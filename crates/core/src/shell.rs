//! Constantes y funciones puras de la integración de shell (OSC 7 / marcador listo).
//! No hacen I/O: las comparten `application` y `adapters` (ADR-002).

use crate::ports::ExecOutput;

/// Sonda del sistema operativo remoto, ejecutada en un canal `exec` aparte.
pub const PROBE_COMMAND: &str = "uname -s 2>/dev/null || echo %OS%";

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

/// Clasifica el sistema operativo a partir de la salida estándar de la sonda.
pub fn classify_os(output: &ExecOutput) -> ServerOs {
    match String::from_utf8_lossy(&output.stdout)
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "linux" => ServerOs::Linux,
        "darwin" => ServerOs::MacOs,
        "windows_nt" => ServerOs::Windows,
        _ => ServerOs::Unknown,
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
