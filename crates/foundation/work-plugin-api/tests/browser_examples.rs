use std::path::Path;
use work_plugin_api::Archive;

fn validate_example(folder: &str, files: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../examples")
        .join(folder);
    let mut tar = tar::Builder::new(Vec::new());
    for name in std::iter::once("plugin.json").chain(files.iter().copied()) {
        let data = std::fs::read(root.join(name)).unwrap();
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, data.as_slice()).unwrap();
    }
    Archive::parse(&tar.into_inner().unwrap(), "0.1.59")
        .unwrap_or_else(|error| panic!("{folder}: {error}"));
}
#[test]
fn browser_examples_are_installable_archives() {
    validate_example(
        "work-plugin-browser-reader",
        &["panels/component.json", "panels/reader.html"],
    );
    validate_example(
        "work-plugin-playwright",
        &[
            "resources/playwright-offline/SKILL.md",
            "resources/playwright-offline/inspect.cjs",
            "resources/playwright-offline/examples/overview.html",
            "resources/playwright-offline/examples/details.html",
        ],
    );
}

#[test]
fn browser_menu_and_toolbar_alias_require_a_valid_panel_target() {
    use serde_json::{Value, json};
    use work_plugin_api::Manifest;
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../examples/work-plugin-browser-reader/plugin.json"
    ))
    .unwrap();
    let valid = |value| {
        serde_json::from_value::<Manifest>(value)
            .unwrap()
            .validate("0.1.59")
            .is_ok()
    };
    let mut alias = manifest.clone();
    alias["contributions"][0]["slot"] = json!("browser.toolbar.actions");
    assert!(valid(alias));
    for invalid in [
        json!({"type":"openPanel","target":"missing"}),
        json!({"type":"insertDraft","text":"hello"}),
        Value::Null,
    ] {
        let mut bad = manifest.clone();
        bad["contributions"][1]["action"] = invalid;
        assert!(!valid(bad));
    }
}
