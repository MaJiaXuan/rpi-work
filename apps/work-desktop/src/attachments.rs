//! Native clipboard, file-picker and file-drop attachments.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{
    ClipboardEntry, Context, Div, ExternalPaths, ImageFormat, PathPromptOptions, Window, div,
    prelude::*, px,
};
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageReader, RgbaImage,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    metadata::Orientation,
};
use rpi_extcore::prompt::{self, PromptBlock, PromptContent};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    DraftKey, Shell,
    file_format::FileFormat,
    message_attachments::{self, ImageSwatch},
};
use crate::icons::icon;

const LEGACY_ATTACHMENTS: &str = "rpi-attachments";
const ATTACHMENTS: &str = "attachments";

pub(super) fn attachment_work_dir() -> Option<PathBuf> {
    work_client::native_config_directory().filter(|path| path.is_absolute())
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AttachmentDirectory {
    work: PathBuf,
    scope: PathBuf,
}

impl AttachmentDirectory {
    pub(super) fn for_session(work: PathBuf, project: &str, session: &str) -> Self {
        // IDs may contain separators or names that are reserved on Windows.
        let component = |id: &str| format!("{:x}", Sha256::digest(id.as_bytes()));
        let scope = Path::new(ATTACHMENTS)
            .join(component(project))
            .join(component(session));
        Self { work, scope }
    }
}

const MAX_PROJECT_FILE: usize = 24 * 1024 * 1024;
pub(crate) const MAX_PROJECT_TOTAL: usize = 48 * 1024 * 1024;
const PROMPT_IMAGE_SIDE: u32 = 2000;
const MAX_SOURCE_PIXELS: u64 = 32 * 1024 * 1024;

enum AttachmentSource {
    Paths(Vec<PathBuf>),
    EncodedScreenshot(ImageFormat, Vec<u8>),
    RawScreenshot(arboard::ImageData<'static>),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct FileOrigin {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
}

impl FileOrigin {
    pub(super) fn unchanged(&self) -> bool {
        self.path.is_absolute()
            && self.modified.is_some()
            && self.path.metadata().is_ok_and(|info| {
                info.is_file() && info.len() == self.size && info.modified().ok() == self.modified
            })
    }
}

#[derive(Clone)]
pub(crate) struct Attachment {
    pub(super) origin: Option<FileOrigin>,
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) block: Arc<PromptBlock>,
    pub(super) project_file: Option<Arc<[u8]>>,
}

impl Attachment {
    pub(crate) fn inline(name: String, block: PromptBlock) -> Self {
        Self {
            id: 0,
            name,
            block: Arc::new(block),
            project_file: None,
            origin: None,
        }
    }

    pub(crate) fn project_bytes(&self) -> usize {
        self.project_file.as_ref().map_or(0, |bytes| bytes.len())
    }

    pub(super) fn raster_project_bytes(&self) -> Option<&Arc<[u8]>> {
        self.project_file
            .as_ref()
            .filter(|_| message_attachments::is_raster_filename(&self.name))
    }

    fn raster_project_path(&self) -> Option<&str> {
        let PromptBlock::Text { text } = self.block.as_ref() else {
            return None;
        };
        let (name, path) = project_attachment(text)?;
        message_attachments::is_raster_filename(name).then_some(path)
    }
}

pub(crate) fn content_blocks(
    message: String,
    items: &[Attachment],
) -> Result<PromptContent, String> {
    let text = (!message.trim().is_empty()).then_some(PromptBlock::Text { text: message });
    let blocks = text
        .into_iter()
        .chain(items.iter().map(|file| file.block.as_ref().clone()))
        .collect();
    PromptContent::new(blocks)
}

// Run on a blocking worker. Queued messages, edited messages and restored drafts
// can carry original image bytes from before the picker normalized images.
pub(crate) fn prepare_content(content: PromptContent) -> Result<Value, String> {
    let mut blocks = content.blocks().to_vec();
    let mut number = 0;
    for block in &mut blocks {
        if let PromptBlock::Image { mime_type, data } = block {
            number += 1;
            let bytes = STANDARD.decode(&*data).map_err(|_| "图片数据无效。")?;
            if let Some(prepared) = prepare_image(mime_type, &bytes)
                .map_err(|reason| format!("第 {number} 张图片：{reason}"))?
            {
                *data = STANDARD.encode(prepared);
            }
        }
    }
    // Re-encoding can increase byte length, so recheck the aggregate budget.
    let prepared = PromptContent::new(blocks)?;
    serde_json::to_value(prepared).map_err(|error| error.to_string())
}

fn attachment_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    // Keep UTF-8 names and extensions. Escape separators and characters that
    // are invalid in Windows paths or could introduce a second prompt line.
    let name = name
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect::<String>();
    let name = name.trim_matches([' ', '.']);
    (!name.is_empty() && name.len() <= 240).then(|| name.to_owned())
}

fn inline_image(name: String, mime_type: &str, bytes: &[u8]) -> Attachment {
    Attachment::inline(
        name,
        PromptBlock::Image {
            mime_type: mime_type.into(),
            data: STANDARD.encode(bytes),
        },
    )
}

fn check_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS {
        return Err("图片尺寸过大或无效，请先缩小图片。".into());
    }
    Ok(())
}

// None preserves an already compatible image byte-for-byte.
fn prepare_image(mime: &str, bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let format = message_attachments::image_format(mime).ok_or("不支持的图片格式。")?;
    let invalid = |_| "图片数据损坏或超出解码限制，请重新导出 PNG 或 JPEG。";
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(invalid)?;
    let (width, height) = decoder.dimensions();
    check_dimensions(width, height)?;
    limits.reserve(decoder.total_bytes()).map_err(invalid)?;
    decoder.set_limits(limits).map_err(invalid)?;
    let orientation = decoder.orientation().map_err(invalid)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(invalid)?;
    if width.max(height) <= PROMPT_IMAGE_SIDE
        && bytes.len() <= prompt::MAX_IMAGE_BYTES
        && orientation == Orientation::NoTransforms
    {
        return Ok(None);
    }
    image.apply_orientation(orientation);
    encode_bounded(image, format).map(Some)
}

fn encoded_screenshot(format: ImageFormat, bytes: &[u8]) -> Result<Attachment, String> {
    let (name, mime) = match format {
        ImageFormat::Png => ("截图.png", "image/png"),
        ImageFormat::Jpeg => ("截图.jpg", "image/jpeg"),
        _ => return Err("剪贴板截图格式无效。".into()),
    };
    let prepared = prepare_image(mime, bytes)?;
    Ok(inline_image(
        name.into(),
        mime,
        prepared.as_deref().unwrap_or(bytes),
    ))
}

fn encode_screenshot(image: arboard::ImageData<'_>) -> Result<Attachment, String> {
    let dimensions = u32::try_from(image.width)
        .ok()
        .zip(u32::try_from(image.height).ok());
    let Some((width, height)) = dimensions else {
        return Err("剪贴板图像尺寸无效。".into());
    };
    check_dimensions(width, height)?;
    let image = RgbaImage::from_raw(width, height, image.bytes.into_owned())
        .ok_or("剪贴板图像数据无效。")?;
    let bytes = encode_bounded(DynamicImage::ImageRgba8(image), image::ImageFormat::Png)?;
    Ok(inline_image("截图.png".into(), "image/png", &bytes))
}

fn encode_bounded(mut image: DynamicImage, format: image::ImageFormat) -> Result<Vec<u8>, String> {
    let mut max_side = image.width().max(image.height()).min(PROMPT_IMAGE_SIDE);
    let mut buffer = vec![0; prompt::MAX_IMAGE_BYTES];
    loop {
        if image.width().max(image.height()) > max_side {
            image = image.thumbnail(max_side, max_side);
        }
        let mut output = buffer.as_mut_slice();
        let result = if format == image::ImageFormat::Jpeg {
            let mut encoder = JpegEncoder::new_with_quality(&mut output, 88);
            if let Some(rgb) = image.as_rgb8() {
                encoder.encode_image(rgb)
            } else {
                encoder.encode_image(&image.to_rgb8())
            }
        } else {
            let converted;
            let rgba = if let Some(rgba) = image.as_rgba8() {
                rgba
            } else {
                converted = image.to_rgba8();
                &converted
            };
            PngEncoder::new(&mut output).write_image(
                rgba,
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
        };
        match result {
            Ok(()) => {
                let written = prompt::MAX_IMAGE_BYTES - output.len();
                buffer.truncate(written);
                return Ok(buffer);
            }
            Err(_) if output.is_empty() && max_side > 1 => {
                max_side = (max_side * 3 / 4).max(1);
            }
            Err(error) => return Err(format!("无法编码图片：{error}")),
        }
    }
}

fn load(mut paths: Vec<PathBuf>, local: bool) -> Result<Vec<Attachment>, String> {
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    if paths.len() >= prompt::MAX_CONTENT_BLOCKS {
        return Err("请选择少于 64 个附件。".into());
    }
    let mut total = 0;
    paths
        .into_iter()
        .map(|path| load_file(path, local, &mut total))
        .collect()
}

pub(super) fn load_file(
    path: PathBuf,
    local: bool,
    total: &mut usize,
) -> Result<Attachment, String> {
    let name = attachment_name(&path).ok_or("文件名无效或过长。")?;
    let read_error = |error| format!("无法读取 {name}：{error}");
    let info = path.metadata().map_err(read_error)?;
    if !path.is_absolute() || !info.is_file() {
        return Err(format!("{name} 不是普通文件。"));
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(read_error)?
        .take((MAX_PROJECT_FILE + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() > MAX_PROJECT_FILE {
        return Err(format!("{name} 超过 24 MiB。"));
    }
    *total += bytes.len();
    if *total > MAX_PROJECT_TOTAL {
        return Err("附件总大小超过 48 MiB。".into());
    }
    let mut item = file_attachment(name, bytes, local)?;
    if path.to_str().is_some() {
        item.origin = Some(FileOrigin {
            path,
            modified: info
                .modified()
                .ok()
                .filter(|t| *t >= SystemTime::UNIX_EPOCH),
            size: info.len(),
        });
    }
    Ok(item)
}

fn remote_file_error(name: &str) -> String {
    format!("远程节点支持 PNG、JPEG 和小型 UTF-8 文本附件。{name} 需要在本机项目中发送。")
}

fn file_attachment(name: String, bytes: Vec<u8>, local: bool) -> Result<Attachment, String> {
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else {
        None
    };
    if let Some(mime_type) = mime.filter(|_| !local || bytes.len() <= prompt::MAX_IMAGE_BYTES) {
        let prepared =
            prepare_image(mime_type, &bytes).map_err(|error| format!("{name}：{error}"))?;
        return Ok(inline_image(
            name,
            mime_type,
            prepared.as_deref().unwrap_or(&bytes),
        ));
    }
    let text = format!("\n\n附件 · {name}\n");
    if bytes.len() + text.len() <= prompt::MAX_TEXT_BYTES
        && !bytes.starts_with(b"%PDF-")
        && !bytes.contains(&0)
        && let Ok(body) = std::str::from_utf8(&bytes)
    {
        return Ok(Attachment::inline(
            name,
            PromptBlock::Text { text: text + body },
        ));
    }
    if !local {
        return Err(remote_file_error(&name));
    }
    Ok(project_file_attachment(name, bytes))
}

fn project_file_attachment(name: String, bytes: Vec<u8>) -> Attachment {
    let digest = Sha256::digest(&bytes);
    // Drafts keep a portable reference until a local session is selected for sending.
    let text = format!("\n\n项目附件 · {name}\n路径：{LEGACY_ATTACHMENTS}/{digest:x}/{name}");
    Attachment {
        id: 0,
        name,
        block: Arc::new(PromptBlock::Text { text }),
        project_file: Some(bytes.into()),
        origin: None,
    }
}

// The native queue accepts only a string. Preserve the queued snapshot, never
// reread a mutable source file, and do all decoding and staging off the UI thread.
pub(super) fn prepare_steer(
    mut text: String,
    mut items: Vec<Attachment>,
    directory: Option<&AttachmentDirectory>,
) -> Result<String, String> {
    content_blocks(text.clone(), &items)?;
    for item in &mut items {
        if let PromptBlock::Image { mime_type, data } = item.block.as_ref() {
            let bytes = STANDARD.decode(data).map_err(|_| "图片数据无效。")?;
            let bytes = prepare_image(mime_type, &bytes)?.unwrap_or(bytes);
            let mut name = attachment_name(Path::new(&item.name)).ok_or("附件名称无效。")?;
            let format =
                message_attachments::image_format(mime_type).ok_or("不支持的图片格式。")?;
            if image::ImageFormat::from_path(&name).ok() != Some(format) {
                name.push_str(if format == image::ImageFormat::Png {
                    ".png"
                } else {
                    ".jpg"
                });
            }
            *item = project_file_attachment(name, bytes);
        }
        let block = submission_block(item, directory)?;
        let PromptBlock::Text { text: block } = &block else {
            return Err("无法准备附件。".into());
        };
        if !block.starts_with("\n\n") && !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(block);
    }
    if text.trim().is_empty() || text.trim_start().starts_with('/') {
        return Err("无法将空消息或斜杠命令发送给当前任务。".into());
    }
    if text.len() > prompt::MAX_TEXT_BYTES {
        return Err("附件引用和正文合计超过 32 KiB，请使用下一轮发送。".into());
    }
    if let Some(directory) = directory {
        stage_attachments(directory, &items)?;
    }
    Ok(text)
}

pub(super) fn project_attachment(text: &str) -> Option<(&str, &str)> {
    let (name, path) = text
        .strip_prefix("\n\n项目附件 · ")?
        .split_once("\n路径：")?;
    let file = Path::new(path);
    let legacy = if file.is_absolute() {
        file.ancestors()
            .nth(3)
            .and_then(|root| file.strip_prefix(root).ok())
            .is_some_and(legacy_attachment_path)
    } else {
        legacy_attachment_path(file)
    };
    let scoped = file.is_absolute()
        && file
            .ancestors()
            .nth(5)
            .and_then(|root| file.strip_prefix(root).ok())
            .is_some_and(scoped_attachment_path);
    ((legacy || scoped)
        && !path.contains(['\r', '\n'])
        && file.file_name()?.to_str()? == name
        && path.ends_with(name)
        && !name.contains(['/', '\\'])
        && attachment_name(Path::new(name)).as_deref() == Some(name))
    .then_some((name, path))
}

fn hex_component(component: std::path::Component<'_>) -> bool {
    matches!(component, std::path::Component::Normal(value) if value.to_str().is_some_and(|value| {
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
    }))
}

fn legacy_attachment_path(path: &Path) -> bool {
    use std::path::Component::Normal;
    let mut parts = path.components();
    parts.next() == Some(Normal(LEGACY_ATTACHMENTS.as_ref()))
        && parts.next().is_some_and(hex_component)
        && matches!(parts.next(), Some(Normal(_)))
        && parts.next().is_none()
}

fn scoped_attachment_path(path: &Path) -> bool {
    use std::path::Component::Normal;
    let mut parts = path.components();
    parts.next() == Some(Normal(ATTACHMENTS.as_ref()))
        && (0..3).all(|_| parts.next().is_some_and(hex_component))
        && matches!(parts.next(), Some(Normal(_)))
        && parts.next().is_none()
}

pub(super) fn stored_attachment_path(relative: &Path) -> bool {
    legacy_attachment_path(relative) || scoped_attachment_path(relative)
}

// Recover only the picker envelope emitted by prepare_steer. A node may
// trim the leading blank lines when the message consists solely of files.
pub(super) fn steer_files(text: &str) -> Option<(&str, Vec<String>)> {
    if text.len() > prompt::MAX_TEXT_BYTES || !text.contains("项目附件 · ") {
        return None;
    }
    let mut end = text.len();
    let mut files = Vec::new();
    let mut has_project_file = false;
    for (at, _) in text.rmatch_indices("附件 · ") {
        let before = text[..at].strip_suffix("项目").unwrap_or(&text[..at]);
        if !before.is_empty() && !before.ends_with("\n\n") {
            continue;
        }
        if files.len() + 1 >= prompt::MAX_CONTENT_BLOCKS {
            return None;
        }
        let block = format!("\n\n{}", &text[before.len()..end]);
        if project_attachment(&block).is_some() {
            has_project_file = true;
        } else {
            let (name, _) = block.strip_prefix("\n\n附件 · ")?.split_once('\n')?;
            if attachment_name(Path::new(name)).as_deref() != Some(name) {
                return None;
            }
        }
        files.push(block);
        end = before.len().saturating_sub(2);
    }
    // Inline notes alone are indistinguishable from ordinary prose.
    if !has_project_file {
        return None;
    }
    files.reverse();
    Some((&text[..end], files))
}

fn submission_block(
    item: &Attachment,
    directory: Option<&AttachmentDirectory>,
) -> Result<PromptBlock, String> {
    let Some(relative) = attachment_snapshot_path(item)? else {
        return Ok(item.block.as_ref().clone());
    };
    let directory = directory.ok_or("附件工作目录不可用。")?;
    let path = directory.work.join(&directory.scope).join(relative);
    let path = path
        .to_str()
        .filter(|path| !path.contains(['\r', '\n']))
        .ok_or("附件工作路径无效。")?;
    Ok(PromptBlock::Text {
        text: format!("\n\n项目附件 · {}\n路径：{path}", item.name),
    })
}

pub(crate) fn prepare_attachment_submission(
    content: PromptContent,
    files: Option<(&AttachmentDirectory, &[Attachment])>,
) -> Result<Value, String> {
    let Some((directory, items)) = files else {
        return prepare_content(content);
    };
    let mut blocks = content.blocks().to_vec();
    let first = blocks
        .len()
        .checked_sub(items.len())
        .ok_or("附件内容不完整。")?;
    for (block, item) in blocks[first..].iter_mut().zip(items) {
        *block = submission_block(item, Some(directory))?;
    }
    let prepared = prepare_content(PromptContent::new(blocks)?)?;
    stage_attachments(directory, items)?;
    Ok(prepared)
}

fn attachment_snapshot_path(item: &Attachment) -> Result<Option<PathBuf>, String> {
    if item.project_file.is_none() {
        return Ok(None);
    }
    let PromptBlock::Text { text } = item.block.as_ref() else {
        return Err("附件引用无效。".into());
    };
    let (name, path) = project_attachment(text)
        .filter(|(name, _)| *name == item.name)
        .ok_or("附件路径无效。")?;
    let digest = Path::new(path)
        .parent()
        .and_then(Path::file_name)
        .ok_or("附件路径无效。")?;
    Ok(Some(Path::new(digest).join(name)))
}

fn stage_attachments(directory: &AttachmentDirectory, items: &[Attachment]) -> Result<(), String> {
    if !items.iter().any(|item| item.project_file.is_some()) {
        return Ok(());
    }
    let root = fs::create_dir_all(&directory.work)
        .and_then(|()| directory.work.canonicalize())
        .map_err(|error| format!("无法打开附件工作目录：{error}"))?;
    for item in items.iter().filter(|item| item.project_file.is_some()) {
        let relative =
            attachment_snapshot_path(item)?.expect("binary attachment has a snapshot path");
        let bytes = item.project_file.as_deref().unwrap();
        stage_file(&root, &directory.scope.join(relative), bytes)
            .map_err(|error| format!("无法保存 {} 到工作目录：{error}", item.name))?;
    }
    Ok(())
}

fn stage_file(root: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path.parent().expect("project attachments have a parent");
    let mut target = root.to_owned();
    for component in directory.components() {
        target.push(component);
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        match builder.create(&target) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !fs::symlink_metadata(&target)?.is_dir() || !target.canonicalize()?.starts_with(root) {
            return Err(io::Error::other("附件目录不是工作目录内的普通目录"));
        }
    }
    let destination = root.join(path);
    let mut file = tempfile::NamedTempFile::new_in(target)?;
    file.write_all(bytes)?;
    match file.persist_noclobber(&destination) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(&destination)?.is_file()
                && destination.canonicalize()?.starts_with(root)
            {
                let mut stored = Vec::new();
                File::open(destination)?
                    .take((bytes.len() + 1) as u64)
                    .read_to_end(&mut stored)?;
                if stored == bytes {
                    return Ok(());
                }
            }
            Err(io::Error::other("同名附件已被修改"))
        }
        Err(error) => Err(error.into()),
    }
}

impl Shell {
    pub(super) fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        let key = self.draft_key();
        if !self.supports_attachments() || !self.drafts.begin_attachments(key) {
            return;
        }
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择附件".into()),
        });
        self.load_attachments(
            key,
            async move {
                match selection.await {
                    Ok(result) => result
                        .map(|paths| paths.map(AttachmentSource::Paths))
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                }
            },
            cx,
        );
    }

    pub(super) fn paste_attachments(&mut self, cx: &mut Context<Self>) -> bool {
        let mut clipboard = arboard::Clipboard::new().ok();
        if let Some(paths) = clipboard
            .as_mut()
            .and_then(|clipboard| clipboard.get().file_list().ok())
            && !paths.is_empty()
        {
            self.queue_attachments(AttachmentSource::Paths(paths), cx);
            return true;
        }
        if let Some(item) = cx.read_from_clipboard() {
            if item
                .entries()
                .iter()
                .any(|entry| matches!(entry, ClipboardEntry::String(_)))
            {
                return false;
            }
            if let Some(image) = item.into_entries().find_map(|entry| match entry {
                ClipboardEntry::Image(image)
                    if matches!(image.format, ImageFormat::Png | ImageFormat::Jpeg) =>
                {
                    Some(image)
                }
                _ => None,
            }) {
                self.queue_attachments(
                    AttachmentSource::EncodedScreenshot(image.format, image.bytes),
                    cx,
                );
                return true;
            }
        }
        let Some(image) = clipboard.and_then(|mut clipboard| clipboard.get().image().ok()) else {
            return false;
        };
        self.queue_attachments(AttachmentSource::RawScreenshot(image), cx);
        true
    }

    pub(super) fn drop_attachments(
        &mut self,
        paths: &ExternalPaths,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !paths.paths().is_empty()
            && self.navigation_keyboard_enabled()
            && self.layout.overlay.is_none()
            && self.startup.is_none()
        {
            self.queue_attachments(AttachmentSource::Paths(paths.paths().to_vec()), cx);
        }
    }

    fn queue_attachments(&mut self, source: AttachmentSource, cx: &mut Context<Self>) {
        let key = self.draft_key();
        if !self.supports_attachments() {
            self.drafts.edit(key).attachment_notice = Some("当前会话尚未确认支持附件。".into());
            cx.notify();
        } else if self.drafts.begin_attachments(key) {
            self.load_attachments(key, async move { Ok(Some(source)) }, cx);
        }
    }

    fn load_attachments(
        &self,
        key: DraftKey,
        selection: impl Future<Output = Result<Option<AttachmentSource>, String>> + 'static,
        cx: &mut Context<Self>,
    ) {
        let background = cx.background_executor().clone();
        let local = self.node.as_ref().is_some_and(crate::data::Node::is_local);
        cx.spawn(async move |this, cx| {
            let result = match selection.await {
                Ok(Some(source)) => background
                    .spawn(async move {
                        match source {
                            AttachmentSource::Paths(paths) => load(paths, local),
                            AttachmentSource::EncodedScreenshot(format, bytes) => {
                                encoded_screenshot(format, &bytes).map(|item| vec![item])
                            }
                            AttachmentSource::RawScreenshot(image) => {
                                encode_screenshot(image).map(|item| vec![item])
                            }
                        }
                    })
                    .await
                    .map(Some),
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |shell, cx| {
                if !shell.drafts.finish_attachments(key) {
                    return;
                }
                let draft = shell.drafts.edit(key);
                match result {
                    Ok(Some(items)) if !items.is_empty() => draft.add_attachments(items),
                    Ok(_) => {}
                    Err(error) => draft.attachment_notice = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn supports_attachments(&self) -> bool {
        if self.session.is_none() {
            return self.node.as_ref().is_some_and(crate::data::Node::is_local)
                && self.project.is_some()
                && !self.creation.in_flight();
        }
        self.runtime
            .frame
            .as_ref()
            .and_then(|frame| frame.access.as_ref())
            .is_some_and(|access| {
                access.supports_prompt_content() && access.supports_command("prompt")
            })
    }

    fn preview_draft_image(
        &mut self,
        key: DraftKey,
        id: u64,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self
            .drafts
            .get(&key)
            .and_then(|draft| draft.attachments.iter().find(|item| item.id == id))
        else {
            return;
        };
        let current = move |shell: &Shell| {
            shell.draft_key() == key
                && shell
                    .drafts
                    .get(&key)
                    .is_some_and(|draft| draft.attachments.iter().any(|item| item.id == id))
        };
        let name = item.name.clone();
        if let PromptBlock::Image { mime_type, data } = item.block.as_ref() {
            self.preview_encoded_image(name, mime_type.clone(), data.clone(), current, window, cx);
        } else if let Some(bytes) = item.raster_project_bytes().cloned() {
            self.preview_raster_image(
                name,
                move || message_attachments::raster_bytes(&bytes),
                current,
                window,
                cx,
            );
        } else if let Some(path) = item.raster_project_path().map(str::to_owned)
            && let Some(root) = self.local_image_project()
        {
            self.preview_raster_image(
                name,
                move || message_attachments::staged_raster(&root, &path),
                current,
                window,
                cx,
            );
        }
    }

    pub(super) fn attachment_chips(
        &self,
        items: &[Attachment],
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        div()
            .id("draft-attachments")
            .when(!items.is_empty(), |list| {
                list.flex()
                    .flex_wrap()
                    .gap_1()
                    .max_h(px(88.0))
                    .overflow_y_scroll()
                    .pb_2()
            })
            .children(items.iter().map(|item| {
                let id = item.id;
                let key = self.draft_key();
                let format = FileFormat::detect(&item.name, "");
                let picture = match item.block.as_ref() {
                    PromptBlock::Image { .. } => {
                        Some(ImageSwatch::encoded(item.block.clone(), palette))
                    }
                    _ => item
                        .raster_project_bytes()
                        .map(|bytes| ImageSwatch::bytes(bytes.clone(), palette))
                        .or_else(|| {
                            let path = item.raster_project_path()?;
                            let root = self.local_image_project()?;
                            Some(ImageSwatch::staged(root, path.to_owned(), palette))
                        }),
                };
                let image = picture.is_some();
                let accent = format.accent(palette).unwrap_or(palette.muted);
                let label = div()
                    .id(("preview-draft-attachment", id))
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .h(px(24.0))
                    .pl_2()
                    .pr_1()
                    .rounded(px(5.0))
                    .children(picture)
                    .when(!image, |label| {
                        label.child(icon(format.icon(), 13.0, accent).flex_none())
                    })
                    .child(self.text(item.name.clone(), 12.0, palette.text).truncate());
                let label = if image {
                    self.navigation_tooltip(
                        self.navigation_control(label, self.layout.overlay.is_none())
                            .cursor_pointer()
                            .hover(|label| label.bg(palette.hover))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.preview_draft_image(key, id, window, cx);
                            })),
                        format!("{} {}", self.tr("预览", "Preview"), item.name),
                    )
                } else {
                    label
                };
                div()
                    .flex()
                    .items_center()
                    .max_w_full()
                    .rounded(px(5.0))
                    .bg(palette.subtle)
                    .child(label)
                    .child(
                        self.navigation_tooltip(
                            self.navigation_control(
                                self.button(("remove-attachment", id), "")
                                    .w(px(22.0))
                                    .px_0()
                                    .child(icon("x", 14.0, palette.muted)),
                                self.layout.overlay.is_none(),
                            )
                            .h(px(24.0)),
                            format!("移除附件 {}", item.name),
                        )
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                if shell.draft_key() != key {
                                    return;
                                }
                                if let Some(draft) = shell.drafts.get_mut(&key) {
                                    draft.attachments.retain(|item| item.id != id);
                                    draft.attachment_notice = None;
                                }
                                shell.focus_composer(window);
                                cx.notify();
                            },
                        )),
                    )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycled_attachment_ids_do_not_share_a_control_across_sessions_or_project_drafts() {
        let scopes = [
            DraftKey::Session(0),
            DraftKey::Session(1),
            DraftKey::NewConversation(Some(0)),
            DraftKey::NewConversation(Some(1)),
            DraftKey::NewConversation(None),
        ];
        let ids: HashSet<_> = scopes.into_iter().map(DraftKey::composer_id).collect();
        assert_eq!(ids.len(), scopes.len());
    }

    #[test]
    fn clipboard_pixels_round_trip_as_a_prompt_png() {
        let pixels = [255, 0, 0, 255, 0, 255, 0, 128];
        let attachment = encode_screenshot(arboard::ImageData {
            width: 2,
            height: 1,
            bytes: (&pixels[..]).into(),
        })
        .unwrap();
        let blocks = prepare_content(
            content_blocks("Describe the screenshot".into(), &[attachment]).unwrap(),
        )
        .unwrap();
        assert_eq!(blocks[1]["mimeType"], "image/png");
        let png = STANDARD
            .decode(blocks[1]["data"].as_str().unwrap())
            .unwrap();
        let decoded = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.as_raw().as_slice(), pixels);
    }

    #[test]
    fn oversized_clipboard_png_is_resized_to_fit_the_prompt() {
        // Incompressible pixels ensure the PNG exceeds the limit even after filtering.
        let mut state = 1_u32;
        let bytes: Vec<_> = (0..1024 * 512 * 4)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        let result = encode_screenshot(arboard::ImageData {
            width: 1024,
            height: 512,
            bytes: bytes.into(),
        })
        .unwrap();
        let blocks = prepare_content(content_blocks(String::new(), &[result]).unwrap()).unwrap();
        let bytes = STANDARD
            .decode(blocks[0]["data"].as_str().unwrap())
            .unwrap();
        assert!(bytes.len() <= prompt::MAX_IMAGE_BYTES);
        let picture = image::load_from_memory(&bytes).unwrap();
        assert!(picture.width() < 1024);
        assert_eq!(picture.width() / 2, picture.height());
    }

    #[test]
    fn bounded_encoding_uses_the_same_rgb_and_rgba_bytes() {
        let rgb = image::RgbImage::from_fn(71, 37, |x, y| {
            image::Rgb([x as u8 * 2, y as u8 * 3, (x + y) as u8])
        });
        let rgba = RgbaImage::from_fn(71, 37, |x, y| {
            image::Rgba([x as u8 * 2, y as u8 * 3, (x + y) as u8, (x * y) as u8])
        });
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 88)
            .encode_image(&rgb)
            .unwrap();
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&rgba, 71, 37, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(
            encode_bounded(DynamicImage::ImageRgb8(rgb), image::ImageFormat::Jpeg).unwrap(),
            jpeg
        );
        assert_eq!(
            encode_bounded(DynamicImage::ImageRgba8(rgba), image::ImageFormat::Png).unwrap(),
            png
        );
    }

    fn test_image(format: image::ImageFormat, width: u32, height: u32) -> Vec<u8> {
        let mut output = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut output, format)
            .unwrap();
        output.into_inner()
    }

    #[test]
    fn steer_preserves_order_and_stages_local_snapshots_before_sending() {
        let root = tempfile::tempdir().unwrap();
        let directory =
            AttachmentDirectory::for_session(root.path().to_owned(), "project", "session");
        let png = test_image(image::ImageFormat::Png, 4, 3);
        let pdf = b"%PDF-1.7\0example";
        let note = file_attachment("note.txt".into(), b"first\nsecond".to_vec(), false).unwrap();
        let image = inline_image("截图.png".into(), "image/png", &png);
        let file = file_attachment("doc.pdf".into(), pdf.to_vec(), true).unwrap();
        let text = prepare_steer("检查".into(), vec![note.clone()], None).unwrap();
        assert_eq!(text, "检查\n\n附件 · note.txt\nfirst\nsecond");
        let items = vec![note, image.clone(), file];
        assert!(prepare_steer("检查".into(), items.clone(), None).is_err());
        let text = prepare_steer("检查".into(), items.clone(), Some(&directory)).unwrap();
        let scope = root.path().join(&directory.scope);
        let png_path = scope
            .join(format!("{:x}", Sha256::digest(&png)))
            .join("截图.png");
        let pdf_path = scope
            .join(format!("{:x}", Sha256::digest(pdf)))
            .join("doc.pdf");
        assert_eq!(
            text,
            format!(
                "检查\n\n附件 · note.txt\nfirst\nsecond\n\n项目附件 · 截图.png\n路径：{}\n\n项目附件 · doc.pdf\n路径：{}",
                png_path.display(),
                pdf_path.display(),
            )
        );
        let (body, blocks) = steer_files(&text).unwrap();
        assert_eq!(body, "检查");
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0], "\n\n附件 · note.txt\nfirst\nsecond");
        assert_eq!(project_attachment(&blocks[1]).unwrap().0, "截图.png");
        assert_eq!(project_attachment(&blocks[2]).unwrap().0, "doc.pdf");
        assert_eq!(fs::read(&png_path).unwrap(), png);
        assert_eq!(fs::read(pdf_path).unwrap(), pdf);
        let only = prepare_steer(String::new(), vec![image], Some(&directory)).unwrap();
        assert!(only.ends_with(png_path.to_str().unwrap()));
        fs::write(&png_path, b"changed").unwrap();
        assert!(prepare_steer("检查".into(), items, Some(&directory)).is_err());
        assert_eq!(fs::read(png_path).unwrap(), b"changed");
    }

    #[test]
    fn steer_screenshot_round_trips_through_history_preview_and_edit() {
        use crate::shell::{Row, present_rows};
        use serde_json::json;

        let root = tempfile::tempdir().unwrap();
        let png = test_image(image::ImageFormat::Png, 4, 3);
        let image = inline_image("截图.png".into(), "image/png", &png);
        let original =
            AttachmentDirectory::for_session(root.path().to_owned(), "project", "session");
        let fork = AttachmentDirectory::for_session(root.path().to_owned(), "project", "fork");
        for body in ["检查截图", ""] {
            let sent = prepare_steer(body.into(), vec![image.clone()], Some(&original)).unwrap();
            for content in [json!(sent), json!([{"type":"text","text":sent.trim()}])] {
                let history = [json!({"entryId":"now","role":"user","content":content})];
                let rows = present_rows(
                    &mut Default::default(),
                    "fixture",
                    &history,
                    &[],
                    None,
                    Default::default(),
                    &[],
                );
                let [
                    Row::User {
                        text, attachments, ..
                    },
                ] = rows.as_slice()
                else {
                    panic!("expected one user message")
                };
                assert_eq!(text, body);
                let [attachment] = attachments.as_slice() else {
                    panic!("expected one screenshot card")
                };
                let restored =
                    message_attachments::draft_attachment(attachment.get(&history).unwrap())
                        .unwrap();
                assert_eq!(restored.name, "截图.png");
                let path = restored.raster_project_path().unwrap();
                let file = message_attachments::resolve_staged_path(
                    root.path(),
                    Some(root.path()),
                    Path::new(path),
                )
                .unwrap();
                assert!(message_attachments::raster_bytes(&fs::read(file).unwrap()).is_some());
                assert_eq!(
                    prepare_steer(text.clone(), vec![restored], Some(&fork)).unwrap(),
                    sent
                );
                assert!(!root.path().join(&fork.scope).exists());
            }
        }
    }

    #[test]
    fn steer_preserves_prose_examples_and_invalid_references() {
        let path = format!("rpi-attachments/{}/file.png", "a".repeat(64));
        let reference = format!("项目附件 · file.png\n路径：{path}");
        for text in [
            path,
            format!("Example: {reference}"),
            format!("```text\n\n{reference}\n```"),
            format!("正文\n\n{reference}\n还有正文"),
            reference.replace("file.png", "../file.png"),
            reference.replace("/file.png", "/other.png"),
            reference.replace(&"a".repeat(64), "invalid"),
            "正文\n\n附件 · note.txt\n普通文字".to_owned(),
        ] {
            assert!(steer_files(&text).is_none(), "{text}");
        }
    }

    #[test]
    fn steer_rejects_invalid_content_before_staging() {
        let root = tempfile::tempdir().unwrap();
        let directory =
            AttachmentDirectory::for_session(root.path().to_owned(), "project", "session");
        let image = inline_image("bad.png".into(), "image/png", b"invalid");
        assert!(prepare_steer("test".into(), vec![image], Some(&directory)).is_err());
        let image = inline_image(
            "ok.png".into(),
            "image/png",
            &test_image(image::ImageFormat::Png, 4, 3),
        );
        for input in [" /compact".into(), "a".repeat(prompt::MAX_TEXT_BYTES)] {
            assert!(prepare_steer(input, vec![image.clone()], Some(&directory)).is_err());
        }
        assert!(!root.path().join(ATTACHMENTS).exists());
    }

    #[test]
    fn remote_files_and_restored_drafts_fit_rpc_dimensions_without_changing_order() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("wide.png");
        let original = test_image(image::ImageFormat::Png, 3000, 1500);
        assert!(original.len() < prompt::MAX_IMAGE_BYTES);
        fs::write(&file, &original).unwrap();
        let selected = load(vec![file.clone()], false).unwrap();
        let restored = vec![inline_image("old.png".into(), "image/png", &original)];
        for items in [selected, restored] {
            let blocks =
                prepare_content(content_blocks("describe".into(), &items).unwrap()).unwrap();
            assert_eq!(blocks[0]["text"], "describe");
            assert_eq!(blocks[1]["mimeType"], "image/png");
            let bytes = STANDARD
                .decode(blocks[1]["data"].as_str().unwrap())
                .unwrap();
            let decoded = image::load_from_memory(&bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (2000, 1000));
            assert!(bytes.len() <= prompt::MAX_IMAGE_BYTES);
        }
        assert_eq!(fs::read(file).unwrap(), original);
    }

    #[test]
    fn remote_large_files_are_reencoded_but_local_project_files_keep_original_bytes() {
        let mut bytes = test_image(image::ImageFormat::Jpeg, 1200, 2400);
        bytes.resize(prompt::MAX_IMAGE_BYTES + 1, 0);
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("photo.jpg");
        fs::write(&file, &bytes).unwrap();
        let remote = load(vec![file.clone()], false).unwrap();
        let PromptBlock::Image { data, mime_type } = remote[0].block.as_ref() else {
            panic!("expected image")
        };
        assert_eq!(mime_type, "image/jpeg");
        let bytes_sent = STANDARD.decode(data).unwrap();
        assert!(bytes_sent.len() <= prompt::MAX_IMAGE_BYTES);
        let decoded = image::load_from_memory(&bytes_sent).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1000, 2000));
        let local = load(vec![file], true).unwrap();
        assert_eq!(local[0].project_file.as_deref(), Some(bytes.as_slice()));
    }

    #[test]
    fn valid_images_are_preserved_and_corrupt_images_are_rejected_before_submission() {
        let png = test_image(image::ImageFormat::Png, 2000, 1);
        assert!(prepare_image("image/png", &png).unwrap().is_none());
        assert!(file_attachment("bad.png".into(), png[..16].to_vec(), false).is_err());
        let corrupt = inline_image("old.png".into(), "image/png", &png[..16]);
        let content = content_blocks(String::new(), &[corrupt]).unwrap();
        assert!(
            prepare_content(content)
                .unwrap_err()
                .contains("第 1 张图片")
        );
    }

    #[test]
    fn jpeg_orientation_is_applied_before_sending() {
        let mut jpeg = test_image(image::ImageFormat::Jpeg, 3, 2);
        let exif = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        jpeg.splice(2..2, exif.iter().copied());
        let rotated = prepare_image("image/jpeg", &jpeg).unwrap().unwrap();
        let decoded = image::load_from_memory(&rotated).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 3));
        assert!(prepare_image("image/jpeg", &rotated).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn scoped_staging_rejects_a_redirected_project_directory() {
        let work = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let directory =
            AttachmentDirectory::for_session(work.path().to_owned(), "project", "session");
        fs::create_dir(work.path().join(ATTACHMENTS)).unwrap();
        std::os::unix::fs::symlink(
            outside.path(),
            work.path().join(directory.scope.parent().unwrap()),
        )
        .unwrap();
        let file = project_file_attachment("file.bin".into(), vec![0, 1]);
        assert!(prepare_steer("test".into(), vec![file], Some(&directory)).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[test]
    fn pdf_is_staged_in_work_data_and_retries_reuse_it() {
        let source = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let file = source.path().join("预算 报告.pdf");
        let bytes = b"%PDF-1.7\n%%EOF\n";
        fs::write(&file, bytes).unwrap();
        assert!(load(vec![file.clone()], false).is_err());
        let items = load(vec![file.clone(), file.clone()], true).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].project_bytes(), bytes.len());
        let directory =
            AttachmentDirectory::for_session(work.path().to_owned(), "repo/one", "session:1");
        let submit = |directory: &AttachmentDirectory| {
            prepare_attachment_submission(
                content_blocks("review".into(), &items).unwrap(),
                Some((directory, &items)),
            )
        };
        fs::remove_file(file).unwrap();
        let blocks = submit(&directory).unwrap();
        assert_eq!(blocks[0]["text"], "review");
        let (name, path) = project_attachment(blocks[1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(name, "预算 报告.pdf");
        let destination = Path::new(path);
        let expected_scope = work
            .path()
            .join(ATTACHMENTS)
            .join(format!("{:x}", Sha256::digest(b"repo/one")))
            .join(format!("{:x}", Sha256::digest(b"session:1")));
        assert_eq!(
            destination.parent().unwrap().parent(),
            Some(expected_scope.as_path())
        );
        assert_eq!(fs::read_dir(project.path()).unwrap().count(), 0);
        assert_eq!(submit(&directory).unwrap(), blocks);
        for (project, session) in [("repo/two", "session:1"), ("repo/one", "session:2")] {
            let other_directory =
                AttachmentDirectory::for_session(work.path().to_owned(), project, session);
            let other_blocks = submit(&other_directory).unwrap();
            let (_, other_path) =
                project_attachment(other_blocks[1]["text"].as_str().unwrap()).unwrap();
            assert_ne!(path, other_path);
            assert!(Path::new(other_path).starts_with(work.path().join(&other_directory.scope)));
            assert_eq!(fs::read(other_path).unwrap(), bytes);
        }
        let resolved = message_attachments::resolve_staged_path(
            project.path(),
            Some(work.path()),
            destination,
        )
        .unwrap();
        assert_eq!(fs::read(resolved).unwrap(), bytes);
        assert!(
            message_attachments::resolve_staged_path(
                project.path(),
                Some(project.path()),
                destination
            )
            .is_err()
        );
        fs::write(destination, b"changed").unwrap();
        assert!(submit(&directory).is_err());
        assert_eq!(fs::read(destination).unwrap(), b"changed");
        assert!(
            project_attachment(&format!(
                "\n\n项目附件 · ../a.pdf\n路径：rpi-attachments/{}/../a.pdf",
                "0".repeat(64)
            ))
            .is_none()
        );
    }
}
