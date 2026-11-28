//! Selección de la shell remota y construcción de la línea de integración OSC 7.
//!
//! La lógica de protocolo vive en `core` para que `adapters` no dependa de esta capa (ADR-002).

use tracing::{info, warn};
use tuki_core::ports::{ConnectionId, SshTransport};

pub use tuki_core::shell::{
    PROBE_COMMAND, READY_MARKER, READY_MARKER_ST, ServerOs, ShellKind, classify_os,
    integration_line, shell_for,
};

/// Decisión de integración: comando con el que abrir el PTY y línea a inyectar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShellChoice {
    /// `None` = shell de login del servidor.
    pub command: Option<&'static str>,
    /// `None` = no se inyecta nada en el PTY.
    pub injection: Option<String>,
}

/// Orquesta las dos sondas `exec` que eligen la shell del sistema operativo remoto.
pub struct SelectShell<'a, T: SshTransport> {
    transport: &'a T,
}

impl<'a, T: SshTransport> SelectShell<'a, T> {
    /// Crea el caso de uso con el transporte de la conexión.
    pub fn new(transport: &'a T) -> Self {
        Self { transport }
    }

    /// Elige una shell conocida solo si la integración está activada y existe en el servidor.
    pub async fn execute(&self, connection: ConnectionId, enabled: bool) -> ShellChoice {
        if !enabled {
            return ShellChoice::default();
        }
        let probe = match self.transport.exec(connection, PROBE_COMMAND).await {
            Ok(output) => output,
            Err(error) => {
                warn!(
                    event = "shell",
                    operation = "probe_os",
                    connection = connection.get(),
                    kind = ?error
                );
                return ShellChoice::default();
            }
        };
        let os = classify_os(&probe);
        let Some((shell, command)) = shell_for(os) else {
            info!(event = "shell", operation = "select", os = ?os, result = "unsupported_os");
            return ShellChoice::default();
        };
        let check = match shell {
            ShellKind::Bash => "command -v bash",
            ShellKind::Zsh => "command -v zsh",
            ShellKind::PowerShell => "where powershell",
            ShellKind::Unknown => return ShellChoice::default(),
        };
        let available = match self.transport.exec(connection, check).await {
            Ok(output) => output.status == Some(0) && !output.stdout.is_empty(),
            Err(error) => {
                warn!(
                    event = "shell",
                    operation = "probe_shell",
                    connection = connection.get(),
                    kind = ?error
                );
                false
            }
        };
        if !available {
            info!(event = "shell", operation = "select", os = ?os, shell = ?shell, result = "missing");
            return ShellChoice::default();
        }
        info!(event = "shell", operation = "select", os = ?os, shell = ?shell, result = "ok");
        ShellChoice {
            command: Some(command),
            injection: integration_line(shell),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_build_posix_lines_when_shell_is_bash_or_zsh() {
        for shell in [ShellKind::Bash, ShellKind::Zsh] {
            let line = integration_line(shell).unwrap_or_else(|| panic!("línea para {shell:?}"));
            assert!(line.starts_with(' '), "{shell:?}");
            assert!(line.ends_with('\r'), "{shell:?}");
            assert!(line.contains("]7;file://"), "{shell:?}");
            assert!(line.contains("]777;tuki-ready"), "{shell:?}");
        }
    }

    #[test]
    fn should_build_windows_line_when_shell_is_powershell() {
        let line = integration_line(ShellKind::PowerShell).unwrap();
        assert!(line.contains("]7;file:///"), "{line}");
        assert!(line.contains("]777;tuki-ready"), "{line}");
    }

    #[test]
    fn should_return_none_when_shell_is_unknown() {
        assert_eq!(integration_line(ShellKind::Unknown), None);
    }

    #[test]
    fn should_preserve_existing_prompt_command_when_building_bash_line() {
        let line = integration_line(ShellKind::Bash).unwrap();
        assert!(line.contains("__tuki_osc7()"));
        assert!(line.contains("PROMPT_COMMAND"));
        assert!(line.contains("${PROMPT_COMMAND:+;$PROMPT_COMMAND}"));
        assert!(line.contains("history -d $((HISTCMD-1)) 2>/dev/null"));
    }

    #[test]
    fn should_hook_precmd_when_building_zsh_line() {
        let line = integration_line(ShellKind::Zsh).unwrap();
        assert!(line.contains("setopt HIST_IGNORE_SPACE"));
        assert!(line.contains("precmd_functions+=(__tuki_osc7)"));
    }

    #[test]
    fn should_wrap_prompt_when_building_powershell_line() {
        let line = integration_line(ShellKind::PowerShell).unwrap();
        assert!(line.contains("$function:prompt"));
        assert!(line.contains("global:prompt"));
        assert!(line.contains(".Replace('\\','/')"));
        assert!(line.contains("Clear-History -Count 1 -Newest"));
    }

    #[test]
    fn should_emit_ready_marker_before_clearing_the_line_when_building_integration_lines() {
        let cases = [
            (ShellKind::Bash, r"\033[K"),
            (ShellKind::Zsh, r"\033[K"),
            (ShellKind::PowerShell, "$([char]27)[K"),
        ];
        for (shell, clear) in cases {
            let line = integration_line(shell).unwrap_or_else(|| panic!("línea para {shell:?}"));
            let marker = line
                .find("]777;tuki-ready")
                .unwrap_or_else(|| panic!("marcador para {shell:?}"));
            let clear_at = line
                .find(clear)
                .unwrap_or_else(|| panic!("limpieza para {shell:?}"));
            assert!(
                marker < clear_at,
                "{shell:?}: marcador en {marker}, limpieza en {clear_at}"
            );
        }
    }

    #[test]
    fn should_use_char_casts_when_building_powershell_escapes() {
        let line = integration_line(ShellKind::PowerShell).unwrap();
        assert!(
            !line.contains("`e"),
            "Windows PowerShell 5.1 no entiende `e"
        );
        assert!(
            !line.contains("`a"),
            "Windows PowerShell 5.1 no entiende `a"
        );
        assert!(line.contains("$([char]27)"));
        assert!(line.contains("$([char]7)"));
    }

    #[test]
    fn should_expose_the_ready_markers_when_emitted_by_the_injected_line() {
        assert_eq!(READY_MARKER, b"\x1b]777;tuki-ready\x07");
        assert_eq!(READY_MARKER_ST, b"\x1b]777;tuki-ready\x1b\\");
    }
}
