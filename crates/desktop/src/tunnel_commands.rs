//! Comandos Tauri de los túneles y composición del gestor.

use std::path::PathBuf;
use std::sync::Arc;

use tauri::State;
use tracing::{debug, info, warn};
use tuki_adapters::key_loader::RusshKeyLoader;
use tuki_adapters::known_hosts::FileHostKeyVerifier;
use tuki_adapters::secret_store::KeyringSecretStore;
use tuki_adapters::session_repository::SqliteSessionRepository;
use tuki_adapters::ssh_transport::RusshTransport;
use tuki_adapters::tunnel_runner::RusshTunnelRunner;
use tuki_application::tunnel_policy::ReconnectPolicy;
use tuki_core::error_code::ErrorCoded;
use tuki_core::port_errors::TunnelError;
use tuki_core::ports::{
    HostKeyFingerprint, SecretString, SessionRepository, TunnelEvents, TunnelRepository,
};
use tuki_core::tunnel::{TunnelFailure, TunnelId, TunnelSpec, TunnelStatus};
use zeroize::Zeroizing;

use crate::terminal::{AppState, CommandError, secret_store};
use crate::tunnel_dto::{
    TunnelDto, TunnelInput, TunnelStartResponse, failure_str, needs, to_dto, to_spec,
};
use crate::tunnel_emitter::TunnelEmitter;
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

/// Copia cada secreto a un tipo envuelto; el original se borra al soltarse (`Zeroizing`).
fn into_secret(value: Option<Zeroizing<String>>) -> Option<SecretString> {
    value.map(|raw| SecretString::new(raw.as_str()))
}

async fn find_spec(
    repository: &SqliteSessionRepository,
    id: TunnelId,
) -> Result<TunnelSpec, CommandError> {
    let specs = repository
        .list_tunnels(None)
        .await
        .map_err(|error| CommandError::from_coded("io", error))?;
    specs
        .into_iter()
        .find(|spec| spec.id == id)
        .ok_or_else(|| CommandError::not_found("tunnel not found"))
}

/// Publica el apagado; un túnel nunca registrado ya está detenido y no es un error.
fn finish_stop(
    events: &dyn TunnelEvents,
    tunnel_id: TunnelId,
    id: u64,
    result: Result<(), TunnelError>,
) -> Result<(), CommandError> {
    match result {
        Ok(()) => {}
        Err(TunnelError::NotFound) => {
            debug!(
                event = "tunnel",
                operation = "stop",
                tunnel = id,
                result = "unknown"
            );
        }
        Err(error) => {
            warn!(
                event = "tunnel", operation = "stop", tunnel = id, ?error,
                code = %error.code()
            );
            return Err(CommandError::from_coded("io", error));
        }
    }
    events.status(tunnel_id, TunnelStatus::Stopped);
    Ok(())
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
        .map_err(|error| CommandError::from_coded("io", error))?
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
                code = %error.code(),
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
        .map_err(|error| CommandError::from_coded("io", error))?;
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
            .map_err(|error| CommandError::from_coded("io", error))?,
    };
    let spec = to_spec(&input, id)?;
    state
        .repository
        .save_tunnel(&spec)
        .await
        .map_err(|error| CommandError::from_coded("io", error))?;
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
                warn!(
                    event = "tunnel", operation = "delete", tunnel = id, ?error,
                    code = %error.code()
                );
                return Err(CommandError::from_coded("io", error));
            }
        }
    }
    state
        .repository
        .delete_tunnel(tunnel_id)
        .await
        .map_err(|error| CommandError::from_coded("io", error))?;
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
    let result = manager.stop(tunnel_id).await;
    finish_stop(emitter.as_ref(), tunnel_id, id, result)
}

/// Cancela un prompt descartando toda la conexión compartida de su sesión.
#[tauri::command]
pub(crate) async fn tunnel_cancel(
    state: State<'_, AppState>,
    manager: State<'_, Arc<DesktopTunnelManager>>,
    emitter: State<'_, Arc<TunnelEmitter>>,
    id: u64,
) -> Result<(), CommandError> {
    let tunnel_id = TunnelId::new(id);
    let spec = find_spec(&state.repository, tunnel_id).await?;
    let session = spec.session;
    manager.discard_session(session).await;
    emitter.status(tunnel_id, TunnelStatus::Stopped);
    info!(
        event = "tunnel",
        operation = "cancel",
        tunnel = id,
        session = session.get(),
        result = "discarded"
    );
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
                code = %error.code(),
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
mod tests {
    use std::sync::{Arc, Mutex};

    use tuki_core::port_errors::TunnelError;
    use tuki_core::ports::TunnelEvents;
    use tuki_core::tunnel::{TunnelId, TunnelStats, TunnelStatus};

    use super::finish_stop;

    #[derive(Default)]
    struct RecordingEvents {
        statuses: Arc<Mutex<Vec<TunnelStatus>>>,
    }

    impl TunnelEvents for RecordingEvents {
        fn status(&self, _: TunnelId, status: TunnelStatus) {
            self.statuses.lock().unwrap().push(status);
        }
        fn stats(&self, _: TunnelId, _: TunnelStats) {}
    }

    #[test]
    fn should_return_ok_and_emit_stopped_when_stopping_an_unregistered_tunnel() {
        let events = RecordingEvents::default();
        let statuses = Arc::clone(&events.statuses);
        assert!(finish_stop(&events, TunnelId::new(42), 42, Err(TunnelError::NotFound)).is_ok());
        assert_eq!(statuses.lock().unwrap().as_slice(), [TunnelStatus::Stopped]);
    }
}
