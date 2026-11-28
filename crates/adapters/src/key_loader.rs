//! Adaptador de carga de llaves privadas basado en `russh`.

use std::path::PathBuf;

use russh::keys::ssh_key::{self, LineEnding};
use tuki_core::auth::KeyRef;
use tuki_core::port_errors::KeyError;
use tuki_core::ports::{KeyLoader, PrivateKey, SecretString};

/// Carga llaves OpenSSH, PEM y PPK sin mantener estado.
#[derive(Default)]
pub struct RusshKeyLoader;

impl KeyLoader for RusshKeyLoader {
    async fn load(
        &self,
        key: &KeyRef,
        passphrase: Option<&SecretString>,
    ) -> Result<PrivateKey, KeyError> {
        let path = PathBuf::from(key.path());
        // La copia sigue envuelta para que la passphrase nunca quede en un `String` plano.
        let passphrase = passphrase.map(|secret| SecretString::new(secret.expose()));
        let result = tokio::task::spawn_blocking(move || {
            let password = passphrase.as_ref().map(SecretString::expose);
            let private_key = russh::keys::load_secret_key(path, password)?;
            let openssh = private_key.to_openssh(LineEnding::LF)?;
            Ok::<PrivateKey, russh::keys::Error>(PrivateKey::new(openssh.as_bytes()))
        })
        .await;

        match result {
            Ok(Ok(loaded)) => {
                tracing::debug!(event = "key_loader", operation = "load", result = "ok");
                Ok(loaded)
            }
            Ok(Err(error)) => {
                tracing::warn!(event = "key_loader", operation = "load", error = ?error);
                Err(map_error(error))
            }
            // El hilo de carga terminó sin producir un resultado.
            Err(error) => {
                tracing::error!(event = "key_loader", operation = "spawn_blocking", error = ?error);
                Err(KeyError::Io)
            }
        }
    }
}

/// Traduce errores de `russh` a `KeyError` sin propagar rutas ni secretos.
fn map_error(error: russh::keys::Error) -> KeyError {
    match error {
        russh::keys::Error::IO(io_error) if io_error.kind() == std::io::ErrorKind::NotFound => {
            KeyError::NotFound
        }
        russh::keys::Error::IO(_) => KeyError::Io,
        russh::keys::Error::KeyIsEncrypted => KeyError::PassphraseRequired,
        russh::keys::Error::SshKey(ssh_error) => match ssh_error {
            ssh_key::Error::Encrypted => KeyError::PassphraseRequired,
            ssh_key::Error::Crypto => KeyError::WrongPassphrase,
            // `PpkParseError` no se re-exporta: sus variantes se identifican por `Debug`.
            ssh_key::Error::Ppk(_) if is_ppk_variant(&ssh_error, "Encrypted") => {
                KeyError::PassphraseRequired
            }
            ssh_key::Error::Ppk(_) if is_ppk_variant(&ssh_error, "IncorrectMac") => {
                KeyError::WrongPassphrase
            }
            _ => KeyError::UnsupportedFormat,
        },
        _ => KeyError::UnsupportedFormat,
    }
}

/// Comprueba una variante interna del error PPK sin exponer su tipo.
fn is_ppk_variant(error: &ssh_key::Error, variant: &str) -> bool {
    format!("{error:?}").contains(variant)
}

/// Utilidades de test para capturar los eventos `tracing` de los adaptadores.
#[cfg(test)]
pub(crate) mod log_capture {
    use std::fmt;
    use std::future::Future;
    use std::sync::{Arc, Mutex};

    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    #[derive(Clone, Default)]
    pub(crate) struct LogCapture(Arc<Mutex<Vec<String>>>);

    struct OperationVisitor<'a> {
        lines: &'a mut Vec<String>,
        level: String,
    }

    impl Visit for OperationVisitor<'_> {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            if field.name() == "operation" {
                let level = self.level.clone();
                self.lines.push(format!("{level} {value:?}"));
            }
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            let level = self.level.clone();
            match field.name() {
                "operation" => self.lines.push(format!("{level} {value}")),
                "kind" => self.lines.push(format!("{level} kind={value}")),
                _ => {}
            }
        }
    }

    impl Subscriber for LogCapture {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut lines = self.0.lock().unwrap();
            let mut visitor = OperationVisitor {
                level: event.metadata().level().to_string(),
                lines: &mut lines,
            };
            event.record(&mut visitor);
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    /// Ejecuta `emit` con un subscriber local y devuelve los eventos capturados.
    pub(crate) fn capture(emit: impl FnOnce()) -> Vec<String> {
        let subscriber = LogCapture::default();
        let lines = Arc::clone(&subscriber.0);
        tracing::callsite::rebuild_interest_cache();
        tracing::subscriber::with_default(subscriber, emit);
        lines.lock().unwrap().clone()
    }

    /// Ejecuta un futuro en un runtime local para los tests síncronos.
    pub(crate) fn run<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }
}

#[cfg(test)]
mod tests {
    use russh::keys::Error as RusshError;
    use tuki_core::auth::KeyRef;
    use tuki_core::port_errors::KeyError;
    use tuki_core::ports::KeyLoader;

    use super::RusshKeyLoader;
    use super::log_key_error;
    use super::log_capture::{capture, run};

    #[test]
    fn should_log_warn_when_key_load_fails() {
        let key = KeyRef::new("clave-inexistente").unwrap();
        let lines = capture(|| {
            assert!(matches!(
                run(RusshKeyLoader.load(&key, None)),
                Err(KeyError::NotFound)
            ));
        });
        assert!(lines.iter().any(|line| line == "WARN load"), "{lines:?}");
    }

    #[test]
    fn should_log_key_error_kind_without_payload_when_error_contains_key_bytes() {
        let error = RusshError::UnsupportedKeyType {
            key_type_string: "hunter2".to_owned(),
            key_type_raw: b"hunter2".to_vec(),
        };
        let lines = capture(|| {
            assert_eq!(log_key_error(error), KeyError::UnsupportedFormat);
        });

        assert!(
            lines.iter().any(|line| line.contains("unsupported_key_type")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("hunter2")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("104, 117")),
            "{lines:?}"
        );
    }
}
