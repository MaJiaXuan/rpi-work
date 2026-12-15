//! The registry lock covers the sharing check and the native operation.
//! No replacement authority comes from the incoming plugin manifest.
use super::{
    InstallMode, Pending, Record, Store, archive_path, check_previous, lock, retire_artifacts,
    settings_directory, write_settings,
};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use work_plugin_api::{
    Archive, ExtensionChange, ExtensionChanges, NativeKind, Source, canonical_plugin_id,
};

type Identities = BTreeMap<String, String>;

fn cached(directory: &Path, record: &Record, host_version: &str) -> Option<Identities> {
    if !record
        .manifest
        .resources
        .iter()
        .any(|r| matches!(r.source, Source::Prebuilt { .. }))
    {
        return None;
    }
    let path = archive_path(directory, &record.sha256).ok()?;
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let bytes = Archive::read_bytes(&path).ok()?;
    if Archive::digest(&bytes) != record.sha256 {
        return None;
    }
    let archive = Archive::parse(&bytes, host_version).ok()?;
    if archive.manifest().id != record.manifest.id
        || archive.manifest().version != record.manifest.version
    {
        return None;
    }
    Some(archive.extension_identities())
}

fn shared(store: &Store, id: &str, name: &str) -> bool {
    store.records.iter().any(|record| {
        let other = &record.manifest;
        canonical_plugin_id(&other.id) != id
            && (other
                .resources
                .iter()
                .any(|r| r.kind == NativeKind::Extension && r.name.eq_ignore_ascii_case(name))
                || other
                    .dependencies
                    .iter()
                    .any(|r| r.kind == NativeKind::Extension && r.name.eq_ignore_ascii_case(name)))
    })
}

// Uninstall retires the original TAR. Keep only the checked identities for a
// later reimport. Never fall back to this file while a registration exists.
fn retained_path(directory: &Path, id: &str) -> PathBuf {
    directory
        .join("gpui-plugin-retained")
        .join(Archive::digest(id.as_bytes()))
}
pub(super) fn forget_retained(directory: &Path, id: &str) {
    let _ = fs::remove_file(retained_path(directory, id));
}
fn retained(directory: &Path, id: &str) -> Option<Identities> {
    let path = retained_path(directory, id);
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(4097)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

impl Pending {
    #[must_use]
    pub fn extension_changes(&self, host_version: &str) -> ExtensionChanges {
        let Some(directory) = self.path.parent() else {
            return ExtensionChanges::new();
        };
        let Some(incoming) = self.store.records.iter().find(|r| r.sha256 == self.sha256) else {
            return ExtensionChanges::new();
        };
        let id = &self.plugin_id;
        let previous = match &self.prior {
            Some(record) => cached(directory, record, host_version),
            None => retained(directory, id),
        }
        .unwrap_or_default();
        incoming
            .manifest
            .resources
            .iter()
            .filter(|r| matches!(r.source, Source::Prebuilt { .. }))
            .filter_map(|r| {
                let change = if shared(&self.store, id, &r.name) {
                    ExtensionChange::Shared
                } else {
                    let key = previous.get(&r.name)?.clone();
                    if self.mode == InstallMode::LocalReinstall {
                        ExtensionChange::Reinstall(key)
                    } else {
                        ExtensionChange::Upgrade(key)
                    }
                };
                Some((r.name.clone(), change))
            })
            .collect()
    }
}

impl Store {
    pub fn uninstall_retaining_extensions(
        previous: &Record,
        host_version: &str,
    ) -> Result<Self, String> {
        Self::uninstall_reviewed(previous, host_version, |_| ()).map(|(store, ())| store)
    }

    /// Commit removal first. Cleanup failures must not conceal the changed registration.
    pub fn uninstall_reviewed<T>(
        previous: &Record,
        host_version: &str,
        cleanup: impl FnOnce(&BTreeMap<String, String>) -> T,
    ) -> Result<(Self, T), String> {
        let directory = settings_directory()?;
        let _lock = lock(&directory)?;
        let mut store = Self::load_at(&directory)?;
        let index = store
            .records
            .iter()
            .position(|r| r.manifest.id == previous.manifest.id)
            .ok_or("Plugin is no longer registered")?;
        let current = &store.records[index];
        check_previous(Some(current), Some(previous))?;
        let id = canonical_plugin_id(&current.manifest.id).to_owned();
        let mut extensions = cached(&directory, current, host_version).unwrap_or_default();
        extensions.retain(|name, _| !shared(&store, &id, name));
        if extensions.is_empty() {
            forget_retained(&directory, &id);
        } else {
            let path = retained_path(&directory, &id);
            fs::create_dir_all(path.parent().ok_or("Missing extension cache directory")?)
                .map_err(|e| e.to_string())?;
            write_settings(
                &path,
                &serde_json::to_vec(&extensions).map_err(|e| e.to_string())?,
            )?;
        }
        store.records.remove(index);
        store.bump_revision()?;
        store.save_at(&directory)?;
        retire_artifacts(&directory, &previous.sha256);
        let result = cleanup(&extensions);
        Ok((store, result))
    }
}

impl Store {
    /// Match an unmodified, locally staged extension before requesting native removal.
    #[must_use]
    pub fn matches_installed_extension(facts: &serde_json::Value, expected: &str) -> bool {
        use work_downloads::storage::{Directory, directory};
        let Some(root) = directory(Directory::Node)
            .and_then(|path| path.join("artifacts/work-plugins").canonicalize().ok())
        else {
            return false;
        };
        facts["ownership"] == "resource"
            && facts["installed"] == true
            && facts["observed"]["sha256"]
                .as_str()
                .is_some_and(work_plugin_api::is_digest)
            && facts["observed"]["sha256"] == facts["recordedDigest"]
            && work_plugin_api::matches_extension_source(facts, &root, expected)
    }
}
