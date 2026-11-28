//! Gestor de túneles SSH: conexión compartida, secretos en memoria y reconexión.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Weak};

use tokio::sync::{Mutex, Notify};
use tracing::{debug, info, warn};
use tuki_application::establish_connection::{
    ConnectError, EstablishConnection, EstablishOutcome, EstablishRequest,
};
use tuki_application::tunnel_policy::{
    ReconnectPolicy, TunnelDecision, TunnelPrompt, classify, classify_outcome, prompt_for_error,
};
use tuki_core::error_code::ErrorCoded;
use tuki_core::port_errors::TunnelError;
use tuki_core::ports::{
    ConnectionId, HostKeyFingerprint, HostKeyVerifier, KeyLoader, SecretStore, SecretString,
    SshTransport, TunnelEvents, TunnelRunner,
};
use tuki_core::session::{Session, SessionId};
use tuki_core::tunnel::{TunnelFailure, TunnelId, TunnelSpec, TunnelStatus};

/// Credenciales del primer arranque; se retienen solo en memoria para reconectar sin preguntar.
pub struct StartInput {
    pub password: Option<SecretString>,
    pub passphrase: Option<SecretString>,
    pub approved_fingerprint: Option<HostKeyFingerprint>,
}

impl fmt::Debug for StartInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StartInput")
            .field("password", &"[REDACTED]")
            .field("passphrase", &"[REDACTED]")
            .field("approved_fingerprint", &self.approved_fingerprint)
            .finish()
    }
}

/// Resultado visible para la UI al pulsar ON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    Started,
    Needs(TunnelPrompt),
    Failed(TunnelFailure),
}

/// Estado de una sesión: conexión compartida, túneles y secretos retenidos.
struct SessionState {
    session: Session,
    connection: Option<ConnectionId>,
    tunnels: HashSet<TunnelId>,
    password: Option<SecretString>,
    passphrase: Option<SecretString>,
    approved_fingerprint: Option<HostKeyFingerprint>,
    generation: u64,
    reconnecting: bool,
    cancel: Arc<Notify>,
}

impl SessionState {
    fn new(session: Session) -> Self {
        Self {
            session,
            connection: None,
            tunnels: HashSet::new(),
            password: None,
            passphrase: None,
            approved_fingerprint: None,
            generation: 0,
            reconnecting: false,
            cancel: Arc::new(Notify::new()),
        }
    }
}

/// Fallo al resolver la conexión compartida; conserva el error para poder loguearlo.
enum ConnectionFailure {
    Needs(TunnelPrompt),
    Retry(ConnectError),
    Failed(TunnelFailure, Option<ConnectError>),
}

#[derive(Default)]
struct State {
    /// Un mutex por sesión permite esperar la red sin bloquear a las demás.
    sessions: HashMap<SessionId, Arc<Mutex<SessionState>>>,
    specs: HashMap<TunnelId, TunnelSpec>,
}

/// Núcleo compartido por el manager y los eventos de los túneles.
struct Shared<T, V, K, S, R>
where
    T: SshTransport + Clone + 'static,
    V: HostKeyVerifier + 'static,
    K: KeyLoader + 'static,
    S: SecretStore + 'static,
    R: TunnelRunner + 'static,
{
    establish: Arc<EstablishConnection<T, V, K, S>>,
    transport: T,
    runner: R,
    ui: Arc<dyn TunnelEvents>,
    policy: ReconnectPolicy,
    state: Mutex<State>,
}

/// Envuelve los eventos del runner: intercepta `Failed(Connection)` para reconectar.
struct ManagerEvents<T, V, K, S, R>
where
    T: SshTransport + Clone + 'static,
    V: HostKeyVerifier + 'static,
    K: KeyLoader + 'static,
    S: SecretStore + 'static,
    R: TunnelRunner + 'static,
{
    shared: Weak<Shared<T, V, K, S, R>>,
    ui: Arc<dyn TunnelEvents>,
}

impl<T, V, K, S, R> TunnelEvents for ManagerEvents<T, V, K, S, R>
where
    T: SshTransport + Clone + 'static,
    V: HostKeyVerifier + 'static,
    K: KeyLoader + 'static,
    S: SecretStore + 'static,
    R: TunnelRunner + 'static,
{
    fn status(&self, id: TunnelId, status: TunnelStatus) {
        self.ui.status(id, status);
        // Un túnel detecta la caída al usarse: sin tráfico no se detecta (keepalive pendiente).
        if matches!(status, TunnelStatus::Failed(TunnelFailure::Connection))
            && let Some(shared) = self.shared.upgrade()
        {
            let events: Arc<dyn TunnelEvents> = Arc::new(ManagerEvents {
                shared: Arc::downgrade(&shared),
                ui: Arc::clone(&shared.ui),
            });
            tokio::spawn(async move {
                shared.on_connection_failure(id, events).await;
            });
        }
    }

    fn stats(&self, id: TunnelId, stats: tuki_core::tunnel::TunnelStats) {
        self.ui.stats(id, stats);
    }
}

/// Gestor de ciclo de vida de los túneles en la composition root.
pub struct TunnelManager<T, V, K, S, R>
where
    T: SshTransport + Clone + 'static,
    V: HostKeyVerifier + 'static,
    K: KeyLoader + 'static,
    S: SecretStore + 'static,
    R: TunnelRunner + 'static,
{
    shared: Arc<Shared<T, V, K, S, R>>,
    events: Arc<dyn TunnelEvents>,
}

impl<T, V, K, S, R> fmt::Debug for TunnelManager<T, V, K, S, R>
where
    T: SshTransport + Clone + 'static,
    V: HostKeyVerifier + 'static,
    K: KeyLoader + 'static,
    S: SecretStore + 'static,
    R: TunnelRunner + 'static,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TunnelManager([REDACTED])")
    }
}

impl<T, V, K, S, R> TunnelManager<T, V, K, S, R>
where
    T: SshTransport + Clone + 'static,
    V: HostKeyVerifier + 'static,
    K: KeyLoader + 'static,
    S: SecretStore + 'static,
    R: TunnelRunner + 'static,
{
    /// Crea el manager con todos los puertos inyectados y la política de reintentos.
    pub fn new(
        transport: T,
        verifier: V,
        keys: K,
        secrets: S,
        runner: R,
        ui: Arc<dyn TunnelEvents>,
        policy: ReconnectPolicy,
    ) -> Self {
        let shared = Arc::new(Shared {
            establish: Arc::new(EstablishConnection::new(
                transport.clone(),
                verifier,
                keys,
                secrets,
            )),
            transport,
            runner,
            ui: Arc::clone(&ui),
            policy,
            state: Mutex::new(State::default()),
        });
        let events: Arc<dyn TunnelEvents> = Arc::new(ManagerEvents {
            shared: Arc::downgrade(&shared),
            ui,
        });
        Self { shared, events }
    }

    /// Enciende un túnel reutilizando la conexión de la sesión si ya existe.
    pub async fn start(
        &self,
        spec: TunnelSpec,
        session: Session,
        input: StartInput,
    ) -> StartOutcome {
        self.shared.start(spec, session, input, &self.events).await
    }

    /// Apaga un túnel y cierra la conexión cuando no queda ninguno en la sesión.
    pub async fn stop(&self, id: TunnelId) -> Result<(), TunnelError> {
        self.shared.stop(id).await
    }

    /// Descarta la conexión de una sesión al cancelar un prompt de sus túneles.
    pub async fn discard_session(&self, session: SessionId) {
        self.shared.discard_session(session).await
    }
}

impl<T, V, K, S, R> Shared<T, V, K, S, R>
where
    T: SshTransport + Clone + 'static,
    V: HostKeyVerifier + 'static,
    K: KeyLoader + 'static,
    S: SecretStore + 'static,
    R: TunnelRunner + 'static,
{
    /// El lock global solo se toma para obtener el mutex de la sesión, nunca durante la red.
    async fn session_entry(
        &self,
        session_id: SessionId,
        session: &Session,
    ) -> Arc<Mutex<SessionState>> {
        let mut state = self.state.lock().await;
        Arc::clone(
            state
                .sessions
                .entry(session_id)
                .or_insert_with(|| Arc::new(Mutex::new(SessionState::new(session.clone())))),
        )
    }

    /// Resuelve la conexión y traduce el resultado al que espera la UI al encender.
    async fn connection_for(
        &self,
        entry: &mut SessionState,
        session: &Session,
    ) -> Result<ConnectionId, StartOutcome> {
        match self.establish(entry, session).await {
            Ok(connection) => Ok(connection),
            Err(ConnectionFailure::Needs(prompt)) => {
                info!(
                    event = "tunnel",
                    operation = "start",
                    session = session.id.get(),
                    result = "needs",
                    ?prompt
                );
                Err(StartOutcome::Needs(prompt))
            }
            // Al encender no se reintenta: sin red el usuario lo ve de inmediato.
            Err(ConnectionFailure::Retry(error)) => {
                warn!(
                    event = "tunnel",
                    operation = "start",
                    session = session.id.get(),
                    result = "connection",
                    ?error,
                    code = %error.code()
                );
                Err(StartOutcome::Failed(TunnelFailure::Connection))
            }
            Err(ConnectionFailure::Failed(failure, error)) => {
                let code = error.as_ref().map(|error| error.code().value());
                warn!(
                    event = "tunnel", operation = "start", session = session.id.get(),
                    result = ?failure, ?error, ?code
                );
                Err(StartOutcome::Failed(failure))
            }
        }
    }

    /// Reutiliza la conexión viva o establece una nueva con los secretos retenidos.
    async fn establish(
        &self,
        entry: &mut SessionState,
        session: &Session,
    ) -> Result<ConnectionId, ConnectionFailure> {
        if let Some(connection) = entry.connection {
            return Ok(connection);
        }
        match self
            .establish
            .execute(EstablishRequest {
                session,
                password: entry.password.as_ref(),
                passphrase: entry.passphrase.as_ref(),
                approved_fingerprint: entry.approved_fingerprint.as_ref(),
            })
            .await
        {
            Ok(EstablishOutcome::Authenticated { connection }) => {
                entry.connection = Some(connection);
                Ok(connection)
            }
            Ok(outcome) => match classify_outcome(&outcome) {
                Some(prompt) => Err(ConnectionFailure::Needs(prompt)),
                None => {
                    warn!(
                        event = "tunnel",
                        operation = "establish",
                        session = session.id.get(),
                        result = "unexpected",
                        ?outcome
                    );
                    Err(ConnectionFailure::Failed(TunnelFailure::Connection, None))
                }
            },
            Err(error) => {
                if let Some(prompt) = prompt_for_error(&error) {
                    info!(
                        event = "tunnel",
                        operation = "establish",
                        session = session.id.get(),
                        result = "needs",
                        ?prompt
                    );
                    return Err(ConnectionFailure::Needs(prompt));
                }
                match classify(&error, &session.auth) {
                    TunnelDecision::Retry => Err(ConnectionFailure::Retry(error)),
                    TunnelDecision::Fail(failure) => {
                        Err(ConnectionFailure::Failed(failure, Some(error)))
                    }
                }
            }
        }
    }

    async fn start(
        &self,
        spec: TunnelSpec,
        session: Session,
        mut input: StartInput,
        events: &Arc<dyn TunnelEvents>,
    ) -> StartOutcome {
        let (session_id, tunnel_id) = (session.id, spec.id);
        let entry = self.session_entry(session_id, &session).await;
        let (outcome, close, close_connection) = 'start: {
            // El lock por sesión puede cruzar el establish: serializa solo esa sesión.
            let mut guard = entry.lock().await;
            if let Some(password) = input.password.take() {
                guard.password = Some(password);
            }
            if let Some(passphrase) = input.passphrase.take() {
                guard.passphrase = Some(passphrase);
            }
            if let Some(fingerprint) = input.approved_fingerprint.take() {
                guard.approved_fingerprint = Some(fingerprint);
            }
            let connection = match self.connection_for(&mut guard, &session).await {
                Ok(connection) => connection,
                Err(outcome) => break 'start (outcome, false, None),
            };
            match self
                .runner
                .start(connection, &spec, Arc::clone(events))
                .await
            {
                Ok(()) => {
                    guard.tunnels.insert(tunnel_id);
                    (StartOutcome::Started, false, None)
                }
                Err(error) => {
                    let failure = TunnelFailure::from(&error);
                    warn!(
                        event = "tunnel", operation = "start", tunnel = tunnel_id.get(),
                        session = session_id.get(), result = ?failure, ?error,
                        code = %error.code()
                    );
                    let close = guard.tunnels.is_empty();
                    let old = if close {
                        guard.connection = None;
                        guard.password = None;
                        guard.passphrase = None;
                        guard.approved_fingerprint = None;
                        Some(connection)
                    } else {
                        None
                    };
                    (StartOutcome::Failed(failure), close, old)
                }
            }
        };
        if outcome == StartOutcome::Started {
            self.state.lock().await.specs.insert(tunnel_id, spec);
        }
        if close {
            if let Some(connection) = close_connection {
                self.close(connection, session_id).await;
            }
            self.remove_session(session_id, &entry).await;
        }
        info!(
            event = "tunnel", operation = "start", tunnel = tunnel_id.get(),
            session = session_id.get(), result = ?outcome
        );
        outcome
    }

    async fn stop(&self, id: TunnelId) -> Result<(), TunnelError> {
        let (session_id, entry) = {
            let state = self.state.lock().await;
            let Some(spec) = state.specs.get(&id) else {
                warn!(
                    event = "tunnel",
                    operation = "stop",
                    tunnel = id.get(),
                    result = "unknown"
                );
                return Err(TunnelError::NotFound);
            };
            (spec.session, state.sessions.get(&spec.session).cloned())
        };
        let result = match entry {
            None => {
                warn!(
                    event = "tunnel",
                    operation = "stop",
                    tunnel = id.get(),
                    result = "no_session"
                );
                Err(TunnelError::NotFound)
            }
            Some(entry) => {
                let mut guard = entry.lock().await;
                let result = match self.runner.stop(id).await {
                    // Tras una caída el runner ya lo soltó; el túnel sigue siendo de la sesión.
                    Err(TunnelError::NotFound) if guard.tunnels.contains(&id) => {
                        info!(
                            event = "tunnel",
                            operation = "stop",
                            tunnel = id.get(),
                            result = "released_by_connection_loss"
                        );
                        Ok(())
                    }
                    other => other,
                };
                if let Err(error) = &result {
                    warn!(
                        event = "tunnel",
                        operation = "stop",
                        tunnel = id.get(),
                        ?error,
                        code = %error.code()
                    );
                }
                guard.tunnels.remove(&id);
                let connection = if guard.tunnels.is_empty() {
                    guard.generation += 1;
                    guard.cancel.notify_waiters();
                    let connection = guard.connection.take();
                    guard.password = None;
                    guard.passphrase = None;
                    guard.approved_fingerprint = None;
                    connection
                } else {
                    None
                };
                drop(guard);
                self.state.lock().await.specs.remove(&id);
                if let Some(connection) = connection {
                    self.close(connection, session_id).await;
                    self.remove_session(session_id, &entry).await;
                }
                result
            }
        };
        info!(
            event = "tunnel", operation = "stop", tunnel = id.get(),
            session = session_id.get(), result = ?result
        );
        result
    }

    /// Cancela el prompt de una sesión: olvida secretos y, sin túneles vivos, suelta la conexión.
    async fn discard_session(&self, session_id: SessionId) {
        let entry = {
            let state = self.state.lock().await;
            state.sessions.get(&session_id).cloned()
        };
        let Some(entry) = entry else {
            debug!(
                event = "tunnel",
                operation = "cancel",
                session = session_id.get(),
                result = "unknown"
            );
            return;
        };
        let (connection, active) = {
            let mut guard = entry.lock().await;
            if !guard.tunnels.is_empty() {
                // Los túneles en marcha necesitan sus secretos y su bucle de reconexión.
                (None, true)
            } else {
                guard.generation += 1;
                guard.cancel.notify_waiters();
                guard.reconnecting = false;
                // Un secreto tecleado para un prompt cancelado nunca se reutiliza.
                guard.password = None;
                guard.passphrase = None;
                guard.approved_fingerprint = None;
                (guard.connection.take(), false)
            }
        };
        if active {
            info!(
                event = "tunnel",
                operation = "cancel",
                session = session_id.get(),
                result = "kept_active"
            );
            return;
        }
        if let Some(connection) = connection {
            self.runner.stop_connection(connection).await;
            self.close(connection, session_id).await;
        }
        self.remove_session(session_id, &entry).await;
        info!(
            event = "tunnel",
            operation = "cancel",
            session = session_id.get(),
            result = "discarded"
        );
    }

    async fn on_connection_failure(&self, id: TunnelId, events: Arc<dyn TunnelEvents>) {
        let (session_id, entry) = {
            let state = self.state.lock().await;
            let Some(spec) = state.specs.get(&id) else {
                return;
            };
            let Some(entry) = state.sessions.get(&spec.session).cloned() else {
                return;
            };
            (spec.session, entry)
        };
        let (generation, cancel, old, ids, session) = {
            let mut guard = entry.lock().await;
            if guard.connection.is_none() || guard.reconnecting {
                return;
            }
            let old = guard.connection.take();
            guard.reconnecting = true;
            (
                guard.generation,
                Arc::clone(&guard.cancel),
                old,
                guard.tunnels.iter().copied().collect::<Vec<_>>(),
                guard.session.clone(),
            )
        };
        let specs = {
            let state = self.state.lock().await;
            ids.iter()
                .filter_map(|id| state.specs.get(id).cloned())
                .collect::<Vec<_>>()
        };
        if let Some(connection) = old {
            // Libera los listeners y el registro del runner para poder rearrancar con la nueva.
            self.runner.stop_connection(connection).await;
            self.close(connection, session_id).await;
        }
        for spec in &specs {
            self.ui.status(spec.id, TunnelStatus::Reconnecting);
        }
        let mut attempt = 0u32;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(self.policy.delay(attempt)) => {}
                _ = cancel.notified() => break,
            }
            let mut guard = entry.lock().await;
            if guard.generation != generation || !guard.reconnecting || guard.tunnels.is_empty() {
                break;
            }
            match self.establish(&mut guard, &session).await {
                Ok(connection) => {
                    for spec in &specs {
                        if !guard.tunnels.contains(&spec.id) {
                            continue;
                        }
                        let status = match self
                            .runner
                            .start(connection, spec, Arc::clone(&events))
                            .await
                        {
                            Ok(()) => TunnelStatus::Active,
                            Err(error) => {
                                warn!(
                                    event = "tunnel",
                                    operation = "reconnect",
                                    tunnel = spec.id.get(),
                                    ?error,
                                    code = %error.code()
                                );
                                TunnelStatus::Failed(TunnelFailure::from(&error))
                            }
                        };
                        self.ui.status(spec.id, status);
                    }
                    info!(
                        event = "tunnel",
                        operation = "reconnect",
                        session = session_id.get(),
                        attempt,
                        result = "authenticated"
                    );
                    drop(guard);
                    self.finish_reconnect(session_id, generation, false).await;
                    break;
                }
                Err(ConnectionFailure::Needs(prompt)) => {
                    // Nunca se acepta una huella nueva sin aprobación del usuario.
                    info!(
                        event = "tunnel",
                        operation = "reconnect",
                        session = session_id.get(),
                        attempt,
                        result = "needs",
                        ?prompt
                    );
                    for spec in &specs {
                        self.ui
                            .status(spec.id, TunnelStatus::Failed(TunnelFailure::Connection));
                    }
                    drop(guard);
                    self.finish_reconnect(session_id, generation, true).await;
                    break;
                }
                Err(ConnectionFailure::Retry(error)) => {
                    warn!(
                        event = "tunnel",
                        operation = "reconnect",
                        session = session_id.get(),
                        attempt,
                        result = "retry",
                        ?error,
                        code = %error.code()
                    );
                    attempt += 1;
                }
                Err(ConnectionFailure::Failed(failure, error)) => {
                    let code = error.as_ref().map(|error| error.code().value());
                    warn!(
                        event = "tunnel", operation = "reconnect",
                        session = session_id.get(), attempt, result = ?failure, ?error, ?code
                    );
                    for spec in &specs {
                        self.ui.status(spec.id, TunnelStatus::Failed(failure));
                    }
                    drop(guard);
                    self.finish_reconnect(session_id, generation, true).await;
                    break;
                }
            }
        }
    }

    async fn finish_reconnect(&self, session_id: SessionId, generation: u64, failed: bool) {
        let entry = {
            let state = self.state.lock().await;
            state.sessions.get(&session_id).cloned()
        };
        let Some(entry) = entry else { return };
        let mut guard = entry.lock().await;
        if guard.generation != generation {
            return;
        }
        guard.reconnecting = false;
        if failed {
            guard.connection = None;
            guard.password = None;
            guard.passphrase = None;
            guard.approved_fingerprint = None;
        }
        let empty = guard.tunnels.is_empty();
        drop(guard);
        if failed && empty {
            self.remove_session(session_id, &entry).await;
        }
    }

    /// Cierra la conexión informando siempre del resultado.
    async fn close(&self, connection: ConnectionId, session_id: SessionId) {
        match self.transport.close(connection).await {
            Ok(()) => info!(
                event = "tunnel",
                operation = "close",
                session = session_id.get(),
                result = "ok"
            ),
            Err(error) => warn!(
                event = "tunnel",
                operation = "close",
                session = session_id.get(),
                ?error,
                code = %error.code()
            ),
        }
    }

    /// No retira el estado si otro `start` ya tomó el mismo mutex: perdería su conexión.
    async fn remove_session(&self, session_id: SessionId, entry: &Arc<Mutex<SessionState>>) {
        let guard = entry.lock().await;
        if !guard.tunnels.is_empty()
            || guard.connection.is_some()
            || guard.reconnecting
            || Arc::strong_count(entry) > 2
        {
            return;
        }
        let mut state = self.state.lock().await;
        if state
            .sessions
            .get(&session_id)
            .is_some_and(|current| Arc::ptr_eq(current, entry))
        {
            state.sessions.remove(&session_id);
        }
    }
}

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
    use tokio::sync::{mpsc, oneshot};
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
    fn transport(outcomes: Vec<Result<(), TransportError>>) -> FakeTransport { FakeTransport { state: Arc::new(Mutex::new(TState { connects: 0, auths: 0, closes: 0, credentials: Vec::new(), outcomes: VecDeque::from(outcomes) })) } }
    fn runner(failures: &[u64], port_in_use: &[u64]) -> FakeRunner { FakeRunner { inner: Arc::new(Mutex::new(RState { starts: Vec::new(), stops: Vec::new(), failures: failures.iter().copied().map(TunnelId::new).collect(), port_in_use: port_in_use.iter().copied().map(TunnelId::new).collect(), ..RState::default() })) } }
    fn setup(outcomes: Vec<Result<(), TransportError>>, status: HostKeyStatus, keys: Result<(), KeyError>, r: FakeRunner, ui: Arc<dyn TunnelEvents>) -> (Manager, FakeTransport) { let t = transport(outcomes); (TunnelManager::new(t.clone(), FakeVerifier { status }, FakeKeys { result: keys }, FakeSecrets, r, ui, policy()), t) }
    async fn next(rx: &mut mpsc::UnboundedReceiver<(TunnelId, TunnelStatus)>) -> TunnelStatus { tokio::time::timeout(Duration::from_millis(500), rx.recv()).await.unwrap().unwrap().1 }

    #[derive(Default)]
    struct TState { connects: usize, auths: usize, closes: usize, credentials: Vec<String>, outcomes: VecDeque<Result<(), TransportError>> }
    #[derive(Clone)]
    struct FakeTransport { state: Arc<Mutex<TState>> }
    impl SshTransport for FakeTransport {
        async fn connect(&self, _: &Host) -> Result<Connected, TransportError> { let mut st = self.state.lock().unwrap(); st.connects += 1; Ok(Connected { id: ConnectionId::new(10 + st.connects as u64), fingerprint: fp() }) }
        async fn authenticate(&self, _: ConnectionId, credential: Credential) -> Result<(), TransportError> { let mut st = self.state.lock().unwrap(); st.auths += 1; if let Credential::Password(secret) = credential { st.credentials.push(secret.expose().to_owned()); } st.outcomes.pop_front().unwrap_or(Ok(())) }
        async fn open_pty(&self, _: ConnectionId, _: PtySize, _: Box<dyn PtySink>, _: Option<&'static str>) -> Result<ChannelId, TransportError> { Err(TransportError::NotConnected) }
        async fn exec(&self, _: ConnectionId, _: &str) -> Result<ExecOutput, TransportError> { Err(TransportError::NotConnected) }
        async fn write(&self, _: ChannelId, _: &[u8]) -> Result<(), TransportError> { Err(TransportError::NotConnected) }
        async fn resize(&self, _: ChannelId, _: PtySize) -> Result<(), TransportError> { Err(TransportError::NotConnected) }
        async fn close(&self, _: ConnectionId) -> Result<(), TransportError> { self.state.lock().unwrap().closes += 1; Ok(()) }
    }

    /// Transporte que bloquea el `connect` de una sesión hasta que el test libera la señal.
    #[derive(Clone)]
    struct GatedTransport { inner: FakeTransport, gate: Arc<tokio::sync::Mutex<Option<oneshot::Receiver<()>>>>, entered: mpsc::UnboundedSender<()> }
    impl SshTransport for GatedTransport {
        async fn connect(&self, host: &Host) -> Result<Connected, TransportError> {
            if host.hostname.as_str() == "slow.example.com" {
                let gate = self.gate.lock().await.take();
                let _ = self.entered.send(()); // log-exempt: test signal
                if let Some(receiver) = gate { let _ = receiver.await; } // log-exempt: test signal
            }
            self.inner.connect(host).await
        }
        async fn authenticate(&self, connection: ConnectionId, credential: Credential) -> Result<(), TransportError> { self.inner.authenticate(connection, credential).await }
        async fn open_pty(&self, connection: ConnectionId, size: PtySize, sink: Box<dyn PtySink>, command: Option<&'static str>) -> Result<ChannelId, TransportError> { self.inner.open_pty(connection, size, sink, command).await }
        async fn exec(&self, connection: ConnectionId, command: &str) -> Result<ExecOutput, TransportError> { self.inner.exec(connection, command).await }
        async fn write(&self, channel: ChannelId, data: &[u8]) -> Result<(), TransportError> { self.inner.write(channel, data).await }
        async fn resize(&self, channel: ChannelId, size: PtySize) -> Result<(), TransportError> { self.inner.resize(channel, size).await }
        async fn close(&self, connection: ConnectionId) -> Result<(), TransportError> { self.inner.close(connection).await }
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
    struct RState { starts: Vec<(ConnectionId, TunnelId)>, stops: Vec<TunnelId>, failures: std::collections::HashSet<TunnelId>, port_in_use: std::collections::HashSet<TunnelId>, active: std::collections::HashMap<TunnelId, ConnectionId>, stopped_connections: Vec<ConnectionId> }
    #[derive(Clone, Default)]
    struct FakeRunner { inner: Arc<Mutex<RState>> }
    impl TunnelRunner for FakeRunner {
        async fn start(&self, conn: ConnectionId, spec: &TunnelSpec, events: Arc<dyn TunnelEvents>) -> Result<(), TunnelError> {
            // Como el runner real: un id que sigue registrado no se puede volver a arrancar.
            let (fail, port, running) = { let mut st = self.inner.lock().unwrap(); st.starts.push((conn, spec.id)); (st.failures.remove(&spec.id), st.port_in_use.contains(&spec.id), st.active.contains_key(&spec.id)) };
            if running { return Err(TunnelError::Bind); }
            if port { return Err(TunnelError::PortInUse); }
            self.inner.lock().unwrap().active.insert(spec.id, conn);
            if fail { events.status(spec.id, TunnelStatus::Failed(TunnelFailure::Connection)); }
            Ok(())
        }
        async fn stop(&self, id: TunnelId) -> Result<(), TunnelError> { let mut st = self.inner.lock().unwrap(); st.stops.push(id); st.active.remove(&id).map(|_| ()).ok_or(TunnelError::NotFound) }
        async fn stop_connection(&self, conn: ConnectionId) { let mut st = self.inner.lock().unwrap(); st.stopped_connections.push(conn); st.active.retain(|_, c| *c != conn); }
    }

    struct FakeEvents { tx: mpsc::UnboundedSender<(TunnelId, TunnelStatus)> }
    impl TunnelEvents for FakeEvents {
        fn status(&self, id: TunnelId, status: TunnelStatus) { let _ = self.tx.send((id, status)); } // log-exempt: test channel receiver may be dropped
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
    async fn should_ask_to_reconnect_trusting_a_changed_fingerprint() {
        let s = password_session(); let (ui, _rx) = events();
        let (m, t) = setup(vec![Ok(())], HostKeyStatus::Changed, Ok(()), runner(&[], &[]), ui);
        assert_eq!(m.start(spec(1, &s), s.clone(), input(Some("pw"), None, None)).await, StartOutcome::Needs(TunnelPrompt::HostKeyChanged(fp())));
        assert_eq!(t.state.lock().unwrap().closes, 1);
        assert_eq!(m.start(spec(1, &s), s, input(Some("pw"), None, Some(fp()))).await, StartOutcome::Started);
        assert_eq!(t.state.lock().unwrap().connects, 2);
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
        assert_eq!(r.inner.lock().unwrap().stopped_connections, [starts[0].0]);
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
        assert!(m.stop(TunnelId::new(1)).await.is_ok(), "apagar un túnel caído no debe fallar");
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
    async fn should_stop_a_tunnel_of_another_session_while_one_connection_waits_for_the_network() {
        let slow_host = Host { hostname: Hostname::new("slow.example.com").unwrap(), port: Port::default(), username: Username::new("alice").unwrap() };
        let slow = Session::new(SessionId::new(9), "slow", slow_host, AuthMethod::Password { remember: false }, None).unwrap();
        let fast = password_session();
        let (release, gate) = oneshot::channel();
        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
        let transport = GatedTransport { inner: transport(vec![Ok(()), Ok(())]), gate: Arc::new(tokio::sync::Mutex::new(Some(gate))), entered: entered_tx };
        let (ui, _rx) = events();
        let manager = Arc::new(TunnelManager::new(transport, FakeVerifier { status: HostKeyStatus::Known }, FakeKeys { result: Ok(()) }, FakeSecrets, runner(&[], &[]), ui, policy()));
        assert_eq!(manager.start(spec(2, &fast), fast.clone(), input(Some("pw"), None, None)).await, StartOutcome::Started);
        let waiting = { let m = Arc::clone(&manager); tokio::spawn(async move { m.start(spec(1, &slow), slow, input(Some("pw"), None, None)).await }) };
        tokio::time::timeout(Duration::from_millis(500), entered_rx.recv()).await.unwrap().unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(200), manager.stop(TunnelId::new(2))).await.is_ok(), "el stop de otra sesión no debe esperar a la red");
        let _ = release.send(()); // log-exempt: test signal
        assert_eq!(tokio::time::timeout(Duration::from_millis(500), waiting).await.unwrap().unwrap(), StartOutcome::Started);
    }

    #[tokio::test]
    async fn should_redact_secrets_when_debug_formatting_manager_types() {
        let (ui, _rx) = events(); let input = input(Some("topsecret"), Some("topsecret"), None);
        let (m, _) = setup(vec![Ok(())], HostKeyStatus::Known, Ok(()), runner(&[], &[]), ui);
        assert!(!format!("{:?}", input).contains("topsecret"));
        assert!(!format!("{:?}", m).contains("topsecret"));
    }

    #[tokio::test]
    async fn should_ask_for_the_password_again_when_a_session_is_discarded() {
        let password = password_session(); let key = key_session(); let id = password.id;
        let (ui, _rx) = events();
        let (m, _) = setup(vec![Ok(())], HostKeyStatus::Known, Err(KeyError::PassphraseRequired), runner(&[], &[]), ui);
        assert_eq!(m.start(spec(1, &password), password.clone(), input(None, None, None)).await, StartOutcome::Needs(TunnelPrompt::Password));
        assert_eq!(m.start(spec(2, &key), key, input(Some("pw"), None, None)).await, StartOutcome::Needs(TunnelPrompt::Passphrase));
        m.discard_session(id).await;
        assert!(!m.shared.state.lock().await.sessions.contains_key(&id));
        assert_eq!(m.start(spec(1, &password), password, input(None, None, None)).await, StartOutcome::Needs(TunnelPrompt::Password));
    }

    #[tokio::test]
    async fn should_keep_an_active_tunnel_when_discarding_another_prompt_of_the_session() {
        let password = password_session(); let key = key_session(); let id = password.id;
        let (ui, _rx) = events(); let r = runner(&[], &[]);
        let (m, t) = setup(vec![Ok(())], HostKeyStatus::Known, Err(KeyError::PassphraseRequired), r.clone(), ui);
        assert_eq!(m.start(spec(1, &password), password, input(Some("pw"), None, None)).await, StartOutcome::Started);
        // Simula un prompt de reconexión: sin conexión viva, pero con el túnel 1 registrado.
        let generation = {
            let state = m.shared.state.lock().await;
            let entry = state.sessions.get(&id).unwrap();
            let mut guard = entry.lock().await;
            guard.connection = None;
            guard.reconnecting = true;
            guard.generation
        };
        assert_eq!(m.start(spec(2, &key), key, input(None, None, None)).await, StartOutcome::Needs(TunnelPrompt::Passphrase));
        let closes_before = t.state.lock().unwrap().closes;
        m.discard_session(id).await;
        assert_eq!(t.state.lock().unwrap().closes, closes_before);
        assert!(r.inner.lock().unwrap().stopped_connections.is_empty());
        assert!(r.inner.lock().unwrap().active.contains_key(&TunnelId::new(1)));
        {
            let state = m.shared.state.lock().await;
            let entry = state.sessions.get(&id).unwrap();
            let guard = entry.lock().await;
            assert!(guard.tunnels.contains(&TunnelId::new(1)));
            assert_eq!(guard.password.as_ref().map(|s| s.expose()), Some("pw"));
            assert_eq!(guard.generation, generation);
            assert!(guard.reconnecting);
        }
        assert!(m.stop(TunnelId::new(1)).await.is_ok());
    }

    #[tokio::test]
    async fn should_stop_and_close_when_discarding_a_session_with_an_open_connection() {
        let s = password_session(); let id = s.id;
        let (ui, _rx) = events(); let r = runner(&[], &[]);
        let (m, t) = setup(vec![Ok(())], HostKeyStatus::Known, Ok(()), r.clone(), ui);
        assert_eq!(m.start(spec(1, &s), s.clone(), input(Some("pw"), None, None)).await, StartOutcome::Started);
        let connection = r.inner.lock().unwrap().starts[0].0;
        // Sin túneles registrados, la conexión queda huérfana al cancelar el prompt.
        {
            let state = m.shared.state.lock().await;
            let entry = state.sessions.get(&id).unwrap();
            entry.lock().await.tunnels.clear();
        }
        m.discard_session(id).await;
        assert_eq!(r.inner.lock().unwrap().stopped_connections, [connection]);
        assert_eq!(t.state.lock().unwrap().closes, 1);
        assert!(!m.shared.state.lock().await.sessions.contains_key(&id));
    }

    #[tokio::test]
    async fn should_log_the_error_code_when_tunnel_start_fails() {
        use std::io::{self, Write};
        use tracing_subscriber::fmt::MakeWriter;
        use tracing_subscriber::prelude::*;
        #[derive(Clone, Default)]
        struct MemoryWriter(Arc<Mutex<Vec<u8>>>);
        struct MemoryGuard(Arc<Mutex<Vec<u8>>>);
        impl Write for MemoryGuard { fn write(&mut self, buf: &[u8]) -> io::Result<usize> { self.0.lock().unwrap().extend_from_slice(buf); Ok(buf.len()) } fn flush(&mut self) -> io::Result<()> { Ok(()) } }
        impl<'a> MakeWriter<'a> for MemoryWriter { type Writer = MemoryGuard; fn make_writer(&'a self) -> Self::Writer { MemoryGuard(Arc::clone(&self.0)) } }

        let writer = MemoryWriter::default();
        let buffer = Arc::clone(&writer.0);
        let subscriber = tracing_subscriber::registry().with(tracing_subscriber::fmt::layer().with_writer(writer).with_ansi(false).without_time().with_target(false));
        let s = password_session(); let (ui, _rx) = events();
        let (m, _) = setup(vec![Ok(())], HostKeyStatus::Known, Ok(()), runner(&[], &[1]), ui);
        let guard = tracing::subscriber::set_default(subscriber);
        tracing::callsite::rebuild_interest_cache();
        assert_eq!(m.start(spec(1, &s), s, input(Some("pw"), None, None)).await, StartOutcome::Failed(TunnelFailure::PortInUse));
        drop(guard);
        let line = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
        assert!(line.contains("code=10430"), "{line}");
    }
}
