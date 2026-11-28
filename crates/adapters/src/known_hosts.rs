//! Verificación TOFU sobre un archivo known_hosts propiedad de la aplicación.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tuki_core::host::Host;
use tuki_core::port_errors::HostKeyError;
use tuki_core::ports::{HostKeyFingerprint, HostKeyStatus, HostKeyVerifier};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Registra un error de I/O y devuelve el error de dominio equivalente.
macro_rules! log_host_error {
    ($operation:literal, $error:expr) => {{
        tracing::warn!(event = "known_hosts", operation = $operation, error = ?$error);
        HostKeyError::Io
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
        validate(fingerprint)?;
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
        tracing::info!(event = "known_hosts", operation = "trust", result = "ok");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;
    use tuki_core::host::{Host, Hostname, Port, Username};
    use tuki_core::port_errors::HostKeyError;
    use tuki_core::ports::{HostKeyFingerprint, HostKeyVerifier};

    use super::FileHostKeyVerifier;
    use crate::key_loader::log_capture::{capture, run};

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
}
