//! Device-local JSON values. The archive admission supplies both the namespace
//! and the operation. Neither is accepted from the component's arguments.
use super::{Archive, InspectorAdmission, open_lock, write_settings};
use fs2::FileExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

const MAX_KEYS: usize = 2048;
const MAX_VALUE: usize = 15 * 1024;
const UNAVAILABLE: &str = "Plugin storage unavailable";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    key: String,
    value: Value,
}

impl InspectorAdmission {
    /// Blocking. Keep the registration read lease through the atomic write.
    pub fn storage(self, args: Value) -> Result<Value, String> {
        storage_at(&self.directory, &self.plugin, &self.capability, args)
    }
}

fn plain_directory(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(e)
            if e.kind() == ErrorKind::AlreadyExists
                && fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) =>
        {
            Ok(())
        }
        _ => Err(UNAVAILABLE.into()),
    }
}

fn storage_at(root: &Path, plugin: &str, action: &str, args: Value) -> Result<Value, String> {
    let (key, write) = match action {
        "desktop.storage.get" | "desktop.storage.delete" => {
            let Key { key } = serde_json::from_value(args).map_err(|_| "Expected key")?;
            (key, None)
        }
        "desktop.storage.set" => {
            let Set { key, value } =
                serde_json::from_value(args).map_err(|_| "Expected key and value")?;
            let bytes = serde_json::to_vec(&value).map_err(|_| "Expected a JSON value")?;
            if bytes.len() > MAX_VALUE {
                return Err("Plugin value exceeds 15 KiB".into());
            }
            (key, Some(bytes))
        }
        _ => return Err("Storage capability required".into()),
    };
    if key.is_empty() || key.len() > 128 || key.chars().any(char::is_control) {
        return Err("Expected a nonempty key up to 128 UTF-8 bytes without controls".into());
    }
    let parent = root.join("plugin-storage-v1");
    plain_directory(&parent)?;
    let dir = parent.join(Archive::digest(plugin.as_bytes()));
    plain_directory(&dir)?;
    let lock = open_lock(&dir.join("storage.lock")).map_err(|_| UNAVAILABLE)?;
    FileExt::lock_exclusive(&lock).map_err(|_| UNAVAILABLE)?;
    let path = dir.join(format!("{}.json", Archive::digest(key.as_bytes())));
    let exists = match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= MAX_VALUE as u64 => true,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        _ => return Err(UNAVAILABLE.into()),
    };
    if let Some(bytes) = write {
        if !exists
            && fs::read_dir(&dir)
                .map_err(|_| UNAVAILABLE)?
                .filter(|entry| {
                    entry
                        .as_ref()
                        .is_ok_and(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                })
                .take(MAX_KEYS)
                .count()
                == MAX_KEYS
        {
            return Err("Plugin storage key limit reached".into());
        }
        write_settings(&path, &bytes).map_err(|_| UNAVAILABLE)?;
        return Ok(json!({"stored":true}));
    }
    if action == "desktop.storage.delete" {
        if exists {
            fs::remove_file(path).map_err(|_| UNAVAILABLE)?;
        }
        return Ok(json!({"deleted":exists}));
    }
    let value: Value = if exists {
        let file = fs::File::open(path).map_err(|_| UNAVAILABLE)?;
        let mut data = Vec::new();
        file.take((MAX_VALUE + 1) as u64)
            .read_to_end(&mut data)
            .map_err(|_| UNAVAILABLE)?;
        if data.len() > MAX_VALUE {
            return Err(UNAVAILABLE.into());
        }
        serde_json::from_slice(&data).map_err(|_| UNAVAILABLE)?
    } else {
        Value::Null
    };
    Ok(json!({"found":exists, "value":value}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_reopen_and_never_cross_plugin_namespaces() {
        let tmp = tempfile::tempdir().unwrap();
        let run = |plugin, action, args| storage_at(tmp.path(), plugin, action, args);
        let key = json!({"key":"../history/1"});
        for (plugin, value) in [("one", json!({"entries":[1,2]})), ("two", Value::Null)] {
            run(
                plugin,
                "desktop.storage.set",
                json!({"key":"../history/1", "value":value}),
            )
            .unwrap();
        }
        assert_eq!(
            run("one", "desktop.storage.get", key.clone()).unwrap()["value"],
            json!({"entries":[1,2]})
        );
        assert_eq!(
            run("one", "desktop.storage.delete", key.clone()).unwrap(),
            json!({"deleted":true})
        );
        assert_eq!(
            run("one", "desktop.storage.get", key.clone()).unwrap()["found"],
            false
        );
        assert_eq!(
            run("two", "desktop.storage.get", key).unwrap(),
            json!({"found":true,"value":null})
        );
        assert!(
            run(
                "one",
                "desktop.storage.get",
                json!({"key":"x","plugin":"two"})
            )
            .is_err()
        );
        assert!(
            run(
                "one",
                "desktop.storage.set",
                json!({"key":"x","value":"x".repeat(MAX_VALUE)})
            )
            .is_err()
        );
        assert!(run("one", "desktop.queryUsage", json!({"key":"x"})).is_err());
    }
}
