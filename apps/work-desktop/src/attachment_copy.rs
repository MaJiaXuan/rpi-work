//! Copy the original attachment, independent of the preview's size and lifetime.
use super::*;
use std::io::{ErrorKind, Result};
use std::time::Duration;

#[derive(Default)]
struct ClipboardOwner {
    revision: u64,
    // File-list clipboards refer to paths. Keep the exported file available
    // after the message and its window have disappeared.
    directory: Option<tempfile::TempDir>,
}
impl Global for ClipboardOwner {}

enum Payload {
    Image(image::RgbaImage),
    File(PathBuf, Option<tempfile::TempDir>),
    Link(String),
}

impl Payload {
    fn write(self, owner: &mut ClipboardOwner) -> std::result::Result<(), arboard::Error> {
        let mut clipboard = arboard::Clipboard::new()?;
        owner.directory = match self {
            Self::Image(image) => {
                clipboard.set_image(arboard::ImageData {
                    width: image.width() as usize,
                    height: image.height() as usize,
                    bytes: image.into_raw().into(),
                })?;
                None
            }
            Self::File(path, directory) => {
                clipboard.set().file_list(&[path])?;
                directory
            }
            Self::Link(url) => {
                clipboard.set_text(url)?;
                None
            }
        };
        Ok(())
    }
}

#[derive(Clone)]
enum Source {
    Image(Arc<Vec<u8>>),
    Attachment {
        block: Block,
        project: Option<Arc<Path>>,
        label: String,
        image: bool,
    },
    Link(String),
}

impl Source {
    fn prepare(self) -> Result<Payload> {
        let (block, project, label, image) = match self {
            Self::Link(url) => return Ok(Payload::Link(url)),
            Self::Image(bytes) => return image_payload(&bytes),
            Self::Attachment {
                block,
                project,
                label,
                image,
            } => (block, project, label, image),
        };
        let value = block.value().ok_or(ErrorKind::NotFound)?;
        let path = project_file_block(value)
            .map(|(_, relative)| {
                staged_path(project.as_deref().ok_or(ErrorKind::NotFound)?, relative)
            })
            .transpose()?;
        if image {
            let bytes = if let Some(path) = path {
                let mut bytes = Vec::new();
                std::fs::File::open(path)?
                    .take((MAX_FILE_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)?;
                if bytes.len() > MAX_FILE_BYTES {
                    return Err(ErrorKind::InvalidData.into());
                }
                bytes
            } else {
                block
                    .encoded()
                    .and_then(|data| decode(data, MAX_FILE_BYTES))
                    .ok_or(ErrorKind::InvalidData)?
            };
            return image_payload(&bytes);
        }
        if let Some(path) = path {
            return Ok(Payload::File(path, None));
        }
        let directory = tempfile::Builder::new()
            .prefix("work-attachment-")
            .tempdir()?;
        let filename = name(&label);
        let path = directory.path().join(if filename.is_empty() {
            "attachment"
        } else {
            &filename
        });
        save_file(
            &path,
            &block,
            block.text().is_some() && block.encoded().is_none(),
        )?;
        Ok(Payload::File(path, Some(directory)))
    }
}

fn image_payload(bytes: &[u8]) -> Result<Payload> {
    let format = image::guess_format(bytes)
        .ok()
        .filter(|&f| supports_raster(f))
        .ok_or(ErrorKind::InvalidData)?;
    Ok(Payload::Image(
        decode_raster(bytes, format)
            .ok_or(ErrorKind::InvalidData)?
            .into_rgba8(),
    ))
}

#[derive(IntoElement)]
pub(super) struct CopyButton {
    source: Source,
    palette: Palette,
    keyboard: bool,
}

impl CopyButton {
    pub(super) fn attachment(card: &BlockCard, label: &str, image: bool) -> Self {
        Self {
            source: Source::Attachment {
                block: card.source.clone(),
                project: card.project.clone(),
                label: label.to_owned(),
                image,
            },
            palette: card.palette,
            keyboard: card.keyboard,
        }
    }

    pub(super) fn image(bytes: Arc<Vec<u8>>, palette: Palette, keyboard: bool) -> Self {
        Self {
            source: Source::Image(bytes),
            palette,
            keyboard,
        }
    }

    pub(super) fn link(url: String, palette: Palette, keyboard: bool) -> Self {
        Self {
            source: Source::Link(url),
            palette,
            keyboard,
        }
    }
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_state(cx, |_, _| (0_u64, None::<bool>));
        let palette = self.palette;
        let (glyph, color, label) = match state.read(cx).1 {
            Some(true) => ("check", palette.info, "已复制"),
            Some(false) => (
                "circle-help",
                palette.warning,
                "复制失败，请检查原文件是否可用",
            ),
            None => (
                if matches!(self.source, Source::Link(_)) {
                    "link"
                } else {
                    "copy"
                },
                palette.muted,
                match self.source {
                    Source::Link(_) => "复制链接",
                    Source::Image(_) | Source::Attachment { image: true, .. } => "复制图片",
                    _ => "复制文件",
                },
            ),
        };
        super::super::navigation::tooltip(
            div()
                .id("copy-attachment")
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(25.))
                .rounded(px(5.))
                .cursor_pointer()
                .tab_index(0)
                .tab_stop(self.keyboard)
                .hover(|b| b.bg(palette.hover))
                .focus(|b| b.bg(palette.hover))
                .child(icon(glyph, 14., color))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let owner = cx.default_global::<ClipboardOwner>();
                    owner.revision = owner.revision.wrapping_add(1);
                    let revision = owner.revision;
                    let source = self.source.clone();
                    let task = cx
                        .background_executor()
                        .spawn(async move { source.prepare() });
                    let state = state.downgrade();
                    cx.spawn(async move |cx| {
                        let result = task.await;
                        let _ = cx.update(|cx| {
                            let owner = cx.default_global::<ClipboardOwner>();
                            if owner.revision != revision {
                                return;
                            }
                            let ok = result.is_ok_and(|payload| payload.write(owner).is_ok());
                            let _ = state.update(cx, |s, cx| {
                                *s = (revision, Some(ok));
                                cx.notify();
                            });
                        });
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        let _ = state.update(cx, |s, cx| {
                            if s.0 == revision {
                                s.1 = None;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }),
            label,
            palette,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inline(value: Value, label: &str, image: bool) -> Source {
        Source::Attachment {
            block: Block::Inline(Arc::new(value)),
            label: label.to_owned(),
            project: None,
            image,
        }
    }

    #[test]
    fn image_copy_keeps_original_dimensions_and_rgba_channels() {
        let mut data = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1400, 2, image::Rgba([230, 70, 9, 153]))
            .write_to(&mut data, ImageFormat::Png)
            .unwrap();
        let Payload::Image(original) = Source::Image(data.get_ref().clone().into())
            .prepare()
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(original.dimensions(), (1400, 2));
        assert_eq!(original.get_pixel(0, 0).0, [230, 70, 9, 153]);
        let source = inline(
            json!({"type":"image","mimeType":"image/png",
            "data":STANDARD.encode(data.into_inner())}),
            "photo.png",
            true,
        );
        let Payload::Image(image) = source.prepare().unwrap() else {
            panic!()
        };
        assert_eq!(image.dimensions(), (1400, 2));
        assert_eq!(image.get_pixel(0, 0).0, [230, 70, 9, 153]);
        assert!(
            inline(json!({"data":"bad base64!"}), "x", true)
                .prepare()
                .is_err()
        );
    }

    #[test]
    fn file_copy_keeps_full_contents_and_exports_only_inside_its_private_directory() {
        let text = "资料".repeat(12000);
        let value = json!({"type":"text","text":format!("\n\n附件 · notes.md\n{text}")});
        let Payload::File(path, Some(dir)) =
            inline(value, "../../notes.md", false).prepare().unwrap()
        else {
            panic!()
        };
        assert_eq!(path, dir.path().join("notes.md"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        drop(dir);
        assert!(!path.exists());
        let binary = json!({"type":"file","data":STANDARD.encode([0,255,4])});
        let Payload::File(path, Some(_dir)) =
            inline(binary, "binary.bin", false).prepare().unwrap()
        else {
            panic!()
        };
        assert_eq!(std::fs::read(path).unwrap(), [0, 255, 4]);
    }

    #[test]
    fn project_copy_requires_the_original_project_and_an_existing_file() {
        let root = tempfile::tempdir().unwrap();
        let relative = format!("rpi-attachments/{}/notes.txt", "a".repeat(64));
        let path = root.path().join(&relative);
        let source = inline(
            json!({"type":"text","text":format!("\n\n项目附件 · notes.txt\n路径：{relative}")}),
            "notes.txt",
            false,
        );
        assert!(source.clone().prepare().is_err());
        let mut local = source;
        if let Source::Attachment { project, .. } = &mut local {
            *project = Some(root.path().into());
        }
        assert!(local.clone().prepare().is_err());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "ok").unwrap();
        let Payload::File(actual, None) = local.prepare().unwrap() else {
            panic!()
        };
        assert_eq!(actual, path.canonicalize().unwrap());
    }
}
