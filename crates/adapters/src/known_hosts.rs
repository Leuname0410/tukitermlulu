//! Verificación TOFU sobre un archivo known_hosts propiedad de la aplicación.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tuki_core::error_code::ErrorCoded;
use tuki_core::host::Host;
use tuki_core::port_errors::HostKeyError;
use tuki_core::ports::{HostKeyFingerprint, HostKeyStatus, HostKeyVerifier};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Registra un error de I/O y devuelve el error de dominio equivalente.
macro_rules! log_host_error {
    ($operation:literal, $error:expr) => {{
        let domain = HostKeyError::Io;
        tracing::warn!(event = "host_key", operation = $operation, error = ?$error, code = %domain.code());
        domain
    }};
}

/// Verificador persistente; la ruta del archivo la decide la composition root.
#[derive(Debug)]
pub struct FileHostKeyVerifier {
    path: PathBuf,
}

impl FileHostKeyVerifier {
    /// Crea el verificador sobre la ruta indicada.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Nombre del archivo temporal, único dentro del mismo directorio.
    fn temp_path(&self, parent: &Path) -> PathBuf {
        let name = self
            .path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("known_hosts");
        let stamp = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(duration) => duration.as_nanos(),
            Err(error) => {
                tracing::warn!(event = "known_hosts", operation = "temp_timestamp", error = ?error);
                0
            }
        };
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        parent.join(format!(".{name}.{stamp}-{unique}.tmp"))
    }
}

/// Las huellas almacenadas deben ser `SHA256:` seguido de caracteres base64.
fn validate(fingerprint: &HostKeyFingerprint) -> Result<(), HostKeyError> {
    let payload = fingerprint
        .as_str()
        .strip_prefix("SHA256:")
        .ok_or(HostKeyError::InvalidFingerprint)?;
    // Solo base64: evita que un salto de línea o un espacio inyecten entradas.
    if payload.is_empty()
        || !payload.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/' || byte == b'='
        })
    {
        return Err(HostKeyError::InvalidFingerprint);
    }
    Ok(())
}

/// Clave de entrada: hostname en minúsculas y puerto entre corchetes.
fn entry_key(host: &Host) -> String {
    format!(
        "[{}]:{}",
        host.hostname.as_str().to_lowercase(),
        host.port.get()
    )
}

/// Primera palabra de una línea que no sea comentario.
fn line_key(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    trimmed.split_whitespace().next()
}

/// Entrada bien formada: exactamente la clave y la huella.
fn parse_entry(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.split_whitespace();
    let key = parts.next()?;
    let fingerprint = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some((key, fingerprint))
}

impl HostKeyVerifier for FileHostKeyVerifier {
    async fn verify(
        &self,
        host: &Host,
        fingerprint: &HostKeyFingerprint,
    ) -> Result<HostKeyStatus, HostKeyError> {
        validate(fingerprint)?;
        let content = match tokio::fs::read_to_string(&self.path).await {
            Ok(content) => content,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                tracing::debug!(
                    event = "known_hosts",
                    operation = "verify",
                    result = "unknown_file"
                );
                return Ok(HostKeyStatus::Unknown);
            }
            Err(error) => return Err(log_host_error!("verify_read", error)),
        };

        let key = entry_key(host);
        let mut status = HostKeyStatus::Unknown;
        for line in content.lines() {
            match parse_entry(line) {
                Some((entry, stored)) if entry == key => {
                    status = if stored == fingerprint.as_str() {
                        HostKeyStatus::Known
                    } else {
                        HostKeyStatus::Changed
                    };
                }
                _ => {}
            }
        }
        tracing::debug!(event = "known_hosts", operation = "verify", result = ?status);
        Ok(status)
    }

    async fn trust(
        &self,
        host: &Host,
        fingerprint: &HostKeyFingerprint,
    ) -> Result<(), HostKeyError> {
        if let Err(error) = validate(fingerprint) {
            tracing::warn!(event = "host_key", operation = "replace", result = "rejected", code = %error.code());
            return Err(error);
        }
        let key = entry_key(host);
        let existing = match tokio::fs::read_to_string(&self.path).await {
            Ok(content) => content,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                tracing::debug!(
                    event = "known_hosts",
                    operation = "trust",
                    result = "new_file"
                );
                String::new()
            }
            Err(error) => return Err(log_host_error!("trust_read", error)),
        };

        let mut lines: Vec<String> = existing
            .lines()
            .filter(|line| line_key(line) != Some(key.as_str()))
            .map(str::to_owned)
            .collect();
        lines.push(format!("{} {}", key, fingerprint.as_str()));
        let mut content = lines.join("\n");
        content.push('\n');

        let parent = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| log_host_error!("create_dir", error))?;
        let temp_path = self.temp_path(parent);
        tokio::fs::write(&temp_path, content)
            .await
            .map_err(|error| log_host_error!("write_temp", error))?;
        tokio::fs::rename(&temp_path, &self.path)
            .await
            .map_err(|error| log_host_error!("rename", error))?;
        let prefix: String = fingerprint.as_str().chars().take(8).collect();
        tracing::info!(event = "host_key", operation = "replace", result = "trusted", fingerprint_prefix = %prefix);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt;
    use std::sync::{Arc, Mutex};

    use tempfile::tempdir;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};
    use tuki_core::host::{Host, Hostname, Port, Username};
    use tuki_core::port_errors::HostKeyError;
    use tuki_core::ports::{HostKeyFingerprint, HostKeyStatus, HostKeyVerifier};

    use super::FileHostKeyVerifier;
    use crate::key_loader::log_capture::{capture, run};

    #[derive(Default)]
    struct Fields(Vec<String>);

    impl Visit for Fields {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            self.0.push(format!("{}={:?}", field.name(), value));
        }
    }

    struct Collector(Arc<Mutex<Fields>>);

    impl Subscriber for Collector {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut fields = Fields::default();
            event.record(&mut fields);
            self.0.lock().unwrap().0.extend(fields.0);
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
        fn register_callsite(
            &self,
            _: &'static Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            tracing::subscriber::Interest::always()
        }
    }

    fn host() -> Host {
        Host {
            hostname: Hostname::new("example.com").unwrap(),
            port: Port::new(22).unwrap(),
            username: Username::new("alice").unwrap(),
        }
    }

    fn fp(value: &str) -> HostKeyFingerprint {
        HostKeyFingerprint::new(value).unwrap()
    }

    #[test]
    fn should_log_warn_when_known_hosts_read_fails() {
        let dir = tempdir().unwrap();
        let verifier = FileHostKeyVerifier::new(dir.path());
        let host = Host {
            hostname: Hostname::new("example.com").unwrap(),
            port: Port::new(22).unwrap(),
            username: Username::new("alice").unwrap(),
        };
        let fingerprint = HostKeyFingerprint::new("SHA256:abc").unwrap();
        let lines = capture(|| {
            assert_eq!(
                run(verifier.verify(&host, &fingerprint)),
                Err(HostKeyError::Io)
            );
        });
        assert!(
            lines.iter().any(|line| line == "WARN verify_read"),
            "{lines:?}"
        );
    }

    #[test]
    fn should_replace_previous_entry_when_trusting_a_changed_fingerprint() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("known_hosts");
        std::fs::write(
            &path,
            "[example.com]:22 SHA256:old\n[other]:22 SHA256:keep\n",
        )
        .unwrap();
        let verifier = FileHostKeyVerifier::new(&path);

        run(verifier.trust(&host(), &fp("SHA256:new"))).unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            content
                .lines()
                .filter(|line| line.starts_with("[example.com]:22"))
                .count(),
            1
        );
        assert!(content.contains("[example.com]:22 SHA256:new"));
        assert!(content.contains("[other]:22 SHA256:keep"));
        assert_eq!(
            run(verifier.verify(&host(), &fp("SHA256:new"))).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            run(verifier.verify(&host(), &fp("SHA256:old"))).unwrap(),
            HostKeyStatus::Changed
        );
    }

    #[test]
    fn should_log_truncated_fingerprint_when_trust_replaces_an_entry() {
        let dir = tempdir().unwrap();
        let verifier = FileHostKeyVerifier::new(dir.path().join("known_hosts"));
        let fields = Arc::new(Mutex::new(Fields::default()));
        let sink = Arc::clone(&fields);

        crate::key_loader::log_capture::install_fallback();
        tracing::subscriber::with_default(Collector(sink), || {
            tracing::callsite::rebuild_interest_cache();
            run(verifier.trust(&host(), &fp("SHA256:abcdefghijkl"))).unwrap();
        });

        let recorded = fields.lock().unwrap().0.join(" ");
        assert!(recorded.contains("replace"), "{recorded}");
        assert!(recorded.contains("trusted"), "{recorded}");
        assert!(
            recorded.contains("fingerprint_prefix=SHA256:a"),
            "{recorded}"
        );
        assert!(!recorded.contains("SHA256:abcdefghijkl"), "{recorded}");
    }

    #[test]
    fn should_log_code_when_trust_rejects_a_fingerprint() {
        let dir = tempdir().unwrap();
        let verifier = FileHostKeyVerifier::new(dir.path().join("known_hosts"));
        let fields = Arc::new(Mutex::new(Fields::default()));
        let sink = Arc::clone(&fields);

        crate::key_loader::log_capture::install_fallback();
        tracing::subscriber::with_default(Collector(sink), || {
            tracing::callsite::rebuild_interest_cache();
            assert_eq!(
                run(verifier.trust(&host(), &fp("deadbeef"))),
                Err(HostKeyError::InvalidFingerprint)
            );
        });

        let recorded = fields.lock().unwrap().0.join(" ");
        assert!(recorded.contains("code="), "{recorded}");
    }
}
