//! Run with CHROMIUM_TAR pointing at the distributable archive.
use std::{env, path::PathBuf, process::Command};
use work_host::plugins::Store;
use work_plugin_api::Archive;

#[test]
#[ignore = "requires the packaged Chromium inspector"]
fn chromium_install_and_revoke() {
    let archive = PathBuf::from(env::var_os("CHROMIUM_TAR").unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let result = Command::new(env::current_exe().unwrap())
        .args(["--exact", "chromium_private_store", "--ignored"])
        .env("RPI_WORK_CONFIG_DIR", &root)
        .env("CHROMIUM_TAR", archive)
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(result.success());
    assert!(root.join("gpui-plugin-archives.lock").exists());
}

#[test]
#[ignore = "called in a private child process"]
fn chromium_private_store() {
    let root = env::current_dir().unwrap();
    assert_eq!(work_client::native_config_directory(), Some(root.clone()));
    assert!(root.read_dir().unwrap().next().is_none());
    let path = PathBuf::from(env::var_os("CHROMIUM_TAR").unwrap());
    let (archive, bytes) = Archive::read(&path, "0.1.59").unwrap();
    let capability = "desktop.chromium";
    let store =
        Store::install_with_inspector_grants(&archive, None, None, [capability.to_owned()].into())
            .unwrap()
            .commit_with_archive(&bytes)
            .unwrap();
    let record = &store.records()[0];
    assert_eq!(record.manifest.id, "rpi-browser");
    assert!(
        record
            .inspector_bundle()
            .unwrap()
            .unwrap()
            .html("agent")
            .is_some()
    );
    let check =
        |revision| Store::admit_inspector_call(revision, "rpi-browser", &record.sha256, capability);
    drop(check(store.revision).unwrap());
    let revoked = Store::revoke_inspector_grants(record).unwrap();
    assert!(check(store.revision).is_err());
    assert!(check(revoked.revision).is_err());
    assert!(
        Store::uninstall(&revoked.records()[0])
            .unwrap()
            .records()
            .is_empty()
    );
}
