//! Sidebar activity and unread results from the connected node.

use std::{collections::HashMap, sync::Arc, time::Duration};

use gpui::{Context, Div, FocusHandle, Hsla, Stateful, Task, Window, div, prelude::*, px};
use work_core::{SettlementOutcome, api::SessionActivity};

use super::Shell;
use crate::data::{AbortRead, CatalogRun, SessionItem, SettlementReplay};

const POLL_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Filter {
    #[default]
    All,
    Running,
    AwaitingApproval,
}

impl Filter {
    pub(super) fn matches(self, activity: Option<SessionActivity>) -> bool {
        match self {
            Self::All => true,
            Self::Running => matches!(
                activity,
                Some(SessionActivity::Running | SessionActivity::AwaitingApproval)
            ),
            Self::AwaitingApproval => activity == Some(SessionActivity::AwaitingApproval),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "全部会话",
            Self::Running => "执行中",
            Self::AwaitingApproval => "待审批",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Refresh {
    #[default]
    Ready,
    Loading,
    Failed,
}

pub(super) struct Panel {
    trigger: FocusHandle,
    filter: Filter,
    menu_open: bool,
    refresh: Refresh,
    poll: Option<Task<()>>,
    refresh_requested: Arc<tokio::sync::Notify>,
    observed: HashMap<String, CatalogEntry>,
    alert: Option<Alert>,
}

#[derive(Default)]
struct CatalogEntry {
    run: CatalogRun,
    activity: Option<SessionActivity>,
    unread: Option<ResultLabel>,
    marked_unread: bool,
    visits: u64,
    retry: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResultLabel {
    Completed,
    Failed,
    Interrupted,
    Suspended,
    Declined,
    AwaitingApproval,
}

/// The session catalog groups questions and permission requests together.
/// Only a live dialog lets us distinguish them without opening a background session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Attention {
    Input,
    Approval,
    Reply,
    Failed,
}

impl Attention {
    fn classify(
        activity: Option<SessionActivity>,
        question: Option<bool>,
        unread: Option<ResultLabel>,
    ) -> Option<Self> {
        match activity {
            Some(SessionActivity::AwaitingApproval) => Some(match question {
                Some(true) => Self::Reply,
                Some(false) => Self::Approval,
                None => Self::Input,
            }),
            Some(SessionActivity::Running) => None,
            _ if unread == Some(ResultLabel::Failed) => Some(Self::Failed),
            _ => None,
        }
    }
}

impl ResultLabel {
    fn from_run(run: &CatalogRun) -> Option<Self> {
        let data = run.settlement.as_ref()?;
        Self::from_outcome(&work_core::api::events::settlement(
            data["outcome"].as_str(),
            data,
        ))
    }

    pub(super) fn from_outcome(outcome: &SettlementOutcome) -> Option<Self> {
        match outcome {
            SettlementOutcome::Completed => Some(Self::Completed),
            SettlementOutcome::Failed => Some(Self::Failed),
            SettlementOutcome::Interrupted => Some(Self::Interrupted),
            SettlementOutcome::Suspended => Some(Self::Suspended),
            SettlementOutcome::Declined => Some(Self::Declined),
            SettlementOutcome::Compacted | SettlementOutcome::Unknown(_) => None,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Completed => "已完成",
            Self::Failed => "执行失败",
            Self::Interrupted => "已停止",
            Self::Suspended => "已暂停",
            Self::Declined => "已拒绝",
            Self::AwaitingApproval => "待处理",
        }
    }
}

struct Alert {
    session_id: String,
    label: ResultLabel,
    _expiry: Task<()>,
}

pub(super) struct ResultReplay {
    visit: u64,
    visible: bool,
    label: ResultLabel,
    through: u64,
}

impl Panel {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            trigger: cx.focus_handle(),
            filter: Filter::All,
            menu_open: false,
            refresh: Refresh::Ready,
            poll: None,
            refresh_requested: Arc::default(),
            observed: HashMap::new(),
            alert: None,
        }
    }

    pub(super) fn filter(&self) -> Filter {
        self.filter
    }
}

struct NodeScope {
    address: String,
    id: Option<String>,
}

impl NodeScope {
    fn matches(&self, shell: &Shell) -> bool {
        shell.node.is_some()
            && shell.snapshot.node == self.address
            && shell.snapshot.node_id == self.id
    }
}

impl Shell {
    pub(super) fn session_filter_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let palette = self.palette;
        let active = self.session_filter.filter != Filter::All || self.session_filter.menu_open;
        self.navigation_tooltip(
            self.navigation_control(
                self.icon_button("filter-sessions", "list-checks", 25.0),
                true,
            )
            .h(px(28.0))
            .when(active, |button| button.bg(palette.hover))
            .track_focus(&self.session_filter.trigger)
            .on_click(cx.listener(|shell, _, _, cx| {
                shell.navigation.project_menu = None;
                shell.session_filter.menu_open = !shell.session_filter.menu_open;
                cx.notify();
            })),
            "筛选会话",
        )
    }

    pub(super) fn session_filter_controls(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let palette = self.palette;
        self.session_filter.menu_open.then(|| {
            div()
                .id("session-filter-menu")
                .absolute()
                .right_0()
                .top(px(38.0))
                .w(px(128.0))
                .occlude()
                .bg(palette.bg)
                .rounded(px(8.0))
                .border_1()
                .border_color(palette.line)
                .shadow_md()
                .p_1()
                .flex()
                .flex_col()
                .children(
                    [Filter::All, Filter::Running, Filter::AwaitingApproval]
                        .into_iter()
                        .map(|filter| {
                            let selected = filter == self.session_filter.filter;
                            self.button(filter.label(), "")
                                .w_full()
                                .justify_between()
                                .tab_index(0)
                                .tab_stop(self.navigation_keyboard_enabled())
                                .focus(|button| button.bg(palette.hover))
                                .when(selected, |button| button.bg(palette.subtle))
                                .child(self.text(filter.label(), 12.0, palette.text))
                                .when(selected, |button| {
                                    button.child(self.text("✓", 12.0, palette.muted))
                                })
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.session_filter.trigger.focus(window);
                                    shell.set_session_filter(filter, cx);
                                }))
                        }),
                )
        })
    }

    /// `has_matches` counts matches before collapsing groups or hiding duplicate shortcuts.
    pub(super) fn session_filter_notice(&self, has_matches: bool) -> Option<Div> {
        let filter = self.session_filter.filter;
        if filter == Filter::All {
            return None;
        }
        let palette = self.palette;
        let (message, color) = match self.session_filter.refresh {
            Refresh::Loading => ("正在读取会话状态…", palette.muted),
            Refresh::Failed => ("会话状态读取失败", palette.danger),
            Refresh::Ready => {
                let unknown = self.snapshot.sessions.iter().any(|session| {
                    session.visible()
                        && matches!(session.activity, None | Some(SessionActivity::Unknown))
                });
                let message = match (unknown, has_matches, filter) {
                    (true, _, _) => "有会话状态未知",
                    (false, false, Filter::Running) => "没有正在执行的会话",
                    (false, false, Filter::AwaitingApproval) => "没有等待审批的会话",
                    _ => return None,
                };
                (message, palette.muted)
            }
        };
        Some(self.text(message, 12.0, color).px_3().py_1())
    }

    pub(super) fn close_session_filter_menu(&mut self) -> bool {
        std::mem::take(&mut self.session_filter.menu_open)
    }

    pub(super) fn dismiss_session_filter_menu(&mut self, window: &mut Window) -> bool {
        if !self.close_session_filter_menu() {
            return false;
        }
        self.session_filter.trigger.focus(window);
        true
    }

    fn set_session_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.close_session_filter_menu();
        cx.notify();
        self.session_filter.filter = filter;
    }

    pub(super) fn request_session_catalog_refresh(&self) {
        self.session_filter.refresh_requested.notify_one();
    }

    /// Start once when the shell acquires its node. Dropping the poll also aborts in-flight reads.
    pub(super) fn start_session_catalog(&mut self, cx: &mut Context<Self>) {
        self.session_filter.poll = None;
        self.session_filter.alert = None;
        self.session_filter.observed.clear();
        self.session_filter.refresh = Refresh::Ready;
        if self.node.is_none() {
            return;
        }
        // Seed already-known results without marking them unread or generating alerts.
        for session in &self.snapshot.sessions {
            self.session_filter.observed.insert(
                session.id.clone(),
                CatalogEntry {
                    run: session.catalog_run.clone(),
                    activity: session.activity,
                    ..CatalogEntry::default()
                },
            );
        }
        self.session_filter.refresh = Refresh::Loading;
        let scope = NodeScope {
            address: self.snapshot.node.clone(),
            id: self.snapshot.node_id.clone(),
        };
        let background = cx.background_executor().clone();
        let refresh = Arc::clone(&self.session_filter.refresh_requested);
        self.session_filter.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some((revision, health_revision, read, abort))) =
                    this.update(cx, |shell, _| {
                        let node = shell.node.as_ref().filter(|_| scope.matches(shell))?;
                        let read = node.sessions();
                        let abort = AbortRead(read.abort_handle());
                        Some((
                            shell.session_catalog_revision,
                            shell.remote_health_revision(),
                            read,
                            abort,
                        ))
                    })
                else {
                    break;
                };
                let listed = read.await;
                drop(abort);
                let Ok(Some(replay)) = this.update(cx, |shell, cx| {
                    if !scope.matches(shell) {
                        return None;
                    }
                    let listed = match listed {
                        Ok(Ok(listed)) => {
                            if !shell.remote_online() {
                                shell.observe_remote_health(true, health_revision, cx);
                            }
                            listed
                        }
                        failure => {
                            use work_client::ClientError;
                            match failure {
                                Ok(Err(ClientError::Http(error))) if error.is_connect() => {
                                    shell.observe_remote_health(false, health_revision, cx);
                                }
                                Ok(Err(ClientError::Api { status, .. }))
                                    if status.as_u16() == 401 =>
                                {
                                    shell.observe_remote_health(false, health_revision, cx);
                                }
                                _ if shell.session_filter.refresh != Refresh::Failed => {
                                    shell.request_remote_health()
                                }
                                _ => {}
                            }
                            if shell.session_catalog_revision == revision {
                                shell.set_session_catalog_refresh(Refresh::Failed, cx);
                            }
                            return Some(None);
                        }
                    };
                    if shell.session_catalog_revision != revision {
                        return Some(None);
                    }
                    shell.set_session_catalog_refresh(Refresh::Ready, cx);
                    shell.check_selected_settlement(&listed, cx);
                    let (requests, pending) = shell.apply_session_catalog(listed, cx);
                    shell.poll_selected_queue(cx);
                    Some(
                        shell
                            .node
                            .as_ref()
                            .filter(|_| !requests.is_empty())
                            .map(|node| {
                                let read = node.replay_session_settlements(requests);
                                let abort = AbortRead(read.abort_handle());
                                (read, abort, pending)
                            }),
                    )
                }) else {
                    break;
                };
                if let Some((read, abort, mut pending)) = replay {
                    let results = read.await.unwrap_or_default();
                    drop(abort);
                    let results: HashMap<_, _> = results.into_iter().collect();
                    let _ = this.update(cx, |shell, cx| {
                        if !scope.matches(shell) {
                            return;
                        }
                        for (id, probe) in pending.drain() {
                            let Some(entry) = shell.session_filter.observed.get_mut(&id) else {
                                continue;
                            };
                            let confirmed = results.get(&id).copied().flatten();
                            if confirmed.is_none() && entry.retry.is_none() {
                                entry.retry = Some(probe.through);
                                continue;
                            }
                            entry.run.cursor = probe.through;
                            entry.retry = None;
                            if confirmed == Some(true) && entry.visits == probe.visit {
                                shell.record_session_result(&id, probe.label, probe.visible, cx);
                            }
                        }
                    });
                }
                futures_util::future::select(
                    background.timer(POLL_INTERVAL),
                    Box::pin(refresh.notified()),
                )
                .await;
            }
        }));
    }

    fn set_session_catalog_refresh(&mut self, refresh: Refresh, cx: &mut Context<Self>) {
        if self.session_filter.refresh != refresh {
            self.session_filter.refresh = refresh;
            cx.notify();
        }
    }

    pub(super) fn apply_session_catalog(
        &mut self,
        listed: Vec<SessionItem>,
        cx: &mut Context<Self>,
    ) -> (Vec<SettlementReplay>, HashMap<String, ResultReplay>) {
        // Creation and fork own the index assigned to their readback, including retries.
        let append = !self.creation.in_flight()
            && self.creation.readback_project().is_none()
            && !self.session_fork.in_flight();
        let removed_projects: std::collections::HashSet<_> = self
            .snapshot
            .projects
            .iter()
            .filter(|project| project.removed)
            .map(|project| project.id.as_str())
            .collect();
        let sessions = &mut self.snapshot.sessions;
        let count = sessions.len();
        let mut changed = false;
        let mut indices: HashMap<_, _> = sessions
            .iter()
            .enumerate()
            .map(|(index, session)| (session.id.clone(), index))
            .collect();
        let mut activities = vec![None; count];
        let mut settled = Vec::new();
        let mut approvals = Vec::new();
        let mut requests = Vec::new();
        let mut pending = HashMap::new();
        let mut selected_archived = false;
        for session in listed {
            if removed_projects.contains(session.project_id.as_str()) {
                continue;
            }
            let id = session.id.clone();
            let existing = indices.get(&id).copied();
            if existing.is_some_and(|index| sessions[index].deleted) {
                continue;
            }
            if existing.is_none() && !append {
                continue;
            }
            let index = existing.unwrap_or(sessions.len());
            let archived = session.archived;
            let activity = if archived {
                Some(SessionActivity::Inactive)
            } else {
                session.activity
            };
            let selected = self.session == Some(index);
            let visible = selected && self.window_active;
            let incoming = &session.catalog_run;
            let entry = self.session_filter.observed.entry(id.clone()).or_default();
            if entry.entered_waiting(activity) && !visible {
                approvals.push((id.clone(), index));
            }
            match entry.observe(incoming, archived) {
                Observation::Result(label) => settled.push((id, label, visible)),
                Observation::Replay(label, settlement) => {
                    pending.insert(
                        id.clone(),
                        ResultReplay {
                            visit: entry.visits,
                            visible,
                            label,
                            through: incoming.cursor,
                        },
                    );
                    requests.push(SettlementReplay {
                        session_id: id,
                        after: entry.run.cursor,
                        through: incoming.cursor,
                        settlement,
                    });
                }
                Observation::None => {}
            }
            if existing.is_some() {
                selected_archived |= selected && archived && !sessions[index].archived;
                changed |= merge_catalog_metadata(&mut sessions[index], session);
                activities[index] = activity;
            } else {
                indices.insert(session.id.clone(), index);
                activities.push(activity);
                sessions.push(session);
            }
        }
        if sessions.len() != count {
            changed = true;
            self.session_catalog_revision = self.session_catalog_revision.wrapping_add(1);
        }
        for (session, activity) in sessions.iter_mut().zip(activities) {
            // A missing row can have history references. Keep its index and show unknown activity.
            changed |= session.activity != activity;
            session.activity = activity;
        }
        if selected_archived {
            self.navigate_session(None, cx);
        }
        if changed {
            cx.notify();
        }
        for (id, label, visible) in settled {
            self.record_session_result(&id, label, visible, cx);
        }
        for (id, index) in approvals {
            self.notify_session_event(index, ResultLabel::AwaitingApproval, cx);
            if self.session != Some(index) {
                self.show_session_alert(id, ResultLabel::AwaitingApproval, cx);
            }
        }
        (requests, pending)
    }

    fn record_session_result(
        &mut self,
        id: &str,
        label: ResultLabel,
        was_visible: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .snapshot
            .sessions
            .iter()
            .position(|session| session.id == id && session.visible())
        else {
            return;
        };
        if was_visible || (self.window_active && self.session == Some(index)) {
            return;
        }
        if let Some(entry) = self.session_filter.observed.get_mut(id) {
            entry.unread = Some(label);
        }
        self.notify_session_event(index, label, cx);
        self.show_session_alert(id.to_owned(), label, cx);
        cx.notify();
    }

    fn notify_session_event(&self, index: usize, label: ResultLabel, cx: &Context<Self>) {
        if !self.preferences.notify_finish || self.window_active || !self.represents_node(cx) {
            return;
        }
        let message = if label == ResultLabel::AwaitingApproval {
            match self.session_attention(index) {
                Some(Attention::Reply) => {
                    self.tr("有问题等待你回复", "A question needs your reply")
                }
                Some(Attention::Approval) => self.tr("任务待审批", "Task awaiting approval"),
                _ => self.task_result_message(label),
            }
        } else {
            self.task_result_message(label)
        };
        crate::notifications::show(message, cx.background_executor()).detach();
    }

    pub(super) fn task_result_message(&self, label: ResultLabel) -> &'static str {
        match label {
            ResultLabel::Completed => self.tr("任务已完成", "Task completed"),
            ResultLabel::Failed => self.tr("任务执行失败", "Task failed"),
            ResultLabel::Interrupted => self.tr("任务已停止", "Task stopped"),
            ResultLabel::Suspended => self.tr("任务已暂停", "Task paused"),
            ResultLabel::Declined => self.tr("任务已拒绝", "Task declined"),
            ResultLabel::AwaitingApproval => self.tr(
                "有会话等待审批或回复",
                "A session needs approval or a reply",
            ),
        }
    }

    fn show_session_alert(&mut self, id: String, label: ResultLabel, cx: &mut Context<Self>) {
        if !self.preferences.notify_finish {
            return;
        }
        let timer = cx.background_executor().timer(Duration::from_secs(6));
        let expiry = cx.spawn(async move |shell, cx| {
            timer.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.session_filter.alert = None;
                cx.notify();
            });
        });
        self.session_filter.alert = Some(Alert {
            session_id: id,
            label,
            _expiry: expiry,
        });
        cx.notify();
    }

    pub(super) fn clear_session_alert(&mut self) {
        self.session_filter.alert = None;
    }

    pub(super) fn forget_session_result(&mut self, id: &str) {
        self.session_filter.observed.remove(id);
        if self
            .session_filter
            .alert
            .as_ref()
            .is_some_and(|alert| alert.session_id == id)
        {
            self.clear_session_alert();
        }
    }

    pub(super) fn visit_session_result(&mut self, index: usize) {
        let Some(session) = self.snapshot.sessions.get(index) else {
            return;
        };
        if let Some(entry) = self.session_filter.observed.get_mut(&session.id) {
            entry.mark_read();
        }
        if self
            .session_filter
            .alert
            .as_ref()
            .is_some_and(|alert| alert.session_id == session.id)
        {
            self.session_filter.alert = None;
        }
    }

    pub(super) fn session_is_unread(&self, session: &SessionItem) -> bool {
        self.session_filter
            .observed
            .get(&session.id)
            .is_some_and(|entry| entry.marked_unread || entry.unread.is_some())
    }

    pub(super) fn session_shows_unread_dot(&self, session: &SessionItem) -> bool {
        self.session_filter
            .observed
            .get(&session.id)
            .is_some_and(CatalogEntry::shows_unread_dot)
    }

    pub(super) fn session_unread_dot(&self) -> Stateful<Div> {
        div()
            .id("session-unread-dot")
            .flex_none()
            .size(px(6.0))
            .mx_2()
            .rounded_full()
            .bg(self.palette.info)
    }

    pub(super) fn toggle_session_unread(&mut self, index: usize) {
        if self.session_is_unread(&self.snapshot.sessions[index]) {
            self.visit_session_result(index);
        } else {
            let id = self.snapshot.sessions[index].id.clone();
            self.session_filter
                .observed
                .entry(id)
                .or_default()
                .marked_unread = true;
        }
    }

    pub(super) fn session_attention(&self, index: usize) -> Option<Attention> {
        let session = self.snapshot.sessions.get(index)?;
        let live = self.live_session_activity(index);
        let question = live
            .filter(|activity| *activity == SessionActivity::AwaitingApproval)
            .and_then(|_| self.runtime.frame.as_ref()?.dialogs.first())
            .map(|dialog| super::question::Question::preview(dialog).is_some());
        let unread = self
            .session_filter
            .observed
            .get(&session.id)
            .and_then(|entry| entry.unread);
        Attention::classify(live.or(session.activity), question, unread)
    }

    pub(super) fn session_result_label(
        &self,
        session: &SessionItem,
    ) -> Option<(&'static str, Hsla)> {
        let entry = self.session_filter.observed.get(&session.id)?;
        if entry.shows_unread_dot() {
            return None;
        }
        let label = entry.unread?;
        let color = match label {
            ResultLabel::Failed | ResultLabel::Declined => self.palette.danger,
            _ => self.palette.text,
        };
        Some((label.text(), color))
    }

    pub(super) fn session_result_alert(&self, cx: &Context<Self>) -> Option<Div> {
        let alert = self
            .session_filter
            .alert
            .as_ref()
            .filter(|_| self.preferences.notify_finish)?;
        let session = self.snapshot.sessions.iter().find(|session| {
            session.id == alert.session_id
                && session.visible()
                && (alert.label != ResultLabel::AwaitingApproval
                    || session.activity == Some(SessionActivity::AwaitingApproval))
        })?;
        let id = session.id.clone();
        let caption = format!("{} · {}", self.session_title(session), alert.label.text());
        Some(
            div()
                .absolute()
                .bottom(px(25.0))
                .left(px(14.0))
                .right(px(14.0))
                .flex()
                .justify_center()
                .child(
                    self.button("session-result-alert", "")
                        .h(px(38.0))
                        .max_w_full()
                        .border_1()
                        .border_color(self.palette.strong_line)
                        .bg(self.palette.bg)
                        .shadow_md()
                        .tab_index(0)
                        .tab_stop(true)
                        .focus(|button| button.bg(self.palette.hover))
                        .child(self.text(caption, 13.0, self.palette.text).truncate())
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            if let Some(index) = shell
                                .snapshot
                                .sessions
                                .iter()
                                .position(|session| session.id == id && session.visible())
                            {
                                shell.select_session(index, cx);
                                shell.focus_composer(window);
                            }
                        })),
                ),
        )
    }
}

pub(super) fn merge_catalog_metadata(current: &mut SessionItem, incoming: SessionItem) -> bool {
    let updated_at = current.updated_at.max(incoming.updated_at);
    let last_user_message_at = current
        .last_user_message_at
        .max(incoming.last_user_message_at);
    let changed = current.title != incoming.title
        || current.last_user_message_at != last_user_message_at
        || current.updated_at != updated_at
        || current.pinned != incoming.pinned
        || current.archived != incoming.archived
        || current.package_appearance != incoming.package_appearance;
    current.title = incoming.title;
    current.updated_at = updated_at;
    current.last_user_message_at = last_user_message_at;
    current.pinned = incoming.pinned;
    current.archived = incoming.archived;
    current.package_appearance = incoming.package_appearance;
    changed
}

enum Observation {
    None,
    Result(ResultLabel),
    Replay(ResultLabel, serde_json::Value),
}

impl CatalogEntry {
    fn shows_unread_dot(&self) -> bool {
        self.marked_unread || self.unread == Some(ResultLabel::Completed)
    }

    fn mark_read(&mut self) {
        self.unread = None;
        self.marked_unread = false;
        self.visits = self.visits.wrapping_add(1);
    }

    fn entered_waiting(&mut self, activity: Option<SessionActivity>) -> bool {
        let Some(activity) = activity.filter(|value| *value != SessionActivity::Unknown) else {
            return false;
        };
        let previous = self.activity.replace(activity);
        activity == SessionActivity::AwaitingApproval && previous != Some(activity)
    }

    fn observe(&mut self, incoming: &CatalogRun, archived: bool) -> Observation {
        if incoming.cursor < self.run.cursor {
            // A cold host has no live cursor. Rebase while retaining the last known settlement.
            if incoming.cursor == 0 && incoming.settlement.is_none() {
                self.run.cursor = 0;
                self.retry = None;
            }
            return Observation::None;
        }
        let label = ResultLabel::from_run(incoming).filter(|_| !archived);
        if let Some(label) = label
            && let Some(settlement) = &incoming.settlement
        {
            if self.run.settlement.as_ref() != Some(settlement) {
                self.run = incoming.clone();
                self.retry = None;
                return Observation::Result(label);
            }
            if incoming.cursor > self.run.cursor
                && settlement["executionId"].is_null()
                && settlement["requestId"].is_null()
                && settlement["timestamp"].is_null()
            {
                // Some hosts reuse byte-identical settlement payloads across runs.
                return Observation::Replay(label, settlement.clone());
            }
        }
        self.run.cursor = incoming.cursor;
        if incoming.settlement.is_some() {
            self.run.settlement.clone_from(&incoming.settlement);
        }
        self.retry = None;
        if archived {
            self.unread = None;
        }
        Observation::None
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        CatalogEntry, CatalogRun, Filter, Observation, ResultLabel, SessionActivity,
        merge_catalog_metadata,
    };
    use crate::data::Snapshot;

    #[test]
    fn attention_distinguishes_dialogs_from_waiting_for_model_output() {
        use super::Attention;
        let pending = Some(SessionActivity::AwaitingApproval);
        let failed = Some(ResultLabel::Failed);
        assert_eq!(
            Attention::classify(pending, None, failed),
            Some(Attention::Input)
        );
        assert_eq!(
            Attention::classify(pending, Some(false), None),
            Some(Attention::Approval)
        );
        assert_eq!(
            Attention::classify(pending, Some(true), None),
            Some(Attention::Reply)
        );
        assert_eq!(
            Attention::classify(Some(SessionActivity::Running), None, failed),
            None
        );
        let idle = Some(SessionActivity::Inactive);
        assert_eq!(
            Attention::classify(idle, None, failed),
            Some(Attention::Failed)
        );
        assert_eq!(
            Attention::classify(idle, None, Some(ResultLabel::Completed)),
            None
        );
        let mut entry = CatalogEntry {
            unread: failed,
            ..Default::default()
        };
        entry.mark_read();
        assert_eq!(Attention::classify(idle, None, entry.unread), None);
        assert_eq!(
            Attention::classify(pending, None, entry.unread),
            Some(Attention::Input)
        );
    }

    #[test]
    fn catalog_keeps_update_time_separate_from_send_order() {
        let mut current = Snapshot::fixture().sessions.remove(0);
        let created = current.created_at;
        let mut incoming = Snapshot::fixture().sessions.remove(0);
        incoming.updated_at = created + 100;
        assert!(merge_catalog_metadata(&mut current, incoming));
        assert_eq!(current.last_sent_at(), created);
        let mut send = Snapshot::fixture().sessions.remove(0);
        send.last_user_message_at = Some(created + 50);
        assert!(merge_catalog_metadata(&mut current, send));
        let mut reply = Snapshot::fixture().sessions.remove(0);
        reply.updated_at = created + 200;
        reply.last_user_message_at = Some(created + 10);
        assert!(merge_catalog_metadata(&mut current, reply));
        assert_eq!(current.last_sent_at(), created + 50);
        assert_eq!(current.updated_at, created + 200);
    }

    #[test]
    fn catalog_preserves_the_most_recent_update_timestamp() {
        let mut sidebar = Snapshot::fixture();
        let mut listed = Snapshot::fixture();
        let peer_updated_at = sidebar.sessions[0].updated_at;
        assert!(sidebar.sessions[1].updated_at < peer_updated_at);
        listed.sessions[1].updated_at = peer_updated_at + 1;

        let changed = merge_catalog_metadata(&mut sidebar.sessions[1], listed.sessions.remove(1));

        assert!(sidebar.sessions[1].updated_at > peer_updated_at);
        assert!(changed);

        let older_listing = Snapshot::fixture().sessions.remove(1);
        assert!(!merge_catalog_metadata(
            &mut sidebar.sessions[1],
            older_listing
        ));
        assert!(sidebar.sessions[1].updated_at > peer_updated_at);
    }

    #[test]
    fn catalog_updates_pinned_and_archived_for_an_existing_session() {
        let mut current = Snapshot::fixture().sessions.remove(0);
        let mut incoming = Snapshot::fixture().sessions.remove(0);
        incoming.pinned = true;
        incoming.archived = true;

        assert!(merge_catalog_metadata(&mut current, incoming));
        assert!(current.pinned);
        assert!(!current.visible());

        let restored = Snapshot::fixture().sessions.remove(0);
        assert!(merge_catalog_metadata(&mut current, restored));
        assert!(!current.pinned);
        assert!(current.visible());
    }

    #[test]
    fn completed_unread_indicator_clears_when_visited() {
        let mut entry = CatalogEntry {
            unread: Some(ResultLabel::Completed),
            ..CatalogEntry::default()
        };
        assert!(entry.shows_unread_dot());
        entry.mark_read();
        assert!(!entry.shows_unread_dot());
        assert_eq!(entry.visits, 1);
        entry.unread = Some(ResultLabel::Failed);
        assert!(!entry.shows_unread_dot());
        entry.marked_unread = true;
        assert!(entry.shows_unread_dot());
        entry.mark_read();
        assert!(!entry.shows_unread_dot());
    }

    #[test]
    fn pending_input_alerts_only_on_a_new_wait() {
        let waiting = Some(SessionActivity::AwaitingApproval);
        let mut entry = CatalogEntry {
            activity: waiting,
            ..CatalogEntry::default()
        };
        // Startup, repeated polls and incomplete catalog responses must stay quiet.
        assert!(!entry.entered_waiting(waiting));
        assert!(!entry.entered_waiting(None));
        assert!(!entry.entered_waiting(Some(SessionActivity::Unknown)));
        assert!(!entry.entered_waiting(waiting));
        assert!(!entry.entered_waiting(Some(SessionActivity::Running)));
        assert!(entry.entered_waiting(waiting));
        assert!(!entry.entered_waiting(waiting));
        assert!(!entry.entered_waiting(Some(SessionActivity::Inactive)));
        assert!(entry.entered_waiting(waiting));
    }

    #[test]
    fn catalog_requires_a_new_settlement_before_notifying() {
        let mut entry = CatalogEntry::default();
        let baseline = CatalogRun {
            cursor: 4,
            settlement: Some(json!({"outcome": "completed", "requestId": "previous"})),
        };
        entry.run = baseline.clone();
        let activity_only = CatalogRun {
            cursor: 5,
            ..baseline
        };
        assert!(matches!(
            entry.observe(&activity_only, false),
            Observation::None
        ));
        let failed = CatalogRun {
            cursor: 6,
            settlement: Some(json!({"outcome": "failed", "requestId": "new"})),
        };
        assert!(matches!(
            entry.observe(&failed, false),
            Observation::Result(ResultLabel::Failed)
        ));
        assert!(matches!(entry.observe(&failed, false), Observation::None));
    }

    #[test]
    fn identical_settlements_without_identity_require_replay() {
        let settled = CatalogRun {
            cursor: 2,
            settlement: Some(json!({"outcome": "completed"})),
        };
        let mut entry = CatalogEntry {
            run: settled.clone(),
            ..CatalogEntry::default()
        };
        let later = CatalogRun {
            cursor: 3,
            ..settled
        };
        assert!(matches!(
            entry.observe(&later, false),
            Observation::Replay(ResultLabel::Completed, _)
        ));
        assert_eq!(entry.run.cursor, 2);
    }

    #[test]
    fn session_filter_matches_activity() {
        use SessionActivity::{AwaitingApproval, Inactive, Running, Unknown};

        for (activity, running, approval) in [
            (None, false, false),
            (Some(Unknown), false, false),
            (Some(Inactive), false, false),
            (Some(Running), true, false),
            (Some(AwaitingApproval), true, true),
        ] {
            assert!(Filter::All.matches(activity));
            assert_eq!(Filter::Running.matches(activity), running, "{activity:?}");
            assert_eq!(
                Filter::AwaitingApproval.matches(activity),
                approval,
                "{activity:?}"
            );
        }
    }
}
