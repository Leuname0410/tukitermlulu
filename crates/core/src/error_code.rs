//! Códigos numéricos estables por módulo (ADR-008). Sin I/O en producción.

use std::fmt;

/// Declara los módulos con su banda y su nombre cualificado.
macro_rules! define_modules {
    ($(($name:ident, $value:literal, $label:literal)),+ $(,)?) => {
        /// Origen de un error; el discriminante es estable y nunca se reutiliza.
        #[repr(u16)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorModule {
            $($name = $value,)+
        }

        impl ErrorModule {
            /// Todos los módulos declarados, ordenados por banda.
            pub const ALL: &[Self] = &[$(Self::$name),+];

            /// Nombre cualificado del módulo, p. ej. `adapters::sftp`.
            pub fn name(self) -> &'static str {
                match self { $(Self::$name => $label,)+ }
            }
        }
    };
}

define_modules! {
    (CoreAuth, 101, "core::auth"),
    (CoreError, 102, "core::error"),
    (CoreHost, 103, "core::host"),
    (CorePortErrors, 104, "core::port_errors"),
    (CorePorts, 105, "core::ports"),
    (CoreRemotePath, 106, "core::remote_path"),
    (CoreSession, 107, "core::session"),
    (CoreTunnel, 108, "core::tunnel"),
    (ApplicationConnectSession, 201, "application::connect_session"),
    (ApplicationConnectTab, 202, "application::connect_tab"),
    (ApplicationCopyDeleteSession, 203, "application::copy_delete_session"),
    (ApplicationEditSession, 204, "application::edit_session"),
    (ApplicationEstablishConnection, 205, "application::establish_connection"),
    (ApplicationImportKey, 206, "application::import_key"),
    (ApplicationShellIntegration, 207, "application::shell_integration"),
    (ApplicationTransferQueue, 208, "application::transfer_queue"),
    (ApplicationTunnelPolicy, 209, "application::tunnel_policy"),
    (AdaptersCwdTracker, 301, "adapters::cwd_tracker"),
    (AdaptersEchoFilter, 302, "adapters::echo_filter"),
    (AdaptersKeyFileStore, 303, "adapters::key_file_store"),
    (AdaptersKeyLoader, 304, "adapters::key_loader"),
    (AdaptersKnownHosts, 305, "adapters::known_hosts"),
    (AdaptersSecretStore, 306, "adapters::secret_store"),
    (AdaptersSessionRepository, 307, "adapters::session_repository"),
    (AdaptersSftp, 308, "adapters::sftp"),
    (AdaptersSocks5, 309, "adapters::socks5"),
    (AdaptersSshTransport, 310, "adapters::ssh_transport"),
    (AdaptersTunnelRunner, 311, "adapters::tunnel_runner"),
    (DesktopDiagnostics, 401, "desktop::diagnostics"),
    (DesktopLogging, 402, "desktop::logging"),
    (DesktopMain, 403, "desktop::main"),
    (DesktopSessions, 404, "desktop::sessions"),
    (DesktopSftp, 405, "desktop::sftp"),
    (DesktopShellHook, 406, "desktop::shell_hook"),
    (DesktopTerminal, 407, "desktop::terminal"),
    (DesktopTransfers, 408, "desktop::transfers"),
    (DesktopTunnelCommands, 409, "desktop::tunnel_commands"),
    (DesktopTunnelDto, 410, "desktop::tunnel_dto"),
    (DesktopTunnelEmitter, 411, "desktop::tunnel_emitter"),
    (DesktopTunnels, 412, "desktop::tunnels"),
    (DesktopUiLog, 413, "desktop::ui_log"),
    (UiApp, 501, "ui::app"),
    (UiConnect, 502, "ui::connect"),
    (UiDialogs, 503, "ui::dialogs"),
    (UiLayout, 504, "ui::layout"),
    (UiLib, 505, "ui::lib"),
    (UiSessions, 506, "ui::sessions"),
    (UiSftp, 507, "ui::sftp"),
    (UiTabs, 508, "ui::tabs"),
    (UiTerminal, 509, "ui::terminal"),
    (UiTunnels, 510, "ui::tunnels"),
}

/// Código `MMMEE`: banda del módulo y causa de 01 a 99.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ErrorCode {
    module: ErrorModule,
    reason: u8,
}

impl ErrorCode {
    /// Construye un código; una causa fuera de rango falla en compilación si es `const`.
    pub const fn new(module: ErrorModule, reason: u8) -> Self {
        assert!(
            reason >= 1 && reason <= 99,
            "la causa debe estar entre 01 y 99"
        );
        Self { module, reason }
    }

    /// Módulo de origen del código.
    pub const fn module(&self) -> ErrorModule {
        self.module
    }

    /// Valor decimal del código, listo para serializar como número.
    pub const fn value(&self) -> u32 {
        self.module as u32 * 100 + self.reason as u32
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:05}", self.value())
    }
}

/// Tipos de error que exponen un código estable por variante.
pub trait ErrorCoded {
    /// Código de la variante concreta.
    fn code(&self) -> ErrorCode;
}

/// Causas que los adaptadores colapsan en una variante genérica; conservan el origen real.
pub const SFTP_OPEN_SESSION: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSftp, 1);
pub const SFTP_SHORT_READ: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSftp, 2);
pub const SFTP_STATUS: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSftp, 3);
pub const KEYRING_UNAVAILABLE: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSecretStore, 1);
pub const KEYRING_IO: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSecretStore, 2);
pub const REPOSITORY_SQLITE: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSessionRepository, 1);
pub const REPOSITORY_CONVERSION: ErrorCode =
    ErrorCode::new(ErrorModule::AdaptersSessionRepository, 2);
pub const SSH_HANDSHAKE_TIMEOUT: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSshTransport, 1);
pub const SSH_HANDSHAKE: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSshTransport, 2);
pub const SSH_FINGERPRINT: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSshTransport, 3);
pub const SSH_OPEN_PTY: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSshTransport, 4);
pub const SSH_IO: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSshTransport, 5);
pub const SSH_AUTH_DECODE: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSshTransport, 6);
pub const SSH_FORWARD_REJECTED: ErrorCode = ErrorCode::new(ErrorModule::AdaptersSshTransport, 7);
pub const TUNNEL_SOCKS: ErrorCode = ErrorCode::new(ErrorModule::AdaptersTunnelRunner, 1);
pub const TUNNEL_SOCKET_IO: ErrorCode = ErrorCode::new(ErrorModule::AdaptersTunnelRunner, 2);

/// Un ejemplo de cada variante de error de `core`, con su causa en español.
#[rustfmt::skip]
pub fn catalog() -> Vec<(ErrorCode, &'static str)> {
    use crate::error::DomainError;
    use crate::port_errors::{
        FsError, HostKeyError, KeyError, RepositoryError, SecretError, TransportError,
        TransferError, TunnelError,
    };
    use crate::tunnel::TunnelFailure;

    vec![
        (DomainError::InvalidPort.code(), "Puerto fuera de rango"),
        (DomainError::EmptyHost.code(), "Host vacío"),
        (DomainError::InvalidHost.code(), "Host con caracteres inválidos"),
        (DomainError::EmptyUsername.code(), "Usuario vacío"),
        (DomainError::EmptyRemotePath.code(), "Ruta remota vacía"),
        (DomainError::InvalidRemotePath.code(), "Ruta remota con bytes NUL"),
        (DomainError::EmptyKeyPath.code(), "Ruta de llave vacía"),
        (DomainError::EmptyName.code(), "Nombre vacío"),
        (DomainError::FolderCycle.code(), "Carpeta hija de sí misma"),
        (DomainError::InvalidPtySize.code(), "Tamaño de PTY inválido"),
        (DomainError::LanBindNotAllowed.code(), "Enlace LAN no permitido"),
        (DomainError::InvalidTunnelName.code(), "Nombre de túnel inválido"),
        (TransportError::Connect.code(), "Conexión SSH fallida"),
        (TransportError::Authentication.code(), "Autenticación SSH fallida"),
        (TransportError::AuthenticationRejected.code(), "Credenciales rechazadas"),
        (TransportError::NotConnected.code(), "Conexión cerrada o desconocida"),
        (TransportError::OpenPty.code(), "No se pudo abrir el PTY"),
        (TransportError::Resize.code(), "Redimensionado de PTY fallido"),
        (TransportError::Close.code(), "No se pudo cerrar la conexión"),
        (TransportError::Io.code(), "E/S del transporte fallida"),
        (FsError::NotFound.code(), "Ruta remota no encontrada"),
        (FsError::PermissionDenied.code(), "Permiso remoto denegado"),
        (FsError::Operation.code(), "Operación de archivos fallida"),
        (TransferError::Cancelled.code(), "Transferencia cancelada"),
        (TransferError::NotFound.code(), "Ruta de transferencia no encontrada"),
        (TransferError::PermissionDenied.code(), "Permiso de transferencia denegado"),
        (TransferError::AlreadyExists.code(), "El destino ya existe"),
        (TransferError::LocalIo.code(), "E/S local fallida"),
        (TransferError::Remote.code(), "Transferencia remota fallida"),
        (KeyError::WrongPassphrase.code(), "Passphrase incorrecta"),
        (KeyError::PassphraseRequired.code(), "Se requiere passphrase"),
        (KeyError::UnsupportedFormat.code(), "Formato de llave no soportado"),
        (KeyError::NotFound.code(), "Archivo de llave no encontrado"),
        (KeyError::Io.code(), "E/S de llave fallida"),
        (SecretError::Unavailable.code(), "Almacén de secretos no disponible"),
        (SecretError::Io.code(), "E/S del almacén de secretos fallida"),
        (HostKeyError::InvalidFingerprint.code(), "Huella de host inválida"),
        (HostKeyError::Io.code(), "E/S de verificación de host fallida"),
        (RepositoryError::NotFound.code(), "Entrada de sesión no encontrada"),
        (RepositoryError::Conflict.code(), "Entrada de sesión en conflicto"),
        (RepositoryError::Io.code(), "E/S del repositorio fallida"),
        (TunnelError::PortInUse.code(), "Puerto de túnel en uso"),
        (TunnelError::Bind.code(), "No se pudo enlazar el túnel"),
        (TunnelError::Connection.code(), "Conexión del túnel fallida"),
        (TunnelError::Rejected.code(), "Servidor rechazó el reenvío"),
        (TunnelError::NotFound.code(), "Túnel no encontrado"),
        (TunnelError::Io.code(), "E/S del túnel fallida"),
        (TunnelFailure::Connection.code(), "No se pudo conectar al servidor"),
        (TunnelFailure::InvalidKey.code(), "Llave inválida"),
        (TunnelFailure::InvalidPassword.code(), "Contraseña incorrecta"),
        (TunnelFailure::PortInUse.code(), "Puerto local en uso"),
        (SFTP_OPEN_SESSION, "No se pudo abrir el subsistema SFTP"),
        (SFTP_SHORT_READ, "Lectura remota corta antes del total anunciado"),
        (SFTP_STATUS, "Error de estado del servidor SFTP"),
        (KEYRING_UNAVAILABLE, "Almacén de credenciales no disponible"),
        (KEYRING_IO, "Fallo de E/S del almacén de credenciales"),
        (REPOSITORY_SQLITE, "Fallo de SQLite en el repositorio"),
        (REPOSITORY_CONVERSION, "Fallo al validar una fila del repositorio"),
        (SSH_HANDSHAKE_TIMEOUT, "Timeout del handshake SSH"),
        (SSH_HANDSHAKE, "Fallo del handshake SSH"),
        (SSH_FINGERPRINT, "Huella del host inválida al conectar"),
        (SSH_OPEN_PTY, "Fallo al abrir o configurar el PTY"),
        (SSH_IO, "Fallo de E/S del transporte SSH"),
        (SSH_AUTH_DECODE, "Fallo al decodificar la llave de autenticación"),
        (SSH_FORWARD_REJECTED, "Fallo o rechazo del reenvío remoto"),
        (TUNNEL_SOCKS, "Fallo de negociación SOCKS5"),
        (TUNNEL_SOCKET_IO, "Fallo de E/S del socket del túnel"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_format_code_when_module_and_reason_are_given() {
        assert_eq!(
            ErrorCode::new(ErrorModule::AdaptersSftp, 26).to_string(),
            "30826"
        );
        assert_eq!(
            ErrorCode::new(ErrorModule::AdaptersSftp, 26).value(),
            30_826
        );
    }

    #[test]
    fn should_expose_every_module_when_listing_all() {
        assert_eq!(ErrorModule::ALL.len(), 51);
        assert_eq!(ErrorModule::AdaptersSftp.name(), "adapters::sftp");
    }

    #[test]
    fn should_keep_core_codes_unique_and_in_band() {
        let mut seen = std::collections::HashSet::new();
        for (code, _) in catalog() {
            assert!(seen.insert(code.value()), "código duplicado: {code}");
            assert_eq!(code.value() / 100, code.module() as u32);
        }
    }

    /// Toda variante conocida (y toda causa colapsada de un adaptador) debe estar en el catálogo.
    #[test]
    fn every_module_code_is_catalogued() {
        use crate::error::DomainError;
        use crate::port_errors::{
            FsError, HostKeyError, KeyError, RepositoryError, SecretError, TransferError,
            TransportError, TunnelError,
        };
        use crate::tunnel::TunnelFailure;
        use std::collections::HashSet;

        let catalogued: HashSet<ErrorCode> = catalog().into_iter().map(|(code, _)| code).collect();
        let mut checked: Vec<(&str, ErrorCode)> = Vec::new();

        macro_rules! from_examples {
            ($($ty:ty),+ $(,)?) => {
                $(checked.extend(<$ty>::examples().iter().map(|e| (stringify!($ty), e.code())));)+
            };
        }
        from_examples!(
            DomainError,
            TransportError,
            FsError,
            TransferError,
            KeyError,
            SecretError,
            HostKeyError,
            RepositoryError,
            TunnelError,
            TunnelFailure,
        );

        checked.extend([
            ("SFTP_OPEN_SESSION", SFTP_OPEN_SESSION),
            ("SFTP_SHORT_READ", SFTP_SHORT_READ),
            ("SFTP_STATUS", SFTP_STATUS),
            ("KEYRING_UNAVAILABLE", KEYRING_UNAVAILABLE),
            ("KEYRING_IO", KEYRING_IO),
            ("REPOSITORY_SQLITE", REPOSITORY_SQLITE),
            ("REPOSITORY_CONVERSION", REPOSITORY_CONVERSION),
            ("SSH_HANDSHAKE_TIMEOUT", SSH_HANDSHAKE_TIMEOUT),
            ("SSH_HANDSHAKE", SSH_HANDSHAKE),
            ("SSH_FINGERPRINT", SSH_FINGERPRINT),
            ("SSH_OPEN_PTY", SSH_OPEN_PTY),
            ("SSH_IO", SSH_IO),
            ("SSH_AUTH_DECODE", SSH_AUTH_DECODE),
            ("SSH_FORWARD_REJECTED", SSH_FORWARD_REJECTED),
            ("TUNNEL_SOCKS", TUNNEL_SOCKS),
            ("TUNNEL_SOCKET_IO", TUNNEL_SOCKET_IO),
        ]);

        for (name, code) in checked {
            assert!(
                ErrorModule::ALL.contains(&code.module()),
                "{name}: módulo no declarado en ErrorModule::ALL"
            );
            assert!(
                catalogued.contains(&code),
                "{name}: {code} no tiene entrada en catalog()"
            );
        }
    }
}
