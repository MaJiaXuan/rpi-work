//! Session creation and one-shot actions that wait for the new session's access.
//! A missing readback is retried by ID. An unknown write cannot be retried safely.

use gpui::{Context, Task};
use rpi_extcore::reply::ReplyKind;
use std::time::Duration;
use work_client::{ClientError, LocalError};

use super::{DraftKey, Shell, rejected};
use crate::{
    data::{Creation, SessionItem},
    prompt::Draft,
};

pub(super) struct WelcomeSend {
    revision: u64,
    message: String,
    last_attachment: Option<u64>,
    attachment_count: usize,
}

impl WelcomeSend {
    fn capture(draft: &Draft) -> Self {
        Self {
            revision: draft.input.revision,
            message: draft.message(),
            last_attachment: draft.last_attachment(),
            attachment_count: draft.attachments.len(),
        }
    }

    fn matches(&self, draft: &Draft) -> bool {
        draft.can_send()
            && draft.input.revision == self.revision
            && draft.message() == self.message
            && draft.last_attachment() == self.last_attachment
            && draft.attachments.len() == self.attachment_count
    }
}

pub(super) enum SessionCreation {
    New,
    NewTab,
    Help,
    Send(WelcomeSend),
    Review,
}

impl SessionCreation {
    pub(super) fn from_draft(draft: &Draft) -> Self {
        Self::Send(WelcomeSend::capture(draft))
    }
}

pub(super) enum CreationError {
    Agent {
        backend: String,
        message: String,
        login: bool,
    },
    HostStartupTimeout,
    HostUnavailable,
    Failed {
        message: String,
        review: String,
    },
    Readback {
        backend: String,
        project: usize,
        id: String,
        message: String,
    },
    Unknown,
}

fn agent_failure(backend: &str, error: &ClientError) -> Option<bool> {
    if backend == "rpi" {
        return None;
    }
    match error {
        ClientError::Api { status, message }
            if status.as_u16() == 422 && message.starts_with("ACP ") =>
        {
            Some(message == "ACP authentication required")
        }
        ClientError::Acp(details) => Some(
            serde_json::from_str::<serde_json::Value>(details)
                .is_ok_and(|e| e["code"].as_i64() == Some(-32000)),
        ),
        _ => None,
    }
}

impl CreationError {
    fn write(error: ClientError) -> Self {
        if error.is_host_startup_timeout() {
            Self::HostStartupTimeout
        } else if matches!(
            error,
            ClientError::Local(LocalError::Service {
                kind: ReplyKind::HostUnavailable,
                ..
            })
        ) {
            Self::HostUnavailable
        } else if rejected(&error)
            || matches!(
                error,
                ClientError::Acp(_)
                    | ClientError::Process(_)
                    | ClientError::ChildExited(_)
                    | ClientError::ProtocolMismatch(_)
            )
        {
            Self::Failed {
                message: format!("新建对话失败：{error}"),
                review: format!("创建独立审阅会话失败：{error}"),
            }
        } else {
            Self::Unknown
        }
    }

    pub(super) fn message(&self) -> &str {
        match self {
            Self::Agent { message, .. } => message,
            Self::HostStartupTimeout => "rpi 宿主启动超时，节点未创建会话。草稿已保留，可以重试。",
            Self::HostUnavailable => "rpi 未能启动新会话。请检查默认模型及供应商凭据，然后重试。",
            Self::Failed { message, .. } | Self::Readback { message, .. } => message,
            Self::Unknown => "新建结果未知。重新连接后可查看节点会话列表。",
        }
    }

    fn review_message(&self) -> &str {
        match self {
            Self::HostStartupTimeout | Self::HostUnavailable | Self::Agent { .. } => self.message(),
            Self::Failed { review, .. } => review,
            Self::Readback { .. } => "独立审阅未提交。可从左栏核对已创建的会话。",
            Self::Unknown => "独立审阅未提交。请核对节点会话列表。",
        }
    }
}

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Creating {
        _task: Task<()>,
    },
    Failed(CreationError),
}

enum Pending {
    Send(WelcomeSend),
    Review,
}

#[derive(Debug, PartialEq, Eq)]
enum BoundAction {
    Send,
    Review,
    ReviewUnavailable,
}

#[derive(Default)]
pub(super) struct State {
    status: Status,
    pending: Option<(usize, Pending)>,
}

impl State {
    pub(super) fn clear_agent_error(&mut self, id: &str) {
        if matches!(self.error(),Some(CreationError::Agent{backend,..}) if backend==id) {
            self.status = Status::Idle;
        }
    }

    pub(super) fn in_flight(&self) -> bool {
        matches!(self.status, Status::Creating { .. })
    }

    pub(super) fn error(&self) -> Option<&CreationError> {
        match &self.status {
            Status::Failed(error) => Some(error),
            _ => None,
        }
    }

    pub(super) fn readback_project(&self) -> Option<usize> {
        match self.error() {
            Some(CreationError::Readback { project, .. }) => Some(*project),
            _ => None,
        }
    }

    pub(super) fn forget_project(&mut self, project: usize) {
        if self.readback_project() == Some(project) {
            self.status = Status::Idle;
        }
    }

    fn can_start(&self, project: usize) -> bool {
        !self.in_flight()
            && !matches!(self.error(), Some(CreationError::Unknown))
            && self
                .readback_project()
                .is_none_or(|origin| origin == project)
    }

    fn target(&self, project: usize, review: bool) -> Option<Target> {
        if !self.can_start(project) {
            return None;
        }
        match self.error() {
            Some(CreationError::Readback { id, .. }) => {
                (!review).then(|| Target::Verify(id.clone()))
            }
            _ => Some(Target::New),
        }
    }

    fn complete(
        &mut self,
        project: usize,
        backend: &str,
        result: Option<Creation>,
    ) -> Option<SessionItem> {
        let failure = match result {
            Some(Creation::Created(session)) => {
                self.status = Status::Idle;
                return Some(session);
            }
            Some(Creation::ReadFailed { id, error }) => CreationError::Readback {
                backend: backend.to_owned(),
                project,
                id,
                message: format!("节点已创建会话，读取详情失败：{error}"),
            },
            Some(Creation::WriteFailed(error)) => CreationError::write(error),
            None => CreationError::Unknown,
        };
        self.status = Status::Failed(failure);
        None
    }

    pub(super) fn cancel_first_prompt(&mut self, index: usize) {
        if matches!(self.pending, Some((target, Pending::Send(_))) if target == index) {
            self.pending = None;
        }
    }

    pub(super) fn awaiting_review(&self) -> bool {
        matches!(self.pending, Some((_, Pending::Review)))
    }

    pub(super) fn awaiting_bind(&self) -> bool {
        self.pending.is_some()
    }

    /// Return whether a detached review needs a failure notice.
    pub(super) fn cancel_binding(&mut self) -> bool {
        matches!(self.pending.take(), Some((_, Pending::Review)))
    }

    fn on_access(
        &mut self,
        index: usize,
        final_access: bool,
        can_send: bool,
        draft: Option<&Draft>,
    ) -> Option<BoundAction> {
        let (target, _) = self.pending.as_ref()?;
        if *target != index || (!final_access && !can_send) {
            return None;
        }
        // Consume once, even if the user edited the draft or access was denied.
        match self.pending.take()?.1 {
            Pending::Review if can_send => Some(BoundAction::Review),
            Pending::Review => Some(BoundAction::ReviewUnavailable),
            Pending::Send(send) if can_send && draft.is_some_and(|d| send.matches(d)) => {
                Some(BoundAction::Send)
            }
            Pending::Send(_) => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    New,
    Verify(String),
}

struct Request {
    project: usize,
    revision: u64,
    welcome: bool,
    source: SessionCreation,
}

struct Selection {
    index: usize,
    move_draft: bool,
    source: SessionCreation,
}

impl Request {
    /// Merge a confirmed session even after navigation. Only the original
    /// destination may receive focus, a draft or an automatic first message.
    fn merge(
        self,
        sessions: &mut Vec<SessionItem>,
        session: SessionItem,
        project: Option<usize>,
        revision: u64,
    ) -> Result<Option<Selection>, &'static str> {
        let existing = sessions.iter().position(|item| item.id == session.id);
        let review = matches!(self.source, SessionCreation::Review);
        let archived = session.archived;
        if review && (existing.is_some() || archived) {
            return Err("节点未确认一个新的可用审阅会话。");
        }
        let index = if let Some(index) = existing {
            sessions[index] = session;
            index
        } else {
            sessions.push(session);
            sessions.len() - 1
        };
        if project != Some(self.project) || revision != self.revision {
            return Ok(None);
        }
        let fresh = existing.is_none() && !archived;
        let source = match self.source {
            SessionCreation::Send(_) if !fresh => SessionCreation::New,
            source => source,
        };
        Ok(Some(Selection {
            index,
            move_draft: self.welcome
                && fresh
                && !review
                && !matches!(source, SessionCreation::Help),
            source,
        }))
    }
}

impl Shell {
    pub(super) fn can_create_session(&self) -> bool {
        self.node.is_some()
            && !self.local_node_unavailable()
            && self
                .project
                .is_some_and(|project| self.creation.can_start(project))
            && !self.project_form.registering()
            && !self.drafts.loading_attachments(self.draft_key())
            && !self.session_fork.in_flight()
    }

    pub(super) fn can_start_welcome_session(&self) -> bool {
        self.session.is_none() && self.can_create_session()
    }

    pub(super) fn create_session(&mut self, source: SessionCreation, cx: &mut Context<Self>) {
        self.create_session_with_agent(source, None, cx);
    }

    // A picker selection is for one new conversation. Never rebind an existing
    // session, change the device default, or redirect a readback retry.
    pub(super) fn start_agent_conversation(&mut self, backend: &str, cx: &mut Context<Self>) {
        if self.creation.readback_project().is_none() {
            self.create_session_with_agent(SessionCreation::New, Some(backend), cx);
        }
    }

    fn create_session_with_agent(
        &mut self,
        source: SessionCreation,
        selected: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_create_session() {
            return;
        }
        let (Some(node), Some(project)) = (self.node.as_ref(), self.project) else {
            return;
        };
        let review = matches!(source, SessionCreation::Review);
        let Some(target) = self.creation.target(project, review) else {
            return;
        };
        let backend = if let Some(CreationError::Readback { backend, .. }) = self.creation.error() {
            // A verification retry belongs to the original creation, even after changing defaults.
            backend.clone()
        } else if matches!(source, SessionCreation::Help) {
            "rpi".to_owned()
        } else {
            selected
                .unwrap_or(&self.preferences.agent_backend)
                .to_owned()
        };
        let work = node.create_session(
            self.snapshot.projects[project].id.clone(),
            match target {
                Target::New => None,
                Target::Verify(id) => Some(id),
            },
            review,
            backend.clone(),
        );
        let request = Request {
            project,
            revision: self.navigation_revision,
            welcome: self.session.is_none(),
            source,
        };
        let task = cx.spawn(async move |this, cx| {
            let result = work.await.ok();
            let _ = this.update(cx, |shell, cx| {
                shell.finish_creation(request, result, &backend, cx);
                cx.notify();
            });
        });
        self.creation.status = Status::Creating { _task: task };
        cx.notify();
    }

    fn finish_creation(
        &mut self,
        request: Request,
        result: Option<Creation>,
        backend: &str,
        cx: &mut Context<Self>,
    ) {
        let project = request.project;
        if let Some(Creation::WriteFailed(error)) = &result
            && let Some(login) = agent_failure(backend, error)
        {
            let name = super::settings::agent_name(backend);
            let reason = if login {
                self.tr("尚未登录或配置模型。", "needs sign-in or model setup.")
            } else {
                self.tr(
                    "启动失败，请检查安装和登录状态。",
                    "could not start. Check installation and sign-in.",
                )
            };
            let message = format!("{name} {reason}");
            self.creation.status = Status::Failed(CreationError::Agent {
                backend: backend.to_owned(),
                message: message.clone(),
                login,
            });
            self.note_agent_result(
                backend,
                if login {
                    work_host::managed_acp::Check::SignIn
                } else {
                    work_host::managed_acp::Check::Failed
                },
            );
            if request.revision == self.navigation_revision && self.session.is_some() {
                self.show_workbench_notice(message, Duration::from_secs(6), cx);
            }
            return;
        }
        let Some(session) = self.creation.complete(project, backend, result) else {
            if request.revision == self.navigation_revision
                && let Some(error) = self.creation.error()
            {
                if matches!(request.source, SessionCreation::Review) {
                    self.files.set_review_notice(error.review_message());
                } else if self.session.is_some() {
                    self.show_workbench_notice(
                        error.message().to_owned(),
                        Duration::from_secs(6),
                        cx,
                    );
                }
            }
            return;
        };
        self.note_agent_result(backend, work_host::managed_acp::Check::Ready);
        let selection = match request.merge(
            &mut self.snapshot.sessions,
            session,
            self.project,
            self.navigation_revision,
        ) {
            Err(notice) => {
                self.files.set_review_notice(notice);
                return;
            }
            Ok(selection) => selection,
        };
        self.session_catalog_revision += 1;
        let Some(Selection {
            index,
            move_draft,
            source,
        }) = selection
        else {
            return;
        };
        if move_draft {
            self.drafts
                .bind_welcome(project, index, &self.snapshot, &self.queue);
        }
        if matches!(source, SessionCreation::NewTab) && self.snapshot.sessions[index].visible() {
            self.keep_current_session_tab();
            self.session_tabs.open(&self.snapshot.sessions[index].id);
        }
        self.select_session(index, cx);
        if move_draft && matches!(source, SessionCreation::Send(_)) && backend == "rpi" {
            self.composer.config.bind_welcome_choices(project, index);
        }
        match source {
            SessionCreation::New | SessionCreation::NewTab | SessionCreation::Help => {}
            SessionCreation::Send(send) => {
                self.creation.pending = Some((index, Pending::Send(send)))
            }
            SessionCreation::Review => {
                self.creation.pending = Some((index, Pending::Review));
                self.files.set_review_notice("正在绑定独立审阅会话…");
            }
        }
    }

    pub(super) fn complete_binding(
        &mut self,
        index: usize,
        final_access: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.creation.awaiting_bind() {
            return;
        }
        let controls = self.session_controls();
        if self.composer.config.preparing_first_prompt(index) {
            if !controls.online
                || controls.busy
                || (final_access
                    && self
                        .runtime
                        .frame
                        .as_ref()
                        .is_none_or(|frame| frame.access.is_none() || !frame.dialogs.is_empty()))
            {
                self.creation.cancel_first_prompt(index);
            }
            return;
        }
        let can_send = controls.send;
        let draft = self.drafts.get(&DraftKey::Session(index));
        match self
            .creation
            .on_access(index, final_access, can_send, draft)
        {
            Some(BoundAction::Send) => self.send_prompt(false, cx),
            Some(BoundAction::Review) => {
                self.files.clear_review_notice();
                self.send_prompt(true, cx);
            }
            Some(BoundAction::ReviewUnavailable) => self
                .files
                .set_review_notice("独立会话未确认可发送，审阅尚未提交。"),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Snapshot;

    fn draft() -> Draft {
        let mut draft = Draft::default();
        draft.input.replace(None, "first message");
        draft
    }

    #[test]
    fn failed_acp_creation_is_actionable_and_safe_to_retry() {
        let login = ClientError::Api {
            status: reqwest::StatusCode::UNPROCESSABLE_ENTITY,
            message: "ACP authentication required".into(),
        };
        assert_eq!(agent_failure("pi", &login), Some(true));
        assert_eq!(agent_failure("rpi", &login), None);
        let old = ClientError::Api {
            status: reqwest::StatusCode::UNPROCESSABLE_ENTITY,
            message: "ACP session could not start.".into(),
        };
        assert_eq!(agent_failure("pi", &old), Some(false));
        let mut state = State {
            status: Status::Failed(CreationError::Agent {
                backend: "pi".into(),
                message: "Sign in".into(),
                login: true,
            }),
            ..Default::default()
        };
        assert_eq!(state.target(0, false), Some(Target::New));
        state.clear_agent_error("claude");
        assert!(state.error().is_some());
        state.clear_agent_error("pi");
        assert!(state.error().is_none());
    }

    #[test]
    fn readback_only_retries_the_created_id_in_the_original_project() {
        let mut state = State::default();
        state.complete(
            0,
            "pi",
            Some(Creation::ReadFailed {
                id: "created".into(),
                error: ClientError::Protocol("disconnected".into()),
            }),
        );
        state.forget_project(1);
        assert!(matches!(state.error(),Some(CreationError::Readback{backend,..}) if backend=="pi"));
        assert_eq!(state.target(1, false), None);
        assert_eq!(state.target(0, true), None);
        assert_eq!(
            state.target(0, false),
            Some(Target::Verify("created".into()))
        );
        state.forget_project(0);
        assert_eq!(state.target(1, false), Some(Target::New));
    }

    #[test]
    fn lost_creation_result_blocks_duplicate_writes() {
        let mut state = State::default();
        state.complete(0, "rpi", None);
        assert_eq!(state.target(0, false), None);
        assert_eq!(state.target(1, true), None);
    }

    #[test]
    fn navigation_keeps_the_catalog_update_but_cancels_the_first_send() {
        for (project, revision) in [(Some(1), 7), (Some(0), 8), (None, 7)] {
            let request = Request {
                project: 0,
                revision: 7,
                welcome: true,
                source: SessionCreation::from_draft(&draft()),
            };
            let mut sessions = vec![];
            let session = Snapshot::fixture().sessions.remove(0);
            assert!(
                request
                    .merge(&mut sessions, session, project, revision)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(sessions.len(), 1);
        }
    }

    #[test]
    fn only_a_fresh_session_can_take_the_welcome_draft_or_start_a_review() {
        let merge = |sessions: &mut Vec<SessionItem>, source, archived| {
            let mut session = Snapshot::fixture().sessions.remove(0);
            session.archived = archived;
            Request {
                project: 0,
                revision: 7,
                welcome: true,
                source,
            }
            .merge(sessions, session, Some(0), 7)
        };
        let mut sessions = vec![];
        let send = || SessionCreation::from_draft(&draft());
        let fresh = merge(&mut sessions, send(), false).unwrap().unwrap();
        assert!(fresh.move_draft && matches!(fresh.source, SessionCreation::Send(_)));
        let duplicate = merge(&mut sessions, send(), false).unwrap().unwrap();
        assert!(!duplicate.move_draft && matches!(duplicate.source, SessionCreation::New));
        assert_eq!(sessions.len(), 1);
        let help = merge(&mut vec![], SessionCreation::Help, false)
            .unwrap()
            .unwrap();
        assert!(!help.move_draft && matches!(help.source, SessionCreation::Help));
        assert!(merge(&mut sessions, SessionCreation::Review, false).is_err());
        assert!(merge(&mut vec![], SessionCreation::Review, true).is_err());
        let archived = merge(&mut vec![], send(), true).unwrap().unwrap();
        assert!(!archived.move_draft && matches!(archived.source, SessionCreation::New));
    }

    fn pending_send(draft: &Draft) -> State {
        State {
            pending: Some((2, Pending::Send(WelcomeSend::capture(draft)))),
            ..State::default()
        }
    }

    #[test]
    fn first_message_waits_for_access_to_the_requested_session_and_runs_once() {
        let draft = draft();
        let mut state = pending_send(&draft);
        assert_eq!(state.on_access(0, true, true, Some(&draft)), None);
        assert_eq!(state.on_access(2, false, false, Some(&draft)), None);
        assert_eq!(
            state.on_access(2, false, true, Some(&draft)),
            Some(BoundAction::Send)
        );
        assert_eq!(state.on_access(2, true, true, Some(&draft)), None);
    }

    #[test]
    fn editing_then_reverting_or_losing_access_cancels_the_automatic_send() {
        let mut draft = draft();
        let mut state = pending_send(&draft);
        draft.input.replace(None, "!");
        draft.input.replace(Some(13..14), "");
        assert_eq!(draft.message(), "first message");
        assert_eq!(state.on_access(2, true, true, Some(&draft)), None);
        assert!(!state.awaiting_bind());
        let mut state = pending_send(&draft);
        assert_eq!(state.on_access(2, true, false, Some(&draft)), None);
        assert_eq!(state.on_access(2, true, true, Some(&draft)), None);
    }

    #[test]
    fn a_failed_setting_cancels_only_its_own_initial_send() {
        let draft = draft();
        let mut state = pending_send(&draft);
        state.cancel_first_prompt(3);
        assert!(state.awaiting_bind());
        state.cancel_first_prompt(2);
        assert_eq!(state.on_access(2, true, true, Some(&draft)), None);
        state.pending = Some((2, Pending::Review));
        state.cancel_first_prompt(2);
        assert_eq!(
            state.on_access(2, true, true, None),
            Some(BoundAction::Review)
        );
    }

    #[test]
    fn review_does_not_need_a_draft_and_reports_final_denial_once() {
        let mut state = State::default();
        for (allowed, action) in [
            (true, BoundAction::Review),
            (false, BoundAction::ReviewUnavailable),
        ] {
            state.pending = Some((1, Pending::Review));
            assert_eq!(state.on_access(1, true, allowed, None), Some(action));
            assert!(!state.awaiting_review());
        }
    }
}
