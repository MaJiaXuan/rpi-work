//! Content blocks and explicit attachment links in the native transcript.

use std::{
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Weak},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{
    App, Context, Div, FontWeight, Global, ObjectFit, RenderImage, RenderOnce, SharedString,
    Stateful, Task, Window, div, img, prelude::*, px,
};
use image::{ImageDecoder, ImageFormat, ImageReader};
use ring::digest::{self, SHA256};
use rpi_extcore::prompt::PromptBlock;
use serde_json::Value;
use work_viewmodel::conversation::{
    markdown::{self, Node},
    transcript_view::ContentRef,
};

use super::{
    Shell,
    attachments::{
        Attachment, attachment_work_dir, project_attachment, steer_files, stored_attachment_path,
    },
    file_format::FileFormat,
    rich_text::ReadingScroll,
    tool_preview::ToolDiff,
};
use crate::{icons::icon, theme::Palette};

#[path = "attachment_inspector.rs"]
mod inspector;
#[path = "remote_image.rs"]
mod remote_image;
pub(super) use inspector::Panel as AttachmentPanel;

pub(super) const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_FILE_BYTES: usize = 24 * 1024 * 1024;
const MAX_TEXT_PREVIEW: usize = 32 * 1024;
const PREVIEW_IMAGE_SIDE: u32 = 1280;
const SWATCH_IMAGE_SIDE: u32 = 96;
const FILE_TILE_WIDTH: f32 = 176.0;
const IMAGE_TILE_WIDTH: f32 = 208.0;
const IMAGE_TILE_HEIGHT: f32 = 120.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Image,
    Video,
    Audio,
    File(FileFormat),
}

impl Kind {
    fn label(self, name: &str) -> &'static str {
        match self {
            Self::Image => "图片",
            Self::Video => "视频",
            Self::Audio => "音频",
            Self::File(format) => format.label(name),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "play",
            Self::Audio => "headphones",
            Self::File(format) => format.icon(),
        }
    }

    fn accent(self, palette: Palette) -> Option<gpui::Hsla> {
        match self {
            Self::File(format) => format.accent(palette),
            _ => None,
        }
    }

    fn open_label(self) -> &'static str {
        match self {
            Self::Image => "打开图片",
            Self::Video => "播放视频",
            Self::Audio => "播放音频",
            Self::File(_) => "打开文件",
        }
    }
}

fn block_mime(value: &Value) -> &str {
    value["mimeType"]
        .as_str()
        .or_else(|| value["mediaType"].as_str())
        .unwrap_or_default()
}

fn block_kind(value: &Value) -> Option<Kind> {
    match value.get("type")?.as_str()? {
        "image" => Some(Kind::Image),
        "video" => Some(Kind::Video),
        "audio" => Some(Kind::Audio),
        "file" | "attachment" => Some(match block_mime(value) {
            mime if mime.starts_with("video/") => Kind::Video,
            mime if mime.starts_with("audio/") => Kind::Audio,
            mime if mime.starts_with("image/") => Kind::Image,
            _ => Kind::File(FileFormat::detect(
                value["name"]
                    .as_str()
                    .or_else(|| value["filename"].as_str())
                    .unwrap_or_default(),
                block_mime(value),
            )),
        }),
        _ => None,
    }
}

fn legacy_text_file(value: &Value) -> Option<(&str, &str)> {
    // This is the exact standalone text block written by the native picker.
    if value["type"] != "text" {
        return None;
    }
    let (name, text) = value["text"]
        .as_str()?
        .strip_prefix("\n\n附件 · ")?
        .split_once('\n')?;
    // The first note of an attachment-only steer can share this block with
    // staged images. Let the row split the complete envelope in that case.
    (!name.trim().is_empty() && steer_files(value["text"].as_str()?).is_none())
        .then_some((name, text))
}

fn project_file_block(value: &Value) -> Option<(&str, &str)> {
    if value["type"] != "text" {
        return None;
    }
    project_attachment(value["text"].as_str()?)
}

pub(super) fn claims(value: &Value, role: &str) -> bool {
    block_kind(value).is_some()
        || (role == "user"
            && (legacy_text_file(value).is_some() || project_file_block(value).is_some()))
}

pub(super) fn draft_attachment(value: &Value) -> Option<Attachment> {
    if let Some((filename, _)) = project_file_block(value).or_else(|| legacy_text_file(value)) {
        return Some(Attachment::inline(
            filename.into(),
            PromptBlock::Text {
                text: value["text"].as_str()?.into(),
            },
        ));
    }
    if block_kind(value) != Some(Kind::Image) {
        return None;
    }
    let mime_type = value["mimeType"]
        .as_str()
        .or_else(|| value["mediaType"].as_str())?;
    let data = value["data"].as_str()?;
    let filename = value["name"]
        .as_str()
        .or_else(|| value["filename"].as_str())
        .map(name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "图片".into());
    Some(Attachment::inline(
        filename,
        PromptBlock::Image {
            data: data.into(),
            mime_type: mime_type.into(),
        },
    ))
}

// A steer arrives as one string. Its attachment blocks have no independent
// history index, so keep just those small blocks on the display row.
pub(super) enum UserAttachment {
    History(ContentRef),
    Inline(Arc<Value>),
}

impl From<Attachment> for UserAttachment {
    fn from(file: Attachment) -> Self {
        let block = match Arc::unwrap_or_clone(file.block) {
            PromptBlock::Text { text } => serde_json::json!({"type":"text", "text":text}),
            PromptBlock::Image { mime_type, data } => {
                let mut block =
                    serde_json::json!({"type":"image", "name":file.name, "mimeType":mime_type});
                block["data"] = Value::String(data);
                block
            }
        };
        Self::Inline(Arc::new(block))
    }
}

impl UserAttachment {
    pub(super) fn get<'a>(&'a self, history: &'a [Value]) -> Option<&'a Value> {
        match self {
            Self::History(reference) => reference.get(history),
            Self::Inline(value) => Some(value),
        }
    }

    fn source(&self, history: &Arc<Vec<Value>>) -> Block {
        match self {
            Self::History(reference) => Block::History {
                history: history.clone(),
                reference: *reference,
            },
            Self::Inline(value) => Block::Inline(value.clone()),
        }
    }
}

pub(super) fn user_attachments(text: &mut String, refs: Vec<ContentRef>) -> Vec<UserAttachment> {
    if !refs.is_empty() {
        return refs.into_iter().map(UserAttachment::History).collect();
    }
    let Some((body, files)) = steer_files(text) else {
        return Vec::new();
    };
    text.truncate(body.len());
    files
        .into_iter()
        .map(|block| {
            UserAttachment::Inline(Arc::new(serde_json::json!({"type":"text", "text":block})))
        })
        .collect()
}

#[derive(Clone)]
enum Block {
    History {
        history: Arc<Vec<Value>>,
        reference: ContentRef,
    },
    Inline(Arc<Value>),
}

impl Block {
    fn history<'a>(
        history: &'a Arc<Vec<Value>>,
        refs: &'a [ContentRef],
    ) -> impl ExactSizeIterator<Item = Self> + 'a {
        refs.iter().map(|reference| Self::History {
            history: history.clone(),
            reference: *reference,
        })
    }

    fn value(&self) -> Option<&Value> {
        match self {
            Self::History { history, reference } => reference.get(history),
            Self::Inline(value) => Some(value),
        }
    }

    fn encoded(&self) -> Option<&str> {
        self.value()?.get("data")?.as_str()
    }

    fn text(&self) -> Option<&str> {
        let value = self.value()?;
        legacy_text_file(value)
            .map(|(_, text)| text)
            .or_else(|| value["text"].as_str())
    }
}

fn name(raw: &str) -> String {
    raw.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, ':' | '<' | '>' | '"' | '|' | '?' | '*') {
                ' '
            } else {
                ch
            }
        })
        .take(160)
        .collect::<String>()
        .trim_matches([' ', '.'])
        .to_owned()
}

pub(super) fn image_format(mime: &str) -> Option<ImageFormat> {
    match mime {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::WebP),
        "image/bmp" => Some(ImageFormat::Bmp),
        _ => None,
    }
}

fn playback_extension(kind: Kind, mime: &str) -> Option<&'static str> {
    let mime = mime.split(';').next()?.trim();
    match (kind, mime) {
        (Kind::Video, "video/mp4") => Some("mp4"),
        (Kind::Video, "video/webm") => Some("webm"),
        (Kind::Video, "video/quicktime") => Some("mov"),
        (Kind::Video, "video/ogg") => Some("ogv"),
        (Kind::Audio, "audio/mpeg" | "audio/mp3") => Some("mp3"),
        (Kind::Audio, "audio/wav" | "audio/wave" | "audio/x-wav" | "audio/vnd.wave") => Some("wav"),
        (Kind::Audio, "audio/mp4" | "audio/m4a" | "audio/x-m4a") => Some("m4a"),
        (Kind::Audio, "audio/aac" | "audio/aacp") => Some("aac"),
        (Kind::Audio, "audio/ogg") => Some("ogg"),
        (Kind::Audio, "audio/opus") => Some("opus"),
        (Kind::Audio, "audio/flac" | "audio/x-flac") => Some("flac"),
        (Kind::Audio, "audio/webm") => Some("webm"),
        _ => None,
    }
}

fn system_preview_extension(name: &str, mime: &str, kind: Kind) -> Option<String> {
    if let Some(extension) = playback_extension(kind, mime) {
        return Some(extension.into());
    }
    if mime == "application/pdf" {
        return Some("pdf".into());
    }
    let extension = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "pdf"
            | "xls"
            | "xlsx"
            | "doc"
            | "docx"
            | "ppt"
            | "pptx"
            | "rtf"
            | "odt"
            | "ods"
            | "odp"
            | "numbers"
            | "pages"
            | "key"
            | "mp4"
            | "webm"
            | "mov"
            | "ogv"
            | "m4v"
            | "mp3"
            | "wav"
            | "m4a"
            | "aac"
            | "ogg"
            | "oga"
            | "opus"
            | "flac"
    )
    .then_some(extension)
}

fn decode(data: &str, limit: usize) -> Option<Vec<u8>> {
    if data.is_empty() || data.len() > limit.div_ceil(3) * 4 {
        return None;
    }
    let bytes = STANDARD.decode(data).ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

fn encoded_raster(encoded: &str, mime: &str) -> Option<Arc<RenderImage>> {
    decode_image(encoded, preview_format(mime)?, PREVIEW_IMAGE_SIDE)
}

fn preview_format(mime: &str) -> Option<Option<ImageFormat>> {
    match mime {
        "" | "application/octet-stream" => Some(None),
        mime => image_format(mime).map(Some),
    }
}

fn decode_image(encoded: &str, format: Option<ImageFormat>, side: u32) -> Option<Arc<RenderImage>> {
    let bytes = decode(encoded, MAX_IMAGE_BYTES)?;
    let actual = image::guess_format(&bytes)
        .ok()
        .filter(|&format| supports_raster(format))?;
    if format.is_some_and(|format| format != actual) {
        return None;
    }
    scaled_raster(&bytes, actual, side)
}

pub(super) fn raster_bytes(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    scaled_raster_bytes(bytes, PREVIEW_IMAGE_SIDE)
}

fn scaled_raster_bytes(bytes: &[u8], side: u32) -> Option<Arc<RenderImage>> {
    let format = image::guess_format(bytes)
        .ok()
        .filter(|&format| supports_raster(format))?;
    scaled_raster(bytes, format, side)
}

fn supports_raster(format: ImageFormat) -> bool {
    matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
    )
}

pub(super) fn is_raster_filename(name: &str) -> bool {
    ImageFormat::from_path(name).is_ok_and(supports_raster)
}

pub(super) fn preview_raster(bytes: &[u8], format: ImageFormat) -> Option<Arc<RenderImage>> {
    scaled_raster(bytes, format, PREVIEW_IMAGE_SIDE)
}

fn decode_raster(bytes: &[u8], format: ImageFormat) -> Option<image::DynamicImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16_000_000 {
        return None;
    }
    image::DynamicImage::from_decoder(decoder).ok()
}

fn scaled_raster(bytes: &[u8], format: ImageFormat, side: u32) -> Option<Arc<RenderImage>> {
    use image::DynamicImage;
    let decoded = decode_raster(bytes, format)?;
    // Opaque RGB8 can shrink before expanding to four channels. Keep the
    // existing RGBA8 sampling for alpha and higher precision input formats.
    let decoded = match decoded {
        DynamicImage::ImageRgb8(_) => decoded,
        other => DynamicImage::ImageRgba8(other.into_rgba8()),
    };
    let mut pixels = if decoded.width() > side || decoded.height() > side {
        decoded.thumbnail(side, side).into_rgba8()
    } else {
        decoded.into_rgba8()
    };
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

struct ImageLoad<Source> {
    source: Source,
    result: Option<Option<Arc<RenderImage>>>,
    _task: Task<()>,
}

impl<Source: Clone + Send + 'static> ImageLoad<Source> {
    fn new(
        source: Source,
        load: impl FnOnce(Source) -> Option<Arc<RenderImage>> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = source.clone();
        Self::start(source, move || load(input), cx)
    }

    fn start(
        source: Source,
        decode: impl FnOnce() -> Option<Arc<RenderImage>> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        // Decoded thumbnails are unique to this keyed row. GPUI's atlas
        // otherwise keeps their texture after the last element is released.
        cx.on_release(|state, cx| {
            if let Some(Some(image)) = state.result.take() {
                cx.defer(move |cx| cx.drop_image(image, None));
            }
        })
        .detach();
        let decode = cx.background_spawn(async move { decode() });
        let task = cx.spawn(async move |this, cx| {
            let result = decode.await;
            let _ = this.update(cx, |state, cx| {
                state.result = Some(result);
                cx.notify();
            });
        });
        Self {
            source,
            result: None,
            _task: task,
        }
    }
}

// Keep the allocation identity alive without retaining an old conversation.
// An Arc mutation with outstanding weak handles detaches from that identity.
#[derive(Clone)]
enum ImageOrigin {
    History(Weak<Vec<Value>>, ContentRef),
    Inline(Weak<Value>),
}

impl ImageOrigin {
    fn from_block(block: &Block) -> Self {
        match block {
            Block::History { history, reference } => {
                Self::History(Arc::downgrade(history), *reference)
            }
            Block::Inline(value) => Self::Inline(Arc::downgrade(value)),
        }
    }

    fn matches(&self, block: &Block) -> bool {
        match (self, block) {
            (Self::History(previous, reference), Block::History { history, .. }) => {
                previous.as_ptr() == Arc::as_ptr(history)
                    && reference
                        .get(history)
                        .zip(block.value())
                        .is_some_and(|(a, b)| std::ptr::eq(a, b))
            }
            (Self::Inline(previous), Block::Inline(value)) => {
                previous.as_ptr() == Arc::as_ptr(value)
            }
            _ => false,
        }
    }
}

#[derive(Clone)]
struct ThumbnailSource {
    origin: ImageOrigin,
    digest: digest::Digest,
    format: Option<ImageFormat>,
}

impl ThumbnailSource {
    fn new(block: &Block, encoded: &str, format: Option<ImageFormat>) -> Self {
        Self {
            origin: ImageOrigin::from_block(block),
            digest: digest::digest(&SHA256, encoded.as_bytes()),
            format,
        }
    }

    fn same_image(&self, other: &Self) -> bool {
        self.format == other.format && self.digest.as_ref() == other.digest.as_ref()
    }
}

fn encoded_thumbnail(
    window: &mut Window,
    cx: &mut App,
    encoded: &str,
    mime: &str,
    block: &Block,
) -> Option<Option<Arc<RenderImage>>> {
    if encoded.is_empty() || encoded.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return Some(None);
    }
    let Some(format) = preview_format(mime) else {
        return Some(None);
    };
    let load = |source, cx: &mut Context<ImageLoad<ThumbnailSource>>| {
        // Only the decode task needs a copy of the encoded input. Keep a
        // digest in the row state to reuse the thumbnail across snapshots.
        let encoded = encoded.to_owned();
        ImageLoad::start(
            source,
            move || decode_image(&encoded, format, PREVIEW_IMAGE_SIDE),
            cx,
        )
    };
    let state = window.use_keyed_state("image-thumbnail", cx, |_, cx| {
        load(ThumbnailSource::new(block, encoded, format), cx)
    });
    let previous = &state.read(cx).source;
    if previous.format != format || !previous.origin.matches(block) {
        let source = ThumbnailSource::new(block, encoded, format);
        if previous.same_image(&source) {
            state.update(cx, |state, _| state.source = source);
        } else {
            state.update(cx, |state, cx| *state = load(source, cx));
        }
    }
    state.read(cx).result.clone()
}

#[derive(IntoElement)]
pub(super) struct ImageSwatch {
    source: SwatchSource,
    palette: Palette,
}

enum SwatchSource {
    Encoded(Arc<PromptBlock>),
    Bytes(Arc<[u8]>),
    Staged(Arc<Path>, String),
}

impl ImageSwatch {
    pub(super) fn encoded(block: Arc<PromptBlock>, palette: Palette) -> Self {
        Self {
            source: SwatchSource::Encoded(block),
            palette,
        }
    }

    pub(super) fn bytes(bytes: Arc<[u8]>, palette: Palette) -> Self {
        Self {
            source: SwatchSource::Bytes(bytes),
            palette,
        }
    }

    pub(super) fn staged(root: Arc<Path>, path: String, palette: Palette) -> Self {
        Self {
            source: SwatchSource::Staged(root, path),
            palette,
        }
    }
}

impl RenderOnce for ImageSwatch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let image = match self.source {
            SwatchSource::Encoded(block) => {
                let load = |cx: &mut Context<ImageLoad<Arc<PromptBlock>>>| {
                    ImageLoad::new(
                        block.clone(),
                        |source| {
                            let PromptBlock::Image { mime_type, data } = source.as_ref() else {
                                return None;
                            };
                            decode_image(data, preview_format(mime_type)?, SWATCH_IMAGE_SIDE)
                        },
                        cx,
                    )
                };
                let state = window.use_keyed_state("image-swatch-encoded", cx, |_, cx| load(cx));
                let previous = &state.read(cx).source;
                if !Arc::ptr_eq(previous, &block) {
                    if previous == &block {
                        // A refreshed queue can contain the same bytes under a new owner.
                        state.update(cx, |state, _| state.source = block.clone());
                    } else {
                        state.update(cx, |state, cx| *state = load(cx));
                    }
                }
                state.read(cx).result.clone()
            }
            SwatchSource::Bytes(bytes) => {
                let load = |cx: &mut Context<ImageLoad<Arc<[u8]>>>| {
                    ImageLoad::new(
                        bytes.clone(),
                        |bytes| scaled_raster_bytes(&bytes, SWATCH_IMAGE_SIDE),
                        cx,
                    )
                };
                let state = window.use_keyed_state("image-bytes", cx, |_, cx| load(cx));
                if !Arc::ptr_eq(&state.read(cx).source, &bytes) {
                    state.update(cx, |state, cx| *state = load(cx));
                }
                state.read(cx).result.clone()
            }
            SwatchSource::Staged(root, path) => {
                staged_thumbnail(window, cx, (root, path), SWATCH_IMAGE_SIDE)
            }
        };
        div()
            .id("image-swatch")
            .flex()
            .flex_none()
            .size(px(24.0))
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(4.0))
            .bg(self.palette.subtle)
            .child(image.flatten().map_or_else(
                || icon("image", 13.0, self.palette.muted).into_any_element(),
                |image| {
                    img(image)
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                },
            ))
    }
}

#[derive(Default)]
struct FileState {
    saving: bool,
    status: Option<&'static str>,
}

#[derive(Default)]
struct PreviewFiles(Vec<Arc<tempfile::TempPath>>);
impl Global for PreviewFiles {}

enum PreviewContent {
    Changes {
        diffs: Vec<Arc<ToolDiff>>,
        incomplete: bool,
    },
    Image(Arc<RenderImage>),
    Text {
        body: String,
        truncated: bool,
    },
    Markdown {
        source: String,
        truncated: bool,
        view: Box<markdown::MarkdownView>,
        show_source: bool,
    },
    File(Option<PathBuf>),
}

fn text_preview_excerpt(text: &str) -> (&str, bool) {
    let end = text.floor_char_boundary(MAX_TEXT_PREVIEW.min(text.len()));
    (&text[..end], end < text.len())
}

impl PreviewContent {
    fn source(path: &str, text: &str, line: Option<u32>) -> Self {
        let start = text
            .split_inclusive('\n')
            .take(line.unwrap_or(1).saturating_sub(1) as usize)
            .map(str::len)
            .sum::<usize>();
        let excerpt = if start < text.len() {
            &text[start..]
        } else {
            text
        };
        if work_viewmodel::source_language::from_path(path) != Some("markdown") {
            return Self::text(excerpt);
        }
        let (source, truncated) = text_preview_excerpt(excerpt);
        Self::Markdown {
            source: source.to_owned(),
            truncated,
            view: Box::new(markdown::present(text)),
            show_source: line.is_some(),
        }
    }

    fn text(text: &str) -> Self {
        let (body, truncated) = text_preview_excerpt(text);
        Self::Text {
            body: body.to_owned(),
            truncated,
        }
    }
}

enum OpenAttachment {
    Loading,
    Failed,
    Preview(PreviewContent),
    System(PathBuf),
    Temporary(Arc<tempfile::TempPath>),
}

impl Shell {
    pub(super) fn preview_turn_changes(
        &mut self,
        path: &str,
        patches: &[Rc<str>],
        incomplete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let diffs = patches
            .iter()
            .filter_map(|p| ToolDiff::observed(p))
            .map(Arc::new)
            .collect();
        self.preview_diffs(path, diffs, incomplete, window, cx);
    }

    pub(super) fn preview_diffs(
        &mut self,
        path: &str,
        diffs: Vec<Arc<ToolDiff>>,
        incomplete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_attachment(
            path.to_owned(),
            OpenAttachment::Preview(PreviewContent::Changes { diffs, incomplete }),
            window,
            cx,
        );
    }

    pub(super) fn preview_tool_text(
        &mut self,
        label: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_attachment(
            label.to_owned(),
            OpenAttachment::Preview(PreviewContent::text(text)),
            window,
            cx,
        );
    }

    pub(super) fn preview_encoded_image(
        &mut self,
        label: String,
        mime: String,
        data: String,
        is_current: impl FnOnce(&Self) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_raster_image(
            label,
            move || encoded_raster(&data, &mime),
            is_current,
            window,
            cx,
        );
    }

    pub(super) fn preview_raster_image(
        &mut self,
        label: String,
        load: impl FnOnce() -> Option<Arc<RenderImage>> + Send + 'static,
        is_current: impl FnOnce(&Self) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.show_attachment(label, OpenAttachment::Loading, window, cx);
        let decode = cx.background_spawn(async move { load() });
        cx.spawn(async move |this, cx| {
            let image = decode.await;
            let _ = this.update(cx, |shell, cx| {
                let content = image
                    .filter(|_| is_current(shell))
                    .map_or(OpenAttachment::Failed, |image| {
                        OpenAttachment::Preview(PreviewContent::Image(image))
                    });
                shell.finish_attachment(id, content, cx);
            });
        })
        .detach();
    }

    fn load_attachment(
        &mut self,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        load: impl FnOnce() -> std::io::Result<OpenAttachment> + Send + 'static,
    ) {
        let id = self.show_attachment(label, OpenAttachment::Loading, window, cx);
        let task = cx.background_spawn(async move { load() });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or(OpenAttachment::Failed);
            let _ = this.update(cx, |shell, cx| shell.finish_attachment(id, result, cx));
        })
        .detach();
    }

    pub(super) fn preview_local_document(
        &mut self,
        root: PathBuf,
        relative: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if system_preview_extension(relative, "", Kind::File(FileFormat::Generic)).is_none() {
            return false;
        }
        let path = relative.to_owned();
        self.load_attachment(path.clone(), window, cx, move || {
            super::project_files::local_file(&root, &path)
                .map(OpenAttachment::System)
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        });
        true
    }
}

fn owner(window: &Window, cx: &App) -> Option<gpui::Entity<Shell>> {
    window
        .root::<gpui_component::Root>()
        .flatten()
        .and_then(|root| crate::workbench(root.read(cx), cx))
}

#[derive(IntoElement)]
pub(super) struct PreviewLink<F>
where
    F: Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
{
    pub(super) button: Stateful<Div>,
    pub(super) keyboard: bool,
    pub(super) open: F,
}

impl<F> RenderOnce for PreviewLink<F>
where
    F: Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
{
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = window.with_global_id("preview-link-focus".into(), |id, _| id.to_string());
        // Full screen unmounts the conversation. Reuse the handle of the
        // preview's opener when its row is mounted again.
        let remembered = owner(window, cx).and_then(|shell| {
            let (source, focus) = shell
                .read(cx)
                .attachment_panel
                .preview_link_focus
                .as_ref()?;
            (source == &key).then(|| focus.clone())
        });
        let focus = remembered
            .unwrap_or_else(|| {
                window
                    .use_keyed_state("preview-link-focus", cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone()
            })
            .tab_index(0)
            .tab_stop(self.keyboard);
        self.button
            .track_focus(&focus)
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                if let Some(shell) = owner(window, cx) {
                    shell.update(cx, |shell, cx| {
                        shell.attachment_panel.preview_link_focus =
                            Some((key.clone(), focus.clone()));
                        focus.focus(window);
                        (self.open)(shell, window, cx);
                    });
                }
            })
    }
}

fn preview_bytes(bytes: &[u8], path: Option<PathBuf>) -> PreviewContent {
    if let Some(image) = raster_bytes(bytes) {
        return PreviewContent::Image(image);
    }
    if !bytes.contains(&0)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return PreviewContent::text(text);
    }
    PreviewContent::File(path)
}

fn staged_preview(
    root: &Path,
    relative_path: &str,
    system: bool,
) -> std::io::Result<OpenAttachment> {
    let path = staged_path(root, relative_path)?;
    if system {
        return Ok(OpenAttachment::System(path));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let content = if bytes.len() > MAX_FILE_BYTES {
        PreviewContent::File(Some(path))
    } else {
        preview_bytes(&bytes, Some(path))
    };
    Ok(OpenAttachment::Preview(content))
}

fn staged_path(project: &Path, path: &str) -> std::io::Result<PathBuf> {
    resolve_staged_path(project, attachment_work_dir().as_deref(), Path::new(path))
}

pub(super) fn resolve_staged_path(
    project: &Path,
    work: Option<&Path>,
    path: &Path,
) -> std::io::Result<PathBuf> {
    use std::{io::ErrorKind, path::Component};

    let (root, relative) = if path.is_absolute() {
        let work_dir = work.ok_or(ErrorKind::NotFound)?;
        let root = work_dir.canonicalize()?;
        let relative = path
            .strip_prefix(work_dir)
            .or_else(|_| path.strip_prefix(&root))
            .map_err(|_| ErrorKind::NotFound)?;
        if !stored_attachment_path(relative) {
            return Err(ErrorKind::NotFound.into());
        }
        (root, relative)
    } else {
        (project.canonicalize()?, path)
    };
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(ErrorKind::NotFound.into());
    }
    let path = root.join(relative);
    if path.canonicalize()? != path || !path.is_file() {
        return Err(ErrorKind::NotFound.into());
    }
    Ok(path)
}

pub(super) fn staged_raster(root: &Path, path: &str) -> Option<Arc<RenderImage>> {
    scaled_staged_raster(root, path, PREVIEW_IMAGE_SIDE)
}

fn scaled_staged_raster(root: &Path, path: &str, side: u32) -> Option<Arc<RenderImage>> {
    let mut bytes = Vec::new();
    std::fs::File::open(staged_path(root, path).ok()?)
        .ok()?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_FILE_BYTES)
        .then(|| scaled_raster_bytes(&bytes, side))
        .flatten()
}

fn staged_thumbnail(
    window: &mut Window,
    cx: &mut App,
    source: (Arc<Path>, String),
    side: u32,
) -> Option<Option<Arc<RenderImage>>> {
    let load = |cx: &mut Context<ImageLoad<(Arc<Path>, String)>>| {
        ImageLoad::new(
            source.clone(),
            move |(root, path): (Arc<Path>, String)| scaled_staged_raster(&root, &path, side),
            cx,
        )
    };
    let state = window.use_keyed_state("project-image-thumbnail", cx, |_, cx| load(cx));
    if state.read(cx).source != source {
        state.update(cx, |state, cx| *state = load(cx));
    }
    state.read(cx).result.clone()
}

fn write_encoded_file(block: &Block, file: &mut std::fs::File) -> std::io::Result<()> {
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let encoded = block
        .encoded()
        .filter(|data| !data.is_empty() && data.len() <= MAX_FILE_BYTES.div_ceil(3) * 4)
        .ok_or_else(invalid)?;
    let decoder = base64::read::DecoderReader::new(encoded.as_bytes(), &STANDARD);
    let mut output = std::io::BufWriter::with_capacity(64 * 1024, file);
    let written = std::io::copy(&mut decoder.take((MAX_FILE_BYTES + 1) as u64), &mut output)?;
    if written > MAX_FILE_BYTES as u64 {
        return Err(invalid());
    }
    output.flush()
}

fn encoded_preview(block: &Block, extension: Option<&str>) -> std::io::Result<OpenAttachment> {
    if let Some(extension) = extension {
        let suffix = format!(".{extension}");
        let mut file = tempfile::Builder::new()
            .prefix("workrpi-attachment-")
            .suffix(&suffix)
            .tempfile()?;
        write_encoded_file(block, file.as_file_mut())?;
        Ok(OpenAttachment::Temporary(Arc::new(file.into_temp_path())))
    } else {
        let bytes = block
            .encoded()
            .and_then(|encoded| decode(encoded, MAX_FILE_BYTES))
            .ok_or(std::io::ErrorKind::InvalidData)?;
        Ok(OpenAttachment::Preview(preview_bytes(&bytes, None)))
    }
}

fn save_file(path: &Path, block: &Block, text: bool) -> std::io::Result<()> {
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let directory = path.parent().ok_or_else(invalid)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    if text {
        let text = block
            .text()
            .filter(|text| text.len() <= MAX_FILE_BYTES)
            .ok_or_else(invalid)?;
        file.write_all(text.as_bytes())?;
    } else {
        write_encoded_file(block, file.as_file_mut())?;
    }
    file.persist(path)?;
    Ok(())
}

#[path = "attachment_copy.rs"]
mod attachment_copy;
use attachment_copy::CopyButton;

#[derive(IntoElement)]
struct BlockCard {
    source: Block,
    palette: Palette,
    keyboard: bool,
    project: Option<Arc<Path>>,
    inline_text: bool,
    wrap_code: bool,
    tiled: bool,
    max_width: f32,
    fallback_name: Option<SharedString>,
    snapshot_label: Option<&'static str>,
}

impl RenderOnce for BlockCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(value) = self.source.value() else {
            return div().into_any_element();
        };
        let mime = block_mime(value);
        let project_file = project_file_block(value);
        let filename = project_file
            .or_else(|| legacy_text_file(value))
            .map(|(name, _)| name)
            .or_else(|| value["name"].as_str())
            .or_else(|| value["filename"].as_str())
            .map(name)
            .filter(|name| !name.is_empty());
        let url = value["url"].as_str().and_then(markdown::safe_href);
        let kind = block_kind(value).unwrap_or_else(|| {
            let filename = filename.as_deref().unwrap_or_default();
            if project_file.is_some() {
                attachment_link_kind(filename).unwrap_or(Kind::File(FileFormat::Generic))
            } else {
                Kind::File(FileFormat::detect(filename, mime))
            }
        });
        let label = filename
            .as_deref()
            .or(self.fallback_name.as_ref().map(SharedString::as_str))
            .unwrap_or_else(|| kind.label(""));
        if let Some((_, relative_path)) = project_file {
            if kind == Kind::Image
                && is_raster_filename(label)
                && let Some(project) = &self.project
            {
                match staged_thumbnail(
                    window,
                    cx,
                    (project.clone(), relative_path.to_owned()),
                    PREVIEW_IMAGE_SIDE,
                ) {
                    None => return self.card(kind, label, "正在读取图片").into_any_element(),
                    Some(Some(image)) => return self.image_card(label, &image).into_any_element(),
                    Some(None) => {}
                }
            }
            return self
                .project_card(kind, label, relative_path)
                .into_any_element();
        }
        if kind == Kind::Image
            && let Some(encoded) = self.source.encoded()
        {
            return match encoded_thumbnail(window, cx, encoded, mime, &self.source) {
                None => self.card(kind, label, "正在读取图片").into_any_element(),
                Some(None) => self
                    .inline_file(kind, label, mime, window, cx)
                    .into_any_element(),
                Some(Some(image)) => self.image_card(label, &image).into_any_element(),
            };
        }
        if (matches!(kind, Kind::File(_)) && self.source.text().is_some())
            || self.source.encoded().is_some()
        {
            return self
                .inline_file(kind, label, mime, window, cx)
                .into_any_element();
        }
        if let Some(url) = url {
            let caption = self
                .snapshot_label
                .map(|prefix| format!("{prefix} · {label}"));
            return link_card(
                kind,
                caption.as_deref().unwrap_or(label),
                url,
                self.palette,
                self.keyboard,
            )
            .into_any_element();
        }
        self.card(kind, label, "没有可用的附件内容")
            .into_any_element()
    }
}

impl BlockCard {
    fn image_card(&self, label: &str, image: &Arc<RenderImage>) -> impl IntoElement {
        let dimensions = image.size(0);
        let max_height: f32 = 180.0;
        let aspect = dimensions.width.0 as f32 / dimensions.height.0 as f32;
        let (width, height) = if self.tiled {
            (IMAGE_TILE_WIDTH.min(self.max_width), IMAGE_TILE_HEIGHT)
        } else {
            let width = (max_height * aspect).min(self.max_width.min(360.0));
            (width, max_height.min(width / aspect))
        };
        let title = label.to_owned();
        let image = image.clone();
        let palette = self.palette;
        let preview = PreviewLink {
            button: super::navigation::tooltip(
                div()
                    .id("attachment-image")
                    .debug_selector(|| "attachment-image".into())
                    .w(px(width))
                    .max_w_full()
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .cursor_pointer()
                    .focus(|image| image.shadow_md())
                    .when(self.tiled, |tile| tile.bg(palette.subtle))
                    .child(
                        img(image.clone())
                            .w_full()
                            .h(px(height))
                            .object_fit(ObjectFit::Contain),
                    ),
                label.to_owned(),
                palette,
            ),
            keyboard: self.keyboard,
            open: move |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
                shell.show_attachment(
                    title.clone(),
                    OpenAttachment::Preview(PreviewContent::Image(image.clone())),
                    window,
                    cx,
                );
            },
        };
        div().relative().max_w_full().child(preview).child(
            div()
                .absolute()
                .top_1()
                .right_1()
                .rounded(px(6.))
                .bg(palette.bg.opacity(0.9))
                .child(CopyButton::attachment(self, label, true)),
        )
    }

    fn card(&self, kind: Kind, label: &str, status: &str) -> Div {
        file_tile(self.palette).child(card_title(kind, label, Some(status), self.palette))
    }

    fn project_card(&self, kind: Kind, label: &str, relative_path: &str) -> Div {
        let palette = self.palette;
        let Some(root) = self.project.clone() else {
            return self.card(kind, label, "附件保存在发送它的设备上");
        };
        let relative_path = relative_path.to_owned();
        let system = system_preview_extension(label, "", kind).is_some();
        let title = label.to_owned();
        file_tile(palette)
            .flex_row()
            .items_center()
            .pr_1()
            .child(PreviewLink {
                button: file_open_button(
                    "project-attachment",
                    kind,
                    label,
                    palette,
                    self.keyboard,
                    None,
                ),
                keyboard: self.keyboard,
                open: move |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
                    let root = root.clone();
                    let relative_path = relative_path.clone();
                    shell.load_attachment(title.clone(), window, cx, move || {
                        staged_preview(&root, &relative_path, system)
                    });
                },
            })
            .child(CopyButton::attachment(self, label, false))
    }

    fn inline_file(
        &self,
        kind: Kind,
        label: &str,
        mime: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let palette = self.palette;
        let text = (matches!(kind, Kind::File(_)))
            .then(|| self.source.text())
            .flatten();
        let extension = playback_extension(kind, mime);
        let state = window.use_state(cx, |_, _| FileState::default());
        let current = state.read(cx);
        let preview = {
            let caption = self
                .snapshot_label
                .map(|prefix| format!("{prefix} · {label}"));
            let source = self.source.clone();
            let filename = label.to_owned();
            let system = system_preview_extension(label, mime, kind);
            let is_text = text.is_some();
            PreviewLink {
                button: file_open_button(
                    "file-preview",
                    kind,
                    caption.as_deref().unwrap_or(label),
                    palette,
                    self.keyboard,
                    None,
                ),
                keyboard: self.keyboard,
                open: move |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
                    if let Some(text) = is_text.then(|| source.text()).flatten() {
                        shell.preview_tool_text(&filename, text, window, cx);
                    } else {
                        let (source, system) = (source.clone(), system.clone());
                        shell.load_attachment(filename.clone(), window, cx, move || {
                            encoded_preview(&source, system.as_deref())
                        });
                    }
                },
            }
        };
        let mut suggested = if label == kind.label(label) {
            "attachment".to_owned()
        } else {
            label.to_owned()
        };
        let suggested_ext = extension.or(text.is_some().then_some("txt"));
        if let Some(ext) = suggested_ext
            && (Path::new(&suggested).extension().is_none()
                || extension.is_some() && !has_extension(Path::new(&suggested), ext))
        {
            suggested.push('.');
            suggested.push_str(ext);
        }
        let copy = CopyButton::attachment(self, &suggested, false);
        let save_label = if extension.is_some() {
            "保存并播放"
        } else {
            "保存"
        };
        let source = self.source.clone();
        let is_text = text.is_some();
        let file_status = current.status;
        let save = if current.saving {
            div()
                .flex_none()
                .text_size(px(12.0))
                .text_color(palette.muted)
                .child("正在保存…")
                .into_any_element()
        } else {
            action("file-save", save_label, palette, self.keyboard)
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| {
                        state.saving = true;
                        state.status = None;
                        cx.notify();
                    });
                    let directory = std::env::current_dir().unwrap_or_default();
                    let selected = cx.prompt_for_new_path(&directory, Some(&suggested));
                    let source = source.clone();
                    let executor = cx.background_executor().clone();
                    let state = state.downgrade();
                    cx.spawn(async move |cx| {
                        let result = match selected.await {
                            Ok(Ok(Some(path))) => {
                                let output = path.clone();
                                executor
                                    .spawn(async move { save_file(&output, &source, is_text) })
                                    .await
                                    .map(|()| Some(path))
                            }
                            Ok(Ok(None)) => Ok(None),
                            _ => Err(std::io::Error::other("选择保存位置失败")),
                        };
                        let _ = cx.update(|cx| {
                            let status = match result {
                                Ok(Some(path)) => match extension {
                                    Some(ext) if has_extension(&path, ext) => {
                                        cx.open_with_system(&path);
                                        Some("已保存")
                                    }
                                    Some(_) => Some("已保存，文件扩展名与媒体格式不符"),
                                    None => Some("已保存"),
                                },
                                Ok(None) => None,
                                Err(_) => Some("无法保存附件"),
                            };
                            let _ = state.update(cx, |state, cx| {
                                state.saving = false;
                                state.status = status;
                                cx.notify();
                            });
                        });
                    })
                    .detach();
                })
                .into_any_element()
        };
        let tile = file_tile(palette)
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .pr_1()
                    .child(preview)
                    .child(copy)
                    .child(save),
            )
            .when_some(file_status, |card, status| {
                card.child(
                    div()
                        .px(px(10.0))
                        .pb(px(8.0))
                        .text_size(px(11.0))
                        .text_color(palette.muted)
                        .child(status),
                )
            });
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(tile)
            .when_some(text.filter(|_| self.inline_text), |card, text| {
                let (body, truncated) = text_preview_excerpt(text);
                card.child(ReadingScroll {
                    id: "inline-read-file",
                    keyboard: self.keyboard,
                    click_to_scroll: true,
                    focus: palette.info,
                    viewport: div()
                        .debug_selector(|| "inline-read-file".into())
                        .flex()
                        .items_start()
                        .w_full()
                        .min_w_0()
                        .max_h(px(260.0))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(palette.line)
                        .bg(palette.subtle)
                        .px_2()
                        .py_1()
                        .font_family(super::rich_text::CODE_FONT)
                        .text_size(px(12.0))
                        .text_color(palette.text)
                        .when(self.wrap_code, |view| view.whitespace_normal())
                        .when(!self.wrap_code, |view| view.whitespace_nowrap())
                        .child(
                            div()
                                .debug_selector(|| "inline-read-file-content".into())
                                .when(self.wrap_code, |body| body.flex_1().min_w_0())
                                .when(!self.wrap_code, |body| body.flex_none())
                                .child(if body.is_empty() { "空文件" } else { body }.to_owned()),
                        ),
                })
                .when(truncated, |card| {
                    card.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.muted)
                            .child("仅显示文件开头"),
                    )
                })
            })
    }
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
}

fn file_tile(palette: Palette) -> Div {
    div()
        .w(px(FILE_TILE_WIDTH))
        .max_w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .border_1()
        .border_color(palette.line)
        .bg(palette.subtle)
        .rounded(px(8.0))
        .overflow_hidden()
}

fn card_title(kind: Kind, label: &str, subtitle: Option<&str>, palette: Palette) -> Div {
    let accent = kind.accent(palette);
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(7.0))
        .px(px(7.0))
        .py(px(6.0))
        .child(
            div()
                .flex_none()
                .size(px(32.0))
                .rounded(px(6.0))
                .bg(accent.map_or(palette.hover, |accent| {
                    palette.subtle.blend(accent.opacity(0.14))
                }))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(kind.icon(), 18.0, accent.unwrap_or(palette.text))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text)
                        .font_weight(FontWeight::MEDIUM)
                        .child(label.to_owned()),
                )
                .when_some(
                    subtitle.filter(|subtitle| *subtitle != label),
                    |column, subtitle| {
                        column.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(accent.unwrap_or(palette.muted))
                                .child(subtitle.to_owned()),
                        )
                    },
                ),
        )
}

fn action(
    id: &'static str,
    label: &'static str,
    palette: Palette,
    keyboard: bool,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .h(px(29.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .tab_index(0)
        .tab_stop(keyboard)
        .focus(move |button| button.bg(palette.hover))
        .hover(move |button| button.bg(palette.hover))
        .text_size(px(12.0))
        .text_color(palette.text)
        .child(label)
}

fn file_open_button(
    id: &'static str,
    kind: Kind,
    label: &str,
    palette: Palette,
    keyboard: bool,
    url: Option<&str>,
) -> gpui::Stateful<Div> {
    super::navigation::tooltip(
        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .tab_index(0)
            .tab_stop(keyboard)
            .focus(move |file| file.bg(palette.hover))
            .hover(move |file| file.bg(palette.hover))
            .child(card_title(kind, label, None, palette)),
        url.map_or_else(|| format!("{} · {label}", kind.open_label()), str::to_owned),
        palette,
    )
}

fn link_card(kind: Kind, label: &str, url: String, palette: Palette, keyboard: bool) -> Div {
    let copy = CopyButton::link(url.clone(), palette, keyboard);
    file_tile(palette)
        .flex_row()
        .items_center()
        .pr_1()
        .child(
            file_open_button(
                "attachment-open",
                kind,
                label,
                palette,
                keyboard,
                Some(&url),
            )
            .on_click(move |_, window, cx| Shell::open_message_link(&url, window, cx)),
        )
        .child(copy)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ImagePolicy {
    LinksOnly,
    Public,
    Answer,
}

/// Preserve ordinary links in prose and give standalone downloads a card.
pub(super) fn markdown_link(
    children: &[Node],
    palette: Palette,
    keyboard: bool,
    preview_images: ImagePolicy,
) -> Option<Div> {
    if let [
        Node::Image {
            alt,
            project_path: Some(path),
            ..
        },
    ] = children
        && preview_images == ImagePolicy::Public
    {
        return Some(div().min_w_0().child(remote_image::ProjectCard {
            label: if alt.trim().is_empty() {
                path.clone()
            } else {
                alt.clone()
            },
            path: path.clone(),
            palette,
            keyboard,
        }));
    }
    let (kind, label, url) = markdown_attachment(children)?;
    if preview_images != ImagePolicy::LinksOnly && kind == Kind::Image {
        return Some(div().min_w_0().child(remote_image::Card {
            label: label.to_owned(),
            url: url.to_owned(),
            allow_local_share: preview_images == ImagePolicy::Answer,
            palette,
            keyboard,
        }));
    }
    Some(link_card(kind, label, url.to_owned(), palette, keyboard))
}

fn markdown_attachment(children: &[Node]) -> Option<(Kind, &str, &str)> {
    if let [
        Node::Image {
            alt,
            href: Some(url),
            ..
        },
    ] = children
    {
        let label = if alt.trim().is_empty() { "图片" } else { alt };
        return Some((Kind::Image, label, url));
    }
    let [
        Node::Link {
            href: Some(url),
            path: _,
            children,
        },
    ] = children
    else {
        return None;
    };
    let [Node::Text { text: label }] = children.as_slice() else {
        return None;
    };
    let path = url
        .split(['?', '#'])
        .next()?
        .split_once("://")?
        .1
        .split_once('/')?
        .1;
    let kind = attachment_link_kind(path.rsplit('/').next()?)?;
    (!label.trim().is_empty()).then_some((kind, label, url))
}

fn attachment_link_kind(filename: &str) -> Option<Kind> {
    let (_, ext) = filename.rsplit_once('.')?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" => Kind::Image,
        "mp4" | "webm" | "mov" | "ogv" | "m4v" => Kind::Video,
        "mp3" | "wav" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "flac" => Kind::Audio,
        ext => {
            let format = FileFormat::detect(filename, "");
            if format == FileFormat::Generic && !matches!(ext, "txt" | "md") {
                return None;
            }
            Kind::File(format)
        }
    })
}

pub(super) struct ToolImages {
    pub(super) text: String,
    pub(super) blocks: Vec<Value>,
}

pub(super) fn live_tool_images(output: &str) -> Option<ToolImages> {
    let mut result = live_image_result(output)?;
    let content = if result.is_object() && result.get("type").is_none() {
        result.get_mut("content")?.take()
    } else {
        result
    };
    let content = match content {
        Value::Array(content) => content,
        image => vec![image],
    };
    let (blocks, text): (Vec<_>, Vec<_>) = content
        .into_iter()
        .partition(|block| block_kind(block) == Some(Kind::Image));
    let text = text
        .iter()
        .map(work_core::api::events::content_text)
        .collect();
    Some(ToolImages { text, blocks })
}

fn live_image_result(output: &str) -> Option<Value> {
    if !output.trim_start().starts_with(['{', '['])
        || !(output.contains("\"image\"") || output.contains("image/"))
    {
        return None;
    }
    let result = serde_json::from_str(output).ok()?;
    work_core::api::events::has_image_content(&result).then_some(result)
}

pub(super) fn live_tool_has_images(output: &str) -> bool {
    live_image_result(output).is_some()
}

impl Shell {
    pub(super) fn local_image_project(&self) -> Option<Arc<Path>> {
        self.node.as_ref().filter(|node| node.is_local())?;
        self.project
            .and_then(|index| self.snapshot.projects.get(index))
            .map(|project| Arc::<Path>::from(Path::new(&project.path)))
    }

    pub(super) fn user_attachment_cards(
        &self,
        history: &Arc<Vec<Value>>,
        attachments: &[UserAttachment],
        max_width: f32,
        project: Option<Arc<Path>>,
    ) -> Div {
        self.attachment_card_list(
            attachments
                .iter()
                .map(|attachment| attachment.source(history)),
            max_width,
            None,
            false,
            project,
        )
    }

    pub(super) fn attachment_cards(
        &self,
        history: &Arc<Vec<Value>>,
        attachments: &[ContentRef],
        max_width: f32,
    ) -> Div {
        self.preview_attachment_cards(history, attachments, max_width, self.local_image_project())
    }

    pub(super) fn preview_attachment_cards(
        &self,
        history: &Arc<Vec<Value>>,
        attachments: &[ContentRef],
        max_width: f32,
        project: Option<Arc<Path>>,
    ) -> Div {
        self.attachment_card_list(
            Block::history(history, attachments),
            max_width,
            None,
            false,
            project,
        )
    }

    pub(super) fn tool_attachment_cards(
        &self,
        history: &Arc<Vec<Value>>,
        attachments: &[ContentRef],
        live_images: Vec<Value>,
        read_path: Option<&str>,
        snapshot_label: Option<&'static str>,
        max_width: f32,
    ) -> Div {
        let fallback = read_path
            .map(name)
            .filter(|name| !name.is_empty())
            .map(SharedString::from);
        self.attachment_card_list(
            Block::history(history, attachments),
            max_width,
            Some((live_images, fallback, snapshot_label)),
            read_path.is_some(),
            self.local_image_project(),
        )
    }

    fn attachment_card_list(
        &self,
        attachments: impl ExactSizeIterator<Item = Block>,
        max_width: f32,
        tool: Option<(Vec<Value>, Option<SharedString>, Option<&'static str>)>,
        inline_read: bool,
        project: Option<Arc<Path>>,
    ) -> Div {
        let palette = self.palette;
        let (images, fallback_name, snapshot_label) = tool.unwrap_or_default();
        let tiled = attachments.len() + images.len() > 1;
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(8.0))
            .min_w_0()
            .max_w(px(max_width))
            .children(
                attachments
                    .chain(
                        images
                            .into_iter()
                            .map(|block| Block::Inline(Arc::new(block))),
                    )
                    .enumerate()
                    .map(|(index, source)| {
                        let inline_text = inline_read
                            && source
                                .value()
                                .and_then(block_kind)
                                .is_some_and(|kind| matches!(kind, Kind::File(_)))
                            && source.text().is_some();
                        div()
                            .id(("attachment", index))
                            .max_w_full()
                            .min_w_0()
                            .when(inline_text, |card| card.w_full())
                            .child(BlockCard {
                                source,
                                palette,
                                keyboard,
                                project: project.clone(),
                                inline_text,
                                wrap_code: self.preferences.wrap_code,
                                tiled,
                                max_width,
                                fallback_name: fallback_name.clone(),
                                snapshot_label,
                            })
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use work_viewmodel::{
        conversation::transcript_view::{self, Part},
        transcript::TranscriptOrder,
    };

    #[test]
    fn tool_images_keep_encoded_data_out_of_the_visible_output() {
        let image = json!({"type":"image","mediaType":"image/png","data":"image-bytes"});
        for result in [
            json!({"content":[{"type":"text","text":"Caption"}, image.clone()]}),
            json!([{"type":"text","text":"Caption"}, image.clone()]),
            image.clone(),
        ] {
            let preview = live_tool_images(&result.to_string()).unwrap();
            assert_eq!(preview.blocks, std::slice::from_ref(&image));
            assert_eq!(preview.text, if result == image { "" } else { "Caption" });
        }
        let metadata = json!({"content":"Caption", "details":image});
        assert!(live_tool_images(&metadata.to_string()).is_none());
        assert!(!live_tool_has_images(&metadata.to_string()));
        let file = json!({"type":"file", "mimeType":"image/png", "data":"image-bytes"});
        let attachment =
            json!({"type":"attachment", "mediaType":"image/jpeg", "data":"image-bytes"});
        let result = json!({"content":[file, {"type":"text","text":"Caption"}, attachment]});
        assert!(live_tool_has_images(&result.to_string()));
        let preview = live_tool_images(&result.to_string()).unwrap();
        assert_eq!(preview.text, "Caption");
        assert_eq!(preview.blocks, [file, attachment]);
    }

    #[test]
    fn sent_prompt_attachments_restore_native_blocks_for_editing() {
        let text = "\n\n附件 · notes.txt\n原始内容";
        let reference = format!(
            "\n\n项目附件 · slides.pdf\n路径：rpi-attachments/{}/slides.pdf",
            "a".repeat(64)
        );
        for (filename, text) in [("notes.txt", text), ("slides.pdf", reference.as_str())] {
            let attachment = draft_attachment(&json!({"type":"text", "text":text})).unwrap();
            assert_eq!(attachment.name, filename);
            assert_eq!(*attachment.block, PromptBlock::Text { text: text.into() });
        }
        let image = draft_attachment(&json!({
            "type":"image", "mediaType":"image/png", "data":"original-data", "name":"screenshot.png"
        }))
        .unwrap();
        assert_eq!(image.name, "screenshot.png");
        assert_eq!(
            *image.block,
            PromptBlock::Image {
                data: "original-data".into(),
                mime_type: "image/png".into()
            }
        );
        assert!(
            draft_attachment(&json!({"type":"image", "url":"https://example.com/image.png"}))
                .is_none()
        );
    }

    #[test]
    fn sent_text_attachment_previews_and_saves_its_original_contents() {
        let history = Arc::new(vec![json!({"role":"user", "content":[
            {"type":"text", "text":"Please review"},
            {"type":"text", "text":"\n\n附件 · notes.md\n# Example\n资料\n"},
        ]})]);
        let rows = TranscriptOrder::default().update("session", &history, &[]);
        let view = transcript_view::present_with_attachments(
            &rows,
            &history,
            &[],
            None,
            None,
            Default::default(),
            Some(claims),
        );
        let [
            Part::Message {
                text, attachments, ..
            },
        ] = view.parts.as_slice()
        else {
            panic!("expected a user message with its attachment");
        };
        assert_eq!(text, "Please review");
        let [reference] = attachments.as_slice() else {
            panic!("expected one attachment")
        };
        let block = Block::History {
            history,
            reference: *reference,
        };
        assert_eq!(block.text(), Some("# Example\n资料\n"));
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("notes.md");
        save_file(&output, &block, true).unwrap();
        assert!(save_file(&output, &block, false).is_err());
        assert_eq!(
            std::fs::read_to_string(output).unwrap(),
            "# Example\n资料\n"
        );
    }

    #[test]
    fn audio_blocks_keep_their_bytes_and_use_audio_playback_extensions() {
        let bytes = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x40\x1f\x00\x00\x80\x3e\x00\x00\x02\x00\x10\x00data\x00\x00\x00\x00";
        let history = Arc::new(vec![json!({"role":"assistant", "content":[
            {"type":"audio", "mimeType":"audio/wav", "data": STANDARD.encode(bytes)}
        ]})]);
        let rows = TranscriptOrder::default().update("session", &history, &[]);
        let view = transcript_view::present_with_attachments(
            &rows,
            &history,
            &[],
            None,
            None,
            Default::default(),
            Some(claims),
        );
        let [Part::Message { attachments, .. }] = view.parts.as_slice() else {
            panic!("expected an audio-only message");
        };
        let [reference] = attachments.as_slice() else {
            panic!("expected one audio block")
        };
        let block = Block::History {
            history,
            reference: *reference,
        };
        assert!(block_kind(block.value().unwrap()) == Some(Kind::Audio));
        assert!(
            block_kind(&json!({"type":"attachment", "mimeType":"audio/mpeg"})) == Some(Kind::Audio)
        );
        assert_eq!(
            playback_extension(Kind::Audio, "audio/webm; codecs=opus"),
            Some("webm")
        );
        assert_eq!(playback_extension(Kind::Audio, "video/webm"), None);
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("clip.wav");
        save_file(&output, &block, false).unwrap();
        assert_eq!(std::fs::read(output).unwrap(), bytes);
    }

    #[test]
    fn embedded_document_keeps_its_original_bytes_and_cleans_up_on_close() {
        let bytes = b"%PDF-1.4\nfixture\n%%EOF";
        let source = Block::Inline(Arc::new(json!({
            "type":"file", "name":"layout.pdf", "mimeType":"application/pdf", "data": STANDARD.encode(bytes)
        })));
        let OpenAttachment::Temporary(file) = encoded_preview(&source, Some("pdf")).unwrap() else {
            panic!("expected a temporary preview file");
        };
        let path = file.to_path_buf();
        assert_eq!(path.extension().unwrap(), "pdf");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn checkout_source_starts_at_the_requested_line_beyond_the_preview_limit() {
        let text = format!("{}\r\n第二行\nend", "x".repeat(MAX_TEXT_PREVIEW));
        assert!(
            matches!(PreviewContent::source("notes.txt", &text,Some(2)),PreviewContent::Text{body,..} if body=="第二行\nend")
        );
    }

    #[test]
    fn legacy_attachment_paths_still_resolve_from_their_original_storage() {
        let project = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let relative = PathBuf::from(format!("rpi-attachments/{}/notes.txt", "a".repeat(64)));
        for (root, text) in [(project.path(), "project copy"), (work.path(), "work copy")] {
            let path = root.join(&relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        for (reference, text) in [
            (relative.clone(), "project copy"),
            (work.path().join(&relative), "work copy"),
        ] {
            let envelope = format!("\n\n项目附件 · notes.txt\n路径：{}", reference.display());
            let (_, path) = project_attachment(&envelope).unwrap();
            let stored =
                resolve_staged_path(project.path(), Some(work.path()), Path::new(path)).unwrap();
            assert_eq!(std::fs::read_to_string(stored).unwrap(), text);
        }
    }

    #[test]
    fn staged_text_can_be_previewed_and_unknown_files_stay_in_the_project() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        std::fs::write(root.join("notes.txt"), "测试").unwrap();
        std::fs::write(root.join("unknown.bin"), [0, 1, 2]).unwrap();
        assert!(matches!(
            staged_preview(&root, "notes.txt", false).unwrap(),
            OpenAttachment::Preview(PreviewContent::Text { body, truncated: false }) if body == "测试"
        ));
        assert!(matches!(
            staged_preview(&root, "unknown.bin", false).unwrap(),
            OpenAttachment::Preview(PreviewContent::File(Some(path))) if path == root.join("unknown.bin")
        ));
        assert!(staged_preview(&root, "missing", false).is_err());
        assert_eq!(
            system_preview_extension("run.command", "", Kind::File(FileFormat::Generic)),
            None
        );
        assert_eq!(
            system_preview_extension("slides.pptx", "", Kind::File(FileFormat::Presentation))
                .as_deref(),
            Some("pptx")
        );
    }

    #[test]
    fn bitmap_attachments_render_from_project_files_and_inline_blocks() {
        let mut bmp = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(2, 1, image::Rgb([240, 100, 20]))
            .write_to(&mut bmp, ImageFormat::Bmp)
            .unwrap();
        let bytes = bmp.into_inner();
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("sample.bmp"), &bytes).unwrap();
        let OpenAttachment::Preview(PreviewContent::Image(image)) =
            staged_preview(directory.path(), "sample.bmp", false).unwrap()
        else {
            panic!("expected a bitmap preview for a staged attachment");
        };
        assert_eq!(image.as_bytes(0).unwrap()[..4], [20, 100, 240, 255]);
        assert!(staged_raster(directory.path(), "sample.bmp").is_some());
        assert!(staged_raster(directory.path(), "../sample.bmp").is_none());
        let format = image_format("image/bmp").unwrap();
        assert!(decode_image(&STANDARD.encode(bytes), Some(format), PREVIEW_IMAGE_SIDE).is_some());
    }

    #[test]
    fn scaled_preview_preserves_color_and_transparency() {
        for transparent in [false, true] {
            let color = |x, y| [(x * 17) as u8, (y * 29) as u8, ((x + y) * 9) as u8];
            let original = if transparent {
                image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(101, 27, |x, y| {
                    let [r, g, b] = color(x, y);
                    image::Rgba([r, g, b, (x * y) as u8])
                }))
            } else {
                image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(101, 27, |x, y| {
                    image::Rgb(color(x, y))
                }))
            };
            let mut png = Cursor::new(Vec::new());
            original.write_to(&mut png, ImageFormat::Png).unwrap();
            let expected = image::DynamicImage::ImageRgba8(original.into_rgba8())
                .thumbnail(16, 16)
                .into_rgba8();
            let actual = scaled_raster(png.get_ref(), ImageFormat::Png, 16).unwrap();
            assert_eq!(actual.size(0).width.0 as u32, expected.width());
            assert_eq!(actual.size(0).height.0 as u32, expected.height());
            let (pixels, remainder) = actual.as_bytes(0).unwrap().as_chunks::<4>();
            assert!(remainder.is_empty());
            for (&bgra, rgba) in pixels.iter().zip(expected.pixels()) {
                let [r, g, b, a] = rgba.0;
                assert_eq!(bgra, [b, g, r, if transparent { a } else { 255 }]);
            }
        }
    }

    #[test]
    fn thumbnail_identity_distinguishes_siblings_and_replaced_snapshots() {
        let mut history = Arc::new(vec![json!({"role":"user", "content":[
            {"type":"image", "data":"AAAA"}, {"type":"image", "data":"BBBB"},
        ]})]);
        let rows = TranscriptOrder::default().update("session", &history, &[]);
        let view = transcript_view::present_with_attachments(
            &rows,
            &history,
            &[],
            None,
            None,
            Default::default(),
            Some(claims),
        );
        let [Part::Message { attachments, .. }] = view.parts.as_slice() else {
            panic!("missing images")
        };
        let block = |history: &Arc<Vec<Value>>, i: usize| Block::History {
            history: history.clone(),
            reference: attachments[i],
        };
        let origin = ImageOrigin::from_block(&block(&history, 0));
        assert!(origin.matches(&block(&history, 0)));
        assert!(!origin.matches(&block(&history, 1)));
        assert_eq!(Arc::strong_count(&history), 1);
        Arc::make_mut(&mut history)[0]["content"][0]["data"] = json!("CCCC");
        assert!(!origin.matches(&block(&history, 0)));
        let inline = Block::Inline(Arc::new(json!({"data":"CCCC"})));
        let owner = ImageOrigin::from_block(&inline);
        assert!(owner.matches(&inline.clone()));
        assert!(!owner.matches(&Block::Inline(Arc::new(json!({"data":"DDDD"})))));
    }

    #[test]
    fn thumbnail_reuses_encoded_contents_across_snapshot_owners() {
        let source = |encoded: &str, format| {
            let block = Block::Inline(Arc::new(json!({"data":encoded})));
            ThumbnailSource::new(&block, encoded, format)
        };
        let previous = source("AAAA", Some(ImageFormat::Png));
        let next = source("AAAA", Some(ImageFormat::Png));
        assert!(previous.same_image(&next));
        assert!(!previous.same_image(&source("AAAB", Some(ImageFormat::Png))));
        assert!(!previous.same_image(&source("AAAA", Some(ImageFormat::Jpeg))));
    }

    #[test]
    fn invalid_attachment_at_the_end_leaves_the_destination_intact() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("existing.pdf");
        std::fs::write(&path, b"existing").unwrap();
        for ending in ["AB==", "AA=A", "AA", "YQ==AAAA"] {
            let encoded = format!("{}{ending}", "YWJj".repeat(32_768));
            let block = Block::Inline(Arc::new(json!({"data": encoded})));
            assert!(save_file(&path, &block, false).is_err(), "{ending}");
            assert_eq!(std::fs::read(&path).unwrap(), b"existing");
        }
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn raster_preview_checks_the_declared_format_and_bounds() {
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([240, 100, 20, 255]))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let encoded = STANDARD.encode(png.into_inner());
        let preview = encoded_raster(&encoded, "image/png").unwrap();
        assert!(encoded_raster(&encoded, "").is_some());
        assert_eq!(preview.as_bytes(0).unwrap()[..4], [20, 100, 240, 255]);
        assert!(encoded_raster(&encoded, "image/jpeg").is_none());
        assert!(encoded_raster("data:image/png;base64,....", "image/png").is_none());
        assert!(decode("AAAA", 2).is_none());
    }
}
