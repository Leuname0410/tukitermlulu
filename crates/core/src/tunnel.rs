//! Tipos de dominio de túneles. Sin I/O.

#[cfg(test)]
mod tests {
    use super::{
        BindAddress, RemoteBind, TunnelError, TunnelFailure, TunnelId, TunnelKind, TunnelSpec,
    };
    use crate::error::DomainError;
    use crate::host::{Hostname, Port};
    use crate::session::SessionId;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    fn port() -> Port {
        Port::new(8080).expect("puerto válido")
    }

    fn local_kind(bind: BindAddress) -> TunnelKind {
        TunnelKind::local(bind, port(), "example.com", Port::new(22).expect("puerto válido"))
            .expect("destino válido")
    }

    fn spec(kind: TunnelKind, allow_lan: bool) -> Result<TunnelSpec, DomainError> {
        TunnelSpec::new(
            TunnelId::new(1),
            SessionId::new(2),
            "web",
            kind,
            allow_lan,
            true,
        )
    }

    #[test]
    fn should_accept_loopback_bind_when_lan_is_not_allowed() {
        let tunnel = spec(local_kind(BindAddress::loopback()), false).expect("túnel válido");
        assert_eq!(tunnel.id, TunnelId::new(1));
        assert_eq!(tunnel.session, SessionId::new(2));
        assert_eq!(tunnel.name, "web");
        assert!(tunnel.auto_start);
        assert!(!tunnel.allow_lan);
    }

    #[test]
    fn should_reject_non_loopback_bind_when_lan_is_not_allowed() {
        let bind = BindAddress::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert!(spec(local_kind(bind), false).is_err());
        assert!(spec(local_kind(bind), true).is_ok());
    }

    #[test]
    fn should_reject_all_interfaces_remote_bind_when_lan_is_not_allowed() {
        let remote = |remote_bind| {
            TunnelKind::remote(remote_bind, port(), "example.com", Port::new(22).unwrap())
                .expect("destino válido")
        };
        assert!(spec(remote(RemoteBind::AllInterfaces), false).is_err());
        assert!(spec(remote(RemoteBind::AllInterfaces), true).is_ok());
        assert!(spec(remote(RemoteBind::Localhost), false).is_ok());
        assert_eq!(RemoteBind::Localhost.as_str(), "localhost");
        assert_eq!(RemoteBind::AllInterfaces.as_str(), "");
    }

    #[test]
    fn should_reject_invalid_name_when_creating_spec() {
        let long = "a".repeat(65);
        for name in ["", " web", "web ", long.as_str()] {
            assert!(TunnelSpec::new(
                TunnelId::new(1),
                SessionId::new(2),
                name,
                local_kind(BindAddress::loopback()),
                false,
                true,
            )
            .is_err());
        }
        assert!(spec(local_kind(BindAddress::loopback()), false).is_ok());
    }

    #[test]
    fn should_reject_target_with_spaces_when_creating_kind() {
        assert!(TunnelKind::local(
            BindAddress::loopback(),
            port(),
            "bad host",
            Port::new(22).expect("puerto válido"),
        )
        .is_err());
        assert!(Hostname::new("example.com").is_ok());
    }

    #[test]
    fn should_detect_ipv6_loopback_when_checking_bind_address() {
        assert!(BindAddress::loopback().is_loopback());
        assert!(BindAddress::new(IpAddr::V6(Ipv6Addr::LOCALHOST)).is_loopback());
        assert!(!BindAddress::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED)).is_loopback());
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
}
