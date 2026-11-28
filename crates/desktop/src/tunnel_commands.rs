//! Puente IPC de los túneles: DTOs, eventos limitados y comandos Tauri.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tracing::{info, warn};
use tuki_adapters::key_loader::RusshKeyLoader;
use tuki_adapters::known_hosts::FileHostKeyVerifier;
use tuki_adapters::secret_store::KeyringSecretStore;
use tuki_adapters::session_repository::SqliteSessionRepository;
use tuki_adapters::ssh_transport::RusshTransport;
use tuki_adapters::tunnel_runner::RusshTunnelRunner;
use tuki_application::tunnel_policy::{ReconnectPolicy, TunnelPrompt};
use tuki_core::error::DomainError;
use tuki_core::host::Port;
use tuki_core::port_errors::TunnelError;
use tuki_core::ports::{
    HostKeyFingerprint, SecretString, SessionRepository, TunnelEvents, TunnelRepository,
};
use tuki_core::session::SessionId;
use tuki_core::tunnel::{
    BindAddress, RemoteBind, TunnelFailure, TunnelId, TunnelKind, TunnelSpec, TunnelStats,
    TunnelStatus,
};
use zeroize::Zeroizing;

use crate::terminal::{AppState, CommandError, secret_store};
use crate::tunnels::{StartInput, StartOutcome, TunnelManager};

/// Manager concreto cableado en la composition root.
pub(crate) type DesktopTunnelManager = TunnelManager<
    RusshTransport,
    FileHostKeyVerifier,
    RusshKeyLoader,
    KeyringSecretStore,
    RusshTunnelRunner,
>;

/// Compone el gestor con los puertos reales sin exponer secretos fuera de memoria.
pub(crate) fn build_tunnel_manager(
    transport: &RusshTransport,
    known_hosts: PathBuf,
    emitter: Arc<TunnelEmitter>,
) -> DesktopTunnelManager {
    TunnelManager::new(
        transport.clone(),
        FileHostKeyVerifier::new(known_hosts),
        RusshKeyLoader,
        secret_store(),
        RusshTunnelRunner::new(transport.clone()),
        emitter,
        ReconnectPolicy::default(),
    )
}

/// Túnel enviado a la UI; nunca incluye credenciales.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TunnelDto {
    id: u64,
    session_id: u64,
    name: String,
    kind: &'static str,
    bind_address: Option<String>,
    bind_port: Option<u16>,
    remote_bind: Option<String>,
    remote_port: Option<u16>,
    target_host: Option<String>,
    target_port: Option<u16>,
    allow_lan: bool,
    auto_start: bool,
    status: &'static str,
    failure: Option<&'static str>,
    bytes_in: u64,
    bytes_out: u64,
    connections: u32,
}

/// Entrada del formulario de túnel; los secretos viajan solo en `tunnel_start`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TunnelInput {
    id: Option<u64>,
    session_id: u64,
    name: String,
    kind: String,
    bind_address: Option<String>,
    bind_port: Option<u16>,
    remote_bind: Option<String>,
    remote_port: Option<u16>,
    target_host: Option<String>,
    target_port: Option<u16>,
    allow_lan: bool,
    auto_start: bool,
}

/// Respuesta visible al encender un túnel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum TunnelStartResponse {
    Started,
    Needs {
        prompt: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        fingerprint: Option<String>,
    },
    Failed {
        failure: &'static str,
    },
}

/// Estado en vivo que se funde con la especificación persistida.
#[derive(Clone, Copy)]
pub(crate) struct LiveState {
    status: TunnelStatus,
    stats: TunnelStats,
    last_stats: Option<Instant>,
}

impl Default for LiveState {
    fn default() -> Self {
        Self {
            status: TunnelStatus::Stopped,
            stats: TunnelStats {
                bytes_in: 0,
                bytes_out: 0,
                connections: 0,
            },
            last_stats: None,
        }
    }
}

/// Traduce validaciones del dominio a mensajes accionables en español.
fn domain_error(error: DomainError) -> CommandError {
    if error == DomainError::LanBindNotAllowed {
        warn!(
            event = "tunnel",
            operation = "validate",
            result = "lan_bind_not_allowed"
        );
        return CommandError::new(
            "invalid_input",
            "Marca «Permitir LAN» para escuchar fuera de este equipo",
        );
    }
    CommandError::invalid_input(error)
}

fn port(value: Option<u16>, field: &'static str) -> Result<Port, CommandError> {
    let number =
        value.ok_or_else(|| CommandError::invalid_input(format!("{field} is required")))?;
    Port::new(number).map_err(CommandError::invalid_input)
}

fn bind(input: &TunnelInput) -> Result<BindAddress, CommandError> {
    match input.bind_address.as_deref() {
        None | Some("") => Ok(BindAddress::loopback()),
        Some(value) => value
            .parse::<IpAddr>()
            .map(BindAddress::new)
            .map_err(|error| {
                warn!(
                    event = "tunnel",
                    operation = "validate",
                    ?error,
                    result = "invalid_bind"
                );
                CommandError::invalid_input("bindAddress must be an IP address")
            }),
    }
}

fn remote_bind(value: Option<&str>) -> Result<RemoteBind, CommandError> {
    match value {
        None | Some("") | Some("localhost") => Ok(RemoteBind::Localhost),
        Some("allInterfaces") | Some("0.0.0.0") => Ok(RemoteBind::AllInterfaces),
        _ => {
            warn!(
                event = "tunnel",
                operation = "validate",
                result = "invalid_remote_bind"
            );
            Err(CommandError::invalid_input(
                "remoteBind must be localhost or allInterfaces",
            ))
        }
    }
}

/// Construye y valida la especificación de dominio desde el DTO de entrada.
fn to_spec(input: &TunnelInput, id: TunnelId) -> Result<TunnelSpec, CommandError> {
    let target = input.target_host.as_deref().unwrap_or("");
    let kind = match input.kind.as_str() {
        "local" => TunnelKind::local(
            bind(input)?,
            port(input.bind_port, "bindPort")?,
            target,
            port(input.target_port, "targetPort")?,
        )
        .map_err(CommandError::invalid_input)?,
        "remote" => TunnelKind::remote(
            remote_bind(input.remote_bind.as_deref())?,
            input
                .remote_port
                .map(Port::new)
                .transpose()
                .map_err(CommandError::invalid_input)?,
            target,
            port(input.target_port, "targetPort")?,
        )
        .map_err(CommandError::invalid_input)?,
        "dynamic" => TunnelKind::Dynamic {
            bind: bind(input)?,
            bind_port: port(input.bind_port, "bindPort")?,
        },
        _ => {
            warn!(
                event = "tunnel",
                operation = "validate",
                result = "invalid_kind"
            );
            return Err(CommandError::invalid_input("unknown tunnel kind"));
        }
    };
    TunnelSpec::new(
        id,
        SessionId::new(input.session_id),
        &input.name,
        kind,
        input.allow_lan,
        input.auto_start,
    )
    .map_err(domain_error)
}

fn failure_str(failure: TunnelFailure) -> &'static str {
    match failure {
        TunnelFailure::Connection => "connection",
        TunnelFailure::InvalidKey => "invalid_key",
        TunnelFailure::InvalidPassword => "invalid_password",
        TunnelFailure::PortInUse => "port_in_use",
    }
}

/// Proyecta una especificación y su estado en vivo al DTO de la UI.
fn to_dto(spec: &TunnelSpec, live: LiveState) -> TunnelDto {
    let (kind, bind_address, bind_port, remote_bind, remote_port, target_host, target_port) =
        match &spec.kind {
            TunnelKind::Local {
                bind,
                bind_port: local_port,
                target_host,
                target_port,
            } => (
                "local",
                Some(bind.get().to_string()),
                Some(local_port.get()),
                None,
                None,
                Some(target_host.as_str().to_owned()),
                Some(target_port.get()),
            ),
            TunnelKind::Remote {
                remote_bind: bind,
                remote_port,
                target_host,
                target_port,
            } => (
                "remote",
                None,
                None,
                Some(bind.as_str().to_owned()),
                remote_port.map(Port::get),
                Some(target_host.as_str().to_owned()),
                Some(target_port.get()),
            ),
            TunnelKind::Dynamic { bind, bind_port } => (
                "dynamic",
                Some(bind.get().to_string()),
                Some(bind_port.get()),
                None,
                None,
                None,
                None,
            ),
        };
    let (status, failure) = match live.status {
        TunnelStatus::Starting => ("starting", None),
        TunnelStatus::Active => ("active", None),
        TunnelStatus::Reconnecting => ("reconnecting", None),
        TunnelStatus::Stopped => ("stopped", None),
        TunnelStatus::Failed(value) => ("failed", Some(failure_str(value))),
    };
    TunnelDto {
        id: spec.id.get(),
        session_id: spec.session.get(),
        name: spec.name.clone(),
        kind,
        bind_address,
        bind_port,
        remote_bind,
        remote_port,
        target_host,
        target_port,
        allow_lan: spec.allow_lan,
        auto_start: spec.auto_start,
        status,
        failure,
        bytes_in: live.stats.bytes_in,
        bytes_out: live.stats.bytes_out,
        connections: live.stats.connections,
    }
}

/// Destino de los eventos; `AppHandle` es el emisor real.
pub(crate) trait TunnelEventSink: Send + Sync {
    fn emit(&self, tunnels: &[TunnelDto]);
}

impl TunnelEventSink for AppHandle {
    fn emit(&self, tunnels: &[TunnelDto]) {
        if let Err(error) = Emitter::emit(self, "tunnels", tunnels.to_vec()) {
            warn!(event = "tunnel", operation = "emit", result = ?error);
        }
    }
}

/// Limita las stats a un evento por túnel cada 500 ms.
pub(crate) struct TunnelThrottle;

impl TunnelThrottle {
    const INTERVAL: Duration = Duration::from_millis(500);

    fn should_emit(last: Instant, now: Instant) -> bool {
        now.checked_duration_since(last)
            .is_some_and(|elapsed| elapsed >= Self::INTERVAL)
    }
}

#[derive(Default)]
struct TunnelView {
    specs: HashMap<TunnelId, TunnelSpec>,
    live: HashMap<TunnelId, LiveState>,
}

/// Publica el snapshot completo: cambios de estado al instante, stats limitadas.
pub(crate) struct TunnelEmitter {
    sink: Arc<dyn TunnelEventSink>,
    view: Mutex<TunnelView>,
}

impl TunnelEmitter {
    pub(crate) fn new(sink: Arc<dyn TunnelEventSink>) -> Self {
        Self {
            sink,
            view: Mutex::new(TunnelView::default()),
        }
    }

    fn view(&self) -> MutexGuard<'_, TunnelView> {
        self.view
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn snapshot(&self) -> Vec<TunnelDto> {
        let view = self.view();
        view.specs
            .values()
            .map(|spec| to_dto(spec, view.live.get(&spec.id).copied().unwrap_or_default()))
            .collect()
    }

    fn emit(&self) {
        let snapshot = self.snapshot();
        self.sink.emit(&snapshot);
    }

    pub(crate) fn set_specs(&self, specs: Vec<TunnelSpec>) {
        let active: Vec<TunnelId> = specs.iter().map(|spec| spec.id).collect();
        let mut view = self.view();
        view.specs = specs.into_iter().map(|spec| (spec.id, spec)).collect();
        view.live.retain(|id, _| active.contains(id));
    }

    pub(crate) fn upsert_spec(&self, spec: TunnelSpec) {
        self.view().specs.insert(spec.id, spec);
    }

    pub(crate) fn remove_spec(&self, id: TunnelId) {
        let mut view = self.view();
        view.specs.remove(&id);
        view.live.remove(&id);
    }

    fn live(&self, id: TunnelId) -> LiveState {
        self.view().live.get(&id).copied().unwrap_or_default()
    }

    fn status_of(&self, id: TunnelId) -> TunnelStatus {
        self.live(id).status
    }

    /// Actualiza stats y decide si corresponde publicar; `now` facilita el test del throttle.
    pub(crate) fn record_stats(&self, id: TunnelId, stats: TunnelStats, now: Instant) -> bool {
        let should_emit = {
            let mut view = self.view();
            let live = view.live.entry(id).or_default();
            live.stats = stats;
            match live.last_stats {
                Some(last) if !TunnelThrottle::should_emit(last, now) => false,
                _ => {
                    live.last_stats = Some(now);
                    true
                }
            }
        };
        if should_emit {
            self.emit();
        }
        should_emit
    }
}

impl TunnelEvents for TunnelEmitter {
    fn status(&self, id: TunnelId, status: TunnelStatus) {
        self.view().live.entry(id).or_default().status = status;
        info!(
            event = "tunnel",
            operation = "status",
            tunnel = id.get(),
            ?status
        );
        self.emit();
    }

    fn stats(&self, id: TunnelId, stats: TunnelStats) {
        self.record_stats(id, stats, Instant::now());
    }
}

/// Copia cada secreto a un tipo envuelto; el original se borra al soltarse (`Zeroizing`).
fn into_secret(value: Option<Zeroizing<String>>) -> Option<SecretString> {
    value.map(|raw| SecretString::new(raw.as_str()))
}

fn needs(prompt: TunnelPrompt) -> TunnelStartResponse {
    match prompt {
        TunnelPrompt::HostKey(fingerprint) => TunnelStartResponse::Needs {
            prompt: "host_key",
            fingerprint: Some(fingerprint.as_str().to_owned()),
        },
        TunnelPrompt::Password => TunnelStartResponse::Needs {
            prompt: "password",
            fingerprint: None,
        },
        TunnelPrompt::Passphrase => TunnelStartResponse::Needs {
            prompt: "passphrase",
            fingerprint: None,
        },
    }
}

async fn find_spec(
    repository: &SqliteSessionRepository,
    id: TunnelId,
) -> Result<TunnelSpec, CommandError> {
    let specs = repository
        .list_tunnels(None)
        .await
        .map_err(|error| CommandError::new("io", error))?;
    specs
        .into_iter()
        .find(|spec| spec.id == id)
        .ok_or_else(|| CommandError::not_found("tunnel not found"))
}

/// Datos opcionales del arranque; los secretos se descartan al construir el dominio.
struct StartRequest {
    password: Option<Zeroizing<String>>,
    passphrase: Option<Zeroizing<String>>,
    approved_fingerprint: Option<String>,
    auto: bool,
}

/// Arranque compartido por el comando manual y por `auto_start`.
async fn start_tunnel(
    repository: &SqliteSessionRepository,
    manager: &DesktopTunnelManager,
    emitter: &TunnelEmitter,
    id: u64,
    request: StartRequest,
) -> Result<TunnelStartResponse, CommandError> {
    let StartRequest {
        password,
        passphrase,
        approved_fingerprint,
        auto,
    } = request;
    let tunnel_id = TunnelId::new(id);
    let spec = find_spec(repository, tunnel_id).await?;
    let session = repository
        .get_session(spec.session)
        .await
        .map_err(|error| CommandError::new("io", error))?
        .ok_or_else(|| CommandError::not_found("session not found"))?;
    let approved = approved_fingerprint
        .map(|raw| {
            let parsed = HostKeyFingerprint::new(&raw);
            drop(raw);
            parsed
        })
        .transpose()
        .map_err(|error| {
            warn!(
                event = "tunnel",
                operation = "start",
                tunnel = id,
                ?error,
                result = "invalid_fingerprint"
            );
            CommandError::invalid_input(error)
        })?;
    let input = StartInput {
        password: into_secret(password),
        passphrase: into_secret(passphrase),
        approved_fingerprint: approved,
    };
    let response = match manager.start(spec, session, input).await {
        StartOutcome::Started => TunnelStartResponse::Started,
        StartOutcome::Needs(prompt) => {
            if auto {
                emitter.status(tunnel_id, TunnelStatus::Failed(TunnelFailure::Connection));
                info!(
                    event = "tunnel",
                    operation = "start",
                    tunnel = id,
                    result = "needs_input"
                );
            }
            needs(prompt)
        }
        StartOutcome::Failed(failure) => {
            emitter.status(tunnel_id, TunnelStatus::Failed(failure));
            TunnelStartResponse::Failed {
                failure: failure_str(failure),
            }
        }
    };
    info!(event = "tunnel", operation = "start", tunnel = id, result = ?response);
    Ok(response)
}

/// Lista los túneles guardados con su estado en vivo.
#[tauri::command]
pub(crate) async fn tunnel_list(
    state: State<'_, AppState>,
    emitter: State<'_, Arc<TunnelEmitter>>,
) -> Result<Vec<TunnelDto>, CommandError> {
    let specs = state
        .repository
        .list_tunnels(None)
        .await
        .map_err(|error| CommandError::new("io", error))?;
    emitter.set_specs(specs);
    let snapshot = emitter.snapshot();
    info!(event = "tunnel", operation = "list", count = snapshot.len());
    Ok(snapshot)
}

/// Crea o actualiza un túnel validando la especificación de dominio.
#[tauri::command]
pub(crate) async fn tunnel_save(
    state: State<'_, AppState>,
    emitter: State<'_, Arc<TunnelEmitter>>,
    input: TunnelInput,
) -> Result<TunnelDto, CommandError> {
    let id = match input.id {
        Some(id) => TunnelId::new(id),
        None => state
            .repository
            .next_tunnel_id()
            .await
            .map_err(|error| CommandError::new("io", error))?,
    };
    let spec = to_spec(&input, id)?;
    state
        .repository
        .save_tunnel(&spec)
        .await
        .map_err(|error| CommandError::new("io", error))?;
    emitter.upsert_spec(spec.clone());
    let dto = to_dto(&spec, emitter.live(id));
    emitter.emit();
    info!(
        event = "tunnel",
        operation = "save",
        tunnel = id.get(),
        result = "ok"
    );
    Ok(dto)
}

/// Borra un túnel, deteniéndolo antes si estaba activo.
#[tauri::command]
pub(crate) async fn tunnel_delete(
    state: State<'_, AppState>,
    manager: State<'_, Arc<DesktopTunnelManager>>,
    emitter: State<'_, Arc<TunnelEmitter>>,
    id: u64,
) -> Result<(), CommandError> {
    let tunnel_id = TunnelId::new(id);
    find_spec(&state.repository, tunnel_id).await?;
    if emitter.status_of(tunnel_id) != TunnelStatus::Stopped {
        match manager.stop(tunnel_id).await {
            Ok(()) => info!(
                event = "tunnel",
                operation = "delete",
                tunnel = id,
                result = "stopped"
            ),
            Err(TunnelError::NotFound) => {
                warn!(
                    event = "tunnel",
                    operation = "delete",
                    tunnel = id,
                    result = "already_stopped"
                );
            }
            Err(error) => {
                warn!(event = "tunnel", operation = "delete", tunnel = id, ?error);
                return Err(CommandError::new("io", error));
            }
        }
    }
    state
        .repository
        .delete_tunnel(tunnel_id)
        .await
        .map_err(|error| CommandError::new("io", error))?;
    emitter.remove_spec(tunnel_id);
    emitter.emit();
    info!(
        event = "tunnel",
        operation = "delete",
        tunnel = id,
        result = "ok"
    );
    Ok(())
}

/// Enciende un túnel; los secretos se envían solo cuando la UI los recogió.
#[tauri::command]
pub(crate) async fn tunnel_start(
    state: State<'_, AppState>,
    manager: State<'_, Arc<DesktopTunnelManager>>,
    emitter: State<'_, Arc<TunnelEmitter>>,
    id: u64,
    password: Option<Zeroizing<String>>,
    passphrase: Option<Zeroizing<String>>,
    approved_fingerprint: Option<String>,
) -> Result<TunnelStartResponse, CommandError> {
    start_tunnel(
        &state.repository,
        &manager,
        &emitter,
        id,
        StartRequest {
            password,
            passphrase,
            approved_fingerprint,
            auto: false,
        },
    )
    .await
}

/// Apaga un túnel y publica el estado detenido.
#[tauri::command]
pub(crate) async fn tunnel_stop(
    manager: State<'_, Arc<DesktopTunnelManager>>,
    emitter: State<'_, Arc<TunnelEmitter>>,
    id: u64,
) -> Result<(), CommandError> {
    let tunnel_id = TunnelId::new(id);
    manager.stop(tunnel_id).await.map_err(|error| {
        warn!(event = "tunnel", operation = "stop", tunnel = id, ?error);
        CommandError::new("io", error)
    })?;
    emitter.status(tunnel_id, TunnelStatus::Stopped);
    Ok(())
}

/// Arranca al inicio los túneles marcados con `auto_start`, sin pedir secretos.
pub(crate) async fn auto_start_tunnels(
    repository: SqliteSessionRepository,
    manager: Arc<DesktopTunnelManager>,
    emitter: Arc<TunnelEmitter>,
) {
    let specs = match repository.list_tunnels(None).await {
        Ok(specs) => specs,
        Err(error) => {
            warn!(
                event = "tunnel",
                operation = "auto_start",
                ?error,
                result = "list_failed"
            );
            return;
        }
    };
    emitter.set_specs(specs.clone());
    emitter.emit();
    for spec in specs.into_iter().filter(|spec| spec.auto_start) {
        let id = spec.id.get();
        let request = StartRequest {
            password: None,
            passphrase: None,
            approved_fingerprint: None,
            auto: true,
        };
        match start_tunnel(&repository, &manager, &emitter, id, request).await {
            Ok(_) => info!(
                event = "tunnel",
                operation = "auto_start",
                tunnel = id,
                result = "done"
            ),
            Err(error) => {
                warn!(
                    event = "tunnel",
                    operation = "auto_start",
                    tunnel = id,
                    ?error
                );
            }
        }
    }
}

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tuki_core::host::Port;
    use tuki_core::ports::TunnelEvents;
    use tuki_core::session::SessionId;
    use tuki_core::tunnel::{
        BindAddress, TunnelId, TunnelKind, TunnelSpec, TunnelStats, TunnelStatus,
    };

    use super::{
        to_dto, to_spec, LiveState, TunnelEmitter, TunnelEventSink, TunnelInput,
        TunnelStartResponse, TunnelThrottle,
    };

    fn input() -> TunnelInput {
        TunnelInput {
            id: None,
            session_id: 3,
            name: "web".to_owned(),
            kind: "local".to_owned(),
            bind_address: Some("127.0.0.1".to_owned()),
            bind_port: Some(8080),
            remote_bind: None,
            remote_port: None,
            target_host: Some("example.com".to_owned()),
            target_port: Some(80),
            allow_lan: false,
            auto_start: true,
        }
    }

    fn spec() -> TunnelSpec {
        TunnelSpec::new(
            TunnelId::new(1),
            SessionId::new(3),
            "web",
            TunnelKind::Dynamic {
                bind: BindAddress::loopback(),
                bind_port: Port::default(),
            },
            false,
            false,
        )
        .unwrap()
    }

    #[derive(Clone, Default)]
    struct RecordingEvents {
        batches: Arc<Mutex<Vec<Vec<super::TunnelDto>>>>,
    }

    impl TunnelEventSink for RecordingEvents {
        fn emit(&self, tunnels: &[super::TunnelDto]) {
            self.batches.lock().unwrap().push(tunnels.to_vec());
        }
    }

    #[test]
    fn should_convert_input_to_spec_for_every_kind_when_saving() {
        let local = to_spec(&input(), TunnelId::new(1)).unwrap();
        assert_eq!(local.name, "web");
        assert!(local.auto_start && !local.allow_lan);
        assert!(matches!(local.kind, TunnelKind::Local { .. }));

        let mut remote = input();
        remote.kind = "remote".to_owned();
        remote.remote_bind = Some("allInterfaces".to_owned());
        remote.remote_port = None;
        remote.allow_lan = true;
        let remote = to_spec(&remote, TunnelId::new(2)).unwrap();
        assert!(matches!(remote.kind, TunnelKind::Remote { remote_port: None, .. }));

        let mut dynamic = input();
        dynamic.kind = "dynamic".to_owned();
        let dynamic = to_spec(&dynamic, TunnelId::new(3)).unwrap();
        assert!(matches!(dynamic.kind, TunnelKind::Dynamic { .. }));
    }

    #[test]
    fn should_explain_lan_bind_when_validation_fails() {
        let mut input = input();
        input.bind_address = Some("0.0.0.0".to_owned());
        let error = to_spec(&input, TunnelId::new(1)).unwrap_err();
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["kind"], "invalid_input");
        assert_eq!(
            json["message"],
            "Marca «Permitir LAN» para escuchar fuera de este equipo"
        );
    }

    #[test]
    fn should_serialize_start_responses_in_camel_case_when_reporting_outcomes() {
        let cases = [
            (TunnelStartResponse::Started, r#"{"kind":"started"}"#),
            (
                TunnelStartResponse::Needs {
                    prompt: "host_key",
                    fingerprint: Some("SHA256:abc".to_owned()),
                },
                r#"{"kind":"needs","prompt":"host_key","fingerprint":"SHA256:abc"}"#,
            ),
            (
                TunnelStartResponse::Failed { failure: "port_in_use" },
                r#"{"kind":"failed","failure":"port_in_use"}"#,
            ),
        ];
        for (response, expected) in cases {
            assert_eq!(
                serde_json::to_value(response).unwrap(),
                serde_json::from_str::<serde_json::Value>(expected).unwrap()
            );
        }
    }

    #[test]
    fn should_emit_status_changes_and_throttle_stats_when_publishing() {
        let base = std::time::Instant::now() + Duration::from_secs(10);
        assert!(!TunnelThrottle::should_emit(base - Duration::from_millis(499), base));
        assert!(TunnelThrottle::should_emit(base - Duration::from_millis(500), base));

        let sink = RecordingEvents::default();
        let batches = Arc::clone(&sink.batches);
        let emitter = TunnelEmitter::new(Arc::new(sink));
        let tunnel = spec();
        emitter.upsert_spec(tunnel.clone());
        let stats = TunnelStats { bytes_in: 1, bytes_out: 2, connections: 3 };

        emitter.record_stats(tunnel.id, stats, base);
        emitter.record_stats(tunnel.id, stats, base + Duration::from_millis(100));
        assert_eq!(batches.lock().unwrap().len(), 1);
        emitter.record_stats(tunnel.id, stats, base + Duration::from_millis(500));
        assert_eq!(batches.lock().unwrap().len(), 2);

        emitter.status(tunnel.id, TunnelStatus::Active);
        let batches = batches.lock().unwrap();
        assert_eq!(batches.len(), 3);
        assert_eq!(batches.last().unwrap()[0].status, "active");
        assert_eq!(batches.last().unwrap()[0].bytes_in, 1);
    }

    #[test]
    fn should_omit_secrets_when_serializing_tunnel_dtos() {
        let dto = to_dto(&spec(), LiveState::default());
        let json = serde_json::to_string(&dto).unwrap().to_ascii_lowercase();
        for secret in ["password", "passphrase", "privatekey", "secret"] {
            assert!(!json.contains(secret), "{secret} filtrado en {json}");
        }
        assert!(json.contains("\"sessionid\":3"));
        assert!(json.contains("\"status\":\"stopped\""));
    }
}
