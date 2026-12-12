//! Persistent registry of user-named browser accounts.

use sha2::{Digest, Sha256};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Profile {
    Personal,
    Work,
    Named(uuid::Uuid),
}

impl Profile {
    pub(super) fn id(self) -> String {
        match self {
            Self::Personal => "default".into(),
            Self::Work => "work".into(),
            Self::Named(id) => id.to_string(),
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn store_uuid(self) -> Option<String> {
        match self {
            Self::Personal => None,
            Self::Work => Some("8470D145-6BD3-46A3-809D-5B60AA95B603".into()),
            Self::Named(_) => Some(self.id()),
        }
    }

    pub(super) fn check(self) -> Result<(), &'static str> {
        if self == Self::Personal {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        {
            super::mac::check_work_profile()
        }
        #[cfg(not(target_os = "macos"))]
        {
            super::system::check_work_profile()
        }
    }
}

fn registry_directory() -> Result<PathBuf, String> {
    work_client::native_config_directory()
        .filter(|root| root.is_absolute())
        .map(|root| root.join("browser-profiles"))
        .ok_or_else(|| "Browser profile registry is unavailable".into())
}

fn validate_name(input: &str) -> Result<&str, String> {
    if input.chars().any(char::is_control) {
        return Err("Browser profile names cannot contain control characters".into());
    }
    let name = input.trim();
    if name.is_empty() || name.chars().count() > 128 {
        return Err("Browser profile names must contain 1 to 128 characters".into());
    }
    if ["default", "personal", "work", "个人", "工作"]
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
    {
        return Err("This browser profile name is reserved".into());
    }
    Ok(name)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Record {
    id: uuid::Uuid,
    name: String,
}

fn record_path(directory: &Path, name: &str) -> PathBuf {
    // Concurrent creates of the same name publish to the same record. The data-store
    // ID inside is independent of the name, even across separate WorkrPi installs.
    directory.join(format!("{:x}.json", Sha256::digest(name.as_bytes())))
}

fn read_record(path: &Path) -> Result<(Profile, String), String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let record: Record = serde_json::from_reader(file).map_err(|e| e.to_string())?;
    let name = validate_name(&record.name)?;
    if record.name != name
        || record.id.get_version_num() != 4
        || record.id == uuid::uuid!("8470d145-6bd3-46a3-809d-5b60aa95b603")
        || path.file_name() != record_path(Path::new(""), name).file_name()
    {
        return Err("Invalid browser profile record".into());
    }
    Ok((Profile::Named(record.id), record.name))
}

pub(super) fn list() -> Result<Vec<(Profile, String)>, String> {
    list_in(&registry_directory()?)
}

fn list_in(directory: &Path) -> Result<Vec<(Profile, String)>, String> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut profiles = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            profiles.push(read_record(&path)?);
        }
    }
    profiles.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(profiles)
}

pub(super) fn create(name: &str) -> Result<(Profile, String), String> {
    create_in(&registry_directory()?, name)
}

fn create_in(directory: &Path, input: &str) -> Result<(Profile, String), String> {
    let name = validate_name(input)?;
    let record = Record {
        id: uuid::Uuid::new_v4(),
        name: name.to_owned(),
    };
    let path = record_path(directory, name);
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut temp, &record).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    match temp.persist_noclobber(&path) {
        Ok(_) => Ok((Profile::Named(record.id), record.name)),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
            let existing = read_record(&path)?;
            if existing.1 != name {
                return Err("Browser profile identifier collision".into());
            }
            Ok(existing)
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_reload_with_stable_ids_and_sort_by_display_name() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("registry");
        assert!(list_in(&directory).unwrap().is_empty());
        let chinese = create_in(&directory, "  客户 / 北京  ").unwrap();
        let alpha = create_in(&directory, "A B").unwrap();
        assert_eq!(chinese.1, "客户 / 北京");
        assert_eq!(create_in(&directory, "客户 / 北京").unwrap(), chinese);
        assert_eq!(list_in(&directory).unwrap(), vec![alpha, chinese.clone()]);
        let id = chinese.0.id();
        assert_ne!(
            create_in(&root.path().join("other"), &chinese.1).unwrap().0,
            chinese.0
        );
        assert_eq!(chinese.0.store_uuid(), Some(id));
        assert_eq!(Profile::Personal.id(), "default");
        assert_eq!(Profile::Personal.store_uuid(), None);
        assert_eq!(Profile::Work.id(), "work");
        assert_eq!(
            Profile::Work.store_uuid().as_deref(),
            Some("8470D145-6BD3-46A3-809D-5B60AA95B603")
        );
    }

    #[test]
    fn rejects_invalid_names_and_preserves_conflicting_records() {
        let root = tempfile::tempdir().unwrap();
        for name in [" ", " x\t", "x\0y", "DEFAULT", " Work ", &"界".repeat(129)] {
            assert!(create_in(root.path(), name).is_err());
        }
        assert!(list_in(root.path()).unwrap().is_empty());
        let path = record_path(root.path(), "A");
        fs::write(&path, br#""B""#).unwrap();
        assert!(create_in(root.path(), "A").is_err());
        assert_eq!(fs::read(&path).unwrap(), br#""B""#);
    }

    #[test]
    fn concurrent_duplicate_and_distinct_creates_preserve_all_accounts() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path();
        let barrier = std::sync::Barrier::new(12);
        std::thread::scope(|scope| {
            for i in 0..12 {
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    create_in(directory, "Shared").unwrap();
                    create_in(directory, &format!("Account {i}")).unwrap();
                });
            }
        });
        let profiles = list_in(directory).unwrap();
        assert_eq!(profiles.len(), 13);
        assert_eq!(
            profiles.iter().filter(|(_, name)| name == "Shared").count(),
            1
        );
    }
}
