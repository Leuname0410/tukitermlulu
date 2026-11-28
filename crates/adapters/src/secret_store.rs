//! Almacenes de secretos de sesión: keyring del SO y fake en memoria.

use std::collections::HashMap;
use std::sync::Mutex;

use keyring::{Entry, Error};
use tracing::warn;
use tuki_core::error_code::{self, ErrorCoded};
use tuki_core::port_errors::SecretError;
use tuki_core::ports::{SecretKey, SecretStore, SecretString};
use tuki_core::session::SessionId;

/// Almacén en memoria para pruebas; nunca persiste secretos en disco.
#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    values: Mutex<HashMap<SessionId, SecretString>>,
}

impl SecretStore for InMemorySecretStore {
    async fn get(&self, key: &SecretKey) -> Result<Option<SecretString>, SecretError> {
        let values = self.values.lock().map_err(|error| {
            tracing::error!(
                event = "secret_store", operation = "in_memory_get", error = ?error,
                code = %SecretError::Io.code()
            );
            SecretError::Io
        })?;
        tracing::debug!(
            event = "secret_store",
            operation = "get",
            session = key.session.get(),
            result = "ok"
        );
        Ok(values
            .get(&key.session)
            .map(|value| SecretString::new(value.expose())))
    }

    async fn set(&self, key: &SecretKey, value: &SecretString) -> Result<(), SecretError> {
        let mut values = self.values.lock().map_err(|error| {
            tracing::error!(
                event = "secret_store", operation = "in_memory_set", error = ?error,
                code = %SecretError::Io.code()
            );
            SecretError::Io
        })?;
        values.insert(key.session, SecretString::new(value.expose()));
        tracing::debug!(
            event = "secret_store",
            operation = "set",
            session = key.session.get(),
            result = "ok"
        );
        Ok(())
    }

    async fn delete(&self, key: &SecretKey) -> Result<(), SecretError> {
        let mut values = self.values.lock().map_err(|error| {
            tracing::error!(
                event = "secret_store", operation = "in_memory_delete", error = ?error,
                code = %SecretError::Io.code()
            );
            SecretError::Io
        })?;
        values.remove(&key.session);
        tracing::debug!(
            event = "secret_store",
            operation = "delete",
            session = key.session.get(),
            result = "ok"
        );
        Ok(())
    }
}

/// Almacén de contraseñas de sesión en el credential store del sistema (ADR-004).
#[derive(Debug)]
pub struct KeyringSecretStore {
    service: String,
}

impl KeyringSecretStore {
    /// Crea el adaptador para el servicio indicado, por ejemplo `tukitermlulu`.
    pub fn new(service: &str) -> Self {
        Self {
            service: service.to_owned(),
        }
    }

    /// Datos de la entrada: `user` deriva del identificador de sesión, nunca de passphrases.
    fn entry_data(&self, key: &SecretKey) -> (String, String) {
        (
            self.service.clone(),
            format!("session-{}", key.session.get()),
        )
    }
}

/// Solo la variante del error: los valores de `keyring` pueden contener secretos o errores de plataforma.
fn keyring_kind(error: &Error) -> &'static str {
    match error {
        Error::NoEntry => "no_entry",
        Error::BadEncoding(_) => "bad_encoding",
        Error::TooLong(_, _) => "too_long",
        Error::Invalid(_, _) => "invalid",
        Error::Ambiguous(_) => "ambiguous",
        Error::PlatformFailure(_) => "platform_failure",
        Error::NoStorageAccess(_) => "no_storage_access",
        _ => "other",
    }
}

/// Traduce y registra fallos del backend sin propagar detalles que puedan contener secretos.
fn map_keyring_error(operation: &str, error: Error) -> SecretError {
    let code = match &error {
        Error::NoStorageAccess(_) | Error::PlatformFailure(_) => error_code::KEYRING_UNAVAILABLE,
        _ => error_code::KEYRING_IO,
    };
    warn!(
        event = "secret_store",
        operation,
        kind = keyring_kind(&error),
        code = %code
    );
    match error {
        Error::NoStorageAccess(_) | Error::PlatformFailure(_) => SecretError::Unavailable,
        _ => SecretError::Io,
    }
}

impl SecretStore for KeyringSecretStore {
    async fn get(&self, key: &SecretKey) -> Result<Option<SecretString>, SecretError> {
        let (service, user) = self.entry_data(key);
        let session = key.session.get();
        tokio::task::spawn_blocking(move || {
            let entry =
                Entry::new(&service, &user).map_err(|error| map_keyring_error("get", error))?;
            match entry.get_password() {
                Ok(password) => Ok(Some(SecretString::new(password))),
                Err(Error::NoEntry) => Ok(None),
                Err(error) => Err(map_keyring_error("get", error)),
            }
        })
        .await
        .map_err(|error| {
            tracing::error!(
                event = "secret_store", operation = "keyring_get", error = ?error,
                code = %SecretError::Io.code()
            );
            SecretError::Io
        })?
        .inspect(|value| {
            tracing::debug!(
                event = "secret_store",
                operation = "get",
                session,
                found = value.is_some(),
                result = "ok"
            );
        })
    }

    async fn set(&self, key: &SecretKey, value: &SecretString) -> Result<(), SecretError> {
        let (service, user) = self.entry_data(key);
        let secret = SecretString::new(value.expose());
        let session = key.session.get();
        tokio::task::spawn_blocking(move || {
            let entry =
                Entry::new(&service, &user).map_err(|error| map_keyring_error("set", error))?;
            entry
                .set_password(secret.expose())
                .map_err(|error| map_keyring_error("set", error))
        })
        .await
        .map_err(|error| {
            tracing::error!(
                event = "secret_store", operation = "keyring_set", error = ?error,
                code = %SecretError::Io.code()
            );
            SecretError::Io
        })?
        .inspect(|()| {
            tracing::debug!(
                event = "secret_store",
                operation = "set",
                session,
                result = "ok"
            );
        })
    }

    async fn delete(&self, key: &SecretKey) -> Result<(), SecretError> {
        let (service, user) = self.entry_data(key);
        let session = key.session.get();
        tokio::task::spawn_blocking(move || {
            let entry =
                Entry::new(&service, &user).map_err(|error| map_keyring_error("delete", error))?;
            match entry.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                Err(error) => Err(map_keyring_error("delete", error)),
            }
        })
        .await
        .map_err(|error| {
            tracing::error!(
                event = "secret_store", operation = "keyring_delete", error = ?error,
                code = %SecretError::Io.code()
            );
            SecretError::Io
        })?
        .inspect(|()| {
            tracing::debug!(
                event = "secret_store",
                operation = "delete",
                session,
                result = "ok"
            );
        })
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use tuki_core::port_errors::SecretError;
    use tuki_core::ports::{SecretKey, SecretStore, SecretString};
    use tuki_core::session::SessionId;

    use keyring::Error as KeyringError;

    use super::InMemorySecretStore;
    use super::map_keyring_error;
    use crate::key_loader::log_capture::{capture, run};

    #[test]
    fn should_log_error_when_in_memory_lock_is_poisoned() {
        let store = InMemorySecretStore::default();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _guard = store.values.lock().unwrap();
            panic!("envenenar");
        }));
        let key = SecretKey {
            session: SessionId::new(1),
        };
        let lines = capture(|| {
            assert_eq!(
                run(store.set(&key, &SecretString::new("valor"))),
                Err(SecretError::Io)
            );
        });
        assert!(
            lines.iter().any(|line| line == "ERROR in_memory_set"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line == "ERROR code=10424"),
            "{lines:?}"
        );
    }

    #[test]
    fn should_log_keyring_variant_without_secret_when_error_contains_secret_bytes() {
        let lines = capture(|| {
            assert_eq!(
                map_keyring_error("get", KeyringError::BadEncoding(b"hunter2".to_vec())),
                SecretError::Io
            );
        });

        assert!(
            lines.iter().any(|line| line.contains("bad_encoding")),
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
        assert!(
            lines.iter().any(|line| line == "WARN code=30602"),
            "{lines:?}"
        );
    }
}
