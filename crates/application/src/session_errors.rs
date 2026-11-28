//! Tipos compartidos por los casos de uso de gestión de sesiones.

use tuki_core::auth::AuthMethod;
use tuki_core::error::DomainError;
use tuki_core::error_code::{ErrorCode, ErrorCoded, ErrorModule};
use tuki_core::host::Host;
use tuki_core::port_errors::{RepositoryError, SecretError};
use tuki_core::ports::SecretString;
use tuki_core::session::FolderId;

/// Error de los casos de uso de gestión de sesiones.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error(transparent)]
    Repository(#[from] RepositoryError),
    #[error(transparent)]
    Secret(#[from] SecretError),
}

impl ErrorCoded for SessionError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::Domain(error) => error.code(),
            Self::Repository(error) => error.code(),
            Self::Secret(error) => error.code(),
        }
    }
}

#[cfg(test)]
impl SessionError {
    /// Un ejemplo por variante; el guard sin comodín impide olvidar una al añadirla.
    #[rustfmt::skip]
    pub(crate) fn examples() -> Vec<Self> {
        let all = vec![
            Self::Domain(DomainError::EmptyHost),
            Self::Repository(RepositoryError::NotFound),
            Self::Secret(SecretError::Io),
        ];
        for example in &all { match example {
            Self::Domain(_) | Self::Repository(_) | Self::Secret(_) => {}
        } }
        all
    }
}

/// Catálogo completo (`core` + `application`) usado para generar la tabla de códigos.
pub fn catalog() -> Vec<(ErrorCode, &'static str)> {
    let mut entries = tuki_core::error_code::catalog();
    let app = ErrorModule::ApplicationEstablishConnection;
    entries.extend([
        (ErrorCode::new(app, 1), "La llave del host cambió"),
        (ErrorCode::new(app, 6), "Falló el cierre de la conexión"),
    ]);
    entries.sort_by_key(|(code, _)| code.value());
    entries
}

/// Cambio solicitado sobre la contraseña guardada de una sesión.
pub enum PasswordChange {
    Keep,
    Set(SecretString),
    Forget,
}

impl std::fmt::Debug for PasswordChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Keep => f.write_str("Keep"),
            Self::Set(_) => f.debug_tuple("Set").field(&"[REDACTED]").finish(),
            Self::Forget => f.write_str("Forget"),
        }
    }
}

/// Datos necesarios para crear o actualizar una sesión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDraft {
    pub name: String,
    pub host: Host,
    pub auth: AuthMethod,
    pub folder: Option<FolderId>,
    /// Integración de la terminal con el directorio de la sesión.
    pub shell_integration: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::establish_connection::ConnectError;
    use std::collections::HashSet;
    use tuki_core::error_code::ErrorCode;
    use tuki_core::port_errors::{HostKeyError, KeyError, TransportError};
    use tuki_core::ports::HostKeyFingerprint;

    fn render(entries: &[(ErrorCode, &'static str)]) -> String {
        let mut table = String::from(
            "# Códigos de error\n\nGenerado por `error_codes_table_is_current`. No editar a mano.\n\n| Código | Módulo | Causa |\n| --- | --- | --- |\n",
        );
        for (code, cause) in entries {
            table.push_str(&format!(
                "| {code} | {} | {cause} |\n",
                code.module().name()
            ));
        }
        table
    }

    fn normalize_line_endings(value: &str) -> String {
        value.replace("\r\n", "\n")
    }

    #[test]
    fn error_codes_table_is_current() {
        let expected = render(&catalog());
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/error-codes.md");
        if std::env::var("UPDATE_ERROR_CODES").as_deref() == Ok("1") {
            std::fs::write(path, &expected).expect("no se pudo escribir la tabla");
        }
        let actual = include_str!("../../../docs/error-codes.md");
        assert_eq!(
            normalize_line_endings(actual),
            expected,
            "docs/error-codes.md está desincronizado"
        );
    }

    #[test]
    fn should_accept_crlf_when_comparing_error_codes_table() {
        let expected = render(&catalog());
        let crlf = expected.replace('\n', "\r\n");
        assert_eq!(normalize_line_endings(&crlf), expected);
    }

    #[test]
    fn codes_are_unique() {
        let mut seen = HashSet::new();
        for (code, _) in catalog() {
            assert!(seen.insert(code.value()), "código duplicado: {code}");
            assert_eq!(code.value() / 100, code.module() as u32);
            assert!((1..=99).contains(&(code.value() % 100)));
        }
    }

    /// Toda variante conocida de `application` debe estar en el catálogo combinado.
    #[test]
    fn every_module_code_is_catalogued() {
        let catalogued: HashSet<ErrorCode> = catalog().into_iter().map(|(code, _)| code).collect();
        let checked: Vec<(&str, ErrorCode)> = SessionError::examples()
            .iter()
            .map(|error| ("SessionError", error.code()))
            .chain(
                ConnectError::examples()
                    .iter()
                    .map(|error| ("ConnectError", error.code())),
            )
            .collect();
        for (name, code) in checked {
            assert!(
                catalogued.contains(&code),
                "{name}: {code} no tiene entrada en catalog()"
            );
        }
    }

    #[test]
    fn should_delegate_code_to_inner_error_when_session_error_wraps_it() {
        assert_eq!(
            SessionError::Domain(DomainError::EmptyHost).code(),
            DomainError::EmptyHost.code()
        );
        assert_eq!(
            SessionError::Repository(RepositoryError::NotFound).code(),
            RepositoryError::NotFound.code()
        );
        assert_eq!(
            SessionError::Secret(SecretError::Io).code(),
            SecretError::Io.code()
        );
    }

    #[test]
    fn should_delegate_code_to_inner_error_when_connect_error_wraps_it() {
        assert_eq!(
            ConnectError::from(TransportError::Connect).code(),
            TransportError::Connect.code()
        );
        assert_eq!(ConnectError::from(KeyError::Io).code(), KeyError::Io.code());
        assert_eq!(
            ConnectError::from(HostKeyError::Io).code(),
            HostKeyError::Io.code()
        );
        assert_eq!(
            ConnectError::from(SecretError::Io).code(),
            SecretError::Io.code()
        );
    }

    #[test]
    fn should_keep_own_code_when_connect_error_has_no_inner_error() {
        let fingerprint = HostKeyFingerprint::new("SHA256:catalog").unwrap();
        let cases = [
            (ConnectError::HostKeyChanged { fingerprint }, 20_501),
            (ConnectError::Close, 20_506),
        ];
        for (error, value) in cases {
            assert_eq!(error.code().value(), value);
        }
    }
}
