use serde_json::{Value, json};
use work_plugin_api::{Archive, Manifest};

fn plugin() -> Value {
    json!({"schemaVersion":2,"id":"browser-test","version":"1.0.0","name":"Test","engines":{"work":"^0.1.59"},"contributions":[
        {"type":"ui","slot":"browser.toolbar","title":"Tools","id":"tools","icon":"workflow","action":{"type":"openPanel","target":"agent"}},
        {"type":"ui","slot":"inspector.tabs","title":"Agent","id":"agent"}
    ]})
}

#[test]
fn toolbar_requires_an_icon_and_own_panel() {
    let valid = |doc| {
        serde_json::from_value::<Manifest>(doc)
            .unwrap()
            .validate("0.1.59")
            .is_ok()
    };
    assert!(valid(plugin()));
    for field in ["icon", "action"] {
        let mut doc = plugin();
        doc["contributions"][0]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(!valid(doc));
    }
    for action in [
        json!({"type":"openPanel","target":"unknown"}),
        json!({"type":"insertDraft","text":"no"}),
    ] {
        let mut doc = plugin();
        doc["contributions"][0]["action"] = action;
        assert!(!valid(doc));
    }
}

#[test]
fn browser_capabilities_cannot_be_remote_or_arbitrary_commands() {
    for (name, local, expected) in [
        ("desktop.chromium", true, true),
        ("desktop.browser.observe", true, true),
        ("desktop.chromium", false, false),
        ("desktop.browser.observe", false, false),
        ("desktop.browserEval", true, false),
    ] {
        let component = json!({"schemaVersion":1,"id":"browser-test","version":"1.0.0","title":"Agent","description":"Browser toolbar test","panels":[
            {"id":"agent","title":"Agent","entry":"agent.html","slot":"inspector.tabs","protocol":1}],
            "actions":{"open":{"capability":name,"localOnly":local}}});
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data) in [
            ("plugin.json", plugin().to_string()),
            ("panels/component.json", component.to_string()),
            ("panels/agent.html", "<main>test</main>".to_string()),
        ] {
            let mut header = tar::Header::new_ustar();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            builder
                .append_data(&mut header, path, data.as_bytes())
                .unwrap();
        }
        let result = Archive::parse(&builder.into_inner().unwrap(), "0.1.59");
        assert_eq!(
            result.is_ok(),
            expected,
            "{name} {local} {:?}",
            result.err()
        );
    }
}

#[test]
fn chromium_inspector_cannot_mix_in_script_capabilities() {
    let component = json!({"schemaVersion":1,"id":"browser-test","version":"1.0.0",
        "title":"Agent","description":"Dedicated Chromium surface",
        "panels":[{"id":"agent","title":"Agent","entry":"agent.html","slot":"inspector.tabs","protocol":1}],
        "actions":{"view":{"capability":"desktop.chromium","localOnly":true},
                   "read":{"capability":"desktop.readSessionTrace","localOnly":true}}});
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in [
        ("plugin.json", plugin().to_string()),
        ("panels/component.json", component.to_string()),
        ("panels/agent.html", "<main>test</main>".to_owned()),
    ] {
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, path, data.as_bytes())
            .unwrap();
    }
    assert!(Archive::parse(&builder.into_inner().unwrap(), "0.1.59").is_err());
}

#[test]
#[ignore = "set CHROMIUM_TAR to the packaged native inspector"]
fn verify_chromium_tar() {
    let path = std::env::var_os("CHROMIUM_TAR").unwrap();
    let (archive, _) = Archive::read(std::path::Path::new(&path), "0.1.59").unwrap();
    let panel = archive.inspector_bundle().unwrap();
    assert_eq!(panel.actions().len(), 1);
    assert_eq!(panel.actions()["chromium"].capability, "desktop.chromium");
    assert!(panel.actions()["chromium"].local_only);
    assert!(panel.html("agent").is_some());
}
