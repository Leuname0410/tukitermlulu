//! Gestor de túneles SSH: conexión compartida, secretos en memoria y reconexión.

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tuki_application::tunnel_policy::{ReconnectPolicy, TunnelPrompt};
    use tuki_core::auth::{AuthMethod, KeyRef};
    use tuki_core::host::{Host, Hostname, Port, Username};
    use tuki_core::port_errors::{HostKeyError, KeyError, SecretError, TransportError, TunnelError};
    use tuki_core::ports::{ChannelId, Connected, ConnectionId, Credential, ExecOutput, HostKeyFingerprint, HostKeyStatus, HostKeyVerifier, KeyLoader, PrivateKey, PtySize, PtySink, SecretKey, SecretStore, SecretString, SshTransport, TunnelEvents, TunnelRunner};
    use tuki_core::session::{Session, SessionId};
    use tuki_core::tunnel::{BindAddress, TunnelFailure, TunnelId, TunnelKind, TunnelSpec, TunnelStatus, TunnelStats};
    use tokio::sync::mpsc;
    use super::{StartInput, StartOutcome, TunnelManager};

    type Manager = TunnelManager<FakeTransport, FakeVerifier, FakeKeys, FakeSecrets, FakeRunner>;
    fn fp() -> HostKeyFingerprint { HostKeyFingerprint::new("SHA256:abc").unwrap() }
    fn session(id: u64, auth: AuthMethod) -> Session { let host = Host { hostname: Hostname::new("example.com").unwrap(), port: Port::default(), username: Username::new("alice").unwrap() }; Session::new(SessionId::new(id), "srv", host, auth, None).unwrap() }
    fn password_session() -> Session { session(7, AuthMethod::Password { remember: false }) }
    fn key_session() -> Session { session(7, AuthMethod::PublicKey { key: KeyRef::new("~/.ssh/id_ed25519").unwrap(), has_passphrase: false }) }
    fn spec(id: u64, s: &Session) -> TunnelSpec { let kind = TunnelKind::local(BindAddress::loopback(), Port::default(), "example.com", Port::default()).unwrap(); TunnelSpec::new(TunnelId::new(id), s.id, "web", kind, false, false).unwrap() }
    fn input(password: Option<&str>, passphrase: Option<&str>, approved: Option<HostKeyFingerprint>) -> StartInput { StartInput { password: password.map(SecretString::new), passphrase: passphrase.map(SecretString::new), approved_fingerprint: approved } }
    fn policy() -> ReconnectPolicy { ReconnectPolicy { base: Duration::from_millis(1), max: Duration::from_millis(5) } }
    fn events() -> (Arc<dyn TunnelEvents>, mpsc::UnboundedReceiver<(TunnelId, TunnelStatus)>) { let (tx, rx) = mpsc::unbounded_channel(); (Arc::new(FakeEvents { tx }), rx) }
    fn transport(outcomes: Vec<Result<(), TransportError>>, status: HostKeyStatus) -> FakeTransport { FakeTransport { state: Arc::new(Mutex::new(TState { connects: 0, auths: 0, closes: 0, credentials: Vec::new(), outcomes: VecDeque::from(outcomes) })), status } }
    fn runner(failures: &[u64], port_in_use: &[u64]) -> FakeRunner { FakeRunner { inner: Arc::new(Mutex::new(RState { starts: Vec::new(), stops: Vec::new(), failures: failures.iter().copied().map(TunnelId::new).collect(), port_in_use: port_in_use.iter().copied().map(TunnelId::new).collect() })) } }
    fn setup(outcomes: Vec<Result<(), TransportError>>, status: HostKeyStatus, keys: Result<(), KeyError>, r: FakeRunner, ui: Arc<dyn TunnelEvents>) -> (Manager, FakeTransport) { let t = transport(outcomes, status); (TunnelManager::new(t.clone(), FakeVerifier { status }, FakeKeys { result: keys }, FakeSecrets, r, ui, policy()), t) }
    async fn next(rx: &mut mpsc::UnboundedReceiver<(TunnelId, TunnelStatus)>) -> TunnelStatus { tokio::time::timeout(Duration::from_millis(500), rx.recv()).await.unwrap().unwrap().1 }

    #[derive(Default)]
    struct TState { connects: usize, auths: usize, closes: usize, credentials: Vec<String>, outcomes: VecDeque<Result<(), TransportError>> }
    #[derive(Clone)]
    struct FakeTransport { state: Arc<Mutex<TState>>, status: HostKeyStatus }
    impl SshTransport for FakeTransport {
        async fn connect(&self, _: &Host) -> Result<Connected, TransportError> { let mut st = self.state.lock().unwrap(); st.connects += 1; Ok(Connected { id: ConnectionId::new(10 + st.connects as u64), fingerprint: fp() }) }
        async fn authenticate(&self, _: ConnectionId, credential: Credential) -> Result<(), TransportError> { let mut st = self.state.lock().unwrap(); st.auths += 1; if let Credential::Password(secret) = credential { st.credentials.push(secret.expose().to_owned()); } st.outcomes.pop_front().unwrap_or(Ok(())) }
        async fn open_pty(&self, _: ConnectionId, _: PtySize, _: Box<dyn PtySink>) -> Result<ChannelId, TransportError> { Err(TransportError::NotConnected) }
        async fn exec(&self, _: ConnectionId, _: &str) -> Result<ExecOutput, TransportError> { Err(TransportError::NotConnected) }
        async fn write(&self, _: ChannelId, _: &[u8]) -> Result<(), TransportError> { Err(TransportError::NotConnected) }
        async fn resize(&self, _: ChannelId, _: PtySize) -> Result<(), TransportError> { Err(TransportError::NotConnected) }
        async fn close(&self, _: ConnectionId) -> Result<(), TransportError> { self.state.lock().unwrap().closes += 1; Ok(()) }
    }

    #[derive(Clone, Copy)]
    struct FakeVerifier { status: HostKeyStatus }
    impl HostKeyVerifier for FakeVerifier {
        async fn verify(&self, _: &Host, _: &HostKeyFingerprint) -> Result<HostKeyStatus, HostKeyError> { Ok(self.status) }
        async fn trust(&self, _: &Host, _: &HostKeyFingerprint) -> Result<(), HostKeyError> { Ok(()) }
    }
    #[derive(Clone)]
    struct FakeKeys { result: Result<(), KeyError> }
    impl KeyLoader for FakeKeys {
        async fn load(&self, _: &KeyRef, _: Option<&SecretString>) -> Result<PrivateKey, KeyError> { self.result?; Ok(PrivateKey::new(vec![1])) }
    }
    #[derive(Clone)]
    struct FakeSecrets;
    impl SecretStore for FakeSecrets {
        async fn get(&self, _: &SecretKey) -> Result<Option<SecretString>, SecretError> { Ok(None) }
        async fn set(&self, _: &SecretKey, _: &SecretString) -> Result<(), SecretError> { Ok(()) }
        async fn delete(&self, _: &SecretKey) -> Result<(), SecretError> { Ok(()) }
    }

    #[derive(Default)]
    struct RState { starts: Vec<(ConnectionId, TunnelId)>, stops: Vec<TunnelId>, failures: std::collections::HashSet<TunnelId>, port_in_use: std::collections::HashSet<TunnelId> }
    #[derive(Clone, Default)]
    struct FakeRunner { inner: Arc<Mutex<RState>> }
    impl TunnelRunner for FakeRunner {
        async fn start(&self, conn: ConnectionId, spec: &TunnelSpec, events: Arc<dyn TunnelEvents>) -> Result<(), TunnelError> {
            let (fail, port) = { let mut st = self.inner.lock().unwrap(); st.starts.push((conn, spec.id)); (st.failures.contains(&spec.id), st.port_in_use.contains(&spec.id)) };
            if port { return Err(TunnelError::PortInUse); }
            if fail { events.status(spec.id, TunnelStatus::Failed(TunnelFailure::Connection)); }
            Ok(())
        }
        async fn stop(&self, id: TunnelId) -> Result<(), TunnelError> { self.inner.lock().unwrap().stops.push(id); Ok(()) }
        async fn stop_connection(&self, _: ConnectionId) {}
    }

    struct FakeEvents { tx: mpsc::UnboundedSender<(TunnelId, TunnelStatus)> }
    impl TunnelEvents for FakeEvents {
        fn status(&self, id: TunnelId, status: TunnelStatus) { let _ = self.tx.send((id, status)); }
        fn stats(&self, _: TunnelId, _: TunnelStats) {}
    }

    #[tokio::test]
    async fn should_share_one_connection_when_two_tunnels_start_on_one_session() {
        let s = password_session(); let (ui, _rx) = events(); let r = runner(&[], &[]);
        let (m, t) = setup(vec![Ok(())], HostKeyStatus::Known, Ok(()), r.clone(), ui);
        assert_eq!(m.start(spec(1, &s), s.clone(), input(Some("pw"), None, None)).await, StartOutcome::Started);
        assert_eq!(m.start(spec(2, &s), s.clone(), input(Some("pw"), None, None)).await, StartOutcome::Started);
        assert_eq!(t.state.lock().unwrap().connects, 1);
        let starts = r.inner.lock().unwrap().starts.clone();
        assert_eq!(starts.len(), 2); assert_eq!(starts[0].0, starts[1].0);
        assert!(m.stop(TunnelId::new(1)).await.is_ok());
        assert_eq!(t.state.lock().unwrap().closes, 0);
        assert!(m.stop(TunnelId::new(2)).await.is_ok());
        assert_eq!(t.state.lock().unwrap().closes, 1);
    }

    #[tokio::test]
    async fn should_fail_with_invalid_password_when_password_is_rejected() {
        let s = password_session(); let (ui, _rx) = events();
        let (m, _) = setup(vec![Err(TransportError::AuthenticationRejected)], HostKeyStatus::Known, Ok(()), runner(&[], &[]), ui);
        assert_eq!(m.start(spec(1, &s), s, input(Some("bad"), None, None)).await, StartOutcome::Failed(TunnelFailure::InvalidPassword));
    }

    #[tokio::test]
    async fn should_fail_with_invalid_key_when_key_cannot_be_loaded() {
        let s = key_session(); let (ui, _rx) = events();
        let (m, _) = setup(vec![Ok(())], HostKeyStatus::Known, Err(KeyError::WrongPassphrase), runner(&[], &[]), ui);
        assert_eq!(m.start(spec(1, &s), s, input(None, Some("bad"), None)).await, StartOutcome::Failed(TunnelFailure::InvalidKey));
    }

    #[tokio::test]
    async fn should_need_host_key_approval_when_fingerprint_is_unknown() {
        let s = password_session(); let (ui, _rx) = events();
        let (m, t) = setup(vec![Ok(())], HostKeyStatus::Unknown, Ok(()), runner(&[], &[]), ui);
        assert_eq!(m.start(spec(1, &s), s, input(Some("pw"), None, None)).await, StartOutcome::Needs(TunnelPrompt::HostKey(fp())));
        assert_eq!(t.state.lock().unwrap().closes, 1);
    }

    #[tokio::test]
    async fn should_fail_with_port_in_use_and_close_when_runner_cannot_bind() {
        let s = password_session(); let (ui, _rx) = events();
        let (m, t) = setup(vec![Ok(())], HostKeyStatus::Known, Ok(()), runner(&[], &[1]), ui);
        assert_eq!(m.start(spec(1, &s), s, input(Some("pw"), None, None)).await, StartOutcome::Failed(TunnelFailure::PortInUse));
        assert_eq!(t.state.lock().unwrap().closes, 1);
    }

    #[tokio::test]
    async fn should_reconnect_and_restart_with_a_new_connection_when_transient_errors_pass() {
        let s = password_session(); let (ui, mut rx) = events(); let r = runner(&[1], &[]);
        let outcomes = vec![Ok(()), Err(TransportError::Connect), Err(TransportError::Connect), Ok(())];
        let (m, t) = setup(outcomes, HostKeyStatus::Known, Ok(()), r.clone(), ui);
        assert_eq!(m.start(spec(1, &s), s, input(Some("pw"), None, None)).await, StartOutcome::Started);
        assert_eq!(next(&mut rx).await, TunnelStatus::Failed(TunnelFailure::Connection));
        assert_eq!(next(&mut rx).await, TunnelStatus::Reconnecting);
        assert_eq!(next(&mut rx).await, TunnelStatus::Active);
        let starts = r.inner.lock().unwrap().starts.clone();
        assert_eq!(starts.len(), 2); assert_ne!(starts[0].0, starts[1].0);
        let st = t.state.lock().unwrap();
        assert_eq!(st.auths, 4); assert_eq!(st.credentials, ["pw", "pw", "pw", "pw"]);
    }

    #[tokio::test]
    async fn should_fail_with_invalid_password_without_retrying_when_reconnection_is_rejected() {
        let s = password_session(); let (ui, mut rx) = events(); let r = runner(&[1], &[]);
        let (m, t) = setup(vec![Ok(()), Err(TransportError::AuthenticationRejected)], HostKeyStatus::Known, Ok(()), r.clone(), ui);
        assert_eq!(m.start(spec(1, &s), s, input(Some("pw"), None, None)).await, StartOutcome::Started);
        assert_eq!(next(&mut rx).await, TunnelStatus::Failed(TunnelFailure::Connection));
        assert_eq!(next(&mut rx).await, TunnelStatus::Reconnecting);
        assert_eq!(next(&mut rx).await, TunnelStatus::Failed(TunnelFailure::InvalidPassword));
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(t.state.lock().unwrap().auths, 2);
        assert_eq!(r.inner.lock().unwrap().starts.len(), 1);
    }

    #[tokio::test]
    async fn should_cancel_reconnection_when_the_last_tunnel_is_stopped() {
        let s = password_session(); let (ui, mut rx) = events(); let r = runner(&[1], &[]);
        let (m, _) = setup(vec![Ok(()), Ok(())], HostKeyStatus::Known, Ok(()), r.clone(), ui);
        assert_eq!(m.start(spec(1, &s), s, input(Some("pw"), None, None)).await, StartOutcome::Started);
        assert_eq!(next(&mut rx).await, TunnelStatus::Failed(TunnelFailure::Connection));
        assert_eq!(next(&mut rx).await, TunnelStatus::Reconnecting);
        assert!(m.stop(TunnelId::new(1)).await.is_ok());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(rx.try_recv().is_err());
        assert_eq!(r.inner.lock().unwrap().starts.len(), 1);
    }

    #[tokio::test]
    async fn should_redact_secrets_when_debug_formatting_manager_types() {
        let (ui, _rx) = events(); let input = input(Some("topsecret"), Some("topsecret"), None);
        let (m, _) = setup(vec![Ok(())], HostKeyStatus::Known, Ok(()), runner(&[], &[]), ui);
        assert!(!format!("{:?}", input).contains("topsecret"));
        assert!(!format!("{:?}", m).contains("topsecret"));
    }
}
