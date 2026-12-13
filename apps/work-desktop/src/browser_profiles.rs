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
    if name.eq_ignore_ascii_case("default") {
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
    if !fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("Invalid browser profile record".into());
    }
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let record: Record = serde_json::from_reader(file).map_err(|e| e.to_string())?;
    let name = validate_name(&record.name)?;
    if record.name != name
        || record.id.get_version_num() != 4
        || record.id.get_variant() != uuid::Variant::RFC4122
        || record.id == uuid::uuid!("8470d145-6bd3-46a3-809d-5b60aa95b603")
        || path.file_name() != record_path(Path::new(""), name).file_name()
    {
        return Err("Invalid browser profile record".into());
    }
    Ok((Profile::Named(record.id), record.name))
}

// Older versions did not register the Work store as a named account. Its
// store lease leaves a file behind even after the last tab closes.
pub(super) fn has_legacy_work_store() -> bool {
    registry_directory().is_ok_and(|directory| directory.join("work.lock").is_file())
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

pub(super) const BUSY: &str = "Close this profile in all windows and retry after the browser exits";

// A separate file lets Windows read the JSON while deletion holds an exclusive lock.
// Keep the lock through native completion, even if the requesting window disappears.
fn lock_store(directory: &Path, profile: Profile, exclusive: bool) -> Result<fs::File, String> {
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let id = profile.id();
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(format!("{id}.lock")))
        .map_err(|e| e.to_string())?;
    if exclusive {
        lock.try_lock()
    } else {
        lock.try_lock_shared()
    }
    .map_err(|_| BUSY)?;
    Ok(lock)
}

fn registered_name(directory: &Path, id: uuid::Uuid) -> Result<String, String> {
    let mut matches = list_in(directory)?
        .into_iter()
        .filter(|(profile, _)| *profile == Profile::Named(id));
    match (matches.next(), matches.next()) {
        (Some((_, name)), None) => Ok(name),
        _ => Err("Missing or ambiguous browser profile".into()),
    }
}

pub(super) fn acquire_store(profile: Profile) -> Result<fs::File, String> {
    let directory = registry_directory()?;
    let lock = lock_store(&directory, profile, false)?;
    if let Profile::Named(id) = profile {
        // A stale tab must never recreate a store after its record has disappeared.
        registered_name(&directory, id)?;
    }
    Ok(lock)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Clear,
    Delete,
}

struct Cleanup {
    directory: PathBuf,
    profile: Profile,
    delete_name: Option<String>,
    _lock: fs::File,
}

impl Cleanup {
    fn begin(
        directory: PathBuf,
        profile: Profile,
        name: &str,
        operation: Operation,
    ) -> Result<Self, String> {
        if operation == Operation::Delete && !matches!(profile, Profile::Named(_)) {
            return Err("Built-in browser profiles cannot be removed".into());
        }
        #[cfg(not(target_os = "macos"))]
        super::system::release_profile(profile)?;
        let lock = lock_store(&directory, profile, true)?;
        if let Profile::Named(id) = profile
            && registered_name(&directory, id)? != name
        {
            return Err("Browser profile changed. Refresh and retry".into());
        }
        Ok(Self {
            directory,
            profile,
            delete_name: (operation == Operation::Delete).then(|| name.to_owned()),
            _lock: lock,
        })
    }

    fn finish(self) -> Result<(), String> {
        let Some(name) = self.delete_name else {
            return Ok(());
        };
        let path = record_path(&self.directory, &name);
        if read_record(&path)? != (self.profile, name) {
            return Err("Browser profile changed. Refresh and retry".into());
        }
        // Only permanent deletion removes the registry record. Clearing preserves the ID.
        fs::remove_file(path).map_err(|e| e.to_string())?;
        drop(self._lock);
        let _ = fs::remove_file(self.directory.join(format!("{}.lock", self.profile.id())));
        Ok(())
    }
}

/// Start on GPUI's main thread after closing the profile's tabs.
pub(super) async fn clean(
    profile: Profile,
    name: &str,
    operation: Operation,
) -> Result<(), String> {
    profile.check()?;
    #[cfg(not(target_os = "macos"))]
    super::system::check_work_profile()?;
    let cleanup = Cleanup::begin(registry_directory()?, profile, name, operation)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    #[cfg(target_os = "macos")]
    mac::clean_store(cleanup, tx)?;
    #[cfg(not(target_os = "macos"))]
    std::thread::Builder::new()
        .spawn(move || {
            let result = super::system::remove_store(profile).and_then(|()| cleanup.finish());
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
    rx.await
        .map_err(|_| "Browser profile cleanup interrupted. Please retry")?
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{BUSY, Cleanup};
    use std::ffi::{CString, c_char, c_void};
    use tokio::sync::oneshot::Sender;

    type Completion = Sender<Result<(), String>>;
    unsafe extern "C" {
        fn work_browser_clean_profile(
            uuid: *const c_char,
            delete: bool,
            context: *mut c_void,
            done: unsafe extern "C" fn(*mut c_void, bool),
        );
    }

    unsafe extern "C" fn completed(context: *mut c_void, success: bool) {
        // SAFETY: WebKit completes exactly once, including native validation errors.
        let (cleanup, tx) = *unsafe { Box::from_raw(context.cast::<(Cleanup, Completion)>()) };
        let result = if success {
            cleanup.finish()
        } else {
            Err(BUSY.into())
        };
        let _ = tx.send(result);
    }

    pub(super) fn clean_store(cleanup: Cleanup, tx: Completion) -> Result<(), String> {
        let uuid = cleanup
            .profile
            .store_uuid()
            .map(CString::new)
            .transpose()
            .map_err(|e| e.to_string())?;
        let delete = cleanup.delete_name.is_some();
        let context = Box::into_raw(Box::new((cleanup, tx)));
        // SAFETY: Native code copies the UUID synchronously and owns context until completed.
        // Only the personal profile uses a null UUID.
        unsafe {
            work_browser_clean_profile(
                uuid.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                delete,
                context.cast(),
                completed,
            )
        };
        Ok(())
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
    fn former_preset_names_are_independent_accounts_created_on_demand() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        assert!(list_in(dir).unwrap().is_empty());
        for input in ["个人", "工作", "Personal", " Work "] {
            let (profile, name) = create_in(dir, input).unwrap();
            assert!(matches!(profile, Profile::Named(_)));
            assert_eq!(name, input.trim());
            assert_eq!(create_in(dir, &name).unwrap().0, profile);
            assert_ne!(profile.store_uuid(), Profile::Work.store_uuid());
            assert_ne!(profile.store_uuid(), Profile::Personal.store_uuid());
            let cleanup = Cleanup::begin(dir.into(), profile, &name, Operation::Delete).unwrap();
            cleanup.finish().unwrap();
            assert!(list_in(dir).unwrap().is_empty());
        }
    }

    #[test]
    fn rejects_invalid_names_and_preserves_conflicting_records() {
        let root = tempfile::tempdir().unwrap();
        for name in [" ", " x\t", "x\0y", "DEFAULT", &"界".repeat(129)] {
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

    #[test]
    fn clearing_preserves_every_profile_and_requires_exclusive_access() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let named = create_in(dir, "客户").unwrap();
        for (profile, name) in [
            (Profile::Personal, "个人"),
            (Profile::Work, "工作"),
            (named.0, "客户"),
        ] {
            let begin = || Cleanup::begin(dir.into(), profile, name, Operation::Clear);
            let live = lock_store(dir, profile, false).unwrap();
            assert!(begin().is_err());
            drop(live);
            let cleanup = begin().unwrap();
            assert!(lock_store(dir, profile, false).is_err());
            cleanup.finish().unwrap();
            assert!(lock_store(dir, profile, false).is_ok());
        }
        assert_eq!(list_in(dir).unwrap(), [named]);
    }

    #[test]
    fn removal_guards_live_stores_and_recreated_names() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let (profile, name) = create_in(dir, "临时账号").unwrap();
        let sibling = create_in(dir, "保留账号").unwrap();
        let begin = || Cleanup::begin(dir.to_owned(), profile, &name, Operation::Delete);
        for builtin in [Profile::Personal, Profile::Work] {
            assert!(Cleanup::begin(dir.to_owned(), builtin, &name, Operation::Delete).is_err());
        }
        assert!(Cleanup::begin(dir.to_owned(), profile, &sibling.1, Operation::Delete).is_err());
        let live = lock_store(dir, profile, false).unwrap();
        assert!(begin().is_err());
        drop(live);
        let removal = begin().unwrap();
        assert!(lock_store(dir, profile, false).is_err());
        drop(removal); // a failed native deletion leaves the registry intact
        assert_eq!(create_in(dir, &name).unwrap().0, profile);
        begin().unwrap().finish().unwrap();
        assert_eq!(list_in(dir).unwrap(), [sibling]);
        let replacement = create_in(dir, &name).unwrap();
        assert_ne!(replacement.0, profile);
        assert!(begin().is_err());
        assert_eq!(create_in(dir, &name).unwrap(), replacement);
    }
}
