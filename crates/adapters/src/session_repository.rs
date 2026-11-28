//! Repositorio SQLite de sesiones y carpetas, con migraciones versionadas.
//!
//! La conexión se protege con un `std::sync::Mutex` que solo se bloquea dentro de `spawn_blocking`.

use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{ErrorCode, Params, Row, Statement, params};
use tuki_core::auth::{AuthMethod, KeyRef};
use tuki_core::error_code::{self, ErrorCoded};
use tuki_core::host::{Host, Hostname, Port, Username};
use tuki_core::port_errors::RepositoryError;
use tuki_core::ports::{SessionRepository, TunnelRepository};
use tuki_core::session::{Folder, FolderId, Session, SessionId};
use tuki_core::tunnel::{BindAddress, RemoteBind, TunnelId, TunnelKind, TunnelSpec};

/// Esquema versionado: el índice del array es `PRAGMA user_version`.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE folders (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        parent INTEGER NULL REFERENCES folders(id) ON DELETE CASCADE
     );
     CREATE TABLE sessions (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        hostname TEXT NOT NULL,
        port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
        username TEXT NOT NULL,
        auth_kind TEXT NOT NULL CHECK(auth_kind IN ('password','key')),
        remember_password INTEGER NOT NULL DEFAULT 0,
        key_path TEXT NULL,
        key_has_passphrase INTEGER NOT NULL DEFAULT 0,
        folder INTEGER NULL REFERENCES folders(id) ON DELETE SET NULL
     );",
    "ALTER TABLE sessions ADD COLUMN shell_integration INTEGER NOT NULL DEFAULT 1;",
    "CREATE TABLE tunnels (
         id INTEGER PRIMARY KEY,
         session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
         name TEXT NOT NULL,
         kind TEXT NOT NULL,
         bind_address TEXT,
         bind_port INTEGER,
         remote_bind TEXT,
         remote_port INTEGER,
         target_host TEXT,
         target_port INTEGER,
         allow_lan INTEGER NOT NULL,
         auto_start INTEGER NOT NULL
      );",
];

/// Columnas de una sesión, en el orden esperado por `session_from_row`.
const SESSION_COLUMNS: &str = "id, name, hostname, port, username, auth_kind, remember_password, key_path, key_has_passphrase, folder, shell_integration";

/// Inserción o actualización de una sesión; nunca incluye secretos.
const UPSERT_SESSION: &str = "INSERT INTO sessions (id, name, hostname, port, username, auth_kind, remember_password, key_path, key_has_passphrase, folder, shell_integration) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT(id) DO UPDATE SET name=excluded.name, hostname=excluded.hostname, port=excluded.port, username=excluded.username, auth_kind=excluded.auth_kind, remember_password=excluded.remember_password, key_path=excluded.key_path, key_has_passphrase=excluded.key_has_passphrase, folder=excluded.folder, shell_integration=excluded.shell_integration";

/// Inserción o actualización de una carpeta.
const UPSERT_FOLDER: &str = "INSERT INTO folders (id, name, parent) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET name=excluded.name, parent=excluded.parent";

/// Columnas de un túnel, en el orden esperado por `tunnel_from_row`.
const TUNNEL_COLUMNS: &str = "id, session_id, name, kind, bind_address, bind_port, remote_bind, remote_port, target_host, target_port, allow_lan, auto_start";

/// Inserción o actualización de un túnel; nunca incluye credenciales.
const UPSERT_TUNNEL: &str = "INSERT INTO tunnels (id, session_id, name, kind, bind_address, bind_port, remote_bind, remote_port, target_host, target_port, allow_lan, auto_start) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) ON CONFLICT(id) DO UPDATE SET session_id=excluded.session_id, name=excluded.name, kind=excluded.kind, bind_address=excluded.bind_address, bind_port=excluded.bind_port, remote_bind=excluded.remote_bind, remote_port=excluded.remote_port, target_host=excluded.target_host, target_port=excluded.target_port, allow_lan=excluded.allow_lan, auto_start=excluded.auto_start";

/// Registra un error convertido sin exponer SQL ni valores de las filas.
macro_rules! log_conversion {
    ($operation:literal, $error:expr, $result:expr) => {{
        tracing::warn!(
            event = "repository", operation = $operation, error = ?$error,
            code = %error_code::REPOSITORY_CONVERSION
        );
        $result
    }};
}

/// Repositorio de sesiones y carpetas sobre una conexión SQLite compartida.
#[derive(Clone)]
pub struct SqliteSessionRepository {
    conn: Arc<Mutex<rusqlite::Connection>>,
}

impl SqliteSessionRepository {
    /// Abre (o crea) el archivo y aplica las migraciones pendientes.
    pub fn open(path: &Path) -> Result<Self, RepositoryError> {
        let mut conn = rusqlite::Connection::open(path).map_err(map_db)?;
        initialize(&mut conn)?;
        tracing::info!(event = "repository", operation = "open", result = "ok");
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Crea un repositorio en memoria, útil para pruebas.
    pub fn in_memory() -> Result<Self, RepositoryError> {
        let mut conn = rusqlite::Connection::open_in_memory().map_err(map_db)?;
        initialize(&mut conn)?;
        tracing::debug!(event = "repository", operation = "in_memory", result = "ok");
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Ejecuta una operación sincrónica en un hilo bloqueante.
    async fn run<T, F>(&self, operation: F) -> Result<T, RepositoryError>
    where
        T: Send + 'static,
        F: FnOnce(&rusqlite::Connection) -> Result<T, RepositoryError> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        let result = tokio::task::spawn_blocking(move || {
            let guard = conn.lock().map_err(|error| {
                tracing::error!(
                    event = "repository", operation = "lock_connection", error = ?error,
                    code = %RepositoryError::Io.code()
                );
                RepositoryError::Io
            })?;
            operation(&guard)
        })
        .await
        .map_err(|error| {
            tracing::error!(
                event = "repository", operation = "spawn_blocking", error = ?error,
                code = %RepositoryError::Io.code()
            );
            RepositoryError::Io
        })?;
        if let Err(ref error) = result {
            tracing::warn!(
                event = "repository", operation = "run", result = ?error,
                code = %error.code()
            );
        } else {
            tracing::debug!(event = "repository", operation = "run", result = "ok");
        }
        result
    }
}

impl SessionRepository for SqliteSessionRepository {
    async fn next_session_id(&self) -> Result<SessionId, RepositoryError> {
        self.run(|conn| next_id(conn, "sessions").map(SessionId::new))
            .await
    }

    async fn next_folder_id(&self) -> Result<FolderId, RepositoryError> {
        self.run(|conn| next_id(conn, "folders").map(FolderId::new))
            .await
    }

    async fn list_sessions(&self) -> Result<Vec<Session>, RepositoryError> {
        let sql = format!("SELECT {SESSION_COLUMNS} FROM sessions ORDER BY id");
        self.run(move |conn| {
            let mut stmt = conn.prepare(&sql).map_err(map_db)?;
            fetch(&mut stmt, [], session_from_row)
        })
        .await
    }

    async fn get_session(&self, id: SessionId) -> Result<Option<Session>, RepositoryError> {
        let db_id = id_to_db(id.get())?;
        let sql = format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id = ?1");
        self.run(move |conn| {
            let mut stmt = conn.prepare(&sql).map_err(map_db)?;
            Ok(fetch(&mut stmt, params![db_id], session_from_row)?
                .into_iter()
                .next())
        })
        .await
    }

    async fn save_session(&self, session: &Session) -> Result<(), RepositoryError> {
        let session = session.clone();
        self.run(move |conn| {
            let (auth_kind, remember, key_path, has_passphrase) = match &session.auth {
                AuthMethod::Password { remember } => ("password", i64::from(*remember), None, 0),
                AuthMethod::PublicKey {
                    key,
                    has_passphrase,
                } => ("key", 0, Some(key.path()), i64::from(*has_passphrase)),
            };
            let folder = session.folder.map(|id| id_to_db(id.get())).transpose()?;
            conn.execute(
                UPSERT_SESSION,
                params![
                    id_to_db(session.id.get())?,
                    session.name,
                    session.host.hostname.as_str(),
                    i64::from(session.host.port.get()),
                    session.host.username.as_str(),
                    auth_kind,
                    remember,
                    key_path,
                    has_passphrase,
                    folder,
                    i64::from(session.shell_integration),
                ],
            )
            .map_err(map_db)?;
            Ok(())
        })
        .await
    }

    async fn delete_session(&self, id: SessionId) -> Result<(), RepositoryError> {
        let db_id = id_to_db(id.get())?;
        self.run(move |conn| {
            let changed = conn
                .execute("DELETE FROM sessions WHERE id = ?1", params![db_id])
                .map_err(map_db)?;
            if changed == 0 {
                Err(RepositoryError::NotFound)
            } else {
                Ok(())
            }
        })
        .await
    }

    async fn list_folders(&self) -> Result<Vec<Folder>, RepositoryError> {
        self.run(|conn| {
            let mut stmt = conn
                .prepare("SELECT id, name, parent FROM folders ORDER BY id")
                .map_err(map_db)?;
            fetch(&mut stmt, [], folder_from_row)
        })
        .await
    }

    async fn save_folder(&self, folder: &Folder) -> Result<(), RepositoryError> {
        let folder = folder.clone();
        self.run(move |conn| {
            let parent = folder.parent.map(|id| id_to_db(id.get())).transpose()?;
            conn.execute(
                UPSERT_FOLDER,
                params![id_to_db(folder.id.get())?, folder.name, parent],
            )
            .map_err(map_db)?;
            Ok(())
        })
        .await
    }

    async fn delete_folder(&self, id: FolderId) -> Result<(), RepositoryError> {
        let db_id = id_to_db(id.get())?;
        self.run(move |conn| {
            let changed = conn
                .execute("DELETE FROM folders WHERE id = ?1", params![db_id])
                .map_err(map_db)?;
            if changed == 0 {
                Err(RepositoryError::NotFound)
            } else {
                Ok(())
            }
        })
        .await
    }
}

impl TunnelRepository for SqliteSessionRepository {
    async fn next_tunnel_id(&self) -> Result<TunnelId, RepositoryError> {
        self.run(|conn| next_id(conn, "tunnels").map(TunnelId::new))
            .await
            .inspect_err(|error| {
                tracing::warn!(event = "repository", operation = "next_tunnel_id", result = ?error, code = %error.code());
            })
    }

    async fn list_tunnels(
        &self,
        session: Option<SessionId>,
    ) -> Result<Vec<TunnelSpec>, RepositoryError> {
        let session_id = session.map(|id| id_to_db(id.get())).transpose()?;
        let sql = if session_id.is_some() {
            format!("SELECT {TUNNEL_COLUMNS} FROM tunnels WHERE session_id = ?1 ORDER BY id")
        } else {
            format!("SELECT {TUNNEL_COLUMNS} FROM tunnels ORDER BY id")
        };
        self.run(move |conn| {
            let mut stmt = conn.prepare(&sql).map_err(map_db)?;
            match session_id {
                Some(id) => fetch(&mut stmt, params![id], tunnel_from_row),
                None => fetch(&mut stmt, [], tunnel_from_row),
            }
        })
        .await
        .inspect_err(|error| {
            tracing::warn!(event = "repository", operation = "list_tunnels", session = ?session, result = ?error, code = %error.code());
        })
    }

    async fn save_tunnel(&self, tunnel: &TunnelSpec) -> Result<(), RepositoryError> {
        let tunnel = tunnel.clone();
        let id = tunnel.id.get();
        self.run(move |conn| {
            let (kind, bind_address, bind_port, remote_bind, remote_port, target_host, target_port) =
                match &tunnel.kind {
                    TunnelKind::Local {
                        bind,
                        bind_port: local_port,
                        target_host,
                        target_port,
                    } => (
                        "local",
                        Some(bind.get().to_string()),
                        Some(i64::from(local_port.get())),
                        None,
                        None,
                        Some(target_host.as_str().to_owned()),
                        Some(i64::from(target_port.get())),
                    ),
                    TunnelKind::Remote {
                        remote_bind,
                        remote_port,
                        target_host,
                        target_port,
                    } => (
                        "remote",
                        None,
                        None,
                        Some(remote_bind.as_str().to_owned()),
                        remote_port.map(|port| i64::from(port.get())),
                        Some(target_host.as_str().to_owned()),
                        Some(i64::from(target_port.get())),
                    ),
                    TunnelKind::Dynamic { bind, bind_port } => (
                        "dynamic",
                        Some(bind.get().to_string()),
                        Some(i64::from(bind_port.get())),
                        None,
                        None,
                        None,
                        None,
                    ),
                };
            conn.execute(
                UPSERT_TUNNEL,
                params![
                    id_to_db(tunnel.id.get())?,
                    id_to_db(tunnel.session.get())?,
                    tunnel.name,
                    kind,
                    bind_address,
                    bind_port,
                    remote_bind,
                    remote_port,
                    target_host,
                    target_port,
                    i64::from(tunnel.allow_lan),
                    i64::from(tunnel.auto_start),
                ],
            )
            .map_err(map_db)?;
            Ok(())
        })
        .await
        .inspect_err(|error| {
            tracing::warn!(event = "repository", operation = "save_tunnel", tunnel = id, result = ?error, code = %error.code());
        })
    }

    async fn delete_tunnel(&self, id: TunnelId) -> Result<(), RepositoryError> {
        let db_id = id_to_db(id.get())?;
        self.run(move |conn| {
            let changed = conn
                .execute("DELETE FROM tunnels WHERE id = ?1", params![db_id])
                .map_err(map_db)?;
            if changed == 0 {
                Err(RepositoryError::NotFound)
            } else {
                Ok(())
            }
        })
        .await
        .inspect_err(|error| {
            tracing::warn!(event = "repository", operation = "delete_tunnel", tunnel = id.get(), result = ?error, code = %error.code());
        })
    }
}

/// Activa las claves foráneas y deja el esquema al día.
fn initialize(conn: &mut rusqlite::Connection) -> Result<(), RepositoryError> {
    let enabled: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .map_err(map_db)?;
    if enabled == 0 {
        conn.execute_batch("PRAGMA foreign_keys = ON")
            .map_err(map_db)?;
    }
    migrate(conn)
}

/// Aplica las migraciones pendientes en una sola transacción.
fn migrate(conn: &mut rusqlite::Connection) -> Result<(), RepositoryError> {
    let current: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(map_db)?;
    let current = usize::try_from(current)
        .map_err(|error| log_conversion!("migrate_version", error, RepositoryError::Io))?;
    if current > MIGRATIONS.len() {
        return Err(RepositoryError::Io);
    }
    let tx = conn.transaction().map_err(map_db)?;
    for sql in &MIGRATIONS[current..] {
        tx.execute_batch(sql).map_err(map_db)?;
    }
    let version = u32::try_from(MIGRATIONS.len())
        .map_err(|error| log_conversion!("migrate_version", error, RepositoryError::Io))?;
    tx.pragma_update(None, "user_version", version)
        .map_err(map_db)?;
    tx.commit().map_err(map_db)
}

/// Traduce errores de SQLite sin exponer SQL ni valores.
fn map_db(error: rusqlite::Error) -> RepositoryError {
    let result = match error.sqlite_error_code() {
        Some(ErrorCode::ConstraintViolation) => RepositoryError::Conflict,
        _ => RepositoryError::Io,
    };
    tracing::warn!(
        event = "repository", operation = "sqlite", result = ?result,
        code = %error_code::REPOSITORY_SQLITE
    );
    result
}

fn id_to_db(value: u64) -> Result<i64, RepositoryError> {
    i64::try_from(value).map_err(|error| log_conversion!("id_to_db", error, RepositoryError::Io))
}

fn id_from_db(value: i64) -> Result<u64, RepositoryError> {
    u64::try_from(value).map_err(|error| log_conversion!("id_from_db", error, RepositoryError::Io))
}

fn as_bool(value: i64) -> bool {
    value != 0
}

/// Devuelve `MAX(id) + 1`, o 1 si la tabla está vacía.
fn next_id(conn: &rusqlite::Connection, table: &str) -> Result<u64, RepositoryError> {
    let sql = format!("SELECT COALESCE(MAX(id), 0) + 1 FROM {table}");
    let value: i64 = conn.query_row(&sql, [], |row| row.get(0)).map_err(map_db)?;
    id_from_db(value)
}

/// Recolecta y valida todas las filas devueltas por una sentencia.
fn fetch<T>(
    stmt: &mut Statement<'_>,
    params: impl Params,
    parse: fn(&Row<'_>) -> Result<T, RepositoryError>,
) -> Result<Vec<T>, RepositoryError> {
    let mut rows = stmt.query(params).map_err(map_db)?;
    let mut values = Vec::new();
    while let Some(row) = rows.next().map_err(map_db)? {
        values.push(parse(row)?);
    }
    Ok(values)
}

/// Reconstruye una carpeta con los constructores del dominio.
fn folder_from_row(row: &Row<'_>) -> Result<Folder, RepositoryError> {
    let id = FolderId::new(id_from_db(row.get(0).map_err(map_db)?)?);
    let name: String = row.get(1).map_err(map_db)?;
    let parent: Option<i64> = row.get(2).map_err(map_db)?;
    let parent = parent
        .map(|value| id_from_db(value).map(FolderId::new))
        .transpose()?;
    Folder::new(id, &name, parent)
        .map_err(|error| log_conversion!("folder_from_row", error, RepositoryError::Io))
}

/// Reconstruye una sesión; cualquier fila inválida se reporta como `Io`.
fn session_from_row(row: &Row<'_>) -> Result<Session, RepositoryError> {
    let id = SessionId::new(id_from_db(row.get(0).map_err(map_db)?)?);
    let name: String = row.get(1).map_err(map_db)?;
    let hostname = Hostname::new(&row.get::<_, String>(2).map_err(map_db)?)
        .map_err(|error| log_conversion!("session_from_row", error, RepositoryError::Io))?;
    let port = u16::try_from(row.get::<_, i64>(3).map_err(map_db)?)
        .map_err(|error| log_conversion!("session_from_row", error, RepositoryError::Io))?;
    let port = Port::new(port)
        .map_err(|error| log_conversion!("session_from_row", error, RepositoryError::Io))?;
    let username = Username::new(&row.get::<_, String>(4).map_err(map_db)?)
        .map_err(|error| log_conversion!("session_from_row", error, RepositoryError::Io))?;
    let kind: String = row.get(5).map_err(map_db)?;
    let remember: i64 = row.get(6).map_err(map_db)?;
    let key_path: Option<String> = row.get(7).map_err(map_db)?;
    let has_passphrase: i64 = row.get(8).map_err(map_db)?;
    let folder: Option<i64> = row.get(9).map_err(map_db)?;
    let shell_integration: i64 = row.get(10).map_err(map_db)?;
    let auth = match kind.as_str() {
        "password" => AuthMethod::Password {
            remember: as_bool(remember),
        },
        "key" => AuthMethod::PublicKey {
            key: KeyRef::new(key_path.as_deref().ok_or(RepositoryError::Io)?)
                .map_err(|error| log_conversion!("session_from_row", error, RepositoryError::Io))?,
            has_passphrase: as_bool(has_passphrase),
        },
        _ => return Err(RepositoryError::Io),
    };
    let folder = folder
        .map(|value| id_from_db(value).map(FolderId::new))
        .transpose()?;
    let host = Host {
        hostname,
        port,
        username,
    };
    Session::new(id, &name, host, auth, folder)
        .map(|session| session.with_shell_integration(as_bool(shell_integration)))
        .map_err(|error| log_conversion!("session_from_row", error, RepositoryError::Io))
}

/// Reconstruye un túnel revalidando la fila; nunca incluye su contenido en el error.
fn tunnel_from_row(row: &Row<'_>) -> Result<TunnelSpec, RepositoryError> {
    let raw_id: i64 = row.get(0).map_err(map_db)?;
    let id = id_from_db(raw_id).inspect_err(|&error| {
        tracing::warn!(event = "repository", operation = "tunnel_from_row", tunnel = raw_id, result = ?error, code = %error.code());
    })?;
    let spec = (|| -> Result<TunnelSpec, RepositoryError> {
        let port_value =
            |value: i64| -> Result<Port, RepositoryError> {
                Port::new(u16::try_from(value).map_err(|error| {
                    log_conversion!("tunnel_from_row", error, RepositoryError::Io)
                })?)
                .map_err(|error| log_conversion!("tunnel_from_row", error, RepositoryError::Io))
            };
        let required_port = |value: Option<i64>| -> Result<Port, RepositoryError> {
            port_value(value.ok_or(RepositoryError::Io)?)
        };
        let bind_value = |value: Option<String>| -> Result<BindAddress, RepositoryError> {
            let ip = value
                .ok_or(RepositoryError::Io)?
                .parse::<IpAddr>()
                .map_err(|error| log_conversion!("tunnel_from_row", error, RepositoryError::Io))?;
            Ok(BindAddress::new(ip))
        };
        let target = |host: Option<String>, port: Option<i64>| {
            let host = Hostname::new(&host.ok_or(RepositoryError::Io)?)
                .map_err(|error| log_conversion!("tunnel_from_row", error, RepositoryError::Io))?;
            Ok((host, required_port(port)?))
        };

        let session = SessionId::new(id_from_db(row.get::<_, i64>(1).map_err(map_db)?)?);
        let name: String = row.get(2).map_err(map_db)?;
        let kind: String = row.get(3).map_err(map_db)?;
        let bind: Option<String> = row.get(4).map_err(map_db)?;
        let bind_port: Option<i64> = row.get(5).map_err(map_db)?;
        let remote_bind: Option<String> = row.get(6).map_err(map_db)?;
        let remote_port: Option<i64> = row.get(7).map_err(map_db)?;
        let target_host: Option<String> = row.get(8).map_err(map_db)?;
        let target_port: Option<i64> = row.get(9).map_err(map_db)?;
        let allow_lan = as_bool(row.get::<_, i64>(10).map_err(map_db)?);
        let auto_start = as_bool(row.get::<_, i64>(11).map_err(map_db)?);

        let direction = match kind.as_str() {
            "local" => {
                let (host, port) = target(target_host, target_port)?;
                TunnelKind::local(
                    bind_value(bind)?,
                    required_port(bind_port)?,
                    host.as_str(),
                    port,
                )
                .map_err(|error| log_conversion!("tunnel_from_row", error, RepositoryError::Io))?
            }
            "remote" => {
                let bind = match remote_bind.as_deref() {
                    Some("localhost") => RemoteBind::Localhost,
                    Some("") => RemoteBind::AllInterfaces,
                    _ => return Err(RepositoryError::Io),
                };
                let (host, port) = target(target_host, target_port)?;
                TunnelKind::remote(
                    bind,
                    remote_port.map(port_value).transpose()?,
                    host.as_str(),
                    port,
                )
                .map_err(|error| log_conversion!("tunnel_from_row", error, RepositoryError::Io))?
            }
            "dynamic" => TunnelKind::Dynamic {
                bind: bind_value(bind)?,
                bind_port: required_port(bind_port)?,
            },
            _ => return Err(RepositoryError::Io),
        };
        TunnelSpec::new(
            TunnelId::new(id),
            session,
            &name,
            direction,
            allow_lan,
            auto_start,
        )
        .map_err(|error| log_conversion!("tunnel_from_row", error, RepositoryError::Io))
    })();
    spec.inspect_err(|&error| {
        tracing::warn!(event = "repository", operation = "tunnel_from_row", tunnel = id, result = ?error, code = %error.code());
    })
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use rusqlite::Connection;
    use tuki_core::auth::{AuthMethod, KeyRef};
    use tuki_core::host::{Host, Hostname, Port, Username};
    use tuki_core::port_errors::RepositoryError;
    use tuki_core::ports::{SessionRepository, TunnelRepository};
    use tuki_core::session::{Folder, FolderId, Session, SessionId};
    use tuki_core::tunnel::{BindAddress, RemoteBind, TunnelId, TunnelKind, TunnelSpec};

    use super::{MIGRATIONS, SqliteSessionRepository};

    fn host(port: u16, user: &str) -> Host {
        Host {
            hostname: Hostname::new("example.com").expect("host válido"),
            port: Port::new(port).expect("puerto válido"),
            username: Username::new(user).expect("usuario válido"),
        }
    }

    fn password_session(id: u64, name: &str, folder: Option<FolderId>) -> Session {
        Session::new(
            SessionId::new(id),
            name,
            host(22, "alice"),
            AuthMethod::Password { remember: true },
            folder,
        )
        .expect("sesión válida")
    }

    fn key_session(id: u64) -> Session {
        Session::new(
            SessionId::new(id),
            "keyed",
            host(2222, "bob"),
            AuthMethod::PublicKey {
                key: KeyRef::new("/home/bob/.ssh/id_ed25519").expect("ruta válida"),
                has_passphrase: true,
            },
            None,
        )
        .expect("sesión válida")
    }

    fn folder(id: u64, parent: Option<FolderId>) -> Folder {
        Folder::new(FolderId::new(id), &format!("folder-{id}"), parent).expect("carpeta válida")
    }

    fn port(value: u16) -> Port {
        Port::new(value).expect("puerto válido")
    }

    fn local(bind: BindAddress) -> TunnelKind {
        TunnelKind::local(bind, port(8080), "example.com", port(80)).expect("destino válido")
    }

    fn dynamic() -> TunnelKind {
        TunnelKind::Dynamic {
            bind: BindAddress::loopback(),
            bind_port: port(1080),
        }
    }

    fn tunnel(
        id: u64,
        session: u64,
        kind: TunnelKind,
        allow_lan: bool,
        auto_start: bool,
    ) -> TunnelSpec {
        TunnelSpec::new(
            TunnelId::new(id),
            SessionId::new(session),
            &format!("tunnel-{id}"),
            kind,
            allow_lan,
            auto_start,
        )
        .expect("túnel válido")
    }

    #[tokio::test]
    async fn should_round_trip_password_session_when_saving_and_getting() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        let session = password_session(1, "prod", None);
        repo.save_session(&session).await.expect("guardar");
        assert_eq!(
            repo.get_session(SessionId::new(1)).await.expect("leer"),
            Some(session)
        );
    }

    #[tokio::test]
    async fn should_share_connection_when_cloning_repository() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        let clone = repo.clone();
        repo.save_session(&password_session(1, "prod", None))
            .await
            .expect("guardar");
        assert_eq!(
            clone.get_session(SessionId::new(1)).await.expect("leer"),
            Some(password_session(1, "prod", None))
        );
    }

    #[tokio::test]
    async fn should_round_trip_key_session_when_saving_and_getting() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        let session = key_session(2);
        repo.save_session(&session).await.expect("guardar");
        assert_eq!(
            repo.get_session(SessionId::new(2)).await.expect("leer"),
            Some(session)
        );
    }

    #[tokio::test]
    async fn should_update_session_when_saving_same_id() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        repo.save_session(&password_session(1, "prod", None))
            .await
            .expect("guardar");
        let updated = Session::new(
            SessionId::new(1),
            "staging",
            host(2222, "bob"),
            AuthMethod::PublicKey {
                key: KeyRef::new("/home/bob/.ssh/id_rsa").expect("ruta válida"),
                has_passphrase: false,
            },
            None,
        )
        .expect("sesión válida");
        repo.save_session(&updated).await.expect("actualizar");
        assert_eq!(
            repo.get_session(SessionId::new(1)).await.expect("leer"),
            Some(updated)
        );
        assert_eq!(repo.list_sessions().await.expect("listar").len(), 1);
    }

    #[tokio::test]
    async fn should_list_sessions_ordered_by_id_when_multiple_saved() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        for id in [5, 2, 9] {
            repo.save_session(&password_session(id, "prod", None))
                .await
                .expect("guardar");
        }
        let ids: Vec<u64> = repo
            .list_sessions()
            .await
            .expect("listar")
            .iter()
            .map(|session| session.id.get())
            .collect();
        assert_eq!(ids, vec![2, 5, 9]);
    }

    #[tokio::test]
    async fn should_return_none_when_getting_deleted_session() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        repo.save_session(&password_session(1, "prod", None))
            .await
            .expect("guardar");
        repo.delete_session(SessionId::new(1))
            .await
            .expect("borrar");
        assert_eq!(
            repo.get_session(SessionId::new(1)).await.expect("leer"),
            None
        );
    }

    #[tokio::test]
    async fn should_keep_hierarchy_when_saving_folders() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        for (id, parent) in [(1, None), (2, Some(FolderId::new(1))), (3, None)] {
            repo.save_folder(&folder(id, parent))
                .await
                .expect("guardar");
        }
        assert_eq!(
            repo.list_folders().await.expect("listar"),
            vec![
                folder(1, None),
                folder(2, Some(FolderId::new(1))),
                folder(3, None)
            ]
        );
    }

    #[tokio::test]
    async fn should_cascade_delete_and_detach_sessions_when_deleting_parent_folder() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        repo.save_folder(&folder(1, None)).await.expect("guardar");
        repo.save_folder(&folder(2, Some(FolderId::new(1))))
            .await
            .expect("guardar");
        repo.save_session(&password_session(1, "prod", Some(FolderId::new(2))))
            .await
            .expect("guardar");
        repo.delete_folder(FolderId::new(1)).await.expect("borrar");
        assert!(repo.list_folders().await.expect("listar").is_empty());
        let session = repo
            .get_session(SessionId::new(1))
            .await
            .expect("leer")
            .expect("sesión");
        assert_eq!(session.folder, None);
    }

    #[tokio::test]
    async fn should_return_one_when_asking_next_ids_on_empty_repository() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        assert_eq!(repo.next_session_id().await.expect("id"), SessionId::new(1));
        assert_eq!(repo.next_folder_id().await.expect("id"), FolderId::new(1));
    }

    #[tokio::test]
    async fn should_return_max_plus_one_when_asking_next_ids_after_saving() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        repo.save_session(&password_session(7, "prod", None))
            .await
            .expect("guardar");
        repo.save_folder(&folder(3, None)).await.expect("guardar");
        assert_eq!(repo.next_session_id().await.expect("id"), SessionId::new(8));
        assert_eq!(repo.next_folder_id().await.expect("id"), FolderId::new(4));
    }

    #[tokio::test]
    async fn should_return_not_found_when_deleting_unknown_entries() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        assert_eq!(
            repo.delete_session(SessionId::new(99)).await,
            Err(RepositoryError::NotFound)
        );
        assert_eq!(
            repo.delete_folder(FolderId::new(99)).await,
            Err(RepositoryError::NotFound)
        );
    }

    #[tokio::test]
    async fn should_return_conflict_when_foreign_key_is_missing() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        assert_eq!(
            repo.save_session(&password_session(1, "prod", Some(FolderId::new(99))))
                .await,
            Err(RepositoryError::Conflict)
        );
        assert_eq!(
            repo.save_folder(&folder(1, Some(FolderId::new(99)))).await,
            Err(RepositoryError::Conflict)
        );
    }

    #[tokio::test]
    async fn should_keep_data_and_bump_version_when_opening_same_file_twice() {
        let dir = tempfile::tempdir().expect("directorio temporal");
        let path = dir.path().join("sessions.db");
        let first = SqliteSessionRepository::open(&path).expect("abrir");
        first
            .save_session(&password_session(1, "prod", None))
            .await
            .expect("guardar");
        let second = SqliteSessionRepository::open(&path).expect("reabrir");
        assert!(path.exists());
        assert_eq!(
            second.get_session(SessionId::new(1)).await.expect("leer"),
            Some(password_session(1, "prod", None))
        );
        let version: u32 = second
            .conn
            .lock()
            .expect("cerrojo")
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("versión");
        assert_eq!(version as usize, MIGRATIONS.len());
    }

    #[tokio::test]
    async fn should_return_io_when_reading_corrupt_row() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        repo.conn
            .lock()
            .expect("cerrojo")
            .execute(
                "INSERT INTO sessions (id, name, hostname, port, username, auth_kind, remember_password, key_path, key_has_passphrase, folder) \
                 VALUES (1, 'bad', '', 22, 'alice', 'password', 0, NULL, 0, NULL)",
                [],
            )
            .expect("fila corrupta");
        assert_eq!(repo.list_sessions().await, Err(RepositoryError::Io));
    }

    #[tokio::test]
    async fn should_have_no_secret_columns_when_inspecting_schema() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        let conn = repo.conn.lock().expect("cerrojo");
        let mut stmt = conn
            .prepare("PRAGMA table_info(sessions)")
            .expect("esquema");
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .expect("columnas");
        for name in rows {
            let name = name.expect("columna");
            assert!(!matches!(name.as_str(), "password" | "passphrase"));
        }
    }

    #[tokio::test]
    async fn should_return_io_when_mutex_is_poisoned() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _guard = repo.conn.lock().expect("cerrojo");
            panic!("envenenar");
        }));
        assert_eq!(repo.list_sessions().await, Err(RepositoryError::Io));
    }

    #[tokio::test]
    async fn should_round_trip_disabled_shell_integration_when_saving_and_getting() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        let session = password_session(1, "prod", None).with_shell_integration(false);
        repo.save_session(&session).await.expect("guardar");
        assert_eq!(
            repo.get_session(SessionId::new(1)).await.expect("leer"),
            Some(session)
        );
    }

    #[tokio::test]
    async fn should_enable_shell_integration_and_bump_version_when_migrating_v1_database() {
        let dir = tempfile::tempdir().expect("directorio temporal");
        let path = dir.path().join("sessions.db");
        {
            let conn = Connection::open(&path).expect("abrir v1");
            conn.execute_batch(MIGRATIONS[0]).expect("migración v1");
            conn.execute(
                "INSERT INTO sessions (id, name, hostname, port, username, auth_kind, remember_password, key_path, key_has_passphrase, folder) \
                 VALUES (1, 'prod', 'example.com', 22, 'alice', 'password', 0, NULL, 0, NULL)",
                [],
            )
            .expect("sesión v1");
            conn.pragma_update(None, "user_version", 1_u32)
                .expect("versión v1");
        }

        let repo = SqliteSessionRepository::open(&path).expect("abrir v2");
        let version: u32 = repo
            .conn
            .lock()
            .expect("cerrojo")
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("versión");
        assert_eq!(version as usize, MIGRATIONS.len());
        let session = repo
            .get_session(SessionId::new(1))
            .await
            .expect("leer")
            .expect("sesión");
        assert!(session.shell_integration);
    }

    #[tokio::test]
    async fn should_persist_filter_and_cascade_tunnels_when_using_repository() {
        let repo = SqliteSessionRepository::in_memory().expect("repositorio");
        for (id, name) in [(1, "prod"), (2, "staging")] {
            repo.save_session(&password_session(id, name, None))
                .await
                .expect("guardar sesión");
        }
        let remote = TunnelKind::remote(RemoteBind::Localhost, None, "example.com", port(5432))
            .expect("destino válido");
        let specs = vec![
            tunnel(1, 1, local(BindAddress::loopback()), false, true),
            tunnel(2, 1, remote, false, false),
            tunnel(3, 1, dynamic(), true, true),
            tunnel(
                4,
                1,
                local(BindAddress::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED))),
                true,
                false,
            ),
            tunnel(5, 2, dynamic(), false, true),
        ];
        assert_eq!(repo.next_tunnel_id().await.expect("id"), TunnelId::new(1));
        for spec in &specs {
            repo.save_tunnel(spec).await.expect("guardar túnel");
        }
        assert_eq!(repo.next_tunnel_id().await.expect("id"), TunnelId::new(6));
        assert_eq!(
            repo.list_tunnels(Some(SessionId::new(1)))
                .await
                .expect("listar"),
            specs[..4].to_vec()
        );
        assert_eq!(
            repo.list_tunnels(Some(SessionId::new(2)))
                .await
                .expect("listar"),
            specs[4..].to_vec()
        );
        assert_eq!(
            repo.list_tunnels(None).await.expect("listar"),
            specs.clone()
        );

        repo.delete_tunnel(TunnelId::new(2)).await.expect("borrar");
        assert_eq!(
            repo.delete_tunnel(TunnelId::new(2)).await,
            Err(RepositoryError::NotFound)
        );
        repo.delete_session(SessionId::new(1))
            .await
            .expect("borrar sesión");
        assert!(
            repo.list_tunnels(Some(SessionId::new(1)))
                .await
                .expect("listar")
                .is_empty()
        );
        assert_eq!(
            repo.list_tunnels(None).await.expect("listar"),
            specs[4..].to_vec()
        );
    }

    #[tokio::test]
    async fn should_migrate_v2_and_reject_unsafe_tunnels_when_reading() {
        let dir = tempfile::tempdir().expect("directorio temporal");
        let path = dir.path().join("sessions.db");
        {
            let conn = Connection::open(&path).expect("abrir v2");
            conn.execute_batch(MIGRATIONS[0]).expect("migración v1");
            conn.execute_batch(MIGRATIONS[1]).expect("migración v2");
            conn.execute(
                "INSERT INTO sessions (id, name, hostname, port, username, auth_kind, remember_password, key_path, key_has_passphrase, folder, shell_integration) \
                 VALUES (1, 'prod', 'example.com', 22, 'alice', 'password', 1, NULL, 0, NULL, 1)",
                [],
            )
            .expect("sesión v2");
            conn.pragma_update(None, "user_version", 2_u32)
                .expect("versión v2");
        }
        let repo = SqliteSessionRepository::open(&path).expect("abrir v3");
        let version: u32 = repo
            .conn
            .lock()
            .expect("cerrojo")
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("versión");
        assert_eq!(version, 3);
        assert_eq!(
            repo.get_session(SessionId::new(1)).await.expect("leer"),
            Some(password_session(1, "prod", None))
        );
        let lan = BindAddress::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        repo.save_tunnel(&tunnel(1, 1, local(lan), true, true))
            .await
            .expect("guardar túnel");
        repo.conn
            .lock()
            .expect("cerrojo")
            .execute("UPDATE tunnels SET allow_lan = 0 WHERE id = 1", [])
            .expect("manipular fila");
        assert_eq!(repo.list_tunnels(None).await, Err(RepositoryError::Io));
    }

    #[test]
    fn should_log_warn_when_converting_out_of_range_id() {
        use super::id_to_db;
        use crate::key_loader::log_capture::capture;

        let lines = capture(|| {
            assert_eq!(id_to_db(u64::MAX), Err(RepositoryError::Io));
        });
        assert!(
            lines.iter().any(|line| line == "WARN id_to_db"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line == "WARN code=30702"),
            "{lines:?}"
        );
    }
}
