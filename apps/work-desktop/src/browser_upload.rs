//! The toolbar and desktop tool use the same native picker and page handoff.
use std::{io::Read, path::Path, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{Context, Div, PathPromptOptions, PromptButton, PromptLevel, Window, prelude::*};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{Shell, interaction::Sender};
use crate::shell::{desktop_tools::Action, settings::Locale, workbench::Workbench};

const LIMIT: u64 = 16 * 1024 * 1024;
const SCRIPT: &str = include_str!("browser_upload.js");

pub(super) struct Upload {
    tab: u64,
    url: String,
    revision: u64,
    status: &'static str,
    error: Option<String>,
}

fn read_image(path: &Path, locale: Locale) -> Result<Value, String> {
    let invalid = locale.text(
        "请选择不超过 16 MiB 的 PNG、JPEG、GIF、WebP 或 BMP 图片。",
        "Choose a PNG, JPEG, GIF, WebP or BMP image up to 16 MiB.",
    );
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.contains(char::is_control))
        .ok_or(invalid)?;
    let file = std::fs::File::open(path).map_err(|_| invalid)?;
    let meta = file.metadata().map_err(|_| invalid)?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(invalid.into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid)?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid.into());
    }
    let format = image::guess_format(&bytes).map_err(|_| invalid)?;
    if !matches!(
        format,
        image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::Gif
            | image::ImageFormat::WebP
            | image::ImageFormat::Bmp
    ) {
        return Err(invalid.into());
    }
    image::ImageReader::with_format(std::io::Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|_| invalid)?;
    Ok(json!({"name":name, "type":format.to_mime_type(), "data":STANDARD.encode(bytes)}))
}

async fn page_result(
    rx: oneshot::Receiver<Result<Vec<u8>, String>>,
    executor: &gpui::BackgroundExecutor,
    expected: &[u8],
    locale: Locale,
) -> Result<(), String> {
    let failed = locale.text(
        "网页未能完成图片选择。",
        "The page could not attach the image.",
    );
    // Only page callbacks have a deadline. The person selecting a file can take their time.
    let result =
        match futures_util::future::select(rx, executor.timer(Duration::from_secs(20))).await {
            futures_util::future::Either::Left((result, _)) => result.map_err(|_| failed)??,
            futures_util::future::Either::Right(_) => {
                return Err(locale
                    .text(
                        "等待网页响应超时，请核对页面后再重试。",
                        "Page response timed out. Check the page before retrying.",
                    )
                    .into());
            }
        };
    if result == expected {
        return Ok(());
    }
    Err(match result.as_slice() {
        b"missing" => locale.text(
            "没有找到文件框，请先打开网页的图片上传区域。",
            "No file input found. Open the page's image upload area first.",
        ),
        b"ambiguous" => locale.text(
            "有多个文件框，请点击网页上的上传按钮或用 selector 指定一个。",
            "Multiple file inputs. Use the site's upload button or specify a unique selector.",
        ),
        b"selector" | b"unsupported" => locale.text(
            "请选择一个可用的文件上传控件。",
            "Choose one enabled file input.",
        ),
        b"format" => locale.text(
            "此网页不接受该图片格式。",
            "This page does not accept that image format.",
        ),
        b"changed" => locale.text(
            "网页或文件框已变更，请重新选择。",
            "The page or file input changed. Select again.",
        ),
        _ => failed,
    }
    .into())
}

impl Shell {
    pub(in crate::shell) fn browser_upload_control(
        &self,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let id = self.selected_browser_tab()?;
        self.browser_link(id)?;
        #[cfg(not(target_os = "macos"))]
        if !super::system::can_embed() {
            return None;
        }
        Some(
            self.navigation_tooltip(
                self.navigation_control(
                    self.icon_button("browser-upload-image", "image", 26.),
                    self.project_keyboard_enabled(),
                ),
                self.tr("上传本地图片", "Upload Local Image"),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                if let Err(error) = shell.start_browser_upload(id, None, None, false, window, cx) {
                    shell.show_workbench_notice(error, Duration::from_secs(5), cx);
                }
            })),
        )
    }

    pub(in crate::shell) fn browser_upload_status(&self, id: u64) -> Value {
        match &self.browser.upload {
            Some(state)
                if state.tab == id
                    && state.revision == self.navigation_revision
                    && self.browser_link(id).as_ref() == Some(&state.url) =>
            {
                json!({"id":id,"status":state.status,"error":state.error})
            }
            _ => json!({"id":id,"status":"idle"}),
        }
    }

    fn upload_script(
        &self,
        id: u64,
        script: &str,
        tx: Sender,
        window: &Window,
    ) -> Result<(), String> {
        self.check_visible_browser(id, window)?;
        let surface = self.tool_surface(id)?;
        surface
            .page_size()
            .ok_or("The webpage must be visible and loaded")?;
        surface.page_operation(script, tx)
    }

    pub(in crate::shell) fn start_browser_upload(
        &mut self,
        id: u64,
        selector: Option<&str>,
        project_image: Option<std::path::PathBuf>,
        from_tool: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self
            .browser
            .upload
            .as_ref()
            .is_some_and(|u| u.status == "pending")
        {
            return Err(self
                .tr(
                    "请先完成当前的图片选择。",
                    "Finish the current image selection first.",
                )
                .into());
        }
        let url = self.browser_link(id).ok_or("Open an HTTP(S) page first")?;
        let origin = reqwest::Url::parse(&url)
            .map_err(|_| "Invalid page URL")?
            .origin()
            .ascii_serialization();
        let profile = self.browser_profile_name(self.tool_surface(id)?.profile());
        let mut args =
            json!({"url":url,"selector":selector,"token":uuid::Uuid::new_v4().to_string()});
        let (tx, ready) = oneshot::channel();
        self.upload_script(id, &format!("{SCRIPT}({args})"), tx, window)?;
        let revision = self.navigation_revision;
        let locale = self.preferences.locale;
        let owner = cx.entity_id();
        let executor = cx.background_executor().clone();
        self.browser.upload = Some(Upload {
            tab: id,
            url: url.clone(),
            revision,
            status: "pending",
            error: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let changed = locale.text(
                "网页或会话已切换，已取消上传。",
                "Page or conversation changed. Upload cancelled.",
            );
            let current = |window: &Window, cx: &gpui::App| {
                let view = this.upgrade().ok_or(changed)?;
                let shell = view.read(cx);
                if !Workbench::shows(owner, window, cx)
                    || shell.navigation_revision != revision
                    || shell.browser_link(id).as_ref() != Some(&url)
                    || (from_tool
                        && shell
                            .preferences
                            .disabled_desktop_actions
                            .contains(Action::UploadImage.id()))
                {
                    return Err(changed.to_owned());
                }
                shell.check_visible_browser(id, window)?;
                Ok(view)
            };
            let operation = async {
                page_result(ready, &executor, b"ready", locale).await?;
                let path = match project_image {
                    Some(path) => path,
                    None => {
                        let prompt = cx
                            .update(|window, cx| {
                                current(window, cx)?;
                                Ok::<_, String>(cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: false,
                                    prompt: Some(locale.text("选择图片", "Choose Image").into()),
                                }))
                            })
                            .map_err(|_| changed)??;
                        match prompt.await {
                            Ok(Ok(selection)) => {
                                let Some(path) = selection.and_then(|mut paths| paths.pop()) else {
                                    return Ok("cancelled");
                                };
                                path
                            }
                            _ => {
                                return Err(locale
                                    .text("无法打开选图窗口。", "Could not open the image picker.")
                                    .to_owned());
                            }
                        }
                    }
                };
                let detail = format!(
                    "{origin} · {profile}\n{}\n\n{}",
                    path.display(),
                    locale.text(
                        "网页收到图片后可能立即上传。",
                        "The site may upload the image immediately."
                    )
                );
                let script = executor
                    .spawn(async move {
                        args["image"] = read_image(&path, locale)?;
                        Ok::<_, String>(format!("{SCRIPT}({args})"))
                    })
                    .await?;
                let confirm = cx
                    .update(|window, cx| {
                        current(window, cx)?;
                        Ok::<_, String>(
                            window.prompt(
                                PromptLevel::Warning,
                                locale.text(
                                    "将这张图片提供给网页？",
                                    "Share this image with the page?",
                                ),
                                Some(&detail),
                                &[
                                    PromptButton::ok(locale.text("上传图片", "Upload Image")),
                                    PromptButton::cancel(locale.text("取消", "Cancel")),
                                ],
                                cx,
                            ),
                        )
                    })
                    .map_err(|_| changed)??;
                if confirm.await != Ok(0) {
                    return Ok("cancelled");
                }
                let (tx, result) = oneshot::channel();
                cx.update(|window, cx| {
                    current(window, cx)?
                        .read(cx)
                        .upload_script(id, &script, tx, window)
                })
                .map_err(|_| changed)??;
                page_result(result, &executor, b"attached", locale).await?;
                Ok("attached")
            };
            let result = operation.await;
            let _ = this.update(cx, |shell, cx| {
                let Some(upload) = shell.browser.upload.as_mut() else {
                    return;
                };
                let message = match result {
                    Ok(status) => {
                        upload.status = status;
                        if status == "cancelled" {
                            return;
                        }
                        locale
                            .text(
                                "图片已交给网页，请在网页中核对。",
                                "Image attached. Check the page for the result.",
                            )
                            .to_owned()
                    }
                    Err(error) => {
                        upload.status = "failed";
                        upload.error = Some(error.clone());
                        error
                    }
                };
                shell.show_workbench_notice(message, Duration::from_secs(5), cx);
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_image_uses_file_content_and_never_sends_the_local_path() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("图.png");
        let bytes = include_bytes!("../../../assets/branding/rpi-256.png");
        std::fs::write(&path, bytes).unwrap();
        let image = read_image(&path, Locale::ZhCn).unwrap();
        assert_eq!(
            image,
            json!({"name":"图.png", "type":"image/png", "data":STANDARD.encode(bytes)})
        );
        std::fs::write(&path, b"not an image").unwrap();
        assert!(read_image(&path, Locale::ZhCn).is_err());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(LIMIT + 1)
            .unwrap();
        assert!(read_image(&path, Locale::ZhCn).is_err());
        assert!(read_image(root.path(), Locale::ZhCn).is_err());
    }
}
