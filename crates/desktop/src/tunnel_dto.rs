//! DTOs de los túneles: validación de la entrada y proyección hacia la UI.

use std::net::IpAddr;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tracing::warn;
use tuki_application::tunnel_policy::TunnelPrompt;
use tuki_core::error::DomainError;
use tuki_core::error_code::ErrorCoded;
use tuki_core::host::Port;
use tuki_core::session::SessionId;
use tuki_core::tunnel::{
    BindAddress, RemoteBind, TunnelFailure, TunnelId, TunnelKind, TunnelSpec, TunnelStats,
    TunnelStatus,
};

use crate::terminal::CommandError;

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
    pub(crate) status: &'static str,
    failure: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_code: Option<u32>,
    pub(crate) bytes_in: u64,
    bytes_out: u64,
    connections: u32,
}

/// Entrada del formulario de túnel; los secretos viajan solo en `tunnel_start`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TunnelInput {
    pub(crate) id: Option<u64>,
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
    pub(crate) status: TunnelStatus,
    pub(crate) stats: TunnelStats,
    pub(crate) last_stats: Option<Instant>,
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
pub(crate) fn to_spec(input: &TunnelInput, id: TunnelId) -> Result<TunnelSpec, CommandError> {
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

pub(crate) fn failure_str(failure: TunnelFailure) -> &'static str {
    match failure {
        TunnelFailure::Connection => "connection",
        TunnelFailure::InvalidKey => "invalid_key",
        TunnelFailure::InvalidPassword => "invalid_password",
        TunnelFailure::PortInUse => "port_in_use",
    }
}

/// Proyecta una especificación y su estado en vivo al DTO de la UI.
pub(crate) fn to_dto(spec: &TunnelSpec, live: LiveState) -> TunnelDto {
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
    let (status, failure, failure_code) = match live.status {
        TunnelStatus::Starting => ("starting", None, None),
        TunnelStatus::Active => ("active", None, None),
        TunnelStatus::Reconnecting => ("reconnecting", None, None),
        TunnelStatus::Stopped => ("stopped", None, None),
        TunnelStatus::Failed(value) => (
            "failed",
            Some(failure_str(value)),
            Some(value.code().value()),
        ),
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
        failure_code,
        bytes_in: live.stats.bytes_in,
        bytes_out: live.stats.bytes_out,
        connections: live.stats.connections,
    }
}

pub(crate) fn needs(prompt: TunnelPrompt) -> TunnelStartResponse {
    match prompt {
        TunnelPrompt::HostKey(fingerprint) => TunnelStartResponse::Needs {
            prompt: "host_key",
            fingerprint: Some(fingerprint.as_str().to_owned()),
        },
        TunnelPrompt::HostKeyChanged(fingerprint) => TunnelStartResponse::Needs {
            prompt: "host_key_changed",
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

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use tuki_core::host::Port;
    use tuki_core::session::SessionId;
    use tuki_core::tunnel::{BindAddress, TunnelFailure, TunnelId, TunnelKind, TunnelSpec, TunnelStatus};

    use super::{to_dto, to_spec, LiveState, TunnelInput, TunnelStartResponse};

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
                TunnelStartResponse::Needs {
                    prompt: "host_key_changed",
                    fingerprint: Some("SHA256:bad".to_owned()),
                },
                r#"{"kind":"needs","prompt":"host_key_changed","fingerprint":"SHA256:bad"}"#,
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
    fn should_omit_secrets_when_serializing_tunnel_dtos() {
        let dto = to_dto(&spec(), LiveState::default());
        let json = serde_json::to_string(&dto).unwrap().to_ascii_lowercase();
        for secret in ["password", "passphrase", "privatekey", "secret"] {
            assert!(!json.contains(secret), "{secret} filtrado en {json}");
        }
        assert!(json.contains("\"sessionid\":3"));
        assert!(json.contains("\"status\":\"stopped\""));
    }

    #[test]
    fn should_expose_failure_code_when_serializing_a_failed_tunnel() {
        let live = LiveState {
            status: TunnelStatus::Failed(TunnelFailure::InvalidKey),
            ..LiveState::default()
        };
        let json = serde_json::to_value(to_dto(&spec(), live)).unwrap();
        assert_eq!(json["failure"], "invalid_key");
        assert_eq!(json["failureCode"], 10802);

        let json = serde_json::to_value(to_dto(&spec(), LiveState::default())).unwrap();
        assert!(json.get("failureCode").is_none());
    }
}
