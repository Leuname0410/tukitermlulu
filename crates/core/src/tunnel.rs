//! Tipos de dominio de túneles. Sin I/O.

use std::net::{IpAddr, Ipv4Addr};

use crate::error::DomainError;
use crate::error_code::{ErrorCode, ErrorCoded, ErrorModule};
use crate::host::{Hostname, Port};
use crate::port_errors::TunnelError;
use crate::session::SessionId;

/// Identificador opaco de un túnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TunnelId(u64);
impl TunnelId {
    pub fn new(value: u64) -> Self {
        Self(value)
    }
    pub fn get(self) -> u64 {
        self.0
    }
}

/// Dirección local donde escucha un túnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindAddress(IpAddr);
impl BindAddress {
    pub fn new(ip: IpAddr) -> Self {
        Self(ip)
    }
    /// Dirección de loopback IPv4 usada por defecto.
    pub fn loopback() -> Self {
        Self(IpAddr::V4(Ipv4Addr::LOCALHOST))
    }
    pub fn get(self) -> IpAddr {
        self.0
    }
    pub fn is_loopback(&self) -> bool {
        self.0.is_loopback()
    }
}

/// Bind remoto de un reenvío inverso; `AllInterfaces` exige `allow_lan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteBind {
    Localhost,
    AllInterfaces,
}
impl RemoteBind {
    /// Valor que espera el servidor SSH.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Localhost => "localhost",
            Self::AllInterfaces => "",
        }
    }
}

/// Configuración de reenvío de un túnel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelKind {
    Local {
        bind: BindAddress,
        bind_port: Port,
        target_host: Hostname,
        target_port: Port,
    },
    Remote {
        remote_bind: RemoteBind,
        /// `None` significa que el servidor SSH asigna el puerto (se envía 0).
        remote_port: Option<Port>,
        target_host: Hostname,
        target_port: Port,
    },
    Dynamic {
        bind: BindAddress,
        bind_port: Port,
    },
}
impl TunnelKind {
    /// Crea un reenvío local validando el destino.
    pub fn local(
        bind: BindAddress,
        bind_port: Port,
        target_host: &str,
        target_port: Port,
    ) -> Result<Self, DomainError> {
        Ok(Self::Local {
            bind,
            bind_port,
            target_host: Hostname::new(target_host)?,
            target_port,
        })
    }
    /// Crea un reenvío remoto validando el destino; `None` pide un puerto libre al servidor.
    pub fn remote(
        remote_bind: RemoteBind,
        remote_port: Option<Port>,
        target_host: &str,
        target_port: Port,
    ) -> Result<Self, DomainError> {
        Ok(Self::Remote {
            remote_bind,
            remote_port,
            target_host: Hostname::new(target_host)?,
            target_port,
        })
    }
    /// Valida que el bind no exponga la LAN sin permiso.
    fn validate(&self, allow_lan: bool) -> Result<(), DomainError> {
        match self {
            Self::Local { bind, .. } => check_bind(*bind, allow_lan),
            Self::Remote { remote_bind, .. } => {
                if *remote_bind == RemoteBind::AllInterfaces && !allow_lan {
                    return Err(DomainError::LanBindNotAllowed);
                }
                Ok(())
            }
            Self::Dynamic { bind, .. } => check_bind(*bind, allow_lan),
        }
    }
}

fn check_bind(bind: BindAddress, allow_lan: bool) -> Result<(), DomainError> {
    if !bind.is_loopback() && !allow_lan {
        Err(DomainError::LanBindNotAllowed)
    } else {
        Ok(())
    }
}

/// Túnel configurado para una sesión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelSpec {
    pub id: TunnelId,
    pub session: SessionId,
    pub name: String,
    pub kind: TunnelKind,
    pub allow_lan: bool,
    pub auto_start: bool,
}
impl TunnelSpec {
    /// Crea un túnel validando nombre, permiso de LAN y destino.
    pub fn new(
        id: TunnelId,
        session: SessionId,
        name: &str,
        kind: TunnelKind,
        allow_lan: bool,
        auto_start: bool,
    ) -> Result<Self, DomainError> {
        let length = name.chars().count();
        if length == 0 || length > 64 || name.trim() != name {
            return Err(DomainError::InvalidTunnelName);
        }
        kind.validate(allow_lan)?;
        Ok(Self {
            id,
            session,
            name: name.to_owned(),
            kind,
            allow_lan,
            auto_start,
        })
    }
}

/// Estado observable de un túnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelStatus {
    Starting,
    Active,
    Reconnecting,
    Stopped,
    Failed(TunnelFailure),
}

/// Motivo de fallo que se muestra al usuario, sin detalles sensibles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelFailure {
    Connection,
    InvalidKey,
    InvalidPassword,
    PortInUse,
}

impl ErrorCoded for TunnelFailure {
    fn code(&self) -> ErrorCode {
        match self {
            Self::Connection => ErrorCode::new(ErrorModule::CoreTunnel, 1),
            Self::InvalidKey => ErrorCode::new(ErrorModule::CoreTunnel, 2),
            Self::InvalidPassword => ErrorCode::new(ErrorModule::CoreTunnel, 3),
            Self::PortInUse => ErrorCode::new(ErrorModule::CoreTunnel, 4),
        }
    }
}

#[cfg(test)]
impl TunnelFailure {
    /// Un ejemplo por variante; el guard sin comodín impide olvidar una al añadirla.
    #[rustfmt::skip]
    pub(crate) fn examples() -> Vec<Self> {
        let all = vec![Self::Connection, Self::InvalidKey, Self::InvalidPassword, Self::PortInUse];
        for example in &all { match example {
            Self::Connection | Self::InvalidKey | Self::InvalidPassword | Self::PortInUse => {}
        } }
        all
    }
}

/// Contadores acumulados de un túnel activo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TunnelStats {
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub connections: u32,
}

impl From<&TunnelError> for TunnelFailure {
    fn from(error: &TunnelError) -> Self {
        match error {
            TunnelError::PortInUse | TunnelError::Bind => Self::PortInUse,
            _ => Self::Connection,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BindAddress, RemoteBind, TunnelError, TunnelFailure, TunnelId, TunnelKind, TunnelSpec,
    };
    use crate::error::DomainError;
    use crate::error_code::{ErrorCoded, ErrorModule};
    use crate::host::Port;
    use crate::session::SessionId;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    #[test]
    fn should_validate_bind_when_creating_spec() {
        let spec = |bind, allow_lan| {
            TunnelSpec::new(
                TunnelId::new(1),
                SessionId::new(2),
                "web",
                TunnelKind::local(bind, Port::default(), "example.com", Port::default())
                    .expect("destino válido"),
                allow_lan,
                true,
            )
        };
        let tunnel = spec(BindAddress::loopback(), false).expect("túnel válido");
        assert_eq!(
            (tunnel.id, tunnel.session, tunnel.name.as_str()),
            (TunnelId::new(1), SessionId::new(2), "web")
        );
        assert!(tunnel.auto_start && !tunnel.allow_lan);
        assert!(BindAddress::new(IpAddr::V6(Ipv6Addr::LOCALHOST)).is_loopback());
        let lan = BindAddress::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert!(!lan.is_loopback());
        assert_eq!(spec(lan, false).err(), Some(DomainError::LanBindNotAllowed));
        assert!(spec(lan, true).is_ok());
        let remote = |remote_bind, allow_lan| {
            TunnelSpec::new(
                TunnelId::new(1),
                SessionId::new(2),
                "web",
                TunnelKind::remote(
                    remote_bind,
                    Some(Port::default()),
                    "example.com",
                    Port::default(),
                )
                .expect("destino válido"),
                allow_lan,
                true,
            )
        };
        assert_eq!(
            remote(RemoteBind::AllInterfaces, false).err(),
            Some(DomainError::LanBindNotAllowed)
        );
        assert!(remote(RemoteBind::AllInterfaces, true).is_ok());
        assert!(remote(RemoteBind::Localhost, false).is_ok());
        assert_eq!(RemoteBind::Localhost.as_str(), "localhost");
        assert_eq!(RemoteBind::AllInterfaces.as_str(), "");
    }

    #[test]
    fn should_allow_server_assigned_port_when_creating_a_remote_tunnel() {
        let kind = TunnelKind::remote(RemoteBind::Localhost, None, "example.com", Port::default())
            .expect("destino válido");
        let TunnelKind::Remote { remote_port, .. } = &kind else {
            panic!("la especificación debe ser remota");
        };
        assert_eq!(*remote_port, None);
        assert!(
            TunnelSpec::new(
                TunnelId::new(1),
                SessionId::new(2),
                "web",
                kind,
                false,
                true,
            )
            .is_ok()
        );
    }

    #[test]
    fn should_validate_name_and_target_when_creating_spec() {
        let local = TunnelKind::local(
            BindAddress::loopback(),
            Port::default(),
            "example.com",
            Port::default(),
        )
        .expect("destino válido");
        let spec = |name| {
            TunnelSpec::new(
                TunnelId::new(1),
                SessionId::new(2),
                name,
                local.clone(),
                false,
                true,
            )
        };
        let long = "a".repeat(65);
        for name in ["", " web", "web ", long.as_str()] {
            assert_eq!(spec(name).err(), Some(DomainError::InvalidTunnelName));
        }
        assert!(
            TunnelKind::local(
                BindAddress::loopback(),
                Port::default(),
                "bad host",
                Port::default()
            )
            .is_err()
        );
    }

    #[test]
    fn should_map_tunnel_errors_when_reporting_a_failure() {
        let cases = [
            (TunnelError::PortInUse, TunnelFailure::PortInUse),
            (TunnelError::Bind, TunnelFailure::PortInUse),
            (TunnelError::Connection, TunnelFailure::Connection),
            (TunnelError::Rejected, TunnelFailure::Connection),
            (TunnelError::NotFound, TunnelFailure::Connection),
            (TunnelError::Io, TunnelFailure::Connection),
        ];
        for (error, failure) in cases {
            assert_eq!(TunnelFailure::from(&error), failure);
        }
    }

    #[test]
    fn should_expose_stable_codes_when_reporting_a_tunnel_failure() {
        let cases = [
            (TunnelFailure::Connection, 10801),
            (TunnelFailure::InvalidKey, 10802),
            (TunnelFailure::InvalidPassword, 10803),
            (TunnelFailure::PortInUse, 10804),
        ];
        for (failure, value) in cases {
            assert_eq!(failure.code().value(), value);
            assert_eq!(failure.code().module(), ErrorModule::CoreTunnel);
        }
    }
}
