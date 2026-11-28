//! Constantes y funciones puras de la integración de shell (OSC 7 / marcador listo).
//! No hacen I/O: las comparten `application` y `adapters` (ADR-002).

use crate::ports::ExecOutput;

/// Sonda del sistema operativo remoto, ejecutada en un canal `exec` aparte.
/// Válida en `sh`, `cmd.exe` y PowerShell 5.1: `;` separa órdenes en las
/// shells POSIX y PowerShell; `cmd.exe` expande `%OS%` y toma el resto como texto.
pub const PROBE_COMMAND: &str = "echo %OS% $env:OS;uname -s";

/// Marcador único que delimita el final de la inyección silenciosa (BEL).
pub const READY_MARKER: &[u8] = b"\x1b]777;tuki-ready\x07";

/// Marcador alternativo terminado en ST (`ESC \`); el filtro de eco lo acepta también.
pub const READY_MARKER_ST: &[u8] = b"\x1b]777;tuki-ready\x1b\\";

/// Sistema operativo del servidor, detectado con `PROBE_COMMAND`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerOs {
    Linux,
    MacOs,
    Windows,
    Unknown,
}

/// Shell que la app abre por SSH cuando se conoce el sistema operativo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    Zsh,
    PowerShell,
    Unknown,
}

/// Clasifica el sistema operativo buscando la marca en cualquier línea de la sonda.
pub fn classify_os(output: &ExecOutput) -> ServerOs {
    let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
    if stdout.lines().any(|line| line.contains("windows_nt")) {
        ServerOs::Windows
    } else if stdout.lines().any(|line| line.contains("linux")) {
        ServerOs::Linux
    } else if stdout.lines().any(|line| line.contains("darwin")) {
        ServerOs::MacOs
    } else {
        ServerOs::Unknown
    }
}

/// Shell y comando de arranque para el sistema operativo indicado.
pub fn shell_for(os: ServerOs) -> Option<(ShellKind, &'static str)> {
    match os {
        ServerOs::Linux => Some((ShellKind::Bash, "bash -l")),
        ServerOs::MacOs => Some((ShellKind::Zsh, "zsh -l")),
        ServerOs::Windows => Some((ShellKind::PowerShell, "powershell -NoLogo")),
        ServerOs::Unknown => None,
    }
}

/// Construye la línea de integración para la shell dada; `Unknown` no se inyecta.
/// El marcador se emite antes de limpiar la línea para que el filtro de eco no se trague la limpieza.
pub fn integration_line(shell: ShellKind) -> Option<String> {
    let line = match shell {
        ShellKind::Bash => concat!(
            r#" __tuki_osc7() { printf '\033]7;file://%s%s\007' "${HOSTNAME:-}" "$PWD"; }"#,
            r#"; export PROMPT_COMMAND="__tuki_osc7${PROMPT_COMMAND:+;$PROMPT_COMMAND}""#,
            r#"; __tuki_osc7; history -d $((HISTCMD-1)) 2>/dev/null; printf '\033]777;tuki-ready\007\r\033[K'"#,
            "\r",
        ),
        ShellKind::Zsh => concat!(
            r#" setopt HIST_IGNORE_SPACE; __tuki_osc7() { printf '\033]7;file://%s%s\007' "${HOST:-}" "$PWD"; }"#,
            r#"; precmd_functions+=(__tuki_osc7); __tuki_osc7; printf '\033]777;tuki-ready\007\r\033[K'"#,
            "\r",
        ),
        ShellKind::PowerShell => concat!(
            r#" Write-Host -NoNewline "$([char]27)]7;file:///$($PWD.Path.Replace('\','/'))$([char]7)"; $tukiOriginalPrompt = $function:prompt; function global:prompt { Write-Host -NoNewline "$([char]27)]7;file:///$($PWD.Path.Replace('\','/'))$([char]7)"; & $tukiOriginalPrompt }"#,
            r#"; Clear-History -Count 1 -Newest; Write-Host -NoNewline "$([char]27)]777;tuki-ready$([char]7)$([char]13)$([char]27)[K""#,
            "\r",
        ),
        ShellKind::Unknown => return None,
    };
    Some(line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(stdout: &str, stderr: &str, status: u32) -> ExecOutput {
        ExecOutput {
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
            status: Some(status),
        }
    }

    #[test]
    fn should_use_a_probe_without_shell_specific_or_else_operators() {
        assert!(PROBE_COMMAND.contains("$env:OS"));
        assert!(PROBE_COMMAND.contains("uname -s"));
        assert!(!PROBE_COMMAND.contains("||"));
    }

    #[test]
    fn should_classify_linux_when_probe_runs_in_sh() {
        let probe = output("%OS% :OS\nLinux\n", "", 0);

        assert_eq!(classify_os(&probe), ServerOs::Linux);
    }

    #[test]
    fn should_classify_windows_when_probe_runs_in_cmd() {
        let probe = output("Windows_NT $env:OS;uname -s\n", "", 0);

        assert_eq!(classify_os(&probe), ServerOs::Windows);
    }

    #[test]
    fn should_classify_windows_when_probe_runs_in_powershell() {
        let probe = output(
            "%OS%\nWindows_NT\n",
            "uname : no se reconoce como cmdlet\n",
            1,
        );

        assert_eq!(classify_os(&probe), ServerOs::Windows);
    }

    #[test]
    fn should_classify_macos_when_uname_reports_darwin() {
        let probe = output("%OS% :OS\nDarwin\n", "", 0);

        assert_eq!(classify_os(&probe), ServerOs::MacOs);
    }

    #[test]
    fn should_classify_unknown_when_probe_has_no_recognizable_os() {
        let probe = output("%OS% :OS\n", "uname: not found\n", 127);

        assert_eq!(classify_os(&probe), ServerOs::Unknown);
    }
}
