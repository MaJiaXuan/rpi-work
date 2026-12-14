//! One bounded, same-origin download per workbench shell.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::future::{Either, select};
use gpui::{Context, Window};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Shell, Surface};
use crate::shell::{desktop_tools::Action, workbench::Workbench};

#[path = "browser_download/storage.rs"]
mod storage;
use storage::Staged;

const SCRIPT: &str = include_str!("browser_download/page.js");
const LIMIT: usize = 4 * 1024 * 1024;
// Each page_operation string must fit in 256 KiB after base64 encoding.
const CHUNK: usize = 96 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
const CANCELLED: &str =
    "Download cancelled because the page, session or browser permissions changed";
const INVALID: &str = "Invalid download response from the page";
const SAVE_FAILED: &str = "Could not safely save the file in the project's downloads directory";

pub(in crate::shell) struct Download {
    tab: u64,
    revision: u64,
    token: Uuid,
    result: Option<Value>,
}

type Receiver = oneshot::Receiver<Result<Vec<u8>, String>>;

fn append_chunk(bytes: &mut Vec<u8>, encoded: &[u8]) -> Result<(), &'static str> {
    if encoded.is_empty() || encoded.len() > CHUNK / 3 * 4 || !bytes.len().is_multiple_of(CHUNK) {
        return Err(INVALID);
    }
    let chunk = STANDARD.decode(encoded).map_err(|_| INVALID)?;
    if bytes.len() + chunk.len() > LIMIT {
        return Err(INVALID);
    }
    bytes.extend_from_slice(&chunk);
    Ok(())
}

async fn transfer(
    executor: &gpui::BackgroundExecutor,
    root: PathBuf,
    start: String,
    poll: &str,
    mut request: impl FnMut(&str) -> Result<Receiver, &'static str>,
) -> Result<(Staged, usize), &'static str> {
    let mut bytes = Vec::new();
    let mut rx = request(&start)?;
    loop {
        let response = rx.await.map_err(|_| CANCELLED)?.map_err(|_| INVALID)?;
        match response.as_slice() {
            b"pending" if bytes.is_empty() => executor.timer(Duration::from_millis(100)).await,
            b"changed" => return Err(CANCELLED),
            b"selector" => return Err("Use a CSS selector matching exactly one link"),
            b"link" => return Err("Choose a same-origin HTTP(S) a[href] link"),
            b"large" => return Err("Download exceeds 4 MiB"),
            b"failed" => {
                return Err("Download failed. Redirects and non-200 responses are rejected");
            }
            data if data.starts_with(b"data:") => append_chunk(&mut bytes, &data[5..])?,
            end if end == format!("end:{}", bytes.len()).as_bytes() => break,
            _ => return Err(INVALID),
        }
        rx = request(&format!("{poll}({}) ?? 'changed'", bytes.len()))?;
    }
    let len = bytes.len();
    let stage = executor
        .spawn(async move { Staged::write(&root, &bytes) })
        .await
        .map_err(|_| SAVE_FAILED)?;
    // A same-URL reload loses the original document's per-download function.
    let ack = request(&format!("{poll}('finish') ?? 'changed'"))?;
    if ack.await.map_err(|_| CANCELLED)?.map_err(|_| CANCELLED)? != b"done" {
        return Err(CANCELLED);
    }
    Ok((stage, len))
}

impl Shell {
    fn download_surface(&self, id: u64, window: &Window) -> Result<&Surface, String> {
        self.check_visible_browser(id, window)?;
        if self.browser.paused
            || [Action::Download, Action::DownloadStatus]
                .iter()
                .any(|action| {
                    self.preferences
                        .disabled_desktop_actions
                        .contains(action.id())
                })
        {
            return Err("Browser downloads are paused or disabled".into());
        }
        let surface = self.tool_surface(id)?;
        if !surface.page_size().is_some_and(|(w, h)| w > 0 && h > 0) {
            return Err("The webpage must be visible and loaded".into());
        }
        Ok(surface)
    }

    pub(in crate::shell) fn browser_download_status(&self, id: u64) -> Value {
        match &self.browser.download {
            Some(state) if state.tab == id && state.revision == self.navigation_revision => state
                .result
                .clone()
                .unwrap_or_else(|| json!({"id":id,"status":"pending"})),
            _ => json!({"id":id,"status":"idle"}),
        }
    }

    pub(in crate::shell) fn start_browser_download(
        &mut self,
        id: u64,
        selector: &str,
        root: &Path,
        panel: Option<std::sync::Arc<()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        if selector.trim().is_empty() || selector.len() > 1024 {
            return Err("A CSS selector must contain 1 to 1024 bytes".into());
        }
        if self
            .browser
            .download
            .as_ref()
            .is_some_and(|d| d.result.is_none())
        {
            return Err("A browser download is already pending".into());
        }
        if !root.is_absolute() || !self.node.as_ref().is_some_and(crate::data::Node::is_local) {
            return Err("Select a local project first".into());
        }
        let url = self
            .download_surface(id, window)?
            .current_url()
            .ok_or("Open an HTTP(S) page first")?;
        let root = root.to_owned();
        let token = Uuid::new_v4();
        let key = format!("__workrpiDownload_{token}");
        let args = json!({"key":key,"url":url,"selector":selector,"limit":LIMIT,"chunk":CHUNK,"timeout":TIMEOUT.as_millis()});
        let start = format!("{}({args})", SCRIPT.trim());
        let poll = format!("window['{key}']?.");
        let revision = self.navigation_revision;
        let epoch = self.browser.automation_epoch;
        let owner = cx.entity_id();
        let executor = cx.background_executor().clone();
        self.browser.download = Some(Download {
            tab: id,
            revision,
            token,
            result: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let current = |window: &Window, cx: &gpui::App| {
                let view = this.upgrade().ok_or(CANCELLED)?;
                let shell = view.read(cx);
                if !Workbench::shows(owner, window, cx)
                    || !shell.node.as_ref().is_some_and(crate::data::Node::is_local)
                    || shell.navigation_revision != revision
                    || shell.browser.automation_epoch != epoch
                    || panel.as_ref().is_some_and(|token| {
                        !shell.plugin_browser_bound(id) || !shell.live_inspector(token, window)
                    })
                    || shell.browser.download.as_ref().map(|d| d.token) != Some(token)
                    || !shell
                        .project
                        .and_then(|i| shell.snapshot.projects.get(i))
                        .is_some_and(|p| !p.removed && Path::new(&p.path) == root)
                {
                    return Err(CANCELLED);
                }
                let surface = shell.download_surface(id, window).map_err(|_| CANCELLED)?;
                if surface.current_url().as_ref() != Some(&url) {
                    return Err(CANCELLED);
                }
                Ok(surface.clone())
            };
            let result = {
                let request = |script: &str| {
                    cx.update(|window, cx| {
                        let (tx, rx) = oneshot::channel();
                        current(window, cx)?
                            .page_operation(script, tx)
                            .map_err(|_| INVALID)?;
                        Ok(rx)
                    })
                    .map_err(|_| CANCELLED)?
                };
                let task = transfer(&executor, root.clone(), start, &poll, request);
                match select(Box::pin(task), executor.timer(TIMEOUT)).await {
                    Either::Left((result, _)) => result,
                    Either::Right(_) => Err("Browser download timed out"),
                }
            };
            let result = result.and_then(|(stage, len)| {
                cx.update(|window, cx| {
                    current(window, cx)?;
                    let file = Uuid::new_v4();
                    stage.publish(file).map_err(|_| SAVE_FAILED)?;
                    Ok((format!("downloads/{file}.bin"), len))
                })
                .map_err(|_| CANCELLED)?
            });
            let _ = this.update(cx, |shell, cx| {
                if result.is_err()
                    && let Ok(surface) = shell.tool_surface(id)
                {
                    // Best effort on hidden pages. The page also self-aborts on pagehide or timeout.
                    let _ = surface.page_operation(
                        &format!("{poll}('cancel') ?? 'changed'"),
                        oneshot::channel().0,
                    );
                }
                let (reply, message) = match result {
                    Ok((path, bytes)) => (
                        json!({"id":id,"status":"saved","path":path,"bytes":bytes}),
                        format!("{} {path}", shell.tr("下载已保存到", "Download saved to")),
                    ),
                    Err(error) => {
                        let status = if error == CANCELLED {
                            "cancelled"
                        } else {
                            "failed"
                        };
                        (
                            json!({"id":id,"status":status,"error":error}),
                            error.to_owned(),
                        )
                    }
                };
                let Some(state) = shell.browser.download.as_mut().filter(|d| d.token == token)
                else {
                    return;
                };
                state.result = Some(reply);
                shell.show_workbench_notice(message, Duration::from_secs(5), cx);
            });
        })
        .detach();
        Ok(json!({"id":id,"status":"pending","next":Action::DownloadStatus.id(),"maxBytes":LIMIT}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn page_chunks_are_bounded_even_if_the_page_forges_replies() {
        let mut bytes = Vec::new();
        for invalid in [b"".as_slice(), b"????", b"Zm8"] {
            assert!(append_chunk(&mut bytes, invalid).is_err());
        }
        let chunk = STANDARD.encode(vec![42; CHUNK]);
        assert!(chunk.len() + 5 < 256 * 1024);
        assert!(append_chunk(&mut bytes, format!("{chunk}AAAA").as_bytes()).is_err());
        for _ in 0..LIMIT / CHUNK {
            append_chunk(&mut bytes, chunk.as_bytes()).unwrap();
        }
        assert!(append_chunk(&mut bytes, chunk.as_bytes()).is_err());
        let tail = STANDARD.encode(vec![42; LIMIT % CHUNK]);
        append_chunk(&mut bytes, tail.as_bytes()).unwrap();
        assert_eq!(bytes.len(), LIMIT);
        assert!(append_chunk(&mut bytes, b"YQ==").is_err());
        let mut short = Vec::new();
        append_chunk(&mut short, b"YQ==").unwrap();
        assert!(append_chunk(&mut short, b"Yg==").is_err());
    }

    #[test]
    fn publication_never_clobbers_an_existing_file_and_cancellation_cleans_up() {
        let root = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let dir = root.path().join("downloads");
        let file = dir.join(format!("{id}.bin"));
        drop(Staged::write(root.path(), b"cancelled").unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        Staged::write(root.path(), b"saved")
            .unwrap()
            .publish(id)
            .unwrap();
        assert!(
            Staged::write(root.path(), b"replacement")
                .unwrap()
                .publish(id)
                .is_err()
        );
        assert_eq!(fs::read(file).unwrap(), b"saved");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn directory_swaps_and_symlink_destinations_cannot_redirect_downloads() {
        use std::os::unix::fs::symlink;
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let outside = tempfile::tempdir().unwrap();
        let dir = root.join("downloads");
        let id = Uuid::new_v4();
        let pending = Staged::write(root, b"private").unwrap();
        let part = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        fs::rename(&part, root.join("moved")).unwrap();
        symlink(outside.path().join("target"), &part).unwrap();
        assert!(pending.publish(id).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let pending = Staged::write(root, b"private").unwrap();
        symlink(outside.path().join("target"), dir.join(format!("{id}.bin"))).unwrap();
        assert!(pending.publish(id).is_err());
        let pending = Staged::write(root, b"private").unwrap();
        fs::rename(&dir, root.join("old")).unwrap();
        symlink(outside.path(), &dir).unwrap();
        assert!(pending.publish(id).is_err());
        assert!(Staged::write(root, b"private").is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        assert_eq!(fs::read_dir(root.join("old")).unwrap().count(), 1);
    }
}
