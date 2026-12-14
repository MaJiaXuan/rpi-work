//! Only basenames, MIME types and the bounded byte snapshot cross into the page.
use std::{
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::Locale;

const LIMIT: u64 = 16 * 1024 * 1024;
const TOTAL: u64 = 32 * 1024 * 1024;
const MAX_FILES: usize = 8;

pub(super) fn check_count(count: usize, image: bool, locale: Locale) -> Result<(), String> {
    if count == 0 || count > MAX_FILES || (image && count != 1) {
        return Err(locale
            .text(
                "请选择 1 至 8 个文件，图片操作仅支持一张。",
                "Choose 1–8 files or a single image for image upload.",
            )
            .into());
    }
    Ok(())
}

fn sensitive(part: &str) -> bool {
    let name = part.to_ascii_lowercase();
    name.trim() != name
        || name.starts_with('.')
        || name.ends_with('.')
        || name.contains([':', '\\'])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || [
            "id_rsa",
            "id_dsa",
            "id_ed25519",
            "id_ecdsa",
            "credentials",
            "secret",
            "token",
            "private_key",
            "password",
            "kubeconfig",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || [
            ".env",
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            ".jks",
            ".keystore",
            ".kdbx",
            ".ppk",
            ".gpg",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

// Paths from the tool have already been resolved by the project path validator.
// A subsequent symlink substitution must not change what is read.
#[cfg(unix)]
fn open_file(path: &Path) -> Option<File> {
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    };
    let mut file = File::open("/").ok()?;
    let mut parts = path.strip_prefix("/").ok()?.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(part) = part else {
            return None;
        };
        let name = std::ffi::CString::new(part.as_bytes()).ok()?;
        let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: the directory and NUL-terminated component live through openat.
        let fd = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return None;
        }
        // SAFETY: openat returned a fresh owned descriptor.
        file = unsafe { File::from_raw_fd(fd) };
    }
    (file.metadata().ok()?.nlink() == 1).then_some(file)
}

#[cfg(windows)]
fn open_file(path: &Path) -> Option<File> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    #[repr(C)]
    struct FileStandardInfo {
        allocation: i64,
        size: i64,
        links: u32,
        delete_pending: u8,
        directory: u8,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            file: *mut c_void,
            name: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
        fn GetFileInformationByHandleEx(
            file: *mut c_void,
            class: i32,
            info: *mut c_void,
            len: u32,
        ) -> i32;
    }
    let file = File::options()
        .read(true)
        .custom_flags(0x0020_0000)
        .open(path)
        .ok()?; // FILE_FLAG_OPEN_REPARSE_POINT
    if file.metadata().ok()?.file_attributes() & 0x400 != 0 {
        return None;
    }
    let mut name = vec![0u16; 32768];
    let mut info = std::mem::MaybeUninit::<FileStandardInfo>::uninit();
    // SAFETY: both output buffers are sized as passed. FileStandardInfo is class 1.
    unsafe {
        let len = GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            0,
        ) as usize;
        if len == 0
            || len >= name.len()
            || PathBuf::from(OsString::from_wide(&name[..len])) != path
            || GetFileInformationByHandleEx(
                file.as_raw_handle(),
                1,
                info.as_mut_ptr().cast(),
                std::mem::size_of::<FileStandardInfo>() as u32,
            ) == 0
            || info.assume_init().links != 1
        {
            return None;
        }
    }
    Some(file)
}

fn mime(path: &Path, bytes: &[u8], image: bool) -> Option<&'static str> {
    if let Ok(format) = image::guess_format(bytes) {
        if matches!(
            format,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::Gif
                | image::ImageFormat::WebP
                | image::ImageFormat::Bmp
        ) {
            if image {
                image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
                    .into_dimensions()
                    .ok()?;
            }
            return Some(format.to_mime_type());
        }
    }
    if image {
        return None;
    }
    Some(
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "txt" | "log" => "text/plain",
            "md" => "text/markdown",
            "csv" => "text/csv",
            "html" | "htm" => "text/html",
            "json" => "application/json",
            "xml" => "application/xml",
            "pdf" => "application/pdf",
            "zip" => "application/zip",
            "gz" => "application/gzip",
            "doc" => "application/msword",
            "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "xls" => "application/vnd.ms-excel",
            "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "svg" => "image/svg+xml",
            "avif" => "image/avif",
            "heic" => "image/heic",
            "mp3" => "audio/mpeg",
            "wav" => "audio/wav",
            "m4a" => "audio/mp4",
            "mp4" => "video/mp4",
            "mov" => "video/quicktime",
            "webm" => "video/webm",
            _ => "application/octet-stream",
        },
    )
}

pub(super) fn prepare(
    paths: &mut [PathBuf],
    project: Option<&Path>,
    image: bool,
    locale: Locale,
) -> Result<Value, String> {
    check_count(paths.len(), image, locale)?;
    let invalid = locale.text(
        "请选择可读取的普通文件，禁止敏感路径、链接或重复文件。",
        "Choose readable regular files. Sensitive paths, links and duplicates are blocked.",
    );
    let limit = locale.text(
        "单个文件不能超过 16 MiB，总计不能超过 32 MiB。",
        "Each file must be at most 16 MiB, up to 32 MiB total.",
    );
    let project = project
        .map(Path::canonicalize)
        .transpose()
        .map_err(|_| invalid)?;
    let mut remaining = TOTAL;
    let mut files = Vec::new();
    for i in 0..paths.len() {
        let path = paths[i].canonicalize().map_err(|_| invalid)?;
        if let Some(root) = &project
            && (path != paths[i] || !path.starts_with(root))
        {
            return Err(invalid.into());
        }
        // The project itself may be under a hidden cache directory. Check the
        // resolved components inside the project, or the whole picker path.
        let checked = match &project {
            Some(root) => path.strip_prefix(root).map_err(|_| invalid)?,
            None => &path,
        };
        if paths[..i].contains(&path)
            || checked.components().any(|part| match part {
                Component::Normal(name) => name.to_str().is_none_or(sensitive),
                Component::ParentDir | Component::CurDir => true,
                _ => false,
            })
        {
            return Err(invalid.into());
        }
        let name = path.file_name().and_then(|s| s.to_str()).ok_or(invalid)?;
        let file = open_file(&path).ok_or(invalid)?;
        let meta = file.metadata().map_err(|_| invalid)?;
        if !meta.is_file() {
            return Err(invalid.into());
        }
        let max = remaining.min(LIMIT);
        if meta.len() > max {
            return Err(limit.into());
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(max + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid)?;
        if bytes.len() as u64 > max {
            return Err(limit.into());
        }
        remaining -= bytes.len() as u64;
        let kind = mime(&path, &bytes, image).ok_or(locale.text(
            "请选择 PNG、JPEG、GIF、WebP 或 BMP 图片。",
            "Choose a PNG, JPEG, GIF, WebP or BMP image.",
        ))?;
        files.push(json!({"name":name, "type":kind, "data":STANDARD.encode(bytes)}));
        paths[i] = path;
    }
    Ok(Value::Array(files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("upload-")
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        (dir, root)
    }

    #[test]
    fn browser_image_uses_file_content_and_never_sends_the_local_path() {
        let (_dir, root) = fixture();
        let path = root.join("图.png");
        let bytes = include_bytes!("../../../assets/branding/rpi-256.png");
        fs::write(&path, bytes).unwrap();
        let image = || prepare(&mut [path.clone()], Some(&root), true, Locale::ZhCn);
        assert_eq!(
            image().unwrap(),
            json!([{"name":"图.png", "type":"image/png", "data":STANDARD.encode(bytes)}])
        );
        fs::write(&path, b"not an image").unwrap();
        assert!(image().is_err());
        File::create(&path).unwrap().set_len(LIMIT + 1).unwrap();
        assert!(image().is_err());
        assert!(prepare(&mut [root.clone()], None, true, Locale::ZhCn).is_err());
    }

    #[test]
    fn batch_preserves_order_and_rejects_duplicates_and_oversized_selections() {
        let (_dir, root) = fixture();
        let a = root.join("z.csv");
        let b = root.join("a.pdf");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        let batch = |paths: &mut [PathBuf]| prepare(paths, Some(&root), false, Locale::ZhCn);
        assert_eq!(
            batch(&mut [a.clone(), b.clone()]).unwrap(),
            json!([
                {"name":"z.csv", "type":"text/csv", "data":"YQ=="},
                {"name":"a.pdf", "type":"application/pdf", "data":"Yg=="},
            ])
        );
        assert!(batch(&mut [a.clone(), a.clone()]).is_err());
        assert!(batch(&mut []).is_err());
        assert!(batch(&mut vec![a.clone(); MAX_FILES + 1]).is_err());
        assert!(check_count(2, true, Locale::ZhCn).is_err());
        File::create(&a).unwrap().set_len(LIMIT).unwrap();
        File::create(&b).unwrap().set_len(LIMIT).unwrap();
        let c = root.join("overflow.txt");
        fs::write(&c, b"c").unwrap();
        assert!(batch(&mut [a, b, c]).is_err());
    }

    #[test]
    fn rejects_sensitive_paths_escapes_and_substituted_links() {
        let (_dir, root) = fixture();
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        let blocked =
            |path: PathBuf| prepare(&mut [path], Some(&project), false, Locale::ZhCn).is_err();
        for name in [
            ".env.local",
            "Private.PEM",
            "credentials.json",
            "id_rsa",
            "key.p12",
            ".git/config",
            ".ssh/config",
        ] {
            let path = project.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"test").unwrap();
            assert!(blocked(path), "{name}");
        }
        let outside = root.join("outside.txt");
        fs::write(&outside, b"test").unwrap();
        assert!(blocked(outside.clone()));
        let alias = project.join("alias");
        fs::hard_link(&outside, &alias).unwrap();
        assert!(blocked(alias.clone()));
        fs::remove_file(&alias).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            assert!(blocked(alias.join("outside.txt")));
            assert!(open_file(&alias.join("outside.txt")).is_none());
        }
    }
}
