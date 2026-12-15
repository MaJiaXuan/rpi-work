//! Pin selected files before confirmation. Chromium gets a private, bounded copy, never a source path.
use super::batch;
use std::{
    fs::{File, OpenOptions},
    io::{Read, copy},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};
use tempfile::TempDir;

const ONE: u64 = 16 * 1024 * 1024;
const MAX: u64 = 2 * ONE;
const INVALID: &str = "请选择 1–8 个普通文件，单个 16 MiB，合计 32 MiB 以内。";
const CHANGED: &str = "附件已变更或无法读取，请重新选择。";

pub(super) struct Selection(Vec<(String, File, std::fs::Metadata)>);
impl Selection {
    pub(super) fn open(paths: Vec<PathBuf>) -> Result<Self, String> {
        if !(1..=8).contains(&paths.len()) {
            return Err(INVALID.into());
        }
        Self::collect(paths, MAX, INVALID, false, None)
    }
    pub(super) fn batch(mut paths: Vec<PathBuf>, directory: bool) -> Result<Self, String> {
        const BAD: &str = "请选择 1–40 个普通文件，单个不超过 16 MiB，合计不超过 128 MiB。批次不接受隐藏文件、链接或重复文件。";
        let mut parent = None;
        if directory {
            let [root] = paths.as_slice() else {
                return Err(BAD.into());
            };
            if !root.symlink_metadata().map_err(|_| BAD)?.is_dir() {
                return Err(BAD.into());
            }
            let handle = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
                .open(root)
                .map_err(|_| BAD)?;
            parent = Some(handle);
            let entries = root.read_dir().map_err(|_| BAD)?;
            let mut picked = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|_| BAD)?;
                if entry.file_name().to_string_lossy().starts_with('.')
                    || !entry.file_type().map_err(|_| BAD)?.is_file()
                {
                    continue;
                }
                let path = entry.path();
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if matches!(
                    ext.as_str(),
                    "pdf"
                        | "xlsx"
                        | "xls"
                        | "docx"
                        | "doc"
                        | "pptx"
                        | "csv"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "webp"
                        | "gif"
                        | "mp4"
                        | "mov"
                        | "webm"
                ) {
                    picked.push(path);
                    if picked.len() > batch::LIMIT {
                        return Err(BAD.into());
                    }
                }
            }
            picked.sort();
            paths = picked;
        }
        if !(1..=batch::LIMIT).contains(&paths.len()) {
            return Err(BAD.into());
        }
        Self::collect(paths, batch::TOTAL, BAD, true, parent.as_ref())
    }
    fn collect(
        paths: Vec<PathBuf>,
        max: u64,
        invalid: &str,
        strict: bool,
        parent: Option<&File>,
    ) -> Result<Self, String> {
        let mut seen = std::collections::HashSet::new();
        let mut files = vec![];
        let mut total = 0;
        for path in paths {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.chars().any(char::is_control))
                .ok_or(invalid)?
                .to_owned();
            let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
            let file = if let Some(parent) = parent {
                use std::os::fd::{AsRawFd, FromRawFd};
                let leaf = std::ffi::CString::new(name.as_bytes()).map_err(|_| invalid)?;
                // SAFETY: `leaf` is a single file name. Both the pinned directory
                // descriptor and C string stay alive until openat returns.
                let fd = unsafe {
                    libc::openat(
                        parent.as_raw_fd(),
                        leaf.as_ptr(),
                        flags | libc::O_RDONLY | libc::O_CLOEXEC,
                    )
                };
                if fd < 0 {
                    return Err(invalid.into());
                }
                // SAFETY: success transfers a new descriptor to this File only.
                unsafe { File::from_raw_fd(fd) }
            } else {
                OpenOptions::new()
                    .read(true)
                    .custom_flags(flags)
                    .open(path)
                    .map_err(|_| invalid)?
            };
            let m = file.metadata().map_err(|_| invalid)?;
            if strict
                && (name.starts_with('.')
                    || m.nlink() != 1
                    || !seen.insert((m.dev(), m.ino()))
                    || name
                        .chars()
                        .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
            {
                return Err(invalid.into());
            }
            if !m.is_file() || m.len() > ONE || total + m.len() > max {
                return Err(invalid.into());
            }
            total += m.len();
            files.push((name, file, m));
        }
        Ok(Self(files))
    }
    pub(super) fn remove(&mut self, index: usize) -> bool {
        if index < self.0.len() {
            self.0.remove(index);
        }
        self.0.is_empty()
    }
    pub(super) fn manifest(&self) -> impl Iterator<Item = (&str, u64)> {
        self.0.iter().map(|(name, _, m)| (name.as_str(), m.len()))
    }
    pub(super) fn summary(&self) -> String {
        self.0
            .iter()
            .map(|(name, _, m)| format!("\n{name} · {} 字节", m.len()))
            .collect()
    }
    pub(super) fn stage(self) -> Result<(TempDir, Vec<PathBuf>), String> {
        let dir = tempfile::Builder::new()
            .prefix("workrpi-attachments-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .map_err(|_| CHANGED)?;
        let mut paths = vec![];
        for (i, (name, mut file, m)) in self.0.into_iter().enumerate() {
            let parent = dir.path().join(i.to_string());
            std::fs::create_dir(&parent).map_err(|_| CHANGED)?;
            let path = parent.join(name);
            let mut out = File::create_new(&path).map_err(|_| CHANGED)?;
            let len = copy(&mut (&mut file).take(m.len() + 1), &mut out).map_err(|_| CHANGED)?;
            let after = file.metadata().map_err(|_| CHANGED)?;
            if len != m.len() || (m.ctime(), m.ctime_nsec()) != (after.ctime(), after.ctime_nsec())
            {
                return Err(CHANGED.into());
            }
            paths.push(path);
        }
        Ok((dir, paths))
    }
}

#[test]
fn chromium_refuses_replaced_attachments() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file.txt");
    std::fs::write(&path, b"old").unwrap();
    let files = Selection::open(vec![path.clone()]).unwrap();
    std::fs::write(&path, b"replacement").unwrap();
    assert!(files.stage().is_err());
    let alias = root.path().join("link");
    std::os::unix::fs::symlink(path, &alias).unwrap();
    assert!(Selection::open(vec![alias]).is_err());
}

#[test]
fn chromium_batch_folder_is_flat_ordered_and_frozen() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for file in ["c.PDF", "a.xlsx", ".hidden.pdf", "unrelated.pem"] {
        std::fs::write(root.join(file), b"ok").unwrap();
    }
    std::os::unix::fs::symlink(root.join("c.PDF"), root.join("link.pdf")).unwrap();
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/hidden.pdf"), b"skip").unwrap();
    let selection = Selection::batch(vec![root.to_owned()], true).unwrap();
    std::fs::write(root.join("later.pdf"), b"later").unwrap();
    assert_eq!(
        selection.manifest().collect::<Vec<_>>(),
        [("a.xlsx", 2), ("c.PDF", 2)]
    );
    assert!(Selection::batch(vec![root.join("a.xlsx"); 2], false).is_err());
    assert!(Selection::batch(vec![root.join("link.pdf")], false).is_err());
    let (staged, paths) = selection.stage().unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().all(|p| p.starts_with(staged.path())));
}
