//! Guardián de regresión de la regla de logging obligatorio (T-50f).
//!
//! Heurística deliberadamente simple: mejor un falso positivo resuelto con
//! `// log-exempt: <motivo>` que un error capturado en silencio.

use std::fs;
use std::path::{Path, PathBuf};

fn crates_src_dirs() -> Vec<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = manifest
        .parent()
        .expect("CARGO_MANIFEST_DIR debe tener directorio padre");
    vec![crates.join("adapters/src"), crates.join("desktop/src")]
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("no se pudo leer {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.expect("entrada de directorio legible");
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Devuelve los rangos de bytes (como rangos de líneas 0-based) que pertenecen
/// a bloques `#[cfg(test)] mod tests`. Heurística: al ver `#[cfg(test)]` se
/// rastrea el `mod tests { ... }` por balance de llaves hasta cerrarlo.
fn test_module_lines(lines: &[&str]) -> Vec<bool> {
    let mut in_test = vec![false; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if trimmed.starts_with("#[cfg(test)]") {
            // Busca el `mod tests` asociado (puede estar en la misma línea o la siguiente).
            let mut j = i;
            let mut found_mod = trimmed.contains("mod tests") || trimmed.contains("mod test");
            while !found_mod && j + 1 < lines.len() {
                j += 1;
                let t = lines[j].trim_start();
                if t.is_empty() || t.starts_with("#[") {
                    continue;
                }
                found_mod = t.starts_with("mod tests") || t.starts_with("mod test");
                break;
            }
            if !found_mod {
                i += 1;
                continue;
            }
            // Balancea llaves desde la línea donde aparece `mod tests`.
            let start = i;
            let mut depth: i32 = 0;
            let mut saw_brace = false;
            let mut k = j;
            while k < lines.len() {
                for ch in lines[k].chars() {
                    if ch == '{' {
                        depth += 1;
                        saw_brace = true;
                    } else if ch == '}' {
                        depth -= 1;
                    }
                }
                if saw_brace && depth <= 0 {
                    for line in in_test.iter_mut().take(k + 1).skip(start) {
                        *line = true;
                    }
                    i = k + 1;
                    break;
                }
                k += 1;
            }
            if !saw_brace || depth > 0 {
                // Si no se pudo balancear, ignora hasta el final del archivo.
                for line in in_test.iter_mut().skip(start) {
                    *line = true;
                }
                break;
            }
            continue;
        }
        i += 1;
    }
    in_test
}

fn has_log_exempt(lines: &[&str], idx: usize) -> bool {
    lines[idx].contains("// log-exempt:") || (idx > 0 && lines[idx - 1].contains("// log-exempt:"))
}

fn check_map_err(lines: &[&str], in_test: &[bool], path: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if in_test[i] {
            continue;
        }
        let Some(col) = line.find("map_err(|_|") else {
            continue;
        };
        if has_log_exempt(lines, i) {
            continue;
        }
        // Busca warn!/error!/info! hasta el cierre del map_err o 8 líneas.
        let end = (i + 9).min(lines.len());
        let window = &lines[i..end];
        let mut depth: i32 = 0;
        let mut saw_open = false;
        let mut closed_at = None;
        for (offset, wline) in window.iter().enumerate() {
            for (cidx, ch) in wline.chars().enumerate() {
                if offset == 0 && cidx < col {
                    continue;
                }
                if ch == '(' {
                    depth += 1;
                    saw_open = true;
                } else if ch == ')' {
                    depth -= 1;
                    if saw_open && depth <= 0 {
                        closed_at = Some(offset);
                        break;
                    }
                }
            }
            if closed_at.is_some() {
                break;
            }
        }
        let search_end = closed_at.map(|c| c + 1).unwrap_or(window.len());
        let has_log = window[..search_end]
            .iter()
            .any(|l| l.contains("warn!") || l.contains("error!") || l.contains("info!"));
        if !has_log {
            violations.push(format!(
                "{}:{}: map_err(|_|) sin log; añade warn!/error!/info! o // log-exempt: <motivo>",
                path.display(),
                i + 1
            ));
        }
    }
    violations
}

fn is_suspicious_let_underscore(line: &str) -> bool {
    let trimmed = line.trim_start();
    if !trimmed.starts_with("let _ =") {
        return false;
    }
    trimmed.ends_with(".await;")
        || trimmed.ends_with(".await")
        || trimmed.contains(".send(")
        || trimmed.contains(".close(")
        || trimmed.contains(".remove_file(")
        || trimmed.contains(".emit(")
}

fn check_let_underscore(lines: &[&str], in_test: &[bool], path: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if in_test[i] {
            continue;
        }
        if !is_suspicious_let_underscore(line) {
            continue;
        }
        if has_log_exempt(lines, i) {
            continue;
        }
        violations.push(format!(
            "{}:{}: `let _ = ...` silencia un Result/operación fallable; añade warn!/error! o // log-exempt: <motivo>",
            path.display(),
            i + 1
        ));
    }
    violations
}

#[test]
fn should_have_no_silent_error_captures_when_scanning_rust_sources() {
    let mut files = Vec::new();
    for dir in crates_src_dirs() {
        collect_rs_files(&dir, &mut files);
    }
    files.sort();

    let mut violations = Vec::new();
    for path in &files {
        let content = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("no se pudo leer {}: {e}", path.display()));
        let lines: Vec<&str> = content.lines().collect();
        let in_test = test_module_lines(&lines);
        violations.extend(check_map_err(&lines, &in_test, path));
        violations.extend(check_let_underscore(&lines, &in_test, path));
    }

    assert!(
        violations.is_empty(),
        "Violaciones de la regla de logging obligatorio:\n{}",
        violations.join("\n")
    );
}
