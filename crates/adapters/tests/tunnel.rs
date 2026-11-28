#![cfg(feature = "integration")]

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, copy};
use tokio::net::{TcpListener, TcpStream};
use tuki_adapters::{
    ssh_transport::{ForwardRegistry, RusshTransport},
    tunnel_runner::RusshTunnelRunner,
};
use tuki_core::{
    host::{Host, Hostname, Port, Username},
    port_errors::TunnelError,
    ports::{ConnectionId, Credential, SecretString, SshTransport, TunnelEvents, TunnelRunner},
    session::SessionId,
    tunnel::{
        BindAddress, RemoteBind, TunnelId, TunnelKind, TunnelSpec, TunnelStats, TunnelStatus,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Status(TunnelStatus),
    Stats(TunnelStats),
}
type Records = Vec<(TunnelId, Event)>;

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Records>>);
impl TunnelEvents for Fake {
    fn status(&self, id: TunnelId, status: TunnelStatus) {
        self.0.lock().unwrap().push((id, Event::Status(status)));
    }
    fn stats(&self, id: TunnelId, stats: TunnelStats) {
        self.0.lock().unwrap().push((id, Event::Stats(stats)));
    }
}
fn has_status(records: &Records, id: TunnelId, status: TunnelStatus) -> bool {
    records.contains(&(id, Event::Status(status)))
}
fn stats_of(records: &Records, id: TunnelId) -> Option<TunnelStats> {
    records
        .iter()
        .rev()
        .find_map(|(owner, event)| match (*owner == id, event) {
            (true, Event::Stats(stats)) => Some(*stats),
            _ => None,
        })
}
/// Espera a que el túnel publique contadores con tráfico real antes de detenerlo.
async fn wait_stats(fake: &Fake, id: TunnelId) -> TunnelStats {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let found = stats_of(&fake.0.lock().unwrap(), id).filter(|stats| stats.bytes_in > 0);
            if let Some(stats) = found {
                return stats;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}
async fn authenticated() -> (RusshTransport, ConnectionId) {
    let transport = RusshTransport::new();
    let host = Host {
        hostname: Hostname::new("127.0.0.1").unwrap(),
        port: Port::new(2222).unwrap(),
        username: Username::new("tuki").unwrap(),
    };
    let connected = transport.connect(&host).await.unwrap();
    transport
        .authenticate(
            connected.id,
            Credential::Password(SecretString::new("tuki-test")),
        )
        .await
        .unwrap();
    (transport, connected.id)
}
async fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}
fn local(id: u64, port: u16) -> TunnelSpec {
    let kind = TunnelKind::local(
        BindAddress::loopback(),
        Port::new(port).unwrap(),
        "127.0.0.1",
        Port::new(22).unwrap(),
    )
    .unwrap();
    TunnelSpec::new(
        TunnelId::new(id),
        SessionId::new(7),
        "web",
        kind,
        false,
        true,
    )
    .unwrap()
}
fn remote(id: u64, port: Option<u16>, echo_port: u16) -> TunnelSpec {
    let kind = TunnelKind::remote(
        RemoteBind::Localhost,
        port.map(|port| Port::new(port).unwrap()),
        "127.0.0.1",
        Port::new(echo_port).unwrap(),
    )
    .unwrap();
    TunnelSpec::new(
        TunnelId::new(id),
        SessionId::new(7),
        "web",
        kind,
        false,
        true,
    )
    .unwrap()
}
async fn echo_server() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let (mut reader, mut writer) = stream.split();
                let _ = copy(&mut reader, &mut writer).await;
            });
        }
    });
    port
}
fn nc_command(port: u16) -> String {
    format!("printf ping | nc -w 2 127.0.0.1 {port}")
}
fn listening_ports(output: &[u8]) -> HashSet<u16> {
    String::from_utf8_lossy(output)
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 4 || fields[3] != "0A" {
                return None;
            }
            let (_, raw) = fields[1].split_once(':')?;
            u16::from_str_radix(raw, 16).ok()
        })
        .collect()
}
async fn banner(port: u16) -> Vec<u8> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut buffer = [0_u8; 128];
    let read = stream.read(&mut buffer).await.unwrap();
    assert!(read > 0, "el túnel no devolvió el banner");
    buffer[..read].to_vec()
}
async fn started(id: u64, port: u16) -> (RusshTunnelRunner, ConnectionId, Fake) {
    let (transport, conn) = authenticated().await;
    let fake = Fake::default();
    let runner = RusshTunnelRunner::new(transport);
    runner
        .start(conn, &local(id, port), Arc::new(fake.clone()))
        .await
        .unwrap();
    (runner, conn, fake)
}

#[tokio::test]
async fn should_forward_banner_and_report_stats_when_starting_a_local_tunnel() {
    let id = TunnelId::new(1);
    let port = free_port().await;
    let (runner, _, fake) = started(id.get(), port).await;
    let (first, second) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(banner(port), banner(port))
    })
    .await
    .unwrap();
    assert!(String::from_utf8_lossy(&first).starts_with("SSH-2.0"));
    assert!(String::from_utf8_lossy(&second).starts_with("SSH-2.0"));
    // Los clientes ya están cerrados: esperamos a que se publique el contador.
    let stats = wait_stats(&fake, id).await;
    assert!(stats.bytes_in > 0);
    runner.stop(id).await.unwrap();
    let records = fake.0.lock().unwrap().clone();
    assert!(has_status(&records, id, TunnelStatus::Active));
}

#[tokio::test]
async fn should_release_port_and_report_stopped_when_stopping_tunnel() {
    let id = TunnelId::new(2);
    let port = free_port().await;
    let (runner, _, fake) = started(id.get(), port).await;
    runner.stop(id).await.unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    assert!(has_status(
        &fake.0.lock().unwrap(),
        id,
        TunnelStatus::Stopped
    ));
    assert_eq!(runner.stop(id).await, Err(TunnelError::NotFound));

    let (transport, conn) = authenticated().await;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let taken_port = listener.local_addr().unwrap().port();
    let result = RusshTunnelRunner::new(transport)
        .start(conn, &local(9, taken_port), Arc::new(Fake::default()))
        .await;
    assert_eq!(result, Err(TunnelError::PortInUse));
}

#[tokio::test]
async fn should_reject_duplicate_id_without_dropping_existing_tunnel() {
    let id = TunnelId::new(5);
    let port = free_port().await;
    let other_port = free_port().await;
    let (runner, conn, fake) = started(id.get(), port).await;
    let result = runner
        .start(conn, &local(id.get(), other_port), Arc::new(fake.clone()))
        .await;
    assert_eq!(result, Err(TunnelError::Bind));
    assert!(String::from_utf8_lossy(&banner(port).await).starts_with("SSH-2.0"));
    assert!(TcpStream::connect(("127.0.0.1", other_port)).await.is_err());
    runner.stop(id).await.unwrap();
}

#[tokio::test]
async fn should_stop_all_tunnels_when_connection_is_closed() {
    let first = TunnelId::new(3);
    let second = TunnelId::new(4);
    let (runner, conn, fake) = started(first.get(), free_port().await).await;
    runner
        .start(
            conn,
            &local(second.get(), free_port().await),
            Arc::new(fake.clone()),
        )
        .await
        .unwrap();
    runner.stop_connection(conn).await;
    let records = fake.0.lock().unwrap();
    assert!(has_status(&records, first, TunnelStatus::Stopped));
    assert!(has_status(&records, second, TunnelStatus::Stopped));
}

#[test]
fn should_reject_lookup_when_forward_is_unregistered() {
    let registry = ForwardRegistry::default();
    assert!(registry.resolve("127.0.0.1", 45000).is_none());
}

#[tokio::test]
async fn should_echo_and_report_stats_when_starting_a_remote_tunnel() {
    let id = TunnelId::new(11);
    let echo_port = echo_server().await;
    let remote_port = free_port().await;
    let (transport, conn) = authenticated().await;
    let fake = Fake::default();
    let runner = RusshTunnelRunner::new(transport.clone());
    runner
        .start(
            conn,
            &remote(id.get(), Some(remote_port), echo_port),
            Arc::new(fake.clone()),
        )
        .await
        .unwrap();

    let output = transport
        .exec(conn, &nc_command(remote_port))
        .await
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ping");

    let stats = wait_stats(&fake, id).await;
    assert!(stats.bytes_in > 0 && stats.connections > 0);
    runner.stop(id).await.unwrap();
    let records = fake.0.lock().unwrap().clone();
    assert!(has_status(&records, id, TunnelStatus::Active));
    assert!(has_status(&records, id, TunnelStatus::Stopped));

    let after = transport
        .exec(conn, &nc_command(remote_port))
        .await
        .unwrap();
    assert!(after.status != Some(0) || after.stdout.is_empty());
}

#[tokio::test]
async fn should_assign_and_echo_when_remote_port_is_zero() {
    let id = TunnelId::new(12);
    let echo_port = echo_server().await;
    let (transport, conn) = authenticated().await;
    let before = listening_ports(
        &transport
            .exec(conn, "cat /proc/net/tcp")
            .await
            .unwrap()
            .stdout,
    );
    let fake = Fake::default();
    let runner = RusshTunnelRunner::new(transport.clone());
    let spec = remote(id.get(), None, echo_port);
    runner
        .start(conn, &spec, Arc::new(fake.clone()))
        .await
        .unwrap();

    let after = listening_ports(
        &transport
            .exec(conn, "cat /proc/net/tcp")
            .await
            .unwrap()
            .stdout,
    );
    let mut assigned: Vec<u16> = after.difference(&before).copied().collect();
    assigned.sort_unstable();
    let port = *assigned
        .first()
        .expect("el servidor debió asignar un puerto");
    let output = transport.exec(conn, &nc_command(port)).await.unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ping");

    runner.stop(id).await.unwrap();
    assert!(has_status(
        &fake.0.lock().unwrap(),
        id,
        TunnelStatus::Stopped
    ));
}
