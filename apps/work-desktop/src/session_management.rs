//! Session metadata edits verified against the node's session record.

use std::time::Duration;

use gpui::{Context, Div, FocusHandle, Task, Window, div, prelude::*, px};
use rpi_extcore::reply::ReplyKind;
use work_client::{ClientError, LocalError, WorkspaceClient};
use work_core::api::{Capabilities, SessionActivity, SessionSummary};
use work_core::{ConnectionState, RunPhase, RunProjection};
use work_viewmodel::config_requests::bounded;

use super::{Shell, editor::Buffer, rejected};
use crate::{
    data::{AbortRead, SessionItem},
    icons::icon,
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Edit {
    Rename(String),
    Pin(bool),
    Archive(bool),
    Delete,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Request {
    index: usize,
    id: String,
    project: String,
    edit: Edit,
    quick: bool,
    check_idle: bool,
}

pub(crate) enum Outcome {
    Observed {
        session: SessionItem,
        matched: bool,
    },
    Deleted,
    DeleteBlocked {
        chinese: &'static str,
        english: &'static str,
    },
    Rejected(String),
    Unverified(String),
}

impl Request {
    pub(crate) async fn run(&self, client: &WorkspaceClient, verify_only: bool) -> Outcome {
        if matches!(self.edit, Edit::Delete) {
            return self.delete(client, verify_only).await;
        }
        if !verify_only {
            if self.check_idle {
                match bounded("核对会话状态", client.get_session(&self.id)).await {
                    Ok(session)
                        if session.session_id == self.id
                            && session.project_id.as_deref() == Some(&self.project)
                            && !session.archived
                            && !session.pending_resume
                            && reported_activity(&session) == SessionActivity::Inactive => {}
                    Ok(_) => return Outcome::Rejected("会话状态已变化，暂时无法归档。".into()),
                    Err(error) => return Outcome::Rejected(error.to_string()),
                }
            }
            let result = match &self.edit {
                Edit::Rename(title) => {
                    bounded("重命名会话", client.rename_session(&self.id, title))
                        .await
                        .map(|reply| reply.session_id)
                }
                Edit::Pin(pinned) => bounded(
                    "更新会话置顶",
                    client.session_preferences(&self.id, None, Some(*pinned)),
                )
                .await
                .map(|reply| reply.session_id),
                Edit::Archive(archived) => bounded(
                    "更新会话归档",
                    client.session_preferences(&self.id, Some(*archived), None),
                )
                .await
                .map(|reply| reply.session_id),
                Edit::Delete => unreachable!(),
            };
            match result {
                Err(error) if rejected(&error) => return Outcome::Rejected(error.to_string()),
                Ok(id) if id != self.id => {
                    return Outcome::Unverified("节点返回了不同的会话标识。".into());
                }
                _ => {}
            }
        }
        let session = match bounded("核对会话资料", client.get_session(&self.id)).await {
            Ok(session) => SessionItem::from(session),
            Err(error) if verify_only && session_not_found(&error) => {
                return Outcome::Rejected("节点中已找不到此会话。".into());
            }
            Err(error) => return Outcome::Unverified(error.to_string()),
        };
        if session.id != self.id || session.project_id != self.project {
            return Outcome::Unverified("节点返回的会话或项目与请求不一致。".into());
        }
        let matched = match &self.edit {
            Edit::Rename(title) => session.title == *title,
            Edit::Pin(pinned) => session.pinned == *pinned,
            Edit::Archive(archived) => session.archived == *archived,
            Edit::Delete => unreachable!(),
        };
        if matched || verify_only {
            Outcome::Observed { session, matched }
        } else {
            Outcome::Unverified("节点尚未显示请求的会话资料。".into())
        }
    }

    async fn delete(&self, client: &WorkspaceClient, verify_only: bool) -> Outcome {
        let session = match bounded("核对会话状态", client.get_session(&self.id)).await {
            Err(error) if session_not_found(&error) => return Outcome::Deleted,
            Err(error) if verify_only => return Outcome::Unverified(error.to_string()),
            Err(error) => return Outcome::Rejected(format!("无法核对会话状态：{error}")),
            Ok(_) if verify_only => {
                return Outcome::Rejected("节点仍保留此会话。可重新确认永久删除。".into());
            }
            Ok(session) => session,
        };
        let blocker = if session.session_id != self.id
            || session.project_id.as_deref() != Some(self.project.as_str())
        {
            Some((
                "节点返回的会话或项目与待删除的会话不一致。",
                "The node returned a different conversation or project.",
            ))
        } else if session.pending_resume {
            Some((
                "此会话有待继续的运行。请继续运行并等待结束后删除。",
                "This conversation has a run waiting to resume. Resume it and let it finish before deleting.",
            ))
        } else {
            match reported_activity(&session) {
                SessionActivity::Inactive => None,
                SessionActivity::Running => Some((
                    "会话正在运行。请停止运行或等待结束后删除。",
                    "This conversation is running. Stop the run or let it finish before deleting.",
                )),
                SessionActivity::AwaitingApproval => Some((
                    "会话正在等待审批或回复。请先处理待办或停止运行。",
                    "This conversation is waiting for input. Respond or stop the run before deleting.",
                )),
                SessionActivity::Unknown => Some((
                    "节点暂时无法确认会话状态。请稍后重试。",
                    "The node could not confirm the conversation status. Try again shortly.",
                )),
            }
        };
        if let Some((chinese, english)) = blocker {
            return Outcome::DeleteBlocked { chinese, english };
        }
        match bounded("永久删除会话", client.delete_session(&self.id)).await {
            Ok(()) => Outcome::Deleted,
            Err(error) => {
                let missing = session_not_found(&error);
                let failure = if missing {
                    Outcome::Rejected(format!("删除会话失败：{error}"))
                } else {
                    delete_failure(error)
                };
                if !missing && !matches!(failure, Outcome::Unverified(_)) {
                    return failure;
                }
                // The node may have removed the record before the reply was lost.
                // Check once without issuing a second destructive request.
                match bounded("核对删除结果", client.get_session(&self.id)).await {
                    Err(error) if session_not_found(&error) => Outcome::Deleted,
                    Ok(_) => failure,
                    Err(error) => Outcome::Unverified(format!("无法确认删除结果：{error}")),
                }
            }
        }
    }
}

fn delete_failure(error: ClientError) -> Outcome {
    let conflict = match &error {
        ClientError::Api { status, message } if status.as_u16() == 409 => Some(message.as_str()),
        ClientError::Local(LocalError::Service {
            kind: ReplyKind::Conflict,
            message,
        }) => Some(message.as_str()),
        _ => None,
    };
    match conflict {
        Some("Session is busy") => Outcome::DeleteBlocked {
            chinese: "会话仍有操作在进行。请在操作结束后删除。",
            english: "This conversation still has an operation in progress. Delete it after the operation finishes.",
        },
        Some("Native session is in use") => Outcome::DeleteBlocked {
            chinese: "会话历史文件仍被占用。若其他 rpi 实例打开了这个会话，请先关闭会话，再删除。",
            english: "The conversation history is still in use. If another rpi instance has this conversation open, close the conversation there before deleting it.",
        },
        _ if conflict.is_some() || rejected(&error) => {
            Outcome::Rejected(format!("删除会话失败：{error}"))
        }
        _ => Outcome::Unverified(format!("无法确认删除结果：{error}")),
    }
}

fn session_not_found(error: &ClientError) -> bool {
    match error {
        ClientError::Api { status, .. } => status.as_u16() == 404,
        ClientError::Local(
            LocalError::NotFound(_)
            | LocalError::Service {
                kind: ReplyKind::NotFound,
                ..
            },
        ) => true,
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum Dialog {
    Actions(usize),
    Rename(usize),
    Status(usize),
    Archives,
    Delete(usize),
}

fn live_activity(projection: &RunProjection, has_dialogs: bool) -> SessionActivity {
    if projection.connection != ConnectionState::Online {
        return SessionActivity::Unknown;
    }
    match projection.phase {
        _ if has_dialogs || projection.phase == RunPhase::AwaitingInput => {
            SessionActivity::AwaitingApproval
        }
        RunPhase::Ready | RunPhase::Settled(_) => SessionActivity::Inactive,
        _ => SessionActivity::Running,
    }
}

fn reported_activity(summary: &SessionSummary) -> SessionActivity {
    // Older nodes report only the runtime status on the session detail endpoint.
    summary.activity.unwrap_or(match summary.status.as_str() {
        "running" => SessionActivity::Running,
        "awaiting_input" => SessionActivity::AwaitingApproval,
        "ready" | "idle" | "closed" | "offline" => SessionActivity::Inactive,
        _ => SessionActivity::Unknown,
    })
}

fn session_title_input(input: &str) -> Option<&str> {
    let title = input.trim();
    (!title.is_empty() && title.chars().count() <= 100 && !title.chars().any(char::is_control))
        .then_some(title)
}

#[derive(Default)]
pub(super) struct Panel {
    dialog: Option<Dialog>,
    return_after_delete: Option<Dialog>,
    scope: Option<FocusHandle>,
    opener: Option<FocusHandle>,
    delete_focus: Option<FocusHandle>,
    settled_scope: Option<FocusHandle>,
    dialog_revision: u64,
    status: Option<SessionActivity>,
    status_poll: Option<Task<()>>,
    capabilities: Option<Capabilities>,
    reading_capabilities: Option<Task<()>>,
    capability_error: Option<String>,
    pub(super) input: Buffer,
    pending: Option<Task<()>>,
    request: Option<Request>,
    error: Option<String>,
    quick_feedback: bool,
}

impl Panel {
    pub(super) fn open(&self) -> bool {
        self.dialog.is_some()
    }

    pub(super) fn dialog_priority(&self) -> usize {
        if matches!(self.dialog, Some(Dialog::Delete(_))) {
            125
        } else {
            100
        }
    }

    pub(super) fn has_request(&self) -> bool {
        self.request.is_some()
    }

    pub(super) fn editing(&self) -> bool {
        matches!(self.dialog, Some(Dialog::Actions(_) | Dialog::Rename(_)))
            && self.pending.is_none()
            && self.request.is_none()
    }

    pub(super) fn supports(&self, action: &str) -> bool {
        self.capabilities
            .as_ref()
            .is_some_and(|caps| caps.supported_actions.iter().any(|item| item == action))
    }

    pub(super) fn blocks_session(&self, session: Option<usize>) -> bool {
        self.request.as_ref().is_some_and(|request| {
            Some(request.index) == session
                && matches!(request.edit, Edit::Archive(true) | Edit::Delete)
        })
    }
}

impl Shell {
    pub(super) fn open_session_actions(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = if self.session == Some(index) {
            Dialog::Actions(index)
        } else {
            Dialog::Status(index)
        };
        self.open_session_management(dialog, window, cx);
    }

    pub(super) fn open_session_rename(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.can_rename_from_menu(index) {
            self.open_session_management(Dialog::Rename(index), window, cx);
        }
    }

    pub(super) fn open_session_status(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_session_management(Dialog::Status(index), window, cx);
    }

    pub(super) fn session_retirement_available(&self, index: usize) -> bool {
        self.node.is_some()
            && !self.session_management.has_request()
            && !self.creation.in_flight()
            && !self.session_fork.in_flight()
            && !self
                .drafts
                .loading_attachments(super::DraftKey::Session(index))
            && self
                .snapshot
                .sessions
                .get(index)
                .is_some_and(|session| !session.deleted && !session.project_removed)
    }

    pub(super) fn can_delete_session(&self, index: usize) -> bool {
        if !self.session_retirement_available(index) {
            return false;
        }
        // The delete request checks node activity even when the transcript is still loading.
        let pending = self.pending_for(Some(index));
        !pending.submitting
            && !pending.awaiting_reply
            && !pending.cancelling
            && !pending.uncertain
            && !self
                .runtime
                .actions
                .get(&index)
                .is_some_and(|action| action.locked())
    }

    pub(super) fn confirm_session_deletion(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_delete_session(index)
            || self.project_form.open
            || self.question.is_some()
            || self.comment.is_some()
        {
            return;
        }
        let previous = self
            .session_management
            .dialog
            .filter(|dialog| !matches!(dialog, Dialog::Delete(_)));
        self.open_session_management(Dialog::Delete(index), window, cx);
        let cancel = cx.focus_handle().tab_stop(true);
        cancel.focus(window);
        self.session_management.delete_focus = Some(cancel);
        self.session_management.return_after_delete = previous;
        self.session_management.error = None;
    }

    fn delete_from_dialog(&mut self, index: usize, cx: &mut Context<Self>) {
        if !matches!(self.session_management.dialog, Some(Dialog::Delete(target)) if target == index)
            || !self.can_delete_session(index)
        {
            return;
        }
        let session = &self.snapshot.sessions[index];
        self.submit_session_edit(
            Request {
                index,
                id: session.id.clone(),
                project: session.project_id.clone(),
                edit: Edit::Delete,
                quick: true,
                check_idle: false,
            },
            false,
            cx,
        );
    }

    pub(super) fn can_rename_from_menu(&self, index: usize) -> bool {
        self.node.is_some()
            && self
                .snapshot
                .sessions
                .get(index)
                .is_some_and(SessionItem::visible)
            && self.session_management.supports("session_organization")
            && !self.session_management.has_request()
            && !self.creation.in_flight()
            && !self.session_fork.in_flight()
            && (self.session != Some(index) || self.session_controls().online)
    }

    fn open_session_management(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_form.open || self.question.is_some() || self.comment.is_some() {
            return;
        }
        self.close_resource_catalog();
        if self.layout.overlay == Some(super::Overlay::Navigation) {
            self.dismiss_drawer(window);
        }
        self.navigation.project_menu = None;
        self.close_session_filter_menu();
        if !matches!(dialog, Dialog::Status(_) | Dialog::Delete(_)) {
            self.read_session_management_capabilities(cx);
        }
        self.drafts.finish_composition(self.draft_key());
        if !self.session_management.open() {
            self.session_management.scope = Some(cx.focus_handle());
            self.session_management.opener = window.focused(cx);
        }
        self.session_management.settled_scope = None;
        self.session_management.return_after_delete = None;
        if let Dialog::Actions(index) | Dialog::Rename(index) = dialog {
            let panel = &mut self.session_management;
            let title = match panel.request.as_ref() {
                Some(Request {
                    index: target,
                    edit: Edit::Rename(title),
                    ..
                }) if *target == index => title,
                _ => &self.snapshot.sessions[index].title,
            };
            panel.input = Buffer::default();
            panel.input.replace(None, title);
            if matches!(dialog, Dialog::Rename(_)) {
                panel.input.select_all();
            }
        }
        self.show_session_management(dialog, window, cx);
    }

    fn show_session_management(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session_management.delete_focus = None;
        self.session_management.dialog = Some(dialog);
        self.session_management.dialog_revision += 1;
        self.session_management.status = None;
        self.session_management.status_poll = None;
        if let Dialog::Actions(index) | Dialog::Status(index) = dialog {
            self.poll_session_status(index, cx);
        }
        self.composer.inputs.reset_layout();
        self.focus_composer(window);
        cx.notify();
    }

    pub(super) fn live_session_activity(&self, index: usize) -> Option<SessionActivity> {
        let session = self.snapshot.sessions.get(index)?;
        let frame = self
            .runtime
            .frame
            .as_ref()
            .filter(|frame| self.session == Some(index) && frame.session_id == session.id)?;
        Some(live_activity(&frame.projection, !frame.dialogs.is_empty()))
    }

    fn poll_session_status(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.node.is_none() {
            self.session_management.status = self.snapshot.sessions[index].activity;
            return;
        }
        let id = self.snapshot.sessions[index].id.clone();
        let revision = self.session_management.dialog_revision;
        let timer = cx.background_executor().clone();
        self.session_management.status_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(read) = this.update(cx, |shell, _| {
                    if shell.live_session_activity(index).is_some() {
                        return None;
                    }
                    shell
                        .node
                        .as_ref()
                        .map(|node| node.read_session_status(id.clone()))
                }) else {
                    break;
                };
                if let Some(read) = read {
                    let abort = AbortRead(read.abort_handle());
                    let status = read
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .filter(|summary| summary.session_id == id)
                        .map_or(SessionActivity::Unknown, |summary| {
                            reported_activity(&summary)
                        });
                    drop(abort);
                    let current = this.update(cx, |shell, cx| {
                        let panel = &mut shell.session_management;
                        if panel.dialog_revision != revision || panel.dialog.is_none() {
                            return false;
                        }
                        panel.status = Some(status);
                        cx.notify();
                        true
                    });
                    if !matches!(current, Ok(true)) {
                        break;
                    }
                }
                timer.timer(Duration::from_secs(2)).await;
            }
        }));
    }

    pub(super) fn session_capabilities_pending(&self) -> bool {
        self.session_management.reading_capabilities.is_some()
    }

    pub(super) fn read_session_management_capabilities(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.session_management;
        if panel.capabilities.is_some() || panel.reading_capabilities.is_some() {
            return;
        }
        let Some(node) = self.node.as_ref() else {
            return;
        };
        let request = node.read_capabilities();
        panel.capability_error = None;
        panel.reading_capabilities = Some(cx.spawn(async move |this, cx| {
            let result = request
                .await
                .map_err(|error| error.to_string())
                .and_then(|reply| reply.map_err(|error| error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                let panel = &mut shell.session_management;
                panel.reading_capabilities = None;
                match result {
                    Ok(capabilities) => panel.capabilities = Some(capabilities),
                    Err(error) => {
                        panel.capability_error = Some(format!("读取节点操作能力失败：{error}"))
                    }
                }
                shell.complete_session_shortcut(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn close_session_management(&mut self) -> bool {
        if self.session_management.dialog.take().is_none() {
            return false;
        }
        self.session_management.return_after_delete = None;
        self.session_management.delete_focus = None;
        self.session_management.scope = None;
        self.session_management.opener = None;
        self.session_management.status_poll = None;
        self.composer.inputs.reset_layout();
        if self.session_management.request.is_none() {
            self.session_management.error = None;
        }
        true
    }

    pub(super) fn rename_from_dialog(&mut self, cx: &mut Context<Self>) {
        let panel = &self.session_management;
        let Some(Dialog::Actions(index) | Dialog::Rename(index)) = panel.dialog else {
            return;
        };
        if panel.editing()
            && panel.input.is_committed()
            && let Some(title) = session_title_input(&panel.input.text)
        {
            self.edit_session(index, Edit::Rename(title.into()), cx);
        }
    }

    pub(super) fn quick_session_edit_available(&self, index: usize, archive: bool) -> bool {
        let panel = &self.session_management;
        let Some(session) = self.snapshot.sessions.get(index) else {
            return false;
        };
        if self.node.is_none()
            || !session.visible()
            || !panel.supports("session_metadata")
            || panel.has_request()
            || self.creation.in_flight()
            || self.session_fork.in_flight()
        {
            return false;
        }
        if self.session == Some(index) {
            return self.session_controls().online
                && (!archive || self.session_idle_for_history_change());
        }
        !archive || session.activity == Some(SessionActivity::Inactive)
    }

    pub(super) fn quick_session_edit(
        &mut self,
        index: usize,
        archive: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.quick_session_edit_available(index, archive) {
            return;
        }
        let session = &self.snapshot.sessions[index];
        self.submit_session_edit(
            Request {
                index,
                id: session.id.clone(),
                project: session.project_id.clone(),
                edit: if archive {
                    Edit::Archive(true)
                } else {
                    Edit::Pin(!session.pinned)
                },
                quick: true,
                check_idle: archive && self.session != Some(index),
            },
            false,
            cx,
        );
    }

    pub(super) fn quick_session_feedback(&self, cx: &Context<Self>) -> Option<Div> {
        let panel = &self.session_management;
        (panel.quick_feedback && !panel.open() && (panel.has_request() || panel.error.is_some()))
            .then(|| self.session_management_feedback(None, cx).px_2().py_1())
    }

    fn edit_session(&mut self, index: usize, edit: Edit, cx: &mut Context<Self>) {
        let Some(session) = self.snapshot.sessions.get(index) else {
            return;
        };
        if session.deleted
            || self.session_management.request.is_some()
            || self.creation.in_flight()
            || self.session_fork.in_flight()
        {
            return;
        }
        let action = if matches!(edit, Edit::Rename(_)) {
            "session_organization"
        } else {
            "session_metadata"
        };
        if !self.session_management.supports(action) {
            return;
        }
        let id = if matches!(edit, Edit::Archive(false)) && session.archived
            || matches!(edit, Edit::Rename(_))
                && matches!(self.session_management.dialog, Some(Dialog::Rename(target)) if target == index)
                && self.can_rename_from_menu(index)
        {
            session.id.clone()
        } else if self.session == Some(index) && !session.archived {
            let Some(frame) = self.runtime.frame.as_ref() else {
                return;
            };
            let controls = self.session_controls();
            if !controls.online
                || matches!(edit, Edit::Archive(true)) && !self.session_idle_for_history_change()
            {
                return;
            }
            frame.session_id.clone()
        } else {
            return;
        };
        self.submit_session_edit(
            Request {
                index,
                id,
                project: session.project_id.clone(),
                edit,
                quick: false,
                check_idle: false,
            },
            false,
            cx,
        );
    }

    pub(super) fn session_idle_for_history_change(&self) -> bool {
        let controls = self.session_controls();
        let pending = self
            .drafts
            .get(&self.draft_key())
            .map(crate::prompt::Draft::pending)
            .unwrap_or_default();
        controls.online
            && !controls.busy
            && !pending.submitting
            && !pending.awaiting_reply
            && !pending.uncertain
            && self.action_available()
            && !self.files.checking_review()
            && self
                .runtime
                .frame
                .as_ref()
                .is_some_and(|frame| frame.dialogs.is_empty() && !frame.pending_resume)
    }

    fn submit_session_edit(&mut self, request: Request, verify_only: bool, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref() else {
            return;
        };
        if self.session_management.pending.is_some()
            || verify_only && self.session_management.request.as_ref() != Some(&request)
        {
            return;
        }
        let dialog_revision = self.session_management.dialog_revision;
        self.session_management.request = Some(request.clone());
        self.session_management.error = None;
        self.session_management.quick_feedback = request.quick;
        let check = node.edit_session(request.clone(), verify_only);
        self.session_management.pending = Some(cx.spawn(async move |this, cx| {
            let outcome = check
                .await
                .unwrap_or_else(|error| Outcome::Unverified(error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                shell.session_management.pending = None;
                match outcome {
                    Outcome::Observed { session, matched } => shell.finish_session_metadata(
                        &request,
                        session,
                        matched,
                        dialog_revision,
                        cx,
                    ),
                    Outcome::Deleted => {
                        shell.session_management.request = None;
                        if shell.session_management.dialog_revision == dialog_revision
                            && matches!(shell.session_management.dialog, Some(Dialog::Delete(_)))
                        {
                            shell.session_management.settled_scope =
                                shell.session_management.scope.clone();
                            if matches!(
                                shell.session_management.return_after_delete.take(),
                                Some(Dialog::Archives)
                            ) {
                                shell.session_management.dialog = Some(Dialog::Archives);
                                shell.session_management.delete_focus = None;
                            } else {
                                shell.close_session_management();
                            }
                        }
                        shell.remove_deleted_session(&request, cx);
                    }
                    Outcome::DeleteBlocked { chinese, english } => {
                        shell.session_management.request = None;
                        shell.session_management.error =
                            Some(shell.tr(chinese, english).to_owned());
                    }
                    Outcome::Rejected(error) => {
                        shell.session_management.request = None;
                        shell.session_management.error = Some(error);
                    }
                    Outcome::Unverified(error) => shell.session_management.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn finish_session_metadata(
        &mut self,
        request: &Request,
        session: SessionItem,
        matched: bool,
        dialog_revision: u64,
        cx: &mut Context<Self>,
    ) {
        self.session_management.request = None;
        let Some(index) = self.snapshot.sessions.iter().position(|item| {
            item.id == session.id
                && item.project_id == session.project_id
                && !item.deleted
                && !item.project_removed
        }) else {
            return;
        };
        let archived = session.archived;
        let renamed = matched && matches!(request.edit, Edit::Rename(_));
        let original_dialog = self.session_management.dialog_revision == dialog_revision;
        let dialog = self.session_management.dialog;
        if !matched {
            self.session_management.error = Some(match request.edit {
                Edit::Rename(_) => format!(
                    "{}“{}”",
                    self.tr("节点当前的会话名称为", "The current conversation name is "),
                    self.session_title(&session),
                ),
                _ => self.tr(
                    "已按节点当前的置顶和归档状态刷新，可重新选择操作。",
                    "Pin and archive status refreshed from the node. You can choose another action.",
                ).to_owned(),
            });
        } else if renamed && matches!(dialog, Some(Dialog::Actions(target)) if target == index) {
            self.session_management.input = Buffer::default();
            self.session_management.input.replace(None, &session.title);
            self.composer.inputs.clear_layout();
        }
        super::session_filter::merge_catalog_metadata(&mut self.snapshot.sessions[index], session);
        self.session_catalog_revision += 1;
        if renamed
            && original_dialog
            && matches!(dialog, Some(Dialog::Rename(target)) if target == index)
        {
            self.close_session_management();
        } else if archived && self.session == Some(index) {
            self.close_session_management();
            if let Some(project) = self.project {
                self.select_project(project, cx);
            } else {
                self.navigate_session(None, cx);
            }
        } else if matched
            && matches!(request.edit, Edit::Archive(false))
            && original_dialog
            && matches!(dialog, Some(Dialog::Archives))
        {
            self.close_session_management();
            self.select_session(index, cx);
        }
    }

    fn remove_deleted_session(&mut self, request: &Request, cx: &mut Context<Self>) {
        let Some(session) = self
            .snapshot
            .sessions
            .get_mut(request.index)
            .filter(|session| session.id == request.id && session.project_id == request.project)
        else {
            return;
        };
        session.deleted = true;
        session.title.clear();
        session.catalog_run = Default::default();
        self.session_catalog_revision += 1;
        self.forget_session_result(&request.id);
        self.session_tabs.remove(&request.id);
        if self.session == Some(request.index) {
            self.navigate_session(None, cx);
        }
        self.remove_session_draft(request.index);
    }

    pub(super) fn dismiss_session_management(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.session_management.open() {
            return false;
        }
        if let Some(parent) = self.session_management.return_after_delete.take() {
            if !self.session_management.has_request() {
                self.session_management.error = None;
            }
            self.show_session_management(parent, window, cx);
        } else {
            let opener = self.session_management.opener.take();
            self.close_session_management();
            if let Some(opener) = opener {
                opener.focus(window);
            } else if self.settings.open {
                self.focus_settings_title(window);
            } else {
                self.focus_composer(window);
            }
            cx.notify();
        }
        true
    }

    pub(super) fn restore_session_management_focus(
        &mut self,
        window: &mut Window,
        cx: &Context<Self>,
    ) {
        let Some(scope) = self.session_management.settled_scope.take() else {
            return;
        };
        if scope.contains_focused(window, cx) || window.focused(cx).is_none() {
            if self.session_management.open() || self.navigation_keyboard_enabled() {
                self.focus_composer(window);
            } else if self.settings.open {
                self.focus_settings_title(window);
            }
        }
    }

    fn delete_session_button(&self, index: usize, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let enabled = self.can_delete_session(index);
        self.button(("delete-session", index), "")
            .gap_1()
            .child(self.text(
                self.preferences.locale.delete_session_label(),
                13.0,
                self.palette.danger,
            ))
            .when(!enabled, |button| button.opacity(0.45).cursor_default())
            .when(enabled, |button| {
                button
                    .tab_index(0)
                    .focus(|button| button.bg(self.palette.hover))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.confirm_session_deletion(index, window, cx);
                    }))
            })
    }

    pub(super) fn session_actions_button(&self, cx: &Context<Self>) -> impl IntoElement {
        self.navigation_control(
            self.icon_button("session-actions", "ellipsis", 26.0),
            self.layout.overlay.is_none(),
        )
        .on_click(cx.listener(|shell, _, window, cx| {
            if let Some(index) = shell.session {
                shell.open_session_actions(index, window, cx);
            }
        }))
    }

    pub(super) fn archives_button(&self, cx: &Context<Self>) -> impl IntoElement {
        self.navigation_control(self.button("archived-sessions", ""), true)
            .justify_start()
            .gap_2()
            .mb_2()
            .child(icon("folder", 15.0, self.palette.muted))
            .child(self.text(
                self.tr("隐藏与归档", "Hidden & Archived"),
                12.0,
                self.palette.muted,
            ))
            .on_click(cx.listener(|shell, _, window, cx| {
                shell.open_session_management(Dialog::Archives, window, cx);
            }))
    }

    pub(super) fn session_management_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let panel = &self.session_management;
        let dialog = panel.dialog?;
        let palette = self.palette;
        let enabled =
            panel.request.is_none() && !self.creation.in_flight() && !self.session_fork.in_flight();
        let metadata = enabled && panel.supports("session_metadata");
        let rename = enabled && panel.supports("session_organization");
        let title = match dialog {
            Dialog::Actions(_) => self.tr("会话操作", "Conversation Actions"),
            Dialog::Rename(_) => self.tr("重命名会话", "Rename Conversation"),
            Dialog::Status(_) => self.tr("会话状态", "Conversation Status"),
            Dialog::Archives => self.tr("隐藏与归档", "Hidden & Archived"),
            Dialog::Delete(_) => self.tr("永久删除会话？", "Permanently delete this conversation?"),
        };
        let confirming_delete = matches!(dialog, Dialog::Delete(_));
        let scope = panel.scope.as_ref()?;
        let mut content = div()
            .id("session-management")
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .max_w(px(450.0))
            .max_h_full()
            .overflow_y_scroll()
            .p_4()
            .bg(palette.bg)
            .border_1()
            .border_color(palette.line)
            .rounded(px(12.0))
            .shadow_lg()
            .when(!panel.editing() && !confirming_delete, |dialog| {
                dialog.track_focus(&self.composer.inputs.focus)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(self.text(title, 16.0, palette.text))
                    .when(!confirming_delete, |heading| {
                        heading.child(
                            self.icon_button("close-session-management", "x", 24.0)
                                .tab_index(0)
                                .focus(|button| button.bg(palette.hover))
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    shell.dismiss_session_management(window, cx);
                                })),
                        )
                    }),
            );
        if let Dialog::Actions(index) | Dialog::Status(index) = dialog {
            let activity = self.live_session_activity(index).or(panel.status);
            let (label, color) = match activity {
                Some(SessionActivity::Running) => ("运行中", palette.success),
                Some(SessionActivity::AwaitingApproval) => ("待审批", palette.danger),
                Some(SessionActivity::Inactive) => ("未运行", palette.muted),
                Some(SessionActivity::Unknown) => ("状态未知", palette.muted),
                None if panel.status_poll.is_some() => ("正在读取…", palette.muted),
                None => ("状态未知", palette.muted),
            };
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(self.text("运行状态", 13.0, palette.text))
                    .child(self.text(label, 13.0, color)),
            );
        }
        match dialog {
            Dialog::Status(index) => {
                let session = &self.snapshot.sessions[index];
                content = content
                    .child(
                        self.text(self.session_title(session).to_owned(), 14.0, palette.text)
                            .truncate(),
                    )
                    .child(
                        self.button("open-status-session", "打开会话")
                            .tab_index(0)
                            .focus(|button| button.bg(palette.hover))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.close_session_management();
                                shell.select_session(index, cx);
                                shell.focus_composer(window);
                            })),
                    );
            }
            Dialog::Actions(index) | Dialog::Rename(index) => {
                let session = &self.snapshot.sessions[index];
                let rename_only = matches!(dialog, Dialog::Rename(_));
                let online = if rename_only {
                    self.can_rename_from_menu(index)
                } else {
                    self.session_controls().online
                };
                let can_fork = self.can_fork();
                let valid_title = session_title_input(&panel.input.text).is_some();
                let can_save = rename && online && panel.input.is_committed() && valid_title;
                content = content
                    .child(self.text(self.tr("会话名称", "Conversation Name"), 13.0, palette.text))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .border_1()
                                    .border_color(palette.strong_line)
                                    .rounded(px(6.0))
                                    .p_1()
                                    .when(panel.editing(), |field| {
                                        field.child(self.input_element(cx))
                                    })
                                    .when(!panel.editing(), |field| {
                                        field.child(self.text(
                                            panel.input.text.clone(),
                                            14.0,
                                            palette.muted,
                                        ))
                                    }),
                            )
                            .child(
                                self.button("save-session-title", self.tr("保存", "Save"))
                                    .when(!can_save, |button| {
                                        button.opacity(0.45).cursor_default()
                                    })
                                    .when(can_save, |button| {
                                        button
                                            .tab_index(0)
                                            .bg(palette.subtle)
                                            .border_1()
                                            .border_color(gpui::transparent_black())
                                            .focus(|button| button.border_color(palette.muted))
                                            .on_click(cx.listener(|shell, _, window, cx| {
                                                shell.focus_composer(window);
                                                shell.rename_from_dialog(cx);
                                            }))
                                    }),
                            ),
                    )
                    .when(panel.editing() && panel.input.is_committed() && !valid_title, |content| {
                        content.child(self.text(
                            self.tr("请输入 1 至 100 个字符的名称，移除换行或其他控制字符。", "Enter a name of 1–100 characters without line breaks or control characters."),
                            12.0, palette.danger,
                        ))
                    })
                    .when(!rename_only, |content| {
                        content.child(
                            div()
                                .flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    self.button(
                                        "pin-session",
                                        if session.pinned {
                                            "取消置顶"
                                        } else {
                                            "置顶会话"
                                        },
                                    )
                                    .when(!(metadata && online), |button| {
                                        button.opacity(0.45).cursor_default()
                                    })
                                    .when(
                                        metadata && online,
                                        |button| {
                                            let desired = !session.pinned;
                                            button
                                                .tab_index(0)
                                                .focus(|button| button.bg(palette.hover))
                                                .on_click(cx.listener(move |shell, _, window, cx| {
                                                    shell.focus_composer(window);
                                                    shell.edit_session(index, Edit::Pin(desired), cx);
                                                }))
                                        },
                                    ),
                                )
                                .child(
                                    self.button("fork-session", "从历史分叉")
                                        .when(!can_fork, |button| {
                                            button.opacity(0.45).cursor_default()
                                        })
                                        .when(can_fork, |button| {
                                            button
                                                .tab_index(0)
                                                .focus(|button| button.bg(palette.hover))
                                                .on_click(cx.listener(|shell, _, window, cx| {
                                                    shell.close_session_management();
                                                    shell.focus_composer(window);
                                                    shell.start_fork(None, cx);
                                                }))
                                        }),
                                )
                                .child(
                                    self.button("archive-session", self.preferences.locale.archive_session_label())
                                        .when(
                                            !(metadata && self.session_idle_for_history_change()),
                                            |button| button.opacity(0.45).cursor_default(),
                                        )
                                        .when(
                                            metadata && self.session_idle_for_history_change(),
                                            |button| {
                                                button
                                                    .tab_index(0)
                                                    .focus(|button| button.bg(palette.hover))
                                                    .on_click(cx.listener(move |shell, _, window, cx| {
                                                        shell.focus_composer(window);
                                                        shell.edit_session(
                                                            index,
                                                            Edit::Archive(true),
                                                            cx,
                                                        );
                                                    }))
                                            },
                                        ),
                                )
                                .child(self.delete_session_button(index, cx)),
                        )
                    });
            }
            Dialog::Delete(index) => {
                let session = &self.snapshot.sessions[index];
                let enabled = self.can_delete_session(index);
                content = content
                    .child(self.confirmation_target(&session.project_id).child(self.confirmation_field(
                        "delete-session-title", self.tr("会话", "Session"), self.session_title(session).to_owned(),
                    )))
                    .child(self.text(
                        self.tr(
                            "如果会话仍打开，节点会先关闭会话，再永久删除记录。所有设备都将无法访问此会话。此操作无法撤销。",
                            "If the session is open, the node will close it before permanently deleting its history. The session will be removed for all connected devices. This cannot be undone.",
                        ),
                        13.0,
                        palette.muted,
                    ))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                self.button(
                                    "cancel-session-deletion",
                                    if panel.has_request() {
                                        self.tr("关闭", "Close")
                                    } else {
                                        self.tr("取消", "Cancel")
                                    },
                                )
                                .when_some(panel.delete_focus.as_ref(), |button, focus| {
                                    button.track_focus(focus)
                                })
                                .tab_index(0)
                                .focus(|button| button.bg(palette.hover))
                                .on_click(cx.listener(
                                    |shell, _, window, cx| {
                                        shell.dismiss_session_management(window, cx);
                                    },
                                )),
                            )
                            .child(
                                self.button("confirm-session-deletion", "")
                                    .child(self.text(
                                        self.tr("永久删除", "Delete Permanently"),
                                        13.0,
                                        palette.danger,
                                    ))
                                    .when(!enabled, |button| button.opacity(0.45).cursor_default())
                                    .when(enabled, |button| {
                                        button
                                            .tab_index(0)
                                            .focus(|button| button.bg(palette.hover))
                                            .on_click(cx.listener(move |shell, _, window, cx| {
                                                if let Some(cancel) =
                                                    &shell.session_management.delete_focus
                                                {
                                                    cancel.focus(window);
                                                }
                                                shell.delete_from_dialog(index, cx)
                                            }))
                                    }),
                            ),
                    );
            }
            Dialog::Archives => {
                content = content
                    .children(self.archived_project_rows(cx))
                    .child(self.text(
                        self.tr("已归档会话（所有设备）", "Archived Sessions (All Devices)"),
                        13.0,
                        palette.muted,
                    ))
                    .child(self.archived_sessions(None, cx));
            }
        }
        Some(
            div()
                .id("session-management-scrim")
                .track_focus(scope)
                .map(|dialog| {
                    let scope = if panel.editing() && self.composer_is_marked() {
                        &self.composer.inputs.focus
                    } else {
                        scope
                    };
                    super::project_management::trap_dialog_focus(dialog, scope)
                })
                .capture_key_down(
                    cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape"
                            && !event.keystroke.modifiers.modified()
                            && !shell.focused_input_is_marked(window)
                        {
                            shell.dismiss_session_management(window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }),
                )
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::rgba(0x00000039))
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .child(
                    content.when(!matches!(dialog, Dialog::Status(_)), |content| {
                        content.child(self.session_management_feedback(None, cx))
                    }),
                ),
        )
    }

    pub(super) fn archive_settings(&self, focus: &FocusHandle, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.text(self.tr(
                "归档和恢复会话会同步到连接此节点的所有设备。",
                "Archiving and restoring sessions syncs across all devices connected to this node.",
            ), 13., self.palette.muted))
            .child(self.archived_sessions(Some(focus), cx))
            .child(self.session_management_feedback(Some(focus), cx))
    }

    fn archived_sessions(&self, focus: Option<&FocusHandle>, cx: &Context<Self>) -> Div {
        let panel = &self.session_management;
        let metadata = panel.supports("session_metadata")
            && panel.request.is_none()
            && !self.creation.in_flight()
            && !self.session_fork.in_flight();
        let palette = self.palette;
        let mut archived = self
            .snapshot
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| session.archived && !session.deleted && !session.project_removed)
            .peekable();
        div()
            .flex()
            .flex_col()
            .when(archived.peek().is_none(), |list| {
                list.child(self.text(
                    self.tr("没有已归档的聊天。", "No archived conversations."),
                    13.0,
                    palette.muted,
                ))
            })
            .children(archived.map(|(index, session)| {
                let project = self
                    .snapshot
                    .projects
                    .iter()
                    .find(|project| project.id == session.project_id);
                let focus = focus.cloned();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h(px(60.0))
                    .border_t_1()
                    .border_color(palette.line)
                    .child(crate::icons::icon(
                        self.session_icon(session),
                        14.0,
                        palette.muted,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                self.text(
                                    self.session_title(session).to_owned(),
                                    14.0,
                                    palette.text,
                                )
                                .truncate(),
                            )
                            .when_some(project, |label, project| {
                                label.child(
                                    self.text(project.name.clone(), 12.0, palette.muted)
                                        .truncate(),
                                )
                            }),
                    )
                    .child(
                        self.button(("restore-session", index), self.tr("恢复", "Restore"))
                            .when(focus.is_some(), |button| button.h(px(44.0)))
                            .when(!metadata, |button| button.opacity(0.45).cursor_default())
                            .when(metadata, |button| {
                                button
                                    .tab_index(0)
                                    .focus(|button| button.bg(palette.hover))
                                    .on_click(cx.listener(move |shell, _, window, cx| {
                                        if let Some(focus) = &focus {
                                            focus.focus(window);
                                        } else {
                                            shell.focus_composer(window);
                                        }
                                        shell.edit_session(index, Edit::Archive(false), cx);
                                    }))
                            }),
                    )
                    .child(self.delete_session_button(index, cx))
            }))
    }

    fn session_management_feedback(&self, focus: Option<&FocusHandle>, cx: &Context<Self>) -> Div {
        let panel = &self.session_management;
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(panel.reading_capabilities.is_some(), |status| {
                status.child(self.text("正在读取节点操作能力…", 12.0, palette.muted))
            })
            .when_some(panel.capability_error.as_ref(), |status, error| {
                status.child(self.text(error.clone(), 12.0, palette.danger))
            })
            .when(
                focus.is_some()
                    && panel.capabilities.is_some()
                    && !panel.supports("session_metadata"),
                |status| {
                    status.child(self.text(
                        "当前节点未提供恢复归档会话的能力。",
                        12.0,
                        palette.muted,
                    ))
                },
            )
            .when(panel.pending.is_some(), |status| {
                let message = if panel
                    .request
                    .as_ref()
                    .is_some_and(|request| matches!(request.edit, Edit::Delete))
                {
                    "正在处理删除请求…"
                } else {
                    "正在核对节点会话资料…"
                };
                status.child(self.text(message, 12.0, palette.muted))
            })
            .when_some(panel.error.as_ref(), |status, error| {
                status.child(self.text(error.clone(), 12.0, palette.danger))
            })
            .when_some(
                panel.request.as_ref().filter(|_| panel.pending.is_none()),
                |status, request| {
                    let request = request.clone();
                    let focus = focus.cloned();
                    status.child(
                        div().flex().child(
                            self.button(
                                "verify-session-edit",
                                if matches!(request.edit, Edit::Delete) {
                                    "核对删除结果"
                                } else {
                                    "核对会话资料"
                                },
                            )
                            .tab_index(0)
                            .tab_stop(if focus.is_some() {
                                !panel.open()
                            } else {
                                panel.open()
                                    || self.navigation_keyboard_enabled()
                                        && self.layout.overlay != Some(super::Overlay::Inspector)
                            })
                            .focus(|button| button.bg(palette.hover))
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    if let Some(focus) = &focus {
                                        focus.focus(window);
                                    } else if let Some(cancel) =
                                        &shell.session_management.delete_focus
                                    {
                                        cancel.focus(window);
                                    } else {
                                        shell.focus_composer(window);
                                    }
                                    shell.submit_session_edit(request.clone(), true, cx);
                                },
                            )),
                        ),
                    )
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionState, RunPhase, RunProjection, SessionActivity, live_activity};
    use work_core::SettlementOutcome;

    async fn session_reply(
        listener: &tokio::net::TcpListener,
        method: &str,
        status: &str,
        body: &str,
    ) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert_eq!(
            line,
            format!("{method} /api/v1/sessions/original HTTP/1.1\r\n")
        );
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn delete_checks_fresh_node_activity_even_without_a_live_transcript() {
        use super::{Edit, Outcome, Request, WorkspaceClient};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            WorkspaceClient::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let request = Request {
            index: 0,
            id: "original".into(),
            project: "project".into(),
            edit: Edit::Delete,
            quick: false,
            check_idle: false,
        };
        for (status, pending, project, reason) in [
            ("offline", false, "project", None),
            ("offline", true, "project", Some("待继续")),
            ("running", false, "project", Some("正在运行")),
            ("awaiting_input", false, "project", Some("等待审批或回复")),
            ("unknown", false, "project", Some("无法确认")),
            ("offline", false, "other", Some("不一致")),
        ] {
            let record = serde_json::json!({
                "sessionId": "original",
                "projectId": project,
                "status": status,
                "pendingResume": pending,
                "createdAt": 1,
                "updatedAt": 2,
                "lastSeq": 0,
            });
            let serve = async {
                session_reply(&listener, "GET", "200 OK", &record.to_string()).await;
                if reason.is_none() {
                    session_reply(&listener, "DELETE", "204 No Content", "").await;
                }
            };
            let (outcome, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::join!(request.run(&client, false), serve)
            })
            .await
            .unwrap();
            match reason {
                Some(reason) => assert!(
                    matches!(outcome, Outcome::DeleteBlocked { chinese, .. } if chinese.contains(reason))
                ),
                None => assert!(matches!(outcome, Outcome::Deleted)),
            }
        }
    }

    #[tokio::test]
    async fn uncertain_delete_reads_back_the_original_record_without_deleting_again() {
        use super::{Edit, Outcome, Request, WorkspaceClient};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            WorkspaceClient::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let request = Request {
            index: 0,
            id: "original".into(),
            project: "project".into(),
            edit: Edit::Delete,
            quick: false,
            check_idle: false,
        };
        let record = r#"{"sessionId":"original","projectId":"project","status":"idle","createdAt":1,"updatedAt":2,"lastSeq":0}"#;
        for (status, body) in [
            ("404 Not Found", r#"{"error":"missing"}"#),
            ("200 OK", record),
        ] {
            let serve = async {
                session_reply(&listener, "GET", "200 OK", record).await;
                session_reply(
                    &listener,
                    "DELETE",
                    "500 Internal Server Error",
                    r#"{"error":"unavailable"}"#,
                )
                .await;
                session_reply(&listener, "GET", status, body).await;
            };
            let (outcome, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::join!(request.run(&client, false), serve)
            })
            .await
            .unwrap();
            if status == "404 Not Found" {
                assert!(matches!(outcome, Outcome::Deleted));
            } else {
                assert!(matches!(outcome, Outcome::Unverified(_)));
            }
        }
    }

    #[test]
    fn manual_metadata_check_finishes_on_a_conflict_or_missing_session() {
        use super::{Edit, Outcome, Request, WorkspaceClient};

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let client = WorkspaceClient::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
                let request = Request {
                    index: 0,
                    id: "original".into(),
                    project: "project".into(),
                    edit: Edit::Rename("Requested title".into()),
                    quick: false,
                    check_idle: false,
                };
                let renamed = r#"{"sessionId":"original","projectId":"project","title":"Other title","status":"idle","createdAt":1,"updatedAt":2,"lastSeq":0}"#;
                for (status, body) in [
                    ("503 Service Unavailable", r#"{"error":"unavailable"}"#),
                    ("200 OK", renamed),
                    ("404 Not Found", r#"{"error":"missing"}"#),
                ] {
                    let reply = session_reply(&listener, "GET", status, body);
                    let (outcome, ()) = tokio::join!(request.run(&client, true), reply);
                    match status {
                        "200 OK" => assert!(matches!(outcome, Outcome::Observed { session, matched: false } if session.title == "Other title")),
                        "404 Not Found" => assert!(matches!(outcome, Outcome::Rejected(_))),
                        _ => assert!(matches!(outcome, Outcome::Unverified(_))),
                    }
                }
            });
    }

    #[test]
    fn rename_accepts_trimmed_titles_and_rejects_invalid_input() {
        use super::session_title_input;
        assert_eq!(session_title_input("  会话  "), Some("会话"));
        let limit = "会".repeat(100);
        assert_eq!(session_title_input(&limit), Some(limit.as_str()));
        for invalid in [" \t", "first\nsecond", "a\0b", &"会".repeat(101)] {
            assert_eq!(session_title_input(invalid), None);
        }
    }

    #[test]
    fn live_activity_tracks_settlement_approval_and_connection() {
        let mut projection = RunProjection::new("session");
        assert_eq!(live_activity(&projection, false), SessionActivity::Inactive);
        projection.phase = RunPhase::AwaitingSettlement;
        assert_eq!(live_activity(&projection, false), SessionActivity::Running);
        projection.phase = RunPhase::AwaitingInput;
        assert_eq!(
            live_activity(&projection, false),
            SessionActivity::AwaitingApproval
        );
        projection.phase = RunPhase::Settled(SettlementOutcome::Completed);
        assert_eq!(
            live_activity(&projection, true),
            SessionActivity::AwaitingApproval
        );
        assert_eq!(live_activity(&projection, false), SessionActivity::Inactive);
        projection.connection = ConnectionState::Reconnecting;
        assert_eq!(live_activity(&projection, false), SessionActivity::Unknown);
    }
}
