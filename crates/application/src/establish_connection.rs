//! Establece una conexión SSH autenticada, sin abrir PTY.

use tuki_core::auth::AuthMethod;
use tuki_core::error_code::{ErrorCode, ErrorCoded, ErrorModule};
use tuki_core::port_errors::{HostKeyError, KeyError, SecretError, TransportError};
use tuki_core::ports::{
    Connected, ConnectionId, Credential, HostKeyFingerprint, HostKeyStatus, HostKeyVerifier,
    KeyLoader, SecretKey, SecretStore, SecretString, SshTransport,
};
use tuki_core::session::Session;

/// Entrada del caso de uso: credenciales y huella aprobada, sin datos del PTY.
pub struct EstablishRequest<'a> {
    pub session: &'a Session,
    pub password: Option<&'a SecretString>,
    pub passphrase: Option<&'a SecretString>,
    pub approved_fingerprint: Option<&'a HostKeyFingerprint>,
}

/// Resultado de establecer la conexión, o lo que falta para completarla.
#[derive(Debug)]
pub enum EstablishOutcome {
    Authenticated { connection: ConnectionId },
    NeedsHostKeyApproval { fingerprint: HostKeyFingerprint },
    NeedsPassword,
    NeedsPassphrase,
}

/// Errores de la orquestación. Nunca incluyen secretos.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("the host key has changed")]
    HostKeyChanged { fingerprint: HostKeyFingerprint },
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    HostKey(#[from] HostKeyError),
    #[error(transparent)]
    Secret(#[from] SecretError),
    /// Fallo al cerrar la conexión cuando no había otro error que propagar.
    #[error("failed to close the SSH connection")]
    Close,
}

impl ErrorCoded for ConnectError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::HostKeyChanged { .. } => {
                ErrorCode::new(ErrorModule::ApplicationEstablishConnection, 1)
            }
            Self::Transport(error) => error.code(),
            Self::Key(error) => error.code(),
            Self::HostKey(error) => error.code(),
            Self::Secret(error) => error.code(),
            Self::Close => ErrorCode::new(ErrorModule::ApplicationEstablishConnection, 6),
        }
    }
}

#[cfg(test)]
impl ConnectError {
    /// Un ejemplo por variante; el guard sin comodín impide olvidar una al añadirla.
    #[rustfmt::skip]
    pub(crate) fn examples() -> Vec<Self> {
        let fingerprint = HostKeyFingerprint::new("SHA256:examples").expect("huella de prueba válida");
        let all = vec![
            Self::HostKeyChanged { fingerprint },
            Self::Transport(TransportError::Connect),
            Self::Key(KeyError::Io),
            Self::HostKey(HostKeyError::Io),
            Self::Secret(SecretError::Io),
            Self::Close,
        ];
        for example in &all { match example {
            Self::HostKeyChanged { .. } | Self::Transport(_) | Self::Key(_)
            | Self::HostKey(_) | Self::Secret(_) | Self::Close => {}
        } }
        all
    }
}

/// Orquesta handshake, verificación TOFU, credencial y autenticación, sin PTY.
pub struct EstablishConnection<T: SshTransport, V: HostKeyVerifier, K: KeyLoader, S: SecretStore> {
    transport: T,
    verifier: V,
    keys: K,
    secrets: S,
}

#[rustfmt::skip]
impl<T, V, K, S> EstablishConnection<T, V, K, S>
where T: SshTransport, V: HostKeyVerifier, K: KeyLoader, S: SecretStore
{
    /// Crea el caso de uso con los puertos que necesita.
    pub fn new(transport: T, verifier: V, keys: K, secrets: S) -> Self {
        Self { transport, verifier, keys, secrets }
    }

    /// Establece y autentica la conexión; cierra si no termina en `Authenticated`.
    pub async fn execute(&self, request: EstablishRequest<'_>) -> Result<EstablishOutcome, ConnectError> {
        let connected = self.transport.connect(&request.session.host).await?;
        let id = connected.id;
        let outcome = self.authenticate(connected, &request).await;
        if matches!(&outcome, Ok(EstablishOutcome::Authenticated { .. })) { return outcome; }
        close_on_failure(&self.transport, id, outcome).await
    }

    /// Devuelve el transporte para las operaciones posteriores al establecimiento.
    pub(crate) fn transport(&self) -> &T { &self.transport }

    /// Comprueba la huella, resuelve la credencial y autentica, sin abrir canales.
    async fn authenticate(&self, connected: Connected, request: &EstablishRequest<'_>) -> Result<EstablishOutcome, ConnectError> {
        let Connected { id, fingerprint } = connected;
        match self.verifier.verify(&request.session.host, &fingerprint).await? {
            HostKeyStatus::Known => {}
            HostKeyStatus::Unknown if request.approved_fingerprint == Some(&fingerprint) => { self.verifier.trust(&request.session.host, &fingerprint).await?; }
            HostKeyStatus::Unknown => { return Ok(EstablishOutcome::NeedsHostKeyApproval { fingerprint }); }
            HostKeyStatus::Changed if request.approved_fingerprint == Some(&fingerprint) => { self.verifier.trust(&request.session.host, &fingerprint).await?; }
            HostKeyStatus::Changed => { return Err(ConnectError::HostKeyChanged { fingerprint }); }
        }
        let credential = match &request.session.auth {
            AuthMethod::Password { remember } => {
                let password = match request.password {
                    Some(typed) => Some(SecretString::new(typed.expose())),
                    None if *remember => self.secrets.get(&SecretKey { session: request.session.id }).await?,
                    None => None,
                };
                match password { Some(password) => Credential::Password(password), None => return Ok(EstablishOutcome::NeedsPassword) }
            }
            AuthMethod::PublicKey { key, .. } => match self.keys.load(key, request.passphrase).await {
                Ok(key) => Credential::PublicKey(key),
                Err(KeyError::PassphraseRequired) => return Ok(EstablishOutcome::NeedsPassphrase),
                Err(error) => return Err(ConnectError::Key(error)),
            },
        };
        self.transport.authenticate(id, credential).await?;
        Ok(EstablishOutcome::Authenticated { connection: id })
    }
}

/// Cierra la conexión tras un resultado que no es `Authenticated`.
/// El error del `close` solo se propaga como `ConnectError::Close` si no había otro error;
/// si lo había, se descarta para no ocultar la causa original.
pub(crate) async fn close_on_failure<T: SshTransport, R>(
    transport: &T,
    connection: ConnectionId,
    outcome: Result<R, ConnectError>,
) -> Result<R, ConnectError> {
    match transport.close(connection).await {
        Ok(()) => outcome,
        Err(_) => match outcome {
            Err(error) => Err(error),
            Ok(_) => Err(ConnectError::Close),
        },
    }
}

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};
    use tuki_core::auth::{AuthMethod, KeyRef};
    use tuki_core::host::{Host, Hostname, Port, Username};
    use tuki_core::ports::{MockHostKeyVerifier, MockKeyLoader, MockSecretStore, MockSshTransport, PrivateKey};
    use tuki_core::session::SessionId;
    use super::*;

    fn block_on<F: Future>(future: F) -> F::Output { let mut context = Context::from_waker(Waker::noop()); let mut future = std::pin::pin!(future); match future.as_mut().poll(&mut context) { Poll::Ready(output) => output, Poll::Pending => panic!("future pending") } }
    fn conn() -> ConnectionId { ConnectionId::new(1) }
    fn fp() -> HostKeyFingerprint { HostKeyFingerprint::new("SHA256:abc").unwrap() }
    fn other_fp() -> HostKeyFingerprint { HostKeyFingerprint::new("SHA256:stale").unwrap() }

    fn session(auth: AuthMethod) -> Session {
        let host = Host { hostname: Hostname::new("example.com").unwrap(), port: Port::default(), username: Username::new("alice").unwrap() };
        Session::new(SessionId::new(7), "srv", host, auth, None).unwrap()
    }
    fn password_session() -> Session { session(AuthMethod::Password { remember: false }) }
    fn key_session() -> Session { session(AuthMethod::PublicKey { key: KeyRef::new("~/.ssh/id_ed25519").unwrap(), has_passphrase: false }) }
    fn request<'a>(session: &'a Session, password: Option<&'a SecretString>, passphrase: Option<&'a SecretString>) -> EstablishRequest<'a> {
        EstablishRequest { session, password, passphrase, approved_fingerprint: None }
    }

    #[derive(Clone, Copy)]
    enum Auth { Password, Key, Reject, None }

    /// Mocks de la secuencia de establecimiento; `close_error` fuerza un fallo al cerrar.
    fn mocks(status: HostKeyStatus, auth: Auth, close_error: bool, trust_times: usize) -> (MockSshTransport, MockHostKeyVerifier, MockKeyLoader, MockSecretStore) {
        let mut transport = MockSshTransport::new();
        transport.expect_connect().once().returning(|_| Box::pin(async { Ok(Connected { id: conn(), fingerprint: fp() }) }));
        let mut keys = MockKeyLoader::new();
        match auth {
            Auth::Password => { transport.expect_authenticate().once().withf(|_, credential| matches!(credential, Credential::Password(secret) if secret.expose() == "pw")).returning(|_, _| Box::pin(async { Ok(()) })); }
            Auth::Key => {
                keys.expect_load().once().returning(|_, _| Box::pin(async { Ok(PrivateKey::new(vec![1, 2, 3])) }));
                transport.expect_authenticate().once().withf(|_, credential| matches!(credential, Credential::PublicKey(_))).returning(|_, _| Box::pin(async { Ok(()) }));
            }
            Auth::Reject => { transport.expect_authenticate().once().returning(|_, _| Box::pin(async { Err(TransportError::AuthenticationRejected) })); }
            Auth::None => {}
        }
        let closes = if matches!(auth, Auth::Password | Auth::Key) { 0 } else { 1 };
        if close_error { transport.expect_close().times(closes).returning(|_| Box::pin(async { Err(TransportError::Close) })); }
        else { transport.expect_close().times(closes).returning(|_| Box::pin(async { Ok(()) })); }
        let mut verifier = MockHostKeyVerifier::new();
        verifier.expect_verify().once().returning(move |_, _| Box::pin(async move { Ok(status) }));
        verifier.expect_trust().times(trust_times).withf(|host, fingerprint| host.hostname.as_str() == "example.com" && fingerprint.as_str() == "SHA256:abc").returning(|_, _| Box::pin(async { Ok(()) }));
        let mut secrets = MockSecretStore::new();
        secrets.expect_get().times(0).returning(|_| Box::pin(async { Ok(None) }));
        (transport, verifier, keys, secrets)
    }

    #[test]
    fn should_authenticate_with_typed_password_when_host_key_is_known() {
        let session = password_session(); let password = SecretString::new("pw");
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Known, Auth::Password, false, 0);
        let outcome = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request(&session, Some(&password), None))).unwrap();
        assert!(matches!(outcome, EstablishOutcome::Authenticated { connection } if connection == conn()));
    }

    #[test]
    fn should_authenticate_with_key_when_host_key_is_known() {
        let session = key_session();
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Known, Auth::Key, false, 0);
        let outcome = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request(&session, None, None))).unwrap();
        assert!(matches!(outcome, EstablishOutcome::Authenticated { connection } if connection == conn()));
    }

    #[test]
    fn should_need_host_key_approval_and_close_when_fingerprint_is_unknown() {
        let session = password_session(); let password = SecretString::new("pw");
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Unknown, Auth::None, false, 0);
        let outcome = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request(&session, Some(&password), None))).unwrap();
        assert!(matches!(outcome, EstablishOutcome::NeedsHostKeyApproval { fingerprint } if fingerprint == fp()));
    }

    #[test]
    fn should_fail_and_close_when_password_is_rejected() {
        let session = password_session(); let password = SecretString::new("pw");
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Known, Auth::Reject, false, 0);
        let error = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request(&session, Some(&password), None))).unwrap_err();
        assert!(matches!(error, ConnectError::Transport(TransportError::AuthenticationRejected)));
    }

    #[test]
    fn should_report_close_error_when_close_fails_without_another_error() {
        let session = password_session(); let password = SecretString::new("pw");
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Unknown, Auth::None, true, 0);
        let error = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request(&session, Some(&password), None))).unwrap_err();
        assert!(matches!(error, ConnectError::Close));
    }

    #[test]
    fn should_keep_original_error_when_close_also_fails() {
        let session = password_session(); let password = SecretString::new("pw");
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Known, Auth::Reject, true, 0);
        let error = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request(&session, Some(&password), None))).unwrap_err();
        assert!(matches!(error, ConnectError::Transport(TransportError::AuthenticationRejected)));
    }

    #[test]
    fn should_trust_and_authenticate_when_changed_fingerprint_is_exactly_approved() {
        let session = password_session(); let password = SecretString::new("pw"); let approved = fp();
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Changed, Auth::Password, false, 1);
        let request = EstablishRequest { session: &session, password: Some(&password), passphrase: None, approved_fingerprint: Some(&approved) };
        let outcome = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request)).unwrap();
        assert!(matches!(outcome, EstablishOutcome::Authenticated { connection } if connection == conn()));
    }

    #[test]
    fn should_reject_stale_approval_when_host_key_changed_again() {
        let session = password_session(); let password = SecretString::new("pw"); let approved = other_fp();
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Changed, Auth::None, false, 0);
        let request = EstablishRequest { session: &session, password: Some(&password), passphrase: None, approved_fingerprint: Some(&approved) };
        let error = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request)).unwrap_err();
        assert!(matches!(error, ConnectError::HostKeyChanged { fingerprint } if fingerprint == fp()));
    }

    #[test]
    fn should_reject_changed_fingerprint_when_approval_is_missing() {
        let session = password_session(); let password = SecretString::new("pw");
        let (transport, verifier, keys, secrets) = mocks(HostKeyStatus::Changed, Auth::None, false, 0);
        let error = block_on(EstablishConnection::new(transport, verifier, keys, secrets).execute(request(&session, Some(&password), None))).unwrap_err();
        assert!(matches!(error, ConnectError::HostKeyChanged { fingerprint } if fingerprint == fp()));
    }
}
