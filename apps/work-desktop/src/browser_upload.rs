//! The toolbar and desktop tools share a native picker, confirmation and page handoff.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{Context, Div, PathPromptOptions, PromptButton, PromptLevel, Window, prelude::*};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Profile, Shell, interaction::Sender};
use crate::shell::{desktop_tools::Action, settings::Locale, workbench::Workbench};

#[path = "browser_upload_files.rs"]
mod files;

const SCRIPT: &str = include_str!("browser_upload.js");

// Never serialized. Only the extra native prompt button can create a grant.
#[derive(PartialEq)]
pub(super) struct Grant {
    session: String,
    revision: u64,
    epoch: u64,
    origin: String,
    profile: Profile,
    directory: PathBuf,
    action: Action,
}

fn common_directory(paths: &[PathBuf]) -> Option<&Path> {
    let directory = paths.first()?.parent()?;
    paths
        .iter()
        .all(|path| path.parent() == Some(directory))
        .then_some(directory)
}

pub(super) struct Upload {
    token: Uuid,
    tab: u64,
    url: String,
    profile: Profile,
    revision: u64,
    tool: Option<(Action, u64)>,
    status: &'static str,
    error: Option<String>,
}

impl Upload {
    fn valid(&self, shell: &Shell) -> bool {
        self.revision == shell.navigation_revision
            && shell.selected_browser_tab() == Some(self.tab)
            && self.tool.is_none_or(|(action, epoch)| {
                !shell.browser.paused
                    && shell.browser.automation_epoch == epoch
                    && !shell
                        .preferences
                        .disabled_desktop_actions
                        .contains(action.id())
            })
            && shell.browser_link(self.tab).as_ref() == Some(&self.url)
            && shell
                .tool_surface(self.tab)
                .is_ok_and(|surface| surface.profile() == self.profile)
    }
}

async fn page_result(
    rx: oneshot::Receiver<Result<Vec<u8>, String>>,
    executor: &gpui::BackgroundExecutor,
    expected: &[u8],
    locale: Locale,
) -> Result<bool, String> {
    let failed = locale.text(
        "网页未能完成文件选择。",
        "The page could not attach the files.",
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
        return Ok(false);
    }
    if expected == b"ready" && result == b"ready_multiple" {
        return Ok(true);
    }
    Err(match result.as_slice() {
        b"missing" => locale.text(
            "没有找到文件框，请先打开网页的文件上传区域。",
            "No file input found. Open the page's file upload area first.",
        ),
        b"ambiguous" => locale.text(
            "有多个文件框，请点击网页上的上传按钮或用 selector 指定一个。",
            "Multiple file inputs. Use the site's upload button or specify a unique selector.",
        ),
        b"selector" | b"unsupported" => locale.text(
            "请选择一个可用的文件上传控件。",
            "Choose one enabled file input.",
        ),
        b"multiple" => locale.text(
            "该控件不支持多个文件。",
            "This input only accepts one file.",
        ),
        b"format" => locale.text(
            "此网页不接受所选文件格式。",
            "This page does not accept all selected file types.",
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
                    self.icon_button("browser-upload-file", "file-text", 26.),
                    self.project_keyboard_enabled(),
                ),
                self.tr("上传本地文件", "Upload Local Files"),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                if let Err(error) = shell.start_file_upload(id, None, None, None, window, cx) {
                    shell.show_workbench_notice(error, Duration::from_secs(5), cx);
                }
            })),
        )
    }

    pub(super) fn active_upload_grant(&self, id: u64) -> Option<Value> {
        let grant = self.browser.upload_grant.as_ref()?;
        let session = self.snapshot.sessions.get(self.session?)?;
        let project = self.snapshot.projects.get(self.project?)?;
        let origin = reqwest::Url::parse(&self.browser_link(id)?)
            .ok()?
            .origin()
            .ascii_serialization();
        if session.deleted
            || project.removed
            || session.project_id != project.id
            || grant.session != session.id
            || grant.origin != origin
            || grant.profile != self.tool_surface(id).ok()?.profile()
            || grant.epoch != self.browser.automation_epoch
            || grant.revision != self.navigation_revision
            || self
                .preferences
                .disabled_desktop_actions
                .contains(grant.action.id())
        {
            return None;
        }
        let directory = grant
            .directory
            .strip_prefix(Path::new(&project.path))
            .ok()?;
        let directory = if directory.as_os_str().is_empty() {
            Path::new(".")
        } else {
            directory
        };
        Some(json!({"action":grant.action.id(), "origin":origin, "directory":directory}))
    }

    pub(in crate::shell) fn browser_upload_status(&self, id: u64) -> Value {
        match &self.browser.upload {
            Some(state)
                if state.tab == id
                    && state.revision == self.navigation_revision
                    && self.browser_link(id).as_ref() == Some(&state.url) =>
            {
                if state.status == "pending" && !state.valid(self) {
                    return json!({"id":id,"status":"cancelled","error":null});
                }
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
            .filter(|&(w, h)| w > 0 && h > 0)
            .ok_or("The webpage must be visible and loaded")?;
        surface.page_operation(script, tx)
    }

    pub(in crate::shell) fn start_file_upload(
        &mut self,
        id: u64,
        selector: Option<&str>,
        paths: Option<Vec<PathBuf>>,
        source: Option<(Action, Option<std::sync::Arc<()>>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<&'static str, String> {
        let locale = self.preferences.locale;
        let action = source.as_ref().map(|(action, _)| *action);
        let panel = source.and_then(|(_, panel)| panel);
        if let Some(action) = action
            && (!matches!(action, Action::UploadImage | Action::UploadFile)
                || self.browser.paused
                || self
                    .preferences
                    .disabled_desktop_actions
                    .contains(action.id()))
        {
            return Err(locale
                .text(
                    "上传操作已暂停或禁用。",
                    "Upload automation is paused or disabled.",
                )
                .into());
        }
        if self
            .browser
            .upload
            .as_ref()
            .is_some_and(|u| u.status == "pending" && u.valid(self))
        {
            return Err(locale
                .text(
                    "请先完成当前的文件选择。",
                    "Finish the current file selection first.",
                )
                .into());
        }
        if selector.is_some_and(|s| s.trim().is_empty() || s.len() > 1024 || s.contains('\0')) {
            return Err("A CSS selector must contain 1 to 1024 bytes".into());
        }
        let image = action == Some(Action::UploadImage);
        let url = self.browser_link(id).ok_or("Open an HTTP(S) page first")?;
        let parsed = reqwest::Url::parse(&url).map_err(|_| "Invalid page URL")?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
            return Err("Open an HTTP(S) page first".into());
        }
        let origin = parsed.origin().ascii_serialization();
        let profile = self.tool_surface(id)?.profile();
        let profile_name = self.browser_profile_name(profile);
        let revision = self.navigation_revision;
        let epoch = self.browser.automation_epoch;
        let (project, grant) = if let Some(paths) = paths.as_deref() {
            files::check_count(paths.len(), image, locale)?;
            let project = self
                .project
                .and_then(|i| self.snapshot.projects.get(i))
                .filter(|p| !p.removed)
                .ok_or("No project selected")?;
            let grant = action
                .zip(common_directory(paths))
                .and_then(|(action, directory)| {
                    let session = self.snapshot.sessions.get(self.session?)?;
                    if session.deleted || session.project_id != project.id {
                        return None;
                    }
                    Some(Grant {
                        session: session.id.clone(),
                        revision,
                        epoch,
                        origin: origin.clone(),
                        profile,
                        directory: directory.to_owned(),
                        action,
                    })
                });
            (Some(PathBuf::from(&project.path)), grant)
        } else {
            (None, None)
        };
        let authorized = grant.is_some() && grant == self.browser.upload_grant;
        let status = if paths.is_none() {
            "awaiting_user_input"
        } else if authorized {
            "pending"
        } else {
            "awaiting_confirmation"
        };
        let token = Uuid::new_v4();
        let mut args = json!({"url":url,"origin":origin,"selector":selector,"token":token.to_string(),
            "count":paths.as_ref().map(Vec::len),"picker":paths.is_none() && !image});
        let (tx, ready) = oneshot::channel();
        self.upload_script(id, &format!("{SCRIPT}({args})"), tx, window)?;
        let owner = cx.entity_id();
        let executor = cx.background_executor().clone();
        self.browser.upload = Some(Upload {
            token,
            tab: id,
            url,
            profile,
            revision,
            tool: action.map(|action| (action, epoch)),
            status: "pending",
            error: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let changed = locale.text(
                "网页、会话或授权已变更，已取消上传。",
                "Page, conversation or permission changed. Upload cancelled.",
            );
            let current = |window: &Window, cx: &gpui::App| {
                let view = this.upgrade().ok_or(changed)?;
                let shell = view.read(cx);
                if !Workbench::shows(owner, window, cx)
                    || !shell
                        .browser
                        .upload
                        .as_ref()
                        .is_some_and(|u| u.token == token && u.valid(shell))
                    || panel.as_ref().is_some_and(|token| !shell.plugin_browser_bound(id) || !shell.live_inspector(token, window))
                    || (authorized && shell.browser.upload_grant != grant)
                {
                    return Err(changed.to_owned());
                }
                shell.check_visible_browser(id, window)?;
                Ok(view)
            };
            let mut remember = false;
            let operation = async {
                let multiple = page_result(ready, &executor, b"ready", locale).await?;
                let paths = match paths {
                    Some(paths) => paths,
                    None => {
                        let title = if image {
                            locale.text("选择图片", "Choose Image")
                        } else {
                            locale.text("选择文件", "Choose Files")
                        };
                        let prompt = cx
                            .update(|window, cx| {
                                current(window, cx)?;
                                Ok::<_, String>(cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: multiple && !image,
                                    prompt: Some(title.into()),
                                }))
                            })
                            .map_err(|_| changed)??;
                        match prompt.await {
                            Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
                            Ok(Ok(_)) => return Ok("cancelled"),
                            _ => {
                                return Err(locale
                                    .text("无法打开文件选择窗口。", "Could not open the file picker.")
                                    .to_owned());
                            }
                        }
                    }
                };
                cx.update(|window, cx| current(window, cx).map(|_| ()))
                    .map_err(|_| changed)??;
                let (paths, script) = executor
                    .spawn(async move {
                        let mut paths = paths;
                        args["files"] = files::prepare(&mut paths, project.as_deref(), image, locale)?;
                        Ok::<_, String>((paths, format!("{SCRIPT}({args})")))
                    })
                    .await?;
                if !authorized {
                    let mut detail = format!(
                        "{origin} · {profile_name}\n{}\n",
                        locale.text(
                            "网页收到文件后可能立即上传。",
                            "The site may upload the files immediately."
                        )
                    );
                    let mut buttons = vec![PromptButton::ok(locale.text("仅本次上传", "Upload Once"))];
                    if let Some(scope) = &grant {
                        detail.push_str(if image {
                                    locale.text("\n授权后，本次会话可将该目录直属图片提供给上述网站和容器，无需再次确认。\n", "\nAllow this conversation to share images directly in this folder with this site and profile without asking again.\n")
                                } else {
                                    locale.text("\n授权后，本次会话可将该目录直属文件提供给上述网站和容器，无需再次确认。\n", "\nAllow this conversation to share files directly in this folder with this site and profile without asking again.\n")
                                });
                        detail.push_str(&scope.directory.to_string_lossy());
                        buttons.push(PromptButton::new(
                            locale.text("上传并授权此目录", "Upload and Allow Folder"),
                        ));
                    }
                    buttons.push(PromptButton::cancel(locale.text("取消", "Cancel")));
                    detail.push_str("\n\n");
                    for path in &paths {
                        detail.push_str(&path.to_string_lossy());
                        detail.push('\n');
                    }
                    let confirm = cx
                        .update(|window, cx| {
                            current(window, cx)?;
                            Ok::<_, String>(window.prompt(
                                PromptLevel::Warning,
                                if image {
                                    locale.text("将这张图片提供给网页？", "Share this image with the page?")
                                } else {
                                    locale.text(
                                        "将所选文件提供给网页？",
                                        "Share selected files with the page?",
                                    )
                                },
                                Some(&detail),
                                &buttons,
                                cx,
                            ))
                        })
                        .map_err(|_| changed)??;
                    match confirm.await {
                        Ok(0) => (),
                        Ok(1) if grant.is_some() => remember = true,
                        _ => return Ok("cancelled"),
                    }
                }
                // Recheck the request after the native answer, immediately before sending bytes.
                let (tx, result) = oneshot::channel();
                cx.update(|window, cx| {
                    current(window, cx)?
                        .read(cx)
                        .upload_script(id, &script, tx, window)
                })
                .map_err(|_| changed)??;
                drop(script);
                page_result(result, &executor, b"attached", locale).await?;
                cx.update(|window, cx| current(window, cx).map(|_| ()))
                    .map_err(|_| changed)??;
                Ok("attached")
            };
            let result: Result<&'static str, String> = operation.await;
            let _ = this.update(cx, |shell, cx| {
                // A cancelled picker can return after a newer request has started.
                let valid = shell
                    .browser
                    .upload
                    .as_ref()
                    .is_some_and(|u| u.valid(shell));
                let Some(upload) = shell.browser.upload.as_mut().filter(|u| u.token == token) else {
                    return;
                };
                if !valid || matches!(result, Ok("cancelled")) {
                    upload.status = "cancelled";
                    return;
                }
                let message = match result {
                    Ok(status) => {
                        upload.status = status;
                        if remember {
                            shell.browser.upload_grant = grant;
                        }
                        locale
                            .text(
                                "文件已交给网页，请在网页中核对。",
                                "Files attached. Check the page for the result.",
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
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_siblings_can_share_a_grant() {
        let paths = [
            PathBuf::from("project/files/a"),
            PathBuf::from("project/files/b"),
        ];
        assert_eq!(common_directory(&paths), Some(Path::new("project/files")));
        assert_eq!(common_directory(&[]), None);
        for other in ["project/files/sub/b", "project/files-other/b", "project/b"] {
            assert_eq!(
                common_directory(&[paths[0].clone(), PathBuf::from(other)]),
                None
            );
        }
    }

    #[test]
    fn grant_is_bound_to_the_session_origin_profile_directory_and_action() {
        let scope = || Grant {
            session: "s1".into(),
            revision: 1,
            epoch: 2,
            origin: "https://example.org".into(),
            profile: Profile::Personal,
            directory: "project/files".into(),
            action: Action::UploadImage,
        };
        assert!(scope() == scope());
        for other in [
            Grant {
                session: "s2".into(),
                ..scope()
            },
            Grant {
                revision: 2,
                ..scope()
            },
            Grant {
                epoch: 3,
                ..scope()
            },
            Grant {
                origin: "https://example.org:444".into(),
                ..scope()
            },
            Grant {
                profile: Profile::Work,
                ..scope()
            },
            Grant {
                directory: "project/files/sub".into(),
                ..scope()
            },
            Grant {
                action: Action::UploadFile,
                ..scope()
            },
        ] {
            assert!(scope() != other);
        }
    }
}
