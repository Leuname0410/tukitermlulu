//! Puente IPC de los túneles: DTOs, eventos limitados y comandos Tauri.

// La implementación se añade en el commit `feat:` siguiente; estos tests definen el contrato.

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tuki_core::host::Port;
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
        assert!(TunnelThrottle::should_emit(base - Duration::from_millis(499), base));
        assert!(TunnelThrottle::should_emit(base - Duration::from_millis(500), base));
        assert!(!TunnelThrottle::should_emit(base - Duration::from_millis(100), base));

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
