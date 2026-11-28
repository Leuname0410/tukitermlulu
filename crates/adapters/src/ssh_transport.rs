//! Adaptador SSH basado en `russh`: handshake, huella del host y autenticación.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use russh::client::{AuthResult, ChannelOpenHandle, Config, Handle, Msg, Session};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, ChannelWriteHalf};
use russh::{Disconnect, Error as RusshError};
use tokio::io::copy_bidirectional;
use tokio::net::TcpStream;
use tokio::sync::{Mutex, watch};
use tuki_core::error_code::{self, ErrorCoded};
use tuki_core::host::Host;
use tuki_core::port_errors::{TransportError, TunnelError};
use tuki_core::ports::{
    ChannelId, Connected, ConnectionId, Credential, ExecOutput, HostKeyFingerprint, PrivateKey,
    PtySink, PtySize, SshTransport, TunnelEvents,
};
use tuki_core::tunnel::TunnelId;

use crate::tunnel_runner::Stats;

/// Tope de bytes retenidos por cada flujo de un `exec`; el resto se descarta.
const EXEC_OUTPUT_LIMIT: usize = 64 * 1024;

/// Etiqueta del resultado para logs: `ok` o la variante del error.
fn result_label<T, E: std::fmt::Debug>(result: &Result<T, E>) -> String {
    match result {
        Ok(_) => "ok".to_owned(),
        Err(error) => format!("{error:?}"),
    }
}

/// Variante segura de un error `russh`: nunca incluye payload con datos del usuario.
fn russh_kind(error: &RusshError) -> &'static str {
    match error {
        RusshError::IO(_) => "io",
        RusshError::Keys(_) | RusshError::SshKey(_) => "key",
        RusshError::ChannelOpenFailure(_) => "channel_open_failure",
        RusshError::Elapsed(_) | RusshError::ConnectionTimeout | RusshError::KeepaliveTimeout => {
            "timeout"
        }
        RusshError::Disconnect
        | RusshError::HUP
        | RusshError::RecvError
        | RusshError::SendError => "closed",
        RusshError::RequestDenied
        | RusshError::NotAuthenticated
        | RusshError::UnsupportedAuthMethod => "auth",
        _ => "protocol",
    }
}

/// Registra un fallo al abrir el PTY y devuelve el error del dominio.
fn open_pty_failure(conn: ConnectionId, kind: &'static str) -> TransportError {
    tracing::warn!(
        event = "open_pty",
        operation = "open_pty",
        connection = conn.get(),
        kind,
        code = %error_code::SSH_OPEN_PTY
    );
    TransportError::OpenPty
}

fn append_capped(buffer: &mut Vec<u8>, data: &[u8]) {
    let available = EXEC_OUTPUT_LIMIT.saturating_sub(buffer.len());
    buffer.extend_from_slice(&data[..data.len().min(available)]);
}

#[derive(Clone)]
pub struct ForwardEntry {
    pub(crate) target_host: String,
    pub(crate) target_port: u16,
    pub(crate) tunnel: TunnelId,
    pub(crate) events: Arc<dyn TunnelEvents>,
    pub(crate) stats: Arc<Mutex<Stats>>,
    pub(crate) cancel: watch::Receiver<bool>,
}

/// Registro de binds remotos: solo los canales dados de alta aquí son aceptados.
#[derive(Default)]
pub struct ForwardRegistry {
    entries: HashMap<(String, u16), ForwardEntry>,
}

impl ForwardRegistry {
    pub(crate) fn register(&mut self, address: &str, port: u16, entry: ForwardEntry) {
        self.entries.insert((address.to_owned(), port), entry);
    }

    /// Busca `(dirección, puerto)`; `None` significa que el canal debe rechazarse.
    pub fn resolve(&self, address: &str, port: u32) -> Option<ForwardEntry> {
        let Ok(port) = u16::try_from(port) else {
            tracing::debug!(
                event = "tunnel",
                operation = "resolve_forward",
                result = "invalid_port"
            );
            return None;
        };
        self.entries.get(&(address.to_owned(), port)).cloned()
    }

    pub(crate) fn unregister(&mut self, address: &str, port: u16) {
        self.entries.remove(&(address.to_owned(), port));
    }

    /// Actualiza el puerto del bind cuando el servidor asignó uno (`port == 0`).
    pub(crate) fn rekey(&mut self, address: &str, from: u16, to: u16) {
        if let Some(entry) = self.entries.remove(&(address.to_owned(), from)) {
            self.entries.insert((address.to_owned(), to), entry);
        }
    }
}

/// Copia un `forwarded-tcpip` al destino local; al soltarlo se cierra el canal.
async fn forward_connection(entry: ForwardEntry, mut channel: russh::ChannelStream<Msg>) {
    let work = async {
        let mut local = TcpStream::connect((entry.target_host.as_str(), entry.target_port)).await?;
        copy_bidirectional(&mut local, &mut channel).await
    };
    let mut cancel = entry.cancel.clone();
    tokio::select! {
        _ = cancel.changed() => {}
        result = work => match result {
            Ok((output, input)) => {
                crate::tunnel_runner::report(
                    &entry.stats, &entry.events, entry.tunnel, input, output,
                ).await;
                tracing::info!(event = "tunnel", operation = "forwarded", tunnel = entry.tunnel.get(), result = "ok");
            }
            Err(error) => tracing::warn!(
                event = "tunnel", operation = "forwarded", tunnel = entry.tunnel.get(),
                result = ?error.kind(),
                code = %TransportError::Io.code()
            ),
        },
    }
}

struct FingerprintHandler {
    fingerprint: Arc<Mutex<Option<String>>>,
    forwards: Arc<Mutex<ForwardRegistry>>,
}

impl russh::client::Handler for FingerprintHandler {
    type Error = RusshError;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let observed = server_public_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        *self.fingerprint.lock().await = Some(observed);
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let entry = self
            .forwards
            .lock()
            .await
            .resolve(connected_address, connected_port);
        let Some(entry) = entry else {
            tracing::warn!(
                event = "tunnel",
                operation = "forwarded",
                result = "unregistered",
                port = connected_port,
                code = %TunnelError::Rejected.code()
            );
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(forward_connection(entry, channel.into_stream()));
        Ok(())
    }
}

/// Conexión viva junto al usuario del `Host` original y su registro de reenvíos.
struct StoredConnection {
    handle: Handle<FingerprintHandler>,
    username: String,
    forwards: Arc<Mutex<ForwardRegistry>>,
}

/// Conexión compartida: cada operación bloquea solo su propio handle, nunca el mapa.
type SharedConnection = Arc<Mutex<StoredConnection>>;

/// Escritor de un PTY junto a la conexión que lo originó.
struct PtyChannel {
    connection: ConnectionId,
    writer: Arc<ChannelWriteHalf<Msg>>,
}

/// Canales PTY compartidos con la tarea lectora; nunca se retiene el lock durante I/O.
type SharedChannels = Arc<Mutex<HashMap<ChannelId, PtyChannel>>>;

/// Estado interno compartido: todos los clones ven las mismas conexiones y canales.
struct Inner {
    config: Arc<Config>,
    connect_timeout: Duration,
    connections: Mutex<HashMap<ConnectionId, SharedConnection>>,
    channels: SharedChannels,
    next_id: AtomicU64,
    next_channel_id: AtomicU64,
}

/// Transporte SSH con keepalive activo y connections indexadas por `ConnectionId`.
#[derive(Clone)]
pub struct RusshTransport {
    inner: Arc<Inner>,
}

impl RusshTransport {
    /// Crea el transporte con 20 s de timeout de conexión y keepalive de 30 s.
    pub fn new() -> Self {
        Self::with_connect_timeout(Duration::from_secs(20))
    }

    /// Crea el transporte con un timeout de handshake personalizado.
    pub fn with_connect_timeout(connect_timeout: Duration) -> Self {
        let config = Config {
            keepalive_interval: Some(Duration::from_secs(30)),
            keepalive_max: 3,
            inactivity_timeout: None,
            ..Config::default()
        };
        Self {
            inner: Arc::new(Inner {
                config: Arc::new(config),
                connect_timeout,
                connections: Mutex::new(HashMap::new()),
                channels: Arc::new(Mutex::new(HashMap::new())),
                next_id: AtomicU64::new(1),
                next_channel_id: AtomicU64::new(1),
            }),
        }
    }

    async fn connection_for(
        &self,
        conn: ConnectionId,
        operation: &str,
    ) -> Option<SharedConnection> {
        let connection = self.inner.connections.lock().await.get(&conn).cloned();
        if connection.is_none() {
            tracing::warn!(
                event = "tunnel",
                operation,
                connection = conn.get(),
                result = "NotConnected",
                code = %TransportError::NotConnected.code()
            );
        }
        connection
    }

    /// Abre un canal `direct-tcpip` sobre una conexión ya autenticada.
    pub(crate) async fn open_direct_tcpip(
        &self,
        conn: ConnectionId,
        target_host: &str,
        target_port: u16,
        origin_host: &str,
        origin_port: u16,
    ) -> Result<russh::ChannelStream<Msg>, TransportError> {
        let connection = {
            let connections = self.inner.connections.lock().await;
            Arc::clone(connections.get(&conn).ok_or(TransportError::NotConnected)?)
        };
        let stored = connection.lock().await;
        let channel = stored
            .handle
            .channel_open_direct_tcpip(
                target_host,
                u32::from(target_port),
                origin_host,
                u32::from(origin_port),
            )
            .await
            .map_err(|error| {
                tracing::warn!(
                    event = "tunnel",
                    operation = "open_direct",
                    connection = conn.get(),
                    kind = russh_kind(&error),
                    code = %error_code::SSH_IO
                );
                TransportError::Io
            })?;
        Ok(channel.into_stream())
    }

    /// Registra el bind y pide al servidor que escuche para un reenvío remoto.
    pub(crate) async fn tcpip_forward(
        &self,
        conn: ConnectionId,
        bind: &str,
        port: u16,
        entry: ForwardEntry,
    ) -> Result<u16, TunnelError> {
        let tunnel = entry.tunnel.get();
        let Some(connection) = self.connection_for(conn, "tcpip_forward").await else {
            return Err(TunnelError::NotFound);
        };
        let stored = connection.lock().await;
        stored.forwards.lock().await.register(bind, port, entry);
        match stored.handle.tcpip_forward(bind, u32::from(port)).await {
            Ok(assigned) => {
                // `russh` devuelve 0 cuando el servidor respeta el puerto pedido.
                let Ok(assigned) = u16::try_from(assigned) else {
                    tracing::warn!(
                        event = "tunnel",
                        operation = "tcpip_forward",
                        tunnel,
                        result = "invalid_port",
                        code = %error_code::SSH_FORWARD_REJECTED
                    );
                    stored.forwards.lock().await.unregister(bind, port);
                    return Err(TunnelError::Rejected);
                };
                let bound = if assigned == 0 { port } else { assigned };
                stored.forwards.lock().await.rekey(bind, port, bound);
                tracing::info!(
                    event = "tunnel",
                    operation = "tcpip_forward",
                    tunnel,
                    port = bound,
                    result = "ok"
                );
                Ok(bound)
            }
            Err(error) => {
                tracing::warn!(
                    event = "tunnel",
                    operation = "tcpip_forward",
                    tunnel,
                    kind = russh_kind(&error),
                    code = %error_code::SSH_FORWARD_REJECTED
                );
                stored.forwards.lock().await.unregister(bind, port);
                Err(TunnelError::Rejected)
            }
        }
    }

    /// Cancela el reenvío remoto y retira su entrada del registro compartido.
    pub(crate) async fn cancel_tcpip_forward(&self, conn: ConnectionId, bind: &str, port: u16) {
        let Some(connection) = self.connection_for(conn, "cancel_tcpip_forward").await else {
            return;
        };
        let stored = connection.lock().await;
        let result = stored
            .handle
            .cancel_tcpip_forward(bind, u32::from(port))
            .await;
        if let Err(error) = &result {
            tracing::warn!(
                event = "tunnel",
                operation = "cancel_tcpip_forward",
                port,
                kind = russh_kind(error),
                code = %error_code::SSH_FORWARD_REJECTED
            );
        }
        stored.forwards.lock().await.unregister(bind, port);
        tracing::info!(
            event = "tunnel",
            operation = "cancel_tcpip_forward",
            port,
            result = if result.is_ok() { "ok" } else { "failed" }
        );
    }

    /// Abre un canal para un subsistema SSH, reteniendo el handle solo durante la apertura.
    pub(crate) async fn open_subsystem(
        &self,
        conn: ConnectionId,
        name: &str,
    ) -> Result<Channel<Msg>, TransportError> {
        let channel = {
            let connection = {
                let connections = self.inner.connections.lock().await;
                Arc::clone(connections.get(&conn).ok_or(TransportError::NotConnected)?)
            };
            let stored = connection.lock().await;
            stored
                .handle
                .channel_open_session()
                .await
                .map_err(|error| {
                    tracing::warn!(
                        event = "ssh",
                        operation = "open_subsystem",
                        connection = conn.get(),
                        kind = russh_kind(&error),
                        code = %error_code::SSH_IO
                    );
                    TransportError::Io
                })?
        };
        channel
            .request_subsystem(false, name)
            .await
            .map_err(|error| {
                tracing::warn!(
                    event = "ssh",
                    operation = "open_subsystem",
                    connection = conn.get(),
                    kind = russh_kind(&error),
                    code = %error_code::SSH_IO
                );
                TransportError::Io
            })?;
        tracing::debug!(
            event = "ssh",
            operation = "open_subsystem",
            connection = conn.get(),
            result = "ok"
        );
        Ok(channel)
    }
}

impl Default for RusshTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl SshTransport for RusshTransport {
    async fn connect(&self, host: &Host) -> Result<Connected, TransportError> {
        let started = Instant::now();
        let result: Result<Connected, TransportError> = async {
            let observed = Arc::new(Mutex::new(None));
            let forwards = Arc::new(Mutex::new(ForwardRegistry::default()));
            let handler = FingerprintHandler {
                fingerprint: Arc::clone(&observed),
                forwards: Arc::clone(&forwards),
            };
            let address = (host.hostname.as_str(), host.port.get());
            let handle = tokio::time::timeout(
                self.inner.connect_timeout,
                russh::client::connect(Arc::clone(&self.inner.config), address, handler),
            )
            .await
            .map_err(|error| {
                tracing::warn!(
                    event = "connect", operation = "handshake", kind = ?error,
                    code = %error_code::SSH_HANDSHAKE_TIMEOUT
                );
                TransportError::Connect
            })?
            .map_err(|error| {
                tracing::warn!(
                    event = "connect",
                    operation = "handshake",
                    kind = russh_kind(&error),
                    code = %error_code::SSH_HANDSHAKE
                );
                TransportError::Connect
            })?;
            let raw = observed
                .lock()
                .await
                .take()
                .ok_or(TransportError::Connect)?;
            let fingerprint = HostKeyFingerprint::new(&raw).map_err(|error| {
                tracing::warn!(
                    event = "connect", operation = "fingerprint", kind = ?error,
                    code = %error_code::SSH_FINGERPRINT
                );
                TransportError::Connect
            })?;
            let id = ConnectionId::new(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
            let stored = StoredConnection {
                handle,
                username: host.username.as_str().to_owned(),
                forwards,
            };
            self.inner
                .connections
                .lock()
                .await
                .insert(id, Arc::new(Mutex::new(stored)));
            Ok(Connected { id, fingerprint })
        }
        .await;
        tracing::info!(
            event = "connect",
            operation = "connect",
            host = host.hostname.as_str(),
            port = host.port.get(),
            user = host.username.as_str(),
            duration_ms = started.elapsed().as_millis() as u64,
            result = result_label(&result),
        );
        result
    }

    async fn authenticate(
        &self,
        conn: ConnectionId,
        credential: Credential,
    ) -> Result<(), TransportError> {
        let connection = {
            let connections = self.inner.connections.lock().await;
            Arc::clone(connections.get(&conn).ok_or(TransportError::NotConnected)?)
        };
        let mut stored = connection.lock().await;
        let username = stored.username.clone();
        let method = match &credential {
            Credential::Password(_) => "password",
            Credential::PublicKey(_) => "key",
        };
        let result = match credential {
            Credential::Password(password) => {
                stored
                    .handle
                    .authenticate_password(&username, password.expose())
                    .await
            }
            Credential::PublicKey(key) => {
                let decoded = decode_key(key).await?;
                let hash_alg = stored
                    .handle
                    .best_supported_rsa_hash()
                    .await
                    .map_err(map_auth_error)?
                    .flatten();
                let method = PrivateKeyWithHashAlg::new(Arc::new(decoded), hash_alg);
                stored
                    .handle
                    .authenticate_publickey(&username, method)
                    .await
            }
        };
        let outcome = match result {
            Ok(AuthResult::Success) => Ok(()),
            Ok(AuthResult::Failure { .. }) => Err(TransportError::AuthenticationRejected),
            Err(error) => Err(map_auth_error(error)),
        };
        tracing::info!(
            event = "authenticate",
            operation = "authenticate",
            method,
            result = result_label(&outcome),
        );
        outcome
    }

    async fn open_pty(
        &self,
        conn: ConnectionId,
        size: PtySize,
        sink: Box<dyn PtySink>,
        command: Option<&'static str>,
    ) -> Result<ChannelId, TransportError> {
        if command.is_some() {
            // T-70e ejecutará `command` en el canal con PTY; hoy se rechaza de forma tipada.
            tracing::warn!(
                event = "open_pty",
                operation = "open_pty",
                connection = conn.get(),
                kind = "command_not_supported"
            );
            return Err(TransportError::OpenPty);
        }
        let channel = {
            let connection = {
                let connections = self.inner.connections.lock().await;
                Arc::clone(connections.get(&conn).ok_or(TransportError::NotConnected)?)
            };
            let stored = connection.lock().await;
            stored
                .handle
                .channel_open_session()
                .await
                .map_err(|error| open_pty_failure(conn, russh_kind(&error)))?
        };
        channel
            .request_pty(
                false,
                "xterm-256color",
                u32::from(size.cols),
                u32::from(size.rows),
                0,
                0,
                &[],
            )
            .await
            .map_err(|error| open_pty_failure(conn, russh_kind(&error)))?;
        channel
            .request_shell(false)
            .await
            .map_err(|error| open_pty_failure(conn, russh_kind(&error)))?;

        let (mut reader, writer) = channel.split();
        let channel_id = ChannelId::new(self.inner.next_channel_id.fetch_add(1, Ordering::Relaxed));
        let channels = Arc::clone(&self.inner.channels);
        channels.lock().await.insert(
            channel_id,
            PtyChannel {
                connection: conn,
                writer: Arc::new(writer),
            },
        );
        tracing::info!(
            event = "open_pty",
            operation = "open_pty",
            connection = conn.get(),
            channel = channel_id.get(),
            result = "ok"
        );

        let mut sink = sink;
        tokio::spawn(async move {
            let mut status = None;
            let mut eof = false;
            loop {
                let msg = if eof {
                    // OpenSSH envía EOF antes del exit-status: esperamos un instante para
                    // capturarlo sin bloquear el runtime ni retener locks del transporte.
                    match tokio::time::timeout(Duration::from_secs(1), reader.wait()).await {
                        Ok(Some(msg)) => msg,
                        Ok(None) => {
                            tracing::debug!(
                                event = "pty",
                                operation = "read",
                                connection = conn.get(),
                                channel = channel_id.get(),
                                result = "eof"
                            );
                            break;
                        }
                        Err(_) => {
                            tracing::debug!(
                                event = "pty",
                                operation = "read",
                                connection = conn.get(),
                                channel = channel_id.get(),
                                result = "timeout"
                            );
                            break;
                        }
                    }
                } else {
                    match reader.wait().await {
                        Some(msg) => msg,
                        None => break,
                    }
                };
                match msg {
                    ChannelMsg::Data { data } => {
                        // `PtySink` es síncrono y debe ser barato: esta tarea nunca hace I/O
                        // ni retiene locks del transporte mientras entrega los bytes.
                        sink.data(&data);
                    }
                    ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                    ChannelMsg::Eof => eof = true,
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            channels.lock().await.remove(&channel_id);
            sink.closed(status);
        });

        Ok(channel_id)
    }

    async fn exec(&self, conn: ConnectionId, command: &str) -> Result<ExecOutput, TransportError> {
        let mut channel = {
            let connection = {
                let connections = self.inner.connections.lock().await;
                Arc::clone(connections.get(&conn).ok_or(TransportError::NotConnected)?)
            };
            let stored = connection.lock().await;
            stored
                .handle
                .channel_open_session()
                .await
                .map_err(|error| {
                    tracing::warn!(
                        event = "ssh",
                        operation = "exec",
                        connection = conn.get(),
                        kind = russh_kind(&error),
                        code = %error_code::SSH_IO
                    );
                    TransportError::Io
                })?
        };
        channel.exec(true, command).await.map_err(|error| {
            tracing::warn!(
                event = "ssh",
                operation = "exec",
                connection = conn.get(),
                kind = russh_kind(&error),
                code = %error_code::SSH_IO
            );
            TransportError::Io
        })?;

        let collect = async {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut status = None;
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => append_capped(&mut stdout, &data),
                    ChannelMsg::ExtendedData { data, ext: 1 } => {
                        append_capped(&mut stderr, &data);
                    }
                    ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            ExecOutput {
                stdout,
                stderr,
                status,
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(5), collect)
            .await
            .map_err(|error| {
                tracing::warn!(
                    event = "ssh", operation = "exec", connection = conn.get(), kind = ?error,
                    code = %error_code::SSH_IO
                );
                TransportError::Io
            });
        tracing::info!(
            event = "ssh",
            operation = "exec",
            connection = conn.get(),
            result = result_label(&result)
        );
        result
    }

    async fn write(&self, channel: ChannelId, bytes: &[u8]) -> Result<(), TransportError> {
        let writer = {
            let channels = self.inner.channels.lock().await;
            Arc::clone(
                &channels
                    .get(&channel)
                    .ok_or(TransportError::NotConnected)?
                    .writer,
            )
        };
        let result = writer.data_bytes(bytes.to_vec()).await.map_err(|error| {
            tracing::warn!(
                event = "pty",
                operation = "write",
                channel = channel.get(),
                kind = russh_kind(&error),
                code = %error_code::SSH_IO
            );
            TransportError::Io
        });
        tracing::debug!(
            event = "pty",
            operation = "write",
            channel = channel.get(),
            result = result_label(&result)
        );
        result
    }

    async fn resize(&self, channel: ChannelId, size: PtySize) -> Result<(), TransportError> {
        let writer = {
            let channels = self.inner.channels.lock().await;
            Arc::clone(
                &channels
                    .get(&channel)
                    .ok_or(TransportError::NotConnected)?
                    .writer,
            )
        };
        let result = writer
            .window_change(u32::from(size.cols), u32::from(size.rows), 0, 0)
            .await
            .map_err(|error| {
                tracing::warn!(
                    event = "pty",
                    operation = "resize",
                    channel = channel.get(),
                    kind = russh_kind(&error),
                    code = %TransportError::Resize.code()
                );
                TransportError::Resize
            });
        tracing::debug!(
            event = "pty",
            operation = "resize",
            channel = channel.get(),
            result = result_label(&result)
        );
        result
    }

    async fn close(&self, conn: ConnectionId) -> Result<(), TransportError> {
        let connection = {
            let mut connections = self.inner.connections.lock().await;
            connections.remove(&conn).ok_or_else(|| {
                tracing::warn!(
                    event = "close",
                    operation = "close",
                    connection = conn.get(),
                    result = "NotConnected",
                    code = %TransportError::NotConnected.code()
                );
                TransportError::NotConnected
            })?
        };
        let writers = {
            let mut channels = self.inner.channels.lock().await;
            let ids: Vec<ChannelId> = channels
                .iter()
                .filter(|(_, pty)| pty.connection == conn)
                .map(|(id, _)| *id)
                .collect();
            let mut writers = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(pty) = channels.remove(&id) {
                    writers.push(pty.writer);
                }
            }
            writers
        };
        for writer in writers {
            if let Err(error) = writer.close().await {
                tracing::warn!(
                    event = "pty",
                    operation = "close_pty",
                    connection = conn.get(),
                    kind = russh_kind(&error),
                    code = %error_code::SSH_IO
                );
            }
        }
        let stored = connection.lock().await;
        let result = stored
            .handle
            .disconnect(Disconnect::ByApplication, "", "")
            .await;
        if let Err(error) = &result {
            tracing::warn!(
                event = "ssh",
                operation = "close",
                connection = conn.get(),
                kind = russh_kind(error),
                code = %TransportError::Close.code()
            );
        }
        tracing::info!(
            event = "close",
            operation = "close",
            connection = conn.get(),
            result = if result.is_ok() { "ok" } else { "failed" },
        );
        if result.is_ok() {
            Ok(())
        } else {
            Err(TransportError::Close)
        }
    }
}

async fn decode_key(key: PrivateKey) -> Result<russh::keys::PrivateKey, TransportError> {
    tokio::task::spawn_blocking(move || {
        let text = std::str::from_utf8(key.as_bytes()).map_err(|error| {
            tracing::warn!(
                event = "ssh", operation = "decode_key", kind = ?error,
                code = %error_code::SSH_AUTH_DECODE
            );
            TransportError::Authentication
        })?;
        russh::keys::decode_secret_key(text, None).map_err(|_| {
            tracing::warn!(
                event = "ssh",
                operation = "decode_key",
                kind = "invalid_key",
                code = %error_code::SSH_AUTH_DECODE
            );
            TransportError::Authentication
        })
    })
    .await
    .map_err(|error| {
        tracing::warn!(
            event = "ssh", operation = "decode_key", kind = ?error,
            code = %error_code::SSH_AUTH_DECODE
        );
        TransportError::Authentication
    })?
}

fn map_auth_error(error: RusshError) -> TransportError {
    match error {
        RusshError::IO(_) => TransportError::Io,
        _ => TransportError::Authentication,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key_loader::log_capture::{capture, run};

    #[test]
    fn should_log_warn_when_closing_unknown_connection() {
        let transport = RusshTransport::new();
        let lines = capture(|| {
            assert!(matches!(
                run(transport.close(ConnectionId::new(404))),
                Err(TransportError::NotConnected)
            ));
        });
        assert!(lines.iter().any(|line| line == "WARN close"), "{lines:?}");
        assert!(
            lines.iter().any(|line| line == "WARN code=10404"),
            "{lines:?}"
        );
    }
}
