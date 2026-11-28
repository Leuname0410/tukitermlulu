//! Registro de errores de la UI en el log del backend.

use crate::diagnostics::redact_line;

const MAX_SCOPE_CHARS: usize = 64;
const MAX_MESSAGE_CHARS: usize = 1024;

/// Normaliza el scope a caracteres seguros y lo recorta sin partir un carácter UTF-8.
fn sanitize_scope(scope: &str) -> String {
    scope
        .chars()
        .take(MAX_SCOPE_CHARS)
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// Redacta campos sensibles, neutraliza controles y recorta sin partir UTF-8.
fn sanitize_message(message: &str) -> String {
    let normalized: String = message
        .chars()
        .take(MAX_MESSAGE_CHARS)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    redact_line(&normalized)
}

/// Registra un error de la UI; el comando nunca falla y no expone secretos.
#[tauri::command]
pub(crate) fn log_ui_error(scope: String, message: String, code: Option<u32>) {
    let scope = sanitize_scope(&scope);
    let message = sanitize_message(&message);
    let code = match code {
        Some(value) if (10_000..=59_999).contains(&value) => Some(value),
        Some(value) => {
            tracing::warn!(
                event = "ui_error",
                operation = "log_ui_error",
                scope,
                result = "invalid_code",
                value
            );
            None
        }
        None => None,
    };
    match code {
        Some(code) => tracing::warn!(
            event = "ui_error",
            operation = "log_ui_error",
            scope,
            message,
            code
        ),
        None => tracing::warn!(
            event = "ui_error",
            operation = "log_ui_error",
            scope,
            message
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::MakeWriter;
    use tracing_subscriber::prelude::*;

    use super::{log_ui_error, sanitize_message, sanitize_scope};

    #[derive(Clone, Default)]
    struct MemoryWriter(Arc<Mutex<Vec<u8>>>);
    struct MemoryGuard(Arc<Mutex<Vec<u8>>>);
    impl Write for MemoryGuard {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl<'a> MakeWriter<'a> for MemoryWriter {
        type Writer = MemoryGuard;
        fn make_writer(&'a self) -> Self::Writer {
            MemoryGuard(Arc::clone(&self.0))
        }
    }

    /// Captura las líneas de log generadas por la acción indicada.
    fn captured_log(action: impl FnOnce()) -> String {
        let writer = MemoryWriter::default();
        let buffer = Arc::clone(&writer.0);
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .without_time()
                .with_target(false),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::callsite::rebuild_interest_cache();
            action();
        });
        String::from_utf8(buffer.lock().unwrap().clone()).unwrap()
    }

    #[test]
    fn should_sanitize_invalid_scope_characters_when_processing_scope() {
        assert_eq!(sanitize_scope("tabs/connect!"), "tabs_connect_");
    }

    #[test]
    fn should_truncate_long_scope_when_processing_scope() {
        let scope = "a".repeat(100);
        assert_eq!(sanitize_scope(&scope), "a".repeat(64));
    }

    #[test]
    fn should_redact_sensitive_fields_when_processing_message() {
        assert_eq!(sanitize_message("password=abc"), "password=[REDACTED]");
    }

    #[test]
    fn should_truncate_multibyte_message_when_processing_message() {
        let message = "🙂".repeat(5000);
        assert_eq!(sanitize_message(&message), "🙂".repeat(1024));
    }

    #[test]
    fn should_replace_control_characters_when_sanitizing_message() {
        let message = "a\nwarn fake\tb\r";
        let sanitized = sanitize_message(message);
        assert_eq!(sanitized, "a warn fake b ");
        assert!(!sanitized.chars().any(char::is_control));
    }

    #[test]
    fn should_log_warn_when_logging_ui_error() {
        let line = captured_log(|| {
            log_ui_error("tabs.connect".to_owned(), "boom".to_owned(), None);
        });
        assert!(line.contains("ui_error"), "{line}");
        assert!(line.contains("operation"), "{line}");
    }

    #[test]
    fn should_log_the_code_when_logging_ui_error_with_a_valid_code() {
        let line = captured_log(|| {
            log_ui_error("tabs.connect".to_owned(), "boom".to_owned(), Some(30_826));
        });
        assert!(line.contains("code=30826"), "{line}");
    }

    #[test]
    fn should_discard_out_of_range_codes_when_logging_ui_error() {
        for code in [9_999, 60_000] {
            let line = captured_log(|| {
                log_ui_error("tabs.connect".to_owned(), "boom".to_owned(), Some(code));
            });
            assert!(line.contains("invalid_code"), "{line}");
            assert!(!line.contains("code="), "{line}");
        }
    }
}
