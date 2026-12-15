//! Files are staged off the UI thread. Only publish after the final page check.
use std::{
    fs::File,
    io::{self, Write},
    path::Path,
};
use uuid::Uuid;

pub(super) use platform::Staged;

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{
        ffi::CString,
        fs::OpenOptions,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::{MetadataExt, OpenOptionsExt},
        },
        path::PathBuf,
    };

    pub(crate) struct Staged {
        dir: File,
        path: PathBuf,
        part: CString,
        file: File,
    }

    impl Staged {
        pub(crate) fn write(root: &Path, bytes: &[u8]) -> io::Result<Self> {
            let flags = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let project = OpenOptions::new()
                .read(true)
                .custom_flags(flags)
                .open(root)?;
            let name = c"downloads";
            // SAFETY: directory handles stay live for each call and all names
            // are fixed or locally generated, NUL-terminated single components.
            if unsafe { libc::mkdirat(project.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
            }
            // Pin the real directory even if the path is subsequently replaced.
            let fd =
                unsafe { libc::openat(project.as_raw_fd(), name.as_ptr(), flags | libc::O_RDONLY) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: openat returned a new descriptor owned solely by this File.
            let dir = unsafe { File::from_raw_fd(fd) };
            let part = CString::new(format!(".{}.part", Uuid::new_v4()))?;
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    part.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_int,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut stage = Self {
                dir,
                path: root.join("downloads"),
                part,
                // SAFETY: ownership of the newly created file transfers exactly once.
                file: unsafe { File::from_raw_fd(fd) },
            };
            stage.file.write_all(bytes)?;
            stage.file.sync_all()?;
            Ok(stage)
        }

        pub(crate) fn publish(self, id: Uuid) -> io::Result<()> {
            let current = self.path.symlink_metadata()?;
            let pinned = self.dir.metadata()?;
            if !current.is_dir() || (current.dev(), current.ino()) != (pinned.dev(), pinned.ino()) {
                return Err(io::Error::other("Download directory changed"));
            }
            let name = CString::new(format!("{id}.bin"))?;
            let dir = self.dir.as_raw_fd();
            let original = self.file.metadata()?;
            if original.nlink() != 1 {
                return Err(io::Error::other("Staged download changed"));
            }
            // SAFETY: both names and the directory descriptor remain valid.
            // linkat never replaces an existing destination, including a symlink.
            if unsafe { libc::linkat(dir, self.part.as_ptr(), dir, name.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // Check the published name against the still-open file, without
            // following a symlink swapped in during the final page check.
            if !self
                .path
                .join(format!("{id}.bin"))
                .symlink_metadata()
                .is_ok_and(|meta| (meta.dev(), meta.ino()) == (original.dev(), original.ino()))
            {
                // SAFETY: unlink only the generated name in the pinned directory.
                unsafe {
                    libc::unlinkat(dir, name.as_ptr(), 0);
                }
                return Err(io::Error::other("Staged download changed"));
            }
            Ok(())
        }
    }

    impl Drop for Staged {
        fn drop(&mut self) {
            // SAFETY: the descriptor is still owned by self, and part is a CString.
            unsafe {
                libc::unlinkat(self.dir.as_raw_fd(), self.part.as_ptr(), 0);
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{
        fs,
        os::windows::fs::{MetadataExt, OpenOptionsExt},
    };
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    // Deny rename/delete sharing until publication or cleanup. Reject junctions
    // as well as symlinks by inspecting the opened reparse point itself.
    fn pin(path: &Path) -> io::Result<File> {
        let dir = fs::OpenOptions::new()
            .read(true)
            // Renaming a child requires write sharing on its parent. Keep
            // FILE_SHARE_DELETE off so the pinned directories cannot move.
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags(0x0200_0000 | 0x0020_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
            .open(path)?;
        let metadata = dir.metadata()?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Expected a plain download directory"));
        }
        Ok(dir)
    }

    pub(crate) struct Staged {
        part: tempfile::NamedTempFile,
        _dir: File,
        _project: File,
    }

    impl Staged {
        pub(crate) fn write(root: &Path, bytes: &[u8]) -> io::Result<Self> {
            let project = pin(root)?;
            let path = root.join("downloads");
            if let Err(error) = fs::create_dir(&path)
                && error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(error);
            }
            let dir = pin(&path)?;
            let mut part = tempfile::NamedTempFile::new_in(path)?;
            part.write_all(bytes)?;
            part.as_file().sync_all()?;
            Ok(Self {
                part,
                _dir: dir,
                _project: project,
            })
        }

        pub(crate) fn publish(self, id: Uuid) -> io::Result<()> {
            let path = self.part.path().with_file_name(format!("{id}.bin"));
            self.part.persist_noclobber(path).map_err(|e| e.error)?;
            Ok(())
        }
    }
}
