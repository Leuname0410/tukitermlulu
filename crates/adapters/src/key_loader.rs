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
            Ok(Err(error)) => Err(log_key_error(error)),
            // El hilo de carga terminó sin producir un resultado.
            Err(error) => {
                tracing::error!(event = "key_loader", operation = "spawn_blocking", error = ?error);
                Err(KeyError::Io)
            }
        }
    }
}

/// Solo la variante del error: los valores de `russh` pueden contener bytes de la llave.
fn key_error_kind(error: &russh::keys::Error) -> &'static str {
    use russh::keys::Error;
    match error {
        Error::CouldNotReadKey => "could_not_read_key",
        Error::UnsupportedKeyType { .. } => "unsupported_key_type",
        Error::Ed25519KeyError(_) => "ed25519_key_error",
        Error::EcdsaKeyError(_) => "ecdsa_key_error",
        Error::KeyIsEncrypted => "key_is_encrypted",
        Error::KeyIsCorrupt => "key_is_corrupt",
        Error::NoHomeDir => "no_home_dir",
        Error::KeyChanged { .. } => "key_changed",
        Error::UnknownAlgorithm(_) => "unknown_algorithm",
        Error::IndexOutOfBounds => "index_out_of_bounds",
        Error::UnknownSignatureType { .. } => "unknown_signature_type",
        Error::InvalidSignature => "invalid_signature",
        Error::InvalidParameters => "invalid_parameters",
        Error::AgentProtocolError => "agent_protocol_error",
        Error::AgentFailure => "agent_failure",
        Error::IO(_) => "io",
        Error::Rsa(_) => "rsa",
        Error::Pad(_) => "pad",
        Error::Unpad(_) => "unpad",
        Error::Decode(_) => "decode",
        Error::Der(_) => "der",
        Error::Spki(_) => "spki",
        Error::Pkcs1(_) => "pkcs1",
        Error::Pkcs8(_) => "pkcs8",
        Error::Sec1(_) => "sec1",
        Error::SshKey(_) => "ssh_key",
        Error::SshEncoding(_) => "ssh_encoding",
        Error::EnvVar(_) => "env_var",
        Error::BadAuthSock => "bad_auth_sock",
        Error::Utf8(_) => "utf8",
        #[cfg(windows)]
        Error::Pageant(_) => "pageant",
    }
}

/// Registra la variante del fallo de carga sin exponer contenido de llaves ni passphrases.
fn log_key_error(error: russh::keys::Error) -> KeyError {
    tracing::warn!(
        event = "key_loader",
        operation = "load",
        kind = key_error_kind(&error)
    );
    map_error(error)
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
            let level = self.level.clone();
            match field.name() {
                "operation" => self.lines.push(format!("{level} {value:?}")),
                "code" => self.lines.push(format!("{level} code={value:?}")),
                _ => {}
            }
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            let level = self.level.clone();
            match field.name() {
                "operation" => self.lines.push(format!("{level} {value}")),
                "kind" => self.lines.push(format!("{level} kind={value}")),
                "code" => self.lines.push(format!("{level} code={value}")),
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

        fn register_callsite(
            &self,
            _: &'static Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            tracing::subscriber::Interest::sometimes()
        }

        fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
            Some(tracing::level_filters::LevelFilter::TRACE)
        }
    }

    /// Subscriber global que descarta todo pero nunca deja un callsite en `Interest::never`.
    struct Fallback;

    impl Subscriber for Fallback {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            false
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, _: &Event<'_>) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
        fn register_callsite(
            &self,
            _: &'static Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            tracing::subscriber::Interest::sometimes()
        }
        fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
            Some(tracing::level_filters::LevelFilter::TRACE)
        }
    }

    /// Instala `Fallback` una vez. Sin él, un test sin captura que registra un callsite
    /// mientras no hay subscribers vivos lo deja en `never`, y si eso se cruza con el
    /// `rebuild_interest_cache` de otro test, el evento capturado se pierde (T-81e).
    pub(crate) fn install_fallback() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            if let Err(error) = tracing::subscriber::set_global_default(Fallback) {
                eprintln!("log_capture: global fallback not installed: {error}"); // log-exempt: test helper
            }
        });
    }

    /// Ejecuta `emit` con un subscriber local y devuelve los eventos capturados.
    pub(crate) fn capture(emit: impl FnOnce()) -> Vec<String> {
        install_fallback();
        let subscriber = LogCapture::default();
        let lines = Arc::clone(&subscriber.0);
        tracing::subscriber::with_default(subscriber, || {
            tracing::callsite::rebuild_interest_cache();
            emit();
        });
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
    use super::log_capture::{capture, run};
    use super::log_key_error;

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
            lines
                .iter()
                .any(|line| line.contains("unsupported_key_type")),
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
