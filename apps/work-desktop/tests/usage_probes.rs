//! Each call launches a fresh desktop process, as extcore does between history pages.
#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn desktop_reuses_only_successful_probes_until_the_runtime_is_replaced() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("rpi");
    let library = root.path().join("libdesktop_tools.dylib");
    fs::write(&library, []).unwrap();
    let replace = |version: &str| {
        let next = root.path().join("next");
        let script = r#"#!/bin/sh
printf '%s\n' "$1" >> calls
case "$1" in
    --help) echo '--resource-capabilities' ;;
    --resource-capabilities) echo '{"version":1,"type":"resource_capabilities","loadedFacts":false,"host":{"version":"VERSION"}}' ;;
    --resource-session-read) echo 'read' ;;
    *) exit 1 ;;
esac
"#;
        fs::write(&next, script.replace("VERSION", version)).unwrap();
        fs::set_permissions(&next, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(next, &bin).unwrap();
    };
    let invoke = |flags: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_work-desktop"))
            .current_dir(root.path())
            .env("RPI_WORK_HOME", root.path())
            .env("RPI_WORK_DESKTOP_AGENT_LIBRARY", &library)
            .env("RPI_WORK_RPI_BIN", &bin)
            .args(flags)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    for version in ["1.0.0", "1.0.1"] {
        replace(version);
        for _ in 0..2 {
            assert_eq!(invoke(&["--help"]), "--resource-capabilities\n");
            assert!(invoke(&["--resource-capabilities"]).contains(version));
            assert_eq!(invoke(&["--resource-session-read", "fixture"]), "read\n");
        }
    }
    let calls = fs::read_to_string(root.path().join("calls")).unwrap();
    assert_eq!(
        calls,
        "--help\n--resource-capabilities\n--resource-session-read\n--resource-session-read\n"
            .repeat(2)
    );
}
