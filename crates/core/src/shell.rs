//! Constantes y funciones puras de protocolo de la integración de shell (OSC 7 / marcador listo).
//! No hacen I/O: las comparten `application` y `adapters` (ADR-002).

use crate::ports::ExecOutput;

/// Sonda ejecutada por un canal `exec` aparte, sin tocar el PTY del usuario.
pub const PROBE_COMMAND: &str = "echo %COMSPEC%::$PSVersionTable::$0::$SHELL";

/// Marcador único que delimita el final de la inyección silenciosa (BEL).
pub const READY_MARKER: &[u8] = b"\x1b]777;tuki-ready\x07";

/// Marcador alternativo terminado en ST (`ESC \`), emitido por el `prompt` de `cmd.exe`.
/// El filtro de eco debe aceptar ambos: `READY_MARKER` y `READY_MARKER_ST`.
pub const READY_MARKER_ST: &[u8] = b"\x1b]777;tuki-ready\x1b\\";

/// Shell remota detectada a partir de la sonda.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
    PowerShell,
    Cmd,
    Unknown,
}

/// Clasifica la shell a partir de stdout y stderr de la sonda.
pub fn classify(output: &ExecOutput) -> ShellKind {
    let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    let combined = format!("{stdout}\n{stderr}");

    if combined.contains("cmd.exe") && !combined.contains("::$0") {
        return ShellKind::Cmd;
    }
    if combined.contains("%comspec%")
        && (combined.contains("psversion") || combined.contains("system.collections.hashtable"))
    {
        return ShellKind::PowerShell;
    }
    if stderr.contains("fish:") {
        return ShellKind::Fish;
    }

    // En la sonda, los dos últimos valores separados por `::` son `$0` y `$SHELL`.
    let tail = |suffix: &str| {
        stdout
            .rsplit("::")
            .filter(|part| !part.is_empty() && !part.contains('%'))
            .any(|part| part.trim_end().ends_with(suffix))
    };
    if tail("zsh") {
        return ShellKind::Zsh;
    }
    if tail("bash") {
        return ShellKind::Bash;
    }
    ShellKind::Unknown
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
        ShellKind::Fish => concat!(
            r#" function __tuki_osc7 --on-variable PWD; printf '\e]7;file://%s%s\a' (hostname) $PWD; end"#,
            r#"; __tuki_osc7; printf '\e]777;tuki-ready\a\r\e[K'"#,
            "\r",
        ),
        ShellKind::PowerShell => concat!(
            r#" Write-Host -NoNewline "$([char]27)]7;file:///$($PWD.Path.Replace('\','/'))$([char]7)"; $tukiOriginalPrompt = $function:prompt; function global:prompt { Write-Host -NoNewline "$([char]27)]7;file:///$($PWD.Path.Replace('\','/'))$([char]7)"; & $tukiOriginalPrompt }"#,
            r#"; Clear-History -Count 1 -Newest; Write-Host -NoNewline "$([char]27)]777;tuki-ready$([char]7)$([char]13)$([char]27)[K""#,
            "\r",
        ),
        ShellKind::Cmd => concat!(
            r#"prompt $E]7;file:///$P$E\$E]777;tuki-ready$E\$E[2K$E[G$P$G"#,
            "\r",
        ),
        ShellKind::Unknown => return None,
    };
    Some(line.to_owned())
}
