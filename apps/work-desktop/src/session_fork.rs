//! Fork the observed native session and verify the destination in the node catalog.

use std::collections::HashMap;

use gpui::{Context, Div, Stateful, Task, div, prelude::*};
use work_client::{WorkspaceClient, canonical_entry_id};
use work_viewmodel::config_requests::bounded;

use super::{Shell, rejected};
use crate::{data::SessionItem, icons::icon};

#[derive(Clone)]
pub(crate) struct Request {
    index: usize,
    source: String,
    project: String,
    anchor: Option<String>,
    title: String,
}

pub(crate) enum Outcome {
    Created(SessionItem),
    Rejected(String),
    ReadFailed { id: String, error: String },
    Unknown,
}

impl Request {
    pub(crate) async fn run(&self, client: &WorkspaceClient, readback: Option<String>) -> Outcome {
        let id = match readback {
            Some(id) => id,
            None => match bounded(
                "分叉会话",
                client.fork_session(&self.source, self.anchor.as_deref(), Some(&self.title)),
            )
            .await
            {
                Ok(reply)
                    if !reply.session_id.trim().is_empty()
                        && reply.session_id != self.source
                        && reply.source_session_id.as_deref() == Some(self.source.as_str())
                        && reply.entry_id == self.anchor
                        && reply.title.as_deref() == Some(self.title.as_str()) =>
                {
                    reply.session_id
                }
                Err(error) if rejected(&error) => return Outcome::Rejected(error.to_string()),
                _ => return Outcome::Unknown,
            },
        };
        let error = match bounded("核对分叉会话列表", client.sessions()).await {
            Ok(listed) => {
                if let Some(session) = listed.into_iter().find(|session| {
                    session.session_id == id
                        && session.project_id.as_deref() == Some(self.project.as_str())
                }) {
                    return Outcome::Created(session.into());
                }
                "节点尚未确认同项目中的分叉会话。".into()
            }
            Err(error) => error.to_string(),
        };
        Outcome::ReadFailed { id, error }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    task: Option<Task<()>>,
    source: Option<usize>,
    follow: Option<usize>,
    notices: HashMap<usize, Notice>,
}

enum Notice {
    Finished(String),
    ReadFailed {
        request: Request,
        id: String,
        message: String,
    },
    Unknown,
}

impl Panel {
    pub(super) fn in_flight(&self) -> bool {
        self.task.is_some()
    }

    pub(super) fn blocks_session(&self, index: Option<usize>) -> bool {
        self.in_flight() && self.source == index
    }

    pub(super) fn invalidate_follow(&mut self) {
        self.follow = None;
    }

    fn needs_verification(&self, index: usize) -> bool {
        matches!(
            self.notices.get(&index),
            Some(Notice::ReadFailed { .. } | Notice::Unknown)
        )
    }

    fn end_verification(&mut self, index: usize, expected_id: Option<&str>) -> bool {
        let matches = match self.notices.get(&index) {
            Some(Notice::Unknown) => expected_id.is_none(),
            Some(Notice::ReadFailed { id, .. }) => expected_id == Some(id.as_str()),
            _ => false,
        };
        if matches {
            self.notices.remove(&index);
        }
        matches
    }
}

fn fork_title(source: &str) -> String {
    let suffix = "（分叉）";
    let base: String = source
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(120 - suffix.chars().count())
        .collect();
    format!("{}{suffix}", base.trim_end())
}

impl Shell {
    pub(super) fn can_fork(&self) -> bool {
        let Some(index) = self.session else {
            return false;
        };
        let Some(session) = self.snapshot.sessions.get(index) else {
            return false;
        };
        let pending = self.pending_session_requests();
        if self.node.is_none()
            || session.archived
            || session.project_id.is_empty()
            || self.creation.in_flight()
            || self.creation.readback_project().is_some()
            || self.session_management.has_request()
            || !self.session_management.supports("fork")
            || self.session_fork.in_flight()
            || self.session_fork.needs_verification(index)
            || self.settings.open
            || self.question.is_some()
            || self.project_form.open
            || self.project_form.registering()
            || self.comment.is_some()
            || pending.configuring
            || pending.uncertain
            || !self.session_idle_for_history_change()
        {
            return false;
        }
        let Some(frame) = &self.runtime.frame else {
            return false;
        };
        frame.session_id == session.id
            && frame
                .access
                .as_ref()
                .is_some_and(|access| access.descriptor.identity.protocol == "rpi")
    }

    pub(super) fn supports_message_fork(&self) -> bool {
        self.runtime
            .frame
            .as_ref()
            .and_then(|frame| frame.access.as_ref())
            .is_some_and(|access| access.supports_command("navigate"))
    }

    pub(super) fn start_fork(&mut self, anchor: Option<String>, cx: &mut Context<Self>) {
        let Some(index) = self.session.filter(|_| self.can_fork()) else {
            return;
        };
        if let Some(id) = anchor.as_deref()
            && !(self.supports_message_fork()
                && self
                    .transcript
                    .user_history
                    .context
                    .as_deref()
                    .map_or(self.transcript.history.as_slice(), |page| {
                        page.messages.as_slice()
                    })
                    .iter()
                    .any(|entry| {
                        matches!(entry["role"].as_str(), Some("user" | "assistant"))
                            && canonical_entry_id(entry) == Some(id)
                    }))
        {
            return;
        }
        let session = &self.snapshot.sessions[index];
        let request = Request {
            index,
            source: session.id.clone(),
            project: session.project_id.clone(),
            anchor,
            title: fork_title(self.session_title(session)),
        };
        self.session_fork.follow = Some(index);
        self.submit_fork(request, None, cx);
    }

    fn submit_fork(&mut self, request: Request, id: Option<String>, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref() else {
            return;
        };
        let index = request.index;
        let confirmation = id.as_ref().map(|id| (request.clone(), id.clone()));
        let work = node.fork_session(request, id);
        self.session_fork.source = Some(index);
        self.session_fork.notices.remove(&index);
        self.session_fork.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                shell.session_fork.task = None;
                let (request, outcome) = match result {
                    Ok(result) => result,
                    Err(_) => {
                        if let Some((request, id)) = confirmation {
                            (
                                request,
                                Outcome::ReadFailed {
                                    id,
                                    error: "读取中断。".into(),
                                },
                            )
                        } else {
                            shell.session_fork.notices.insert(index, Notice::Unknown);
                            cx.notify();
                            return;
                        }
                    }
                };
                let notice = match outcome {
                    Outcome::Created(session) => {
                        let destination = shell
                            .snapshot
                            .sessions
                            .iter()
                            .position(|item| item.id == session.id)
                            .unwrap_or(shell.snapshot.sessions.len());
                        if let Some(item) = shell.snapshot.sessions.get_mut(destination) {
                            if !item.deleted
                                && !item.project_removed
                                && item.updated_at <= session.updated_at
                            {
                                *item = session;
                            }
                        } else {
                            shell.snapshot.sessions.push(session);
                        }
                        shell.session_catalog_revision += 1;
                        if shell.session_fork.follow == Some(index)
                            && shell.session == Some(index)
                            && shell.snapshot.sessions[destination].visible()
                            && shell.session_controls().online
                            && shell.navigation_keyboard_enabled()
                            && shell.layout.overlay.is_none()
                        {
                            shell.select_session(destination, cx);
                            cx.notify();
                            return;
                        } else if shell.snapshot.sessions[destination].visible() {
                            Notice::Finished("分叉会话已加入列表。".into())
                        } else {
                            Notice::Finished("分叉会话已归档或移除。".into())
                        }
                    }
                    Outcome::Rejected(error) => Notice::Finished(format!("分叉失败：{error}")),
                    Outcome::ReadFailed { id, error } => Notice::ReadFailed {
                        request,
                        id,
                        message: format!("节点已受理分叉，读取新会话失败：{error}"),
                    },
                    Outcome::Unknown => Notice::Unknown,
                };
                shell.session_fork.notices.insert(index, notice);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn fork_message_button(
        &self,
        key: &str,
        anchor: &str,
        progress: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let anchor = anchor.to_owned();
        let session = self.session;
        let button = self
            .message_action(
                gpui::SharedString::from(format!("fork-message/{key}")),
                progress,
            )
            .child(icon("git-branch", 15.0, self.palette.muted))
            .on_click(cx.listener(move |shell, _, window, cx| {
                if shell.session == session {
                    shell.focus_composer(window);
                    shell.start_fork(Some(anchor.clone()), cx);
                }
            }));
        self.navigation_tooltip(button, self.tr("从此处开始新对话", "Fork from Here"))
    }

    pub(super) fn fork_status(&self, cx: &Context<Self>) -> Option<Div> {
        let index = self.session?;
        let panel = &self.session_fork;
        let notice = panel.notices.get(&index);
        let status = if panel.blocks_session(Some(index)) {
            "正在分叉并核对新会话…"
        } else {
            match notice? {
                Notice::Finished(message) | Notice::ReadFailed { message, .. } => message,
                Notice::Unknown => self.tr(
                    "分叉结果未知。请先核对会话列表，再决定是否重新分叉。",
                    "The fork result is unknown. Check the conversation list before starting another fork.",
                ),
            }
        };
        let verify_id = match notice {
            Some(Notice::ReadFailed { id, .. })
                if !panel.in_flight() && !self.project_form.registering() =>
            {
                Some(id.clone())
            }
            _ => None,
        };
        Some(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .child(
                    self.text(status.to_owned(), 12.0, self.palette.muted)
                        .min_w_0()
                        .max_w_full()
                        .whitespace_normal(),
                )
                .when_some(verify_id.clone(), |row, id| {
                    row.child(
                        self.button("verify-fork", "核对新会话")
                            .tab_index(0)
                            .tab_stop(
                                self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
                            )
                            .focus(|button| button.bg(self.palette.hover))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                if shell.session != Some(index)
                                    || shell.session_fork.in_flight()
                                    || shell.project_form.registering()
                                {
                                    return;
                                }
                                if let Some(Notice::ReadFailed {
                                    request,
                                    id: current,
                                    ..
                                }) = shell.session_fork.notices.get(&index)
                                    && *current == id
                                {
                                    let request = request.clone();
                                    shell.focus_composer(window);
                                    shell.submit_fork(request, Some(id.clone()), cx);
                                }
                            })),
                    )
                })
                .when(
                    verify_id.is_some() || matches!(notice, Some(Notice::Unknown)),
                    |row| {
                        let label = if verify_id.is_some() {
                            self.tr("结束核对", "Stop verifying")
                        } else {
                            self.tr("已核对列表", "I checked the list")
                        };
                        row.child(
                            self.navigation_control(
                                self.button("end-fork-verification", label),
                                self.layout.overlay.is_none(),
                            )
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    if shell.session == Some(index)
                                        && shell
                                            .session_fork
                                            .end_verification(index, verify_id.as_deref())
                                    {
                                        shell.focus_composer(window);
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                    },
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn request(index: usize) -> Request {
        Request {
            index,
            source: format!("original-{index}"),
            project: "project".into(),
            anchor: None,
            title: "Original title".into(),
        }
    }

    #[test]
    fn unresolved_forks_only_block_their_source_and_late_controls_cannot_clear_another_result() {
        let mut panel = Panel::default();
        panel.notices.insert(0, Notice::Unknown);
        assert!(panel.needs_verification(0));
        assert!(!panel.needs_verification(1));
        panel.notices.insert(
            1,
            Notice::ReadFailed {
                request: request(1),
                id: "accepted".into(),
                message: "catalog offline".into(),
            },
        );
        assert!(!panel.end_verification(1, None));
        assert!(!panel.end_verification(1, Some("old")));
        assert!(panel.end_verification(0, None));
        assert!(panel.needs_verification(1));
        assert!(panel.end_verification(1, Some("accepted")));
        assert!(!panel.needs_verification(1));
    }

    #[test]
    fn verification_finds_the_confirmed_id_after_a_rename_without_resubmitting() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let client = WorkspaceClient::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
                let request = request(0);
                let server = async {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut stream = BufReader::new(socket);
                    let mut line = String::new();
                    stream.read_line(&mut line).await.unwrap();
                    assert!(line.starts_with("GET /api/v1/sessions "));
                    loop {
                        line.clear();
                        stream.read_line(&mut line).await.unwrap();
                        if line == "\r\n" { break; }
                    }
                    let body = r#"{"sessions":[{"sessionId":"new","projectId":"project","title":"Renamed on another client","status":"idle","createdAt":1,"updatedAt":2,"lastSeq":0}]}"#;
                    let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    stream.write_all(response.as_bytes()).await.unwrap();
                };
                let (outcome, ()) = tokio::join!(request.run(&client, Some("new".into())), server);
                assert!(matches!(outcome, Outcome::Created(item) if item.id == "new" && item.title == "Renamed on another client"));
            });
    }
}
