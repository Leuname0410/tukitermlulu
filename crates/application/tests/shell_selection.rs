//! Selección de una shell por sistema operativo remoto (T-70d).

use std::future::Future;
use std::io::{self, Write};
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::*;
use tuki_application::connect_session::{ConnectOutcome, ConnectRequest, ConnectSession};
use tuki_application::shell_integration::{SelectShell, ShellChoice};
use tuki_core::auth::AuthMethod;
use tuki_core::host::{Host, Hostname, Port, Username};
use tuki_core::ports::{
    ChannelId, Connected, ConnectionId, ExecOutput, HostKeyFingerprint, HostKeyStatus,
    MockHostKeyVerifier, MockKeyLoader, MockPtySink, MockSecretStore, MockSshTransport, PtySize,
    SecretString,
};
use tuki_core::session::{Session, SessionId};
use tuki_core::shell::{
    PROBE_COMMAND, ServerOs, ShellKind, classify_os, integration_line, shell_for,
};

fn block_on<F: Future>(future: F) -> F::Output {
    let mut context = Context::from_waker(Waker::noop());
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("future pending"),
    }
}

fn output(stdout: &str, status: u32) -> ExecOutput {
    ExecOutput {
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
        status: Some(status),
    }
}

fn fp() -> HostKeyFingerprint {
    HostKeyFingerprint::new("SHA256:abc").unwrap()
}

fn session(enabled: bool) -> Session {
    let host = Host {
        hostname: Hostname::new("example.com").unwrap(),
        port: Port::default(),
        username: Username::new("alice").unwrap(),
    };
    Session::new(
        SessionId::new(7),
        "srv",
        host,
        AuthMethod::Password { remember: false },
        None,
    )
    .unwrap()
    .with_shell_integration(enabled)
}

fn probed(os: &str, status: u32) -> MockSshTransport {
    let mut transport = MockSshTransport::new();
    let os = os.to_owned();
    transport
        .expect_exec()
        .withf(|_, command| command == PROBE_COMMAND)
        .returning(move |_, _| {
            let os = os.clone();
            Box::pin(async move { Ok(output(&os, 0)) })
        });
    transport
        .expect_exec()
        .withf(|_, command| command != PROBE_COMMAND)
        .returning(move |_, _| Box::pin(async move { Ok(output("/usr/bin/shell", status)) }));
    transport
}

#[test]
fn should_classify_os_when_probe_reports_a_known_system() {
    assert_eq!(classify_os(&output("Linux\n", 0)), ServerOs::Linux);
    assert_eq!(classify_os(&output("Darwin\n", 0)), ServerOs::MacOs);
    assert_eq!(classify_os(&output("Windows_NT\r\n", 0)), ServerOs::Windows);
}

#[test]
fn should_classify_unknown_os_when_probe_is_empty_or_unrecognized() {
    assert_eq!(classify_os(&output("", 0)), ServerOs::Unknown);
    assert_eq!(
        classify_os(&output("MINGW64_NT-10.0\n", 0)),
        ServerOs::Unknown
    );
}

#[test]
fn should_map_each_os_to_one_shell_and_command() {
    assert_eq!(
        shell_for(ServerOs::Linux),
        Some((ShellKind::Bash, "bash -l"))
    );
    assert_eq!(shell_for(ServerOs::MacOs), Some((ShellKind::Zsh, "zsh -l")));
    assert_eq!(
        shell_for(ServerOs::Windows),
        Some((ShellKind::PowerShell, "powershell -NoLogo"))
    );
    assert_eq!(shell_for(ServerOs::Unknown), None);
}

#[test]
fn should_select_a_shell_when_os_is_known_and_shell_exists() {
    for (os, shell, command) in [
        ("Linux\n", ShellKind::Bash, "bash -l"),
        ("Darwin\n", ShellKind::Zsh, "zsh -l"),
        (
            "Windows_NT\r\n",
            ShellKind::PowerShell,
            "powershell -NoLogo",
        ),
    ] {
        let transport = probed(os, 0);
        let choice = block_on(SelectShell::new(&transport).execute(ConnectionId::new(1), true));
        assert_eq!(choice.command, Some(command), "{os:?}");
        assert_eq!(choice.injection, integration_line(shell), "{os:?}");
    }
}

#[test]
fn should_select_nothing_when_shell_is_missing() {
    let transport = probed("Linux\n", 1);
    let choice = block_on(SelectShell::new(&transport).execute(ConnectionId::new(1), true));
    assert_eq!(choice, ShellChoice::default());
}

#[test]
fn should_skip_probes_when_integration_is_disabled() {
    let mut transport = MockSshTransport::new();
    transport.expect_exec().times(0);
    let choice = block_on(SelectShell::new(&transport).execute(ConnectionId::new(1), false));
    assert_eq!(choice, ShellChoice::default());
}

/// Mocks de conexión que comprueban el comando pasado a `open_pty`.
fn wired(
    expected: Option<&'static str>,
    os: Option<&'static str>,
) -> ConnectSession<MockSshTransport, MockHostKeyVerifier, MockKeyLoader, MockSecretStore> {
    let mut transport = MockSshTransport::new();
    transport.expect_connect().once().returning(|_| {
        Box::pin(async {
            Ok(Connected {
                id: ConnectionId::new(1),
                fingerprint: fp(),
            })
        })
    });
    transport
        .expect_authenticate()
        .once()
        .returning(|_, _| Box::pin(async { Ok(()) }));
    match os {
        Some(os) => {
            let os = os.to_owned();
            transport
                .expect_exec()
                .withf(|_, command| command == PROBE_COMMAND)
                .returning(move |_, _| {
                    let os = os.clone();
                    Box::pin(async move { Ok(output(&os, 0)) })
                });
            transport
                .expect_exec()
                .withf(|_, command| command != PROBE_COMMAND)
                .returning(|_, _| Box::pin(async { Ok(output("/usr/bin/shell", 0)) }));
        }
        None => {
            transport.expect_exec().times(0);
        }
    }
    transport
        .expect_open_pty()
        .once()
        .returning(move |_, _, _, command| {
            assert_eq!(command, expected);
            Box::pin(async { Ok(ChannelId::new(2)) })
        });
    transport
        .expect_close()
        .times(0)
        .returning(|_| Box::pin(async { Ok(()) }));
    let mut verifier = MockHostKeyVerifier::new();
    verifier
        .expect_verify()
        .once()
        .returning(|_, _| Box::pin(async { Ok(HostKeyStatus::Known) }));
    let keys = MockKeyLoader::new();
    let mut secrets = MockSecretStore::new();
    secrets
        .expect_get()
        .times(0)
        .returning(|_| Box::pin(async { Ok(None) }));
    ConnectSession::new(transport, verifier, keys, secrets)
}

fn request<'a>(session: &'a Session, password: Option<&'a SecretString>) -> ConnectRequest<'a> {
    ConnectRequest {
        session,
        password,
        passphrase: None,
        approved_fingerprint: None,
        pty_size: PtySize { rows: 24, cols: 80 },
        sink: Box::new(MockPtySink::new()),
    }
}

#[test]
fn should_open_the_selected_shell_and_return_its_injection_when_server_os_is_known() {
    for (os, command, shell) in [
        ("Linux\n", "bash -l", ShellKind::Bash),
        ("Darwin\n", "zsh -l", ShellKind::Zsh),
        (
            "Windows_NT\r\n",
            "powershell -NoLogo",
            ShellKind::PowerShell,
        ),
    ] {
        let use_case = wired(Some(command), Some(os));
        let session = session(true);
        let password = SecretString::new("pw");
        let outcome = block_on(use_case.execute(ConnectRequest {
            password: Some(&password),
            ..request(&session, None)
        }))
        .unwrap();
        assert!(
            matches!(&outcome, ConnectOutcome::Connected { injection: Some(line), .. } if *line == integration_line(shell).unwrap()),
            "{os:?}: {outcome:?}"
        );
    }
}

#[test]
fn should_open_default_shell_without_injection_when_os_is_unknown() {
    let use_case = wired(None, Some("Plan9\n"));
    let session = session(true);
    let password = SecretString::new("pw");
    let outcome = block_on(use_case.execute(ConnectRequest {
        password: Some(&password),
        ..request(&session, None)
    }))
    .unwrap();
    assert!(
        matches!(
            outcome,
            ConnectOutcome::Connected {
                injection: None,
                ..
            }
        ),
        "{outcome:?}"
    );
}

#[test]
fn should_open_default_shell_without_probes_when_session_disables_integration() {
    let use_case = wired(None, None);
    let session = session(false);
    let password = SecretString::new("pw");
    let outcome = block_on(use_case.execute(ConnectRequest {
        password: Some(&password),
        ..request(&session, None)
    }))
    .unwrap();
    assert!(
        matches!(
            outcome,
            ConnectOutcome::Connected {
                injection: None,
                ..
            }
        ),
        "{outcome:?}"
    );
}

static LOG_BUFFER: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static LOG_SUBSCRIBER: std::sync::Once = std::sync::Once::new();

struct GlobalWriter;
struct GlobalGuard;

impl Write for GlobalGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        LOG_BUFFER.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for GlobalWriter {
    type Writer = GlobalGuard;
    fn make_writer(&'a self) -> Self::Writer {
        GlobalGuard
    }
}

#[test]
fn should_log_shell_selection_when_a_shell_is_chosen() {
    LOG_SUBSCRIBER.call_once(|| {
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_writer(GlobalWriter)
                .with_ansi(false)
                .without_time()
                .with_target(false),
        );
        tracing::subscriber::set_global_default(subscriber).expect("un único subscriptor global");
    });
    LOG_BUFFER.lock().unwrap().clear();
    let transport = probed("Linux\n", 0);
    block_on(SelectShell::new(&transport).execute(ConnectionId::new(1), true));
    let logged = String::from_utf8(LOG_BUFFER.lock().unwrap().clone()).unwrap();
    assert!(logged.contains(r#"event="shell""#), "{logged}");
    assert!(logged.contains(r#"operation="select""#), "{logged}");
    assert!(logged.contains(r#"os=Linux"#), "{logged}");
    assert!(logged.contains(r#"shell=Bash"#), "{logged}");
}
