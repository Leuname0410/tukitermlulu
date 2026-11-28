//! Túneles sobre canales `direct-tcpip` de una conexión SSH ya autenticada.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use tuki_core::error_code::{self, ErrorCoded};
use tuki_core::port_errors::{TransportError, TunnelError};
use tuki_core::ports::{ConnectionId, TunnelEvents, TunnelRunner};
use tuki_core::tunnel::{
    TunnelFailure, TunnelId, TunnelKind, TunnelSpec, TunnelStats, TunnelStatus,
};

use crate::socks5::{self, SocksError, SocksRequest};
use crate::ssh_transport::{ForwardEntry, RusshTransport};

const STATS_INTERVAL: Duration = Duration::from_secs(1);
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);
const MAX_CONSECUTIVE_ACCEPT_FAILURES: u32 = 50;
const SOCKS_TIMEOUT: Duration = Duration::from_secs(10);

/// Actualiza el contador de fallos consecutivos de `accept` y decide si el túnel falló.
fn accept_outcome(consecutive: u32, accepted: bool) -> (u32, bool) {
    if accepted {
        (0, false)
    } else {
        let failures = consecutive.saturating_add(1);
        (failures, failures >= MAX_CONSECUTIVE_ACCEPT_FAILURES)
    }
}

#[derive(Default)]
pub(crate) struct Stats {
    bytes_in: u64,
    bytes_out: u64,
    connections: u32,
    last: Option<Instant>,
    pending: bool,
}

/// Destino fijo de un reenvío local o resuelto por SOCKS5 en uno dinámico.
enum Target {
    Fixed { host: String, port: u16 },
    Dynamic,
}

/// Fallo al atender una conexión, ya registrado en los logs.
enum ServeError {
    Socks(SocksError),
    Transport(TransportError),
    /// Apertura `direct-tcpip` fallida en SOCKS5; ya se respondió `REP=05`.
    SocksConnect(TransportError),
}

impl From<SocksError> for ServeError {
    fn from(error: SocksError) -> Self {
        Self::Socks(error)
    }
}

struct Running {
    conn: ConnectionId,
    remote: Option<(String, u16)>,
    events: Arc<dyn TunnelEvents>,
    stats: Arc<Mutex<Stats>>,
    cancel: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

/// Runner de túneles que reutiliza los canales de la conexión SSH compartida.
#[derive(Clone)]
pub struct RusshTunnelRunner {
    transport: RusshTransport,
    running: Arc<Mutex<HashMap<TunnelId, Running>>>,
}

impl RusshTunnelRunner {
    /// Crea el runner sobre el transporte con las conexiones ya establecidas.
    pub fn new(transport: RusshTransport) -> Self {
        Self {
            transport,
            running: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

async fn emit(stats: &Arc<Mutex<Stats>>, events: &Arc<dyn TunnelEvents>, id: TunnelId) {
    let snapshot = {
        let mut state = stats.lock().await;
        state.last = Some(Instant::now());
        state.pending = false;
        TunnelStats {
            bytes_in: state.bytes_in,
            bytes_out: state.bytes_out,
            connections: state.connections,
        }
    };
    events.stats(id, snapshot);
}

/// Acumula una conexión cerrada; notifica de inmediato o agrupa dentro del segundo.
pub(crate) async fn report(
    stats: &Arc<Mutex<Stats>>,
    events: &Arc<dyn TunnelEvents>,
    id: TunnelId,
    input: u64,
    output: u64,
) {
    let ready = {
        let mut state = stats.lock().await;
        state.bytes_in = state.bytes_in.saturating_add(input);
        state.bytes_out = state.bytes_out.saturating_add(output);
        state.connections = state.connections.saturating_add(1);
        let ready = state.last.is_none_or(|at| at.elapsed() >= STATS_INTERVAL);
        state.pending = !ready;
        ready
    };
    if ready {
        emit(stats, events, id).await;
    }
}

async fn flush(stats: &Arc<Mutex<Stats>>, events: &Arc<dyn TunnelEvents>, id: TunnelId) {
    let pending = stats.lock().await.pending;
    if pending {
        emit(stats, events, id).await;
    }
}

/// Atiende una conexión local o SOCKS5 hasta que termina el copiado o se detiene el túnel.
#[allow(clippy::too_many_arguments)]
async fn serve(
    transport: RusshTransport,
    conn: ConnectionId,
    target: Arc<Target>,
    mut stream: TcpStream,
    peer: SocketAddr,
    events: Arc<dyn TunnelEvents>,
    id: TunnelId,
    stats: Arc<Mutex<Stats>>,
    mut cancel: watch::Receiver<bool>,
    failed: Arc<AtomicBool>,
) {
    let work = async {
        let (host, port, dynamic) = match target.as_ref() {
            Target::Fixed { host, port } => (host.clone(), *port, false),
            Target::Dynamic => {
                let request = tokio::time::timeout(SOCKS_TIMEOUT, socks5::negotiate(&mut stream))
                    .await
                    .map_err(|_| {
                        tracing::warn!(
                            event = "tunnel",
                            operation = "socks_negotiate",
                            tunnel = id.get(),
                            result = "timeout",
                            code = %error_code::TUNNEL_SOCKS
                        );
                        ServeError::Socks(SocksError::Incomplete)
                    })??;
                let SocksRequest::Connect { host, port } = request;
                (host, port, true)
            }
        };
        tracing::debug!(
            event = "tunnel",
            operation = "socks_connect",
            tunnel = id.get(),
            host = host.as_str()
        );
        let mut channel = match transport
            .open_direct_tcpip(conn, &host, port, &peer.ip().to_string(), peer.port())
            .await
        {
            Ok(channel) => channel,
            Err(error) => {
                if dynamic && let Err(write_error) = socks5::reject(&mut stream).await {
                    tracing::warn!(
                        event = "tunnel", operation = "socks_reply",
                        tunnel = id.get(), result = ?write_error,
                        code = %TransportError::Io.code()
                    );
                }
                return Err(if dynamic {
                    ServeError::SocksConnect(error)
                } else {
                    ServeError::Transport(error)
                });
            }
        };
        if dynamic {
            socks5::accept(&mut stream).await?;
        }
        copy_bidirectional(&mut stream, &mut channel)
            .await
            .map_err(|error| {
                tracing::warn!(
                    event = "tunnel",
                    operation = "copy",
                    tunnel = id.get(),
                    result = ?error,
                    code = %error_code::TUNNEL_SOCKET_IO
                );
                ServeError::Transport(TransportError::Io)
            })
    };
    tokio::select! {
        _ = cancel.changed() => {}
        result = work => match result {
            Ok((output, input)) => {
                report(&stats, &events, id, input, output).await;
                tracing::info!(
                    event = "tunnel", operation = "connection", tunnel = id.get(), result = "ok"
                );
            }
            Err(ServeError::Transport(TransportError::NotConnected))
            | Err(ServeError::SocksConnect(TransportError::NotConnected)) => {
                tracing::warn!(
                    event = "tunnel", operation = "open_direct", tunnel = id.get(),
                    result = "NotConnected", code = %TransportError::NotConnected.code()
                );
                if !failed.swap(true, Ordering::SeqCst) {
                    events.status(id, TunnelStatus::Failed(TunnelFailure::Connection));
                }
            }
            Err(ServeError::SocksConnect(error)) => tracing::warn!(
                event = "tunnel", operation = "socks_connect",
                tunnel = id.get(), result = ?error, code = %error.code()
            ),
            Err(ServeError::Socks(error)) => tracing::warn!(
                event = "tunnel", operation = "socks_connect",
                tunnel = id.get(), result = ?error, code = %error_code::TUNNEL_SOCKS
            ),
            Err(ServeError::Transport(error)) => tracing::warn!(
                event = "tunnel", operation = "open_direct", tunnel = id.get(),
                result = ?error, code = %error.code()
            ),
        },
    }
}

impl TunnelRunner for RusshTunnelRunner {
    async fn start(
        &self,
        conn: ConnectionId,
        spec: &TunnelSpec,
        events: Arc<dyn TunnelEvents>,
    ) -> Result<(), TunnelError> {
        // El registro se bloquea solo para leerlo o escribirlo, nunca durante la red: un
        // `tcpip-forward` lento no frena los túneles de otras sesiones. El manager ya
        // serializa los arranques de cada sesión, así que un id no compite consigo mismo.
        if self.running.lock().await.contains_key(&spec.id) {
            tracing::warn!(
                event = "tunnel",
                operation = "start",
                tunnel = spec.id.get(),
                result = "already_running",
                code = %TunnelError::Bind.code()
            );
            return Err(TunnelError::Bind);
        }
        if let TunnelKind::Remote {
            remote_bind,
            remote_port,
            target_host,
            target_port,
        } = &spec.kind
        {
            let (cancel, receiver) = watch::channel(false);
            let stats = Arc::new(Mutex::new(Stats::default()));
            let entry = ForwardEntry {
                target_host: target_host.as_str().to_owned(),
                target_port: target_port.get(),
                tunnel: spec.id,
                events: Arc::clone(&events),
                stats: Arc::clone(&stats),
                cancel: receiver,
            };
            let port = self
                .transport
                .tcpip_forward(
                    conn,
                    remote_bind.as_str(),
                    remote_port.map_or(0, |port| port.get()),
                    entry,
                )
                .await?;
            events.status(spec.id, TunnelStatus::Active);
            tracing::info!(
                event = "tunnel",
                operation = "start",
                tunnel = spec.id.get(),
                kind = "remote",
                port,
                result = "ok"
            );
            self.running.lock().await.insert(
                spec.id,
                Running {
                    conn,
                    remote: Some((remote_bind.as_str().to_owned(), port)),
                    events,
                    stats,
                    cancel,
                    task: None,
                },
            );
            return Ok(());
        }
        let (bind, bind_port, target, kind) = match &spec.kind {
            TunnelKind::Local {
                bind,
                bind_port,
                target_host,
                target_port,
            } => {
                tracing::debug!(
                    event = "tunnel",
                    operation = "start",
                    target_host = target_host.as_str()
                );
                (
                    *bind,
                    *bind_port,
                    Target::Fixed {
                        host: target_host.as_str().to_owned(),
                        port: target_port.get(),
                    },
                    "local",
                )
            }
            TunnelKind::Dynamic { bind, bind_port } => {
                (*bind, *bind_port, Target::Dynamic, "dynamic")
            }
            _ => {
                tracing::warn!(
                    event = "tunnel",
                    operation = "start",
                    tunnel = spec.id.get(),
                    result = "Io",
                    code = %TunnelError::Io.code()
                );
                return Err(TunnelError::Io);
            }
        };
        let listener = match TcpListener::bind((bind.get(), bind_port.get())).await {
            Ok(listener) => listener,
            Err(error) if error.kind() == ErrorKind::AddrInUse => {
                tracing::warn!(
                    event = "tunnel",
                    operation = "bind",
                    tunnel = spec.id.get(),
                    port = bind_port.get(),
                    result = "port_in_use",
                    code = %TunnelError::PortInUse.code()
                );
                return Err(TunnelError::PortInUse);
            }
            Err(error) => {
                tracing::warn!(
                    event = "tunnel", operation = "bind", tunnel = spec.id.get(),
                    port = bind_port.get(), result = ?error.kind(),
                    code = %error_code::TUNNEL_SOCKET_IO
                );
                return Err(TunnelError::Bind);
            }
        };
        tracing::info!(
            event = "tunnel",
            operation = "start",
            tunnel = spec.id.get(),
            kind,
            bind_port = bind_port.get(),
            result = "ok"
        );
        events.status(spec.id, TunnelStatus::Active);

        let (cancel, receiver) = watch::channel(false);
        let mut accept_rx = receiver.clone();
        let stats = Arc::new(Mutex::new(Stats::default()));
        let target = Arc::new(target);
        let failed = Arc::new(AtomicBool::new(false));
        let transport = self.transport.clone();
        let task_events = Arc::clone(&events);
        let task_stats = Arc::clone(&stats);
        let id = spec.id;
        let task = tokio::spawn(async move {
            let mut consecutive = 0;
            loop {
                tokio::select! {
                    _ = accept_rx.changed() => break,
                    accepted = listener.accept() => match accepted {
                        Ok((stream, peer)) => {
                            consecutive = accept_outcome(consecutive, true).0;
                            tokio::spawn(serve(
                                transport.clone(), conn, Arc::clone(&target), stream, peer,
                                task_events.clone(), id, task_stats.clone(), receiver.clone(),
                                Arc::clone(&failed),
                            ));
                        }
                        Err(error) => {
                            tracing::warn!(
                                event = "tunnel", operation = "accept", tunnel = id.get(),
                                result = ?error, code = %error_code::TUNNEL_SOCKET_IO
                            );
                            let (failures, should_fail) = accept_outcome(consecutive, false);
                            consecutive = failures;
                            if should_fail {
                                if !failed.swap(true, Ordering::SeqCst) {
                                    task_events.status(
                                        id,
                                        TunnelStatus::Failed(TunnelFailure::Connection),
                                    );
                                }
                                break;
                            }
                            tokio::select! {
                                _ = accept_rx.changed() => break,
                                _ = tokio::time::sleep(ACCEPT_RETRY_DELAY) => {}
                            }
                        }
                    },
                }
            }
        });
        self.running.lock().await.insert(
            spec.id,
            Running {
                conn,
                remote: None,
                events,
                stats,
                cancel,
                task: Some(task),
            },
        );
        Ok(())
    }

    async fn stop(&self, id: TunnelId) -> Result<(), TunnelError> {
        let running = {
            let mut running = self.running.lock().await;
            running.remove(&id).ok_or_else(|| {
                tracing::warn!(
                    event = "tunnel",
                    operation = "stop",
                    tunnel = id.get(),
                    result = "NotFound",
                    code = %TunnelError::NotFound.code()
                );
                TunnelError::NotFound
            })?
        };
        if let Some((bind, port)) = &running.remote {
            self.transport
                .cancel_tcpip_forward(running.conn, bind, *port)
                .await;
        }
        running.cancel.send_replace(true);
        if let Some(task) = running.task
            && let Err(error) = task.await
        {
            tracing::warn!(
                event = "tunnel", operation = "stop", tunnel = id.get(), result = ?error,
                code = %TunnelError::Io.code()
            );
        }
        flush(&running.stats, &running.events, id).await;
        running.events.status(id, TunnelStatus::Stopped);
        tracing::info!(
            event = "tunnel",
            operation = "stop",
            tunnel = id.get(),
            result = "ok"
        );
        Ok(())
    }

    async fn stop_connection(&self, conn: ConnectionId) {
        let ids: Vec<TunnelId> = self
            .running
            .lock()
            .await
            .iter()
            .filter(|(_, running)| running.conn == conn)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Err(error) = self.stop(id).await {
                tracing::warn!(
                    event = "tunnel", operation = "stop_connection", connection = conn.get(),
                    tunnel = id.get(), result = ?error, code = %error.code()
                );
            }
        }
        tracing::info!(
            event = "tunnel",
            operation = "stop_connection",
            connection = conn.get(),
            result = "ok"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key_loader::log_capture::{capture, run};

    #[test]
    fn should_log_info_when_stopping_all_tunnels_of_unknown_connection() {
        let runner = RusshTunnelRunner::new(RusshTransport::new());
        let lines = capture(|| run(runner.stop_connection(ConnectionId::new(404))));
        assert!(
            lines.iter().any(|line| line == "INFO stop_connection"),
            "{lines:?}"
        );
    }

    #[test]
    fn should_log_warn_with_code_when_stopping_unknown_tunnel() {
        let runner = RusshTunnelRunner::new(RusshTransport::new());
        let lines = capture(|| {
            assert!(matches!(
                run(runner.stop(TunnelId::new(404))),
                Err(TunnelError::NotFound)
            ));
        });
        assert!(lines.iter().any(|line| line == "WARN stop"), "{lines:?}");
        assert!(
            lines.iter().any(|line| line == "WARN code=10434"),
            "{lines:?}"
        );
    }

    #[test]
    fn should_fail_accept_loop_when_fifty_consecutive_accepts_fail() {
        let mut consecutive = 0;
        for expected in 1..MAX_CONSECUTIVE_ACCEPT_FAILURES {
            let (next, failed) = accept_outcome(consecutive, false);
            assert_eq!(next, expected);
            assert!(!failed);
            consecutive = next;
        }
        let (next, failed) = accept_outcome(consecutive, false);
        assert_eq!(next, MAX_CONSECUTIVE_ACCEPT_FAILURES);
        assert!(failed);
        let (next, failed) = accept_outcome(u32::MAX, false);
        assert_eq!(next, u32::MAX);
        assert!(failed);
    }

    #[test]
    fn should_reset_counter_when_accept_succeeds() {
        let (next, failed) = accept_outcome(MAX_CONSECUTIVE_ACCEPT_FAILURES - 1, true);
        assert_eq!(next, 0);
        assert!(!failed);
    }
}
