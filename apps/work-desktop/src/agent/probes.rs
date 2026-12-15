//! extcore invokes the desktop launcher separately for each native history page.
//! Cache only the two read-only probes in the node's private launcher directory.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
};

fn identity(runtime: &Path) -> Option<String> {
    let path = runtime.canonicalize().ok()?;
    let meta = path.metadata().ok()?;
    let mut hash = Sha256::new();
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update(meta.len().to_le_bytes());
    hash.update(format!(
        "{:?}:{:?}",
        meta.modified().ok()?,
        meta.created().ok()
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        hash.update(meta.dev().to_le_bytes());
        hash.update(meta.ino().to_le_bytes());
        hash.update(meta.ctime().to_le_bytes());
        hash.update(meta.ctime_nsec().to_le_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
        };
        // NTFS can reuse the creation time of a replaced file. Size and
        // timestamps alone cannot distinguish two rapid, same-size installs.
        let file = fs::File::open(&path).ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `file` owns the handle and `info` is writable for the call.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
        hash.update(info.dwVolumeSerialNumber.to_le_bytes());
        hash.update(info.nFileIndexHigh.to_le_bytes());
        hash.update(info.nFileIndexLow.to_le_bytes());
    }
    Some(format!("{:x}", hash.finalize()))
}

fn version(bytes: &[u8]) -> Option<String> {
    let profile: Value = serde_json::from_slice(bytes).ok()?;
    let version = profile["host"]["version"].as_str()?;
    (profile["type"] == "resource_capabilities"
        && profile["version"] == 1
        && profile["loadedFacts"] == false
        && !version.is_empty()
        && version.len() <= 128)
        .then(|| version.to_owned())
}

fn read(path: &Path, max: usize) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= max).then_some(bytes)
}

fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    temp.write_all(bytes)?;
    temp.persist(path)?;
    Ok(())
}

pub(super) fn forward(
    command: &mut Command,
    args: &[OsString],
    extension: &Path,
) -> Option<Result<i32, String>> {
    let [arg] = args else { return None };
    let (name, limit) = match arg.to_str()? {
        "--help" => ("help", 64 * 1024),
        "--resource-capabilities" => ("capabilities", 16 * 1024),
        _ => return None,
    };
    let root = extension.parent()?;
    if !root.is_absolute() || !extension.is_file() {
        return None;
    }
    let runtime = Path::new(command.get_program()).to_owned();
    let stamp = identity(&runtime)?;
    let marker = root.join(format!("native-{stamp}.version"));
    let pending = root.join(format!("native-{stamp}.pending"));
    let cache_path = |version: &[u8], probe: &str| {
        root.join(format!(
            "native-{stamp}-{:x}.{probe}",
            Sha256::digest(version)
        ))
    };
    if let Some(version) = read(&marker, 128)
        && let Some(bytes) = read(&cache_path(&version, name), limit)
    {
        return Some(
            io::stdout()
                .write_all(&bytes)
                .map(|()| 0)
                .map_err(|e| e.to_string()),
        );
    }
    Some(
        (|| -> io::Result<i32> {
            let mut child = command.stdout(Stdio::piped()).spawn()?;
            let mut bytes = Vec::new();
            let result = child
                .stdout
                .take()
                .ok_or(io::ErrorKind::BrokenPipe)?
                .take(limit as u64 + 1)
                .read_to_end(&mut bytes);
            if result.is_err() || bytes.len() > limit {
                let _ = child.kill();
            }
            let status = child.wait()?;
            result?;
            io::stdout().write_all(&bytes)?;
            if status.success()
                && bytes.len() <= limit
                && identity(&runtime).as_ref() == Some(&stamp)
            {
                if name == "help" {
                    if bytes
                        .split(u8::is_ascii_whitespace)
                        .any(|flag| flag == b"--resource-capabilities")
                    {
                        let _ = save(&pending, &bytes);
                    }
                } else if let Some(version) = version(&bytes) {
                    let v = version.as_bytes();
                    if let Some(help) = read(&pending, 64 * 1024)
                        && save(&cache_path(v, "help"), &help).is_ok()
                        && save(&cache_path(v, name), &bytes).is_ok()
                    {
                        let _ = save(&marker, v);
                    }
                }
            }
            Ok(status.code().unwrap_or(1))
        })()
        .map_err(|e| e.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_replacement_and_invalid_profiles_do_not_reuse_negotiation() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("rpi");
        fs::write(&runtime, b"old").unwrap();
        let old = identity(&runtime).unwrap();
        fs::rename(&runtime, dir.path().join("previous")).unwrap();
        fs::write(&runtime, b"new").unwrap();
        assert_ne!(old, identity(&runtime).unwrap());
        assert!(version(br#"{"version":1}"#).is_none());
        assert_eq!(version(br#"{"version":1,"type":"resource_capabilities","loadedFacts":false,"host":{"version":"1.2.3"}}"#).as_deref(), Some("1.2.3"));
    }
}
