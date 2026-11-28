//! Guardián del grafo de dependencias entre crates (T-70a; ADR-002 revisado).
//!
//! Parseo deliberadamente simple: solo importa la sección y el nombre a la
//! izquierda de `=`. Mejor un falso positivo revisable que una arista oculta.

use std::fs;
use std::path::{Path, PathBuf};

fn crate_manifests() -> Vec<(String, PathBuf)> {
    let crates_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("CARGO_MANIFEST_DIR debe tener directorio padre");
    ["core", "application", "adapters", "desktop"]
        .iter()
        .map(|dir| {
            (
                format!("tuki-{dir}"),
                crates_dir.join(dir).join("Cargo.toml"),
            )
        })
        .collect()
}

/// Nombres declarados en una sección de dependencias del manifiesto.
fn deps_in(manifest: &Path, wanted: &str) -> Vec<String> {
    let content = fs::read_to_string(manifest)
        .unwrap_or_else(|e| panic!("no se pudo leer {}: {e}", manifest.display()));
    let mut section = String::new();
    let mut deps = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_owned();
            continue;
        }
        if section != wanted || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, _)) = line.split_once('=') {
            deps.push(name.trim().trim_matches('"').to_owned());
        }
    }
    deps
}

/// Únicas aristas `tuki-*` permitidas por el ADR-002 revisado.
fn allowed_tuki_deps(crate_name: &str) -> &'static [&'static str] {
    match crate_name {
        "tuki-core" => &[],
        "tuki-application" => &["tuki-core"],
        "tuki-adapters" => &["tuki-core"],
        "tuki-desktop" => &["tuki-core", "tuki-application", "tuki-adapters"],
        other => panic!("crate no contemplado en el guardián: {other}"),
    }
}

fn edge_violations() -> Vec<String> {
    let mut violations = Vec::new();
    for (name, manifest) in crate_manifests() {
        for section in ["dependencies", "dev-dependencies"] {
            let allowed = allowed_tuki_deps(&name);
            for dep in deps_in(&manifest, section) {
                if !dep.starts_with("tuki-") {
                    continue;
                }
                if !allowed.contains(&dep.as_str()) {
                    violations.push(format!(
                        "{}: [{section}] declara {dep}; permitidos: {allowed:?}",
                        manifest.display()
                    ));
                }
            }
        }
    }
    violations
}

fn forbidden_in(crate_name: &str, forbidden: &[&str]) -> Vec<String> {
    let (_, manifest) = crate_manifests()
        .into_iter()
        .find(|(name, _)| name == crate_name)
        .unwrap_or_else(|| panic!("falta el manifiesto de {crate_name}"));
    deps_in(&manifest, "dependencies")
        .into_iter()
        .filter(|dep| forbidden.contains(&dep.as_str()))
        .map(|dep| format!("{}: [dependencies] declara {dep}", manifest.display()))
        .collect()
}

#[test]
fn should_reject_unlisted_tuki_edges_when_reading_manifests() {
    let violations = edge_violations();
    assert!(
        violations.is_empty(),
        "Aristas fuera del grafo permitido (ADR-002):\n{}",
        violations.join("\n")
    );
}

#[test]
fn should_keep_core_without_runtime_dependencies_when_reading_its_manifest() {
    let violations = forbidden_in(
        "tuki-core",
        &[
            "tokio",
            "tauri",
            "russh",
            "russh-sftp",
            "rusqlite",
            "keyring",
        ],
    );
    assert!(
        violations.is_empty(),
        "tuki-core debe ser dominio puro:\n{}",
        violations.join("\n")
    );
}

#[test]
fn should_keep_application_without_io_dependencies_when_reading_its_manifest() {
    let violations = forbidden_in(
        "tuki-application",
        &["tauri", "russh", "russh-sftp", "rusqlite", "keyring"],
    );
    assert!(
        violations.is_empty(),
        "tuki-application solo debe depender de core:\n{}",
        violations.join("\n")
    );
}
