use std::path::PathBuf;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn tauri_config() -> serde_json::Value {
    let path = manifest_dir().join("tauri.conf.json");
    let contents = std::fs::read_to_string(&path).expect("tauri.conf.json debe existir");
    serde_json::from_str(&contents).expect("tauri.conf.json debe ser JSON válido")
}

fn bundle_config() -> serde_json::Value {
    tauri_config()
        .get("bundle")
        .expect("debe existir la sección bundle")
        .clone()
}

fn release_workflow() -> String {
    let path = manifest_dir().join("../../.github/workflows/release.yml");
    std::fs::read_to_string(&path).expect("release.yml debe existir")
}

fn field<'a>(config: &'a serde_json::Value, path: &[&str]) -> &'a serde_json::Value {
    let mut current = config;
    for key in path {
        current = current
            .get(key)
            .unwrap_or_else(|| panic!("falta el campo {}", key));
    }
    current
}

#[test]
fn should_allow_tauri_ipc_when_reading_release_csp() {
    let config = tauri_config();
    let csp = field(&config, &["app", "security", "csp"])
        .as_str()
        .expect("csp debe ser texto");

    assert!(csp.contains("default-src 'self'"));
    assert!(csp.contains("style-src 'self' 'unsafe-inline'"));
    assert!(csp.contains("connect-src 'self' ipc: http://ipc.localhost"));
}

#[test]
fn should_expose_bundle_metadata_when_reading_tauri_config() {
    let bundle = bundle_config();

    assert_eq!(field(&bundle, &["active"]), &serde_json::json!(true));
    assert_eq!(
        field(&bundle, &["targets"]),
        &serde_json::json!(["nsis", "msi", "appimage", "deb", "dmg", "app"])
    );
    assert_eq!(field(&bundle, &["license"]), "MPL-2.0");
    assert_eq!(field(&bundle, &["category"]), "DeveloperTool");
    assert_eq!(field(&bundle, &["publisher"]), "tukitermlulu");
    assert_eq!(
        field(&bundle, &["homepage"]),
        "https://github.com/Leuname0410/tukitermlulu"
    );

    let short_description = field(&bundle, &["shortDescription"])
        .as_str()
        .expect("shortDescription debe ser texto");
    assert!(!short_description.is_empty());
    assert!(short_description.len() <= 80);
    assert!(
        !field(&bundle, &["longDescription"])
            .as_str()
            .expect("longDescription debe ser texto")
            .is_empty()
    );
    assert!(
        field(&bundle, &["copyright"])
            .as_str()
            .expect("copyright debe ser texto")
            .contains("2026")
    );

    let license_file = field(&bundle, &["licenseFile"])
        .as_str()
        .expect("licenseFile debe ser texto");
    assert!(
        manifest_dir().join(license_file).is_file(),
        "licenseFile debe existir en disco"
    );

    assert_eq!(
        field(&bundle, &["windows", "nsis", "installMode"]),
        "currentUser"
    );
    assert_eq!(
        field(&bundle, &["windows", "webviewInstallMode", "type"]),
        "downloadBootstrapper"
    );
    assert_eq!(
        field(&bundle, &["linux", "deb", "depends"]),
        &serde_json::json!([])
    );
    assert_eq!(field(&bundle, &["macOS", "minimumSystemVersion"]), "10.15");
    assert!(bundle.get("updater").is_none());
    assert!(
        field(&bundle, &["icon"])
            .as_array()
            .expect("icon debe ser una lista")
            .len()
            >= 5
    );
}

#[test]
fn should_match_cargo_version_when_reading_tauri_config() {
    let config = tauri_config();
    let version = field(&config, &["version"])
        .as_str()
        .expect("version debe ser texto");

    assert_eq!(version, env!("CARGO_PKG_VERSION"));
}

#[test]
fn should_be_numeric_four_part_version_when_reading_wix_config() {
    let bundle = bundle_config();
    let version = field(&bundle, &["windows", "wix", "version"])
        .as_str()
        .expect("wix.version debe ser texto");

    let parts: Vec<&str> = version.split('.').collect();
    assert_eq!(parts.len(), 4, "wix.version debe tener 4 partes");
    assert!(
        parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|digit| digit.is_ascii_digit())),
        "wix.version debe ser numérico"
    );
}

#[test]
fn should_call_pinned_tauri_cli_when_reading_release_workflow() {
    let workflow = release_workflow();

    assert!(
        !workflow.contains("tauriScript: npm"),
        "tauri-action antepone `run` cuando tauriScript empieza por npm"
    );
    assert!(workflow.contains("tauriScript: node ../../ui/node_modules/@tauri-apps/cli/tauri.js"));
}

#[test]
fn should_pass_github_token_to_tauri_action_when_reading_release_workflow() {
    let workflow = release_workflow();

    assert!(
        workflow.contains("GITHUB_TOKEN: ${{ secrets.GITHUB_TOKEN }}"),
        "jobs.build.env debe exponer GITHUB_TOKEN a tauri-action"
    );
}

fn default_capability() -> serde_json::Value {
    let path = manifest_dir().join("capabilities/default.json");
    let contents = std::fs::read_to_string(&path)
        .expect("capabilities/default.json debe existir: sin él Tauri bloquea los eventos");
    serde_json::from_str(&contents).expect("capabilities/default.json debe ser JSON válido")
}

fn permissions(capability: &serde_json::Value) -> Vec<String> {
    capability["permissions"]
        .as_array()
        .expect("permissions debe ser una lista")
        .iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect()
}

#[test]
fn should_allow_event_listening_in_the_main_window() {
    let capability = default_capability();
    assert_eq!(capability["windows"], serde_json::json!(["main"]));
    let granted = permissions(&capability);
    assert!(
        granted
            .iter()
            .any(|p| p == "core:default" || p == "core:event:default"),
        "la UI escucha los eventos transfers, tunnels y file-drop: {granted:?}"
    );
}

#[test]
fn should_allow_the_native_open_dialog_for_key_files() {
    let granted = permissions(&default_capability());
    assert!(
        granted.iter().any(|p| p == "dialog:allow-open"),
        "el formulario elige la llave con el diálogo del sistema: {granted:?}"
    );
}
