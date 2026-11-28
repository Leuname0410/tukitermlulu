//! Errores de validación del dominio. Sin I/O.

use crate::error_code::{ErrorCode, ErrorCoded, ErrorModule};

impl ErrorCoded for DomainError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::InvalidPort => ErrorCode::new(ErrorModule::CoreError, 1),
            Self::EmptyHost => ErrorCode::new(ErrorModule::CoreError, 2),
            Self::InvalidHost => ErrorCode::new(ErrorModule::CoreError, 3),
            Self::EmptyUsername => ErrorCode::new(ErrorModule::CoreError, 4),
            Self::EmptyRemotePath => ErrorCode::new(ErrorModule::CoreError, 5),
            Self::InvalidRemotePath => ErrorCode::new(ErrorModule::CoreError, 6),
            Self::EmptyKeyPath => ErrorCode::new(ErrorModule::CoreError, 7),
            Self::EmptyName => ErrorCode::new(ErrorModule::CoreError, 8),
            Self::FolderCycle => ErrorCode::new(ErrorModule::CoreError, 9),
            Self::InvalidPtySize => ErrorCode::new(ErrorModule::CoreError, 10),
            Self::LanBindNotAllowed => ErrorCode::new(ErrorModule::CoreError, 11),
            Self::InvalidTunnelName => ErrorCode::new(ErrorModule::CoreError, 12),
        }
    }
}

/// Error de validación producido por los value objects del dominio.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("port must be between 1 and 65535")]
    InvalidPort,
    #[error("host must not be empty")]
    EmptyHost,
    #[error("host contains invalid characters")]
    InvalidHost,
    #[error("username must not be empty")]
    EmptyUsername,
    #[error("remote path must not be empty")]
    EmptyRemotePath,
    #[error("remote path must not contain NUL bytes")]
    InvalidRemotePath,
    #[error("key path must not be empty")]
    EmptyKeyPath,
    #[error("name must not be empty")]
    EmptyName,
    #[error("a folder cannot be its own parent")]
    FolderCycle,
    #[error("PTY size dimensions must be greater than zero")]
    InvalidPtySize,
    #[error("LAN bind requires allow_lan to be enabled")]
    LanBindNotAllowed,
    #[error("tunnel name must be 1 to 64 characters and trimmed")]
    InvalidTunnelName,
}

#[cfg(test)]
impl DomainError {
    /// Un ejemplo por variante; el guard sin comodín impide olvidar una al añadirla.
    #[rustfmt::skip]
    pub(crate) fn examples() -> Vec<Self> {
        let all = vec![
            Self::InvalidPort, Self::EmptyHost, Self::InvalidHost, Self::EmptyUsername,
            Self::EmptyRemotePath, Self::InvalidRemotePath, Self::EmptyKeyPath, Self::EmptyName,
            Self::FolderCycle, Self::InvalidPtySize, Self::LanBindNotAllowed, Self::InvalidTunnelName,
        ];
        for example in &all { match example {
            Self::InvalidPort | Self::EmptyHost | Self::InvalidHost | Self::EmptyUsername
            | Self::EmptyRemotePath | Self::InvalidRemotePath | Self::EmptyKeyPath | Self::EmptyName
            | Self::FolderCycle | Self::InvalidPtySize | Self::LanBindNotAllowed | Self::InvalidTunnelName => {}
        } }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::DomainError;

    #[test]
    fn should_expose_actionable_messages_when_displaying_errors() {
        let cases = [
            (DomainError::InvalidPort, "port must be between 1 and 65535"),
            (DomainError::EmptyHost, "host must not be empty"),
            (DomainError::InvalidHost, "host contains invalid characters"),
            (DomainError::EmptyUsername, "username must not be empty"),
            (
                DomainError::EmptyRemotePath,
                "remote path must not be empty",
            ),
            (
                DomainError::InvalidRemotePath,
                "remote path must not contain NUL bytes",
            ),
            (DomainError::EmptyKeyPath, "key path must not be empty"),
            (DomainError::EmptyName, "name must not be empty"),
            (
                DomainError::FolderCycle,
                "a folder cannot be its own parent",
            ),
            (
                DomainError::InvalidPtySize,
                "PTY size dimensions must be greater than zero",
            ),
            (
                DomainError::LanBindNotAllowed,
                "LAN bind requires allow_lan to be enabled",
            ),
            (
                DomainError::InvalidTunnelName,
                "tunnel name must be 1 to 64 characters and trimmed",
            ),
        ];

        for (error, message) in cases {
            assert_eq!(error.to_string(), message);
        }
    }
}
