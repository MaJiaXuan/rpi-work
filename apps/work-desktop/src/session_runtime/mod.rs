//! Project selection, session switching and subscription lifetime.

use super::{Overlay, Shell, composer_commands, project_files, tool_timing, turn_timing};
use gpui::Context;
use std::time::{Duration, Instant};

use super::{composer_error, session_action, turn_changes};
use crate::data::SessionFrame;
use std::collections::HashMap;

mod recovery;

/// Observations belong to the selected subscription. In-flight actions, by
/// contrast, must survive selection changes until their receipts are observed.
#[derive(Default)]
pub(super) struct State {
    #[cfg(unix)]
    preview: Option<(gpui::Task<()>, crate::data::AbortRead)>,
    watcher: Option<(gpui::Task<()>, crate::data::AbortRead)>,
    pub(super) frame: Option<SessionFrame>,
    last_settlement_check: Option<Instant>,
    pub(super) actions: HashMap<usize, session_action::Request>,
    pub(super) next_action: u64,
    pub(super) load_error: Option<String>,
    pub(super) error_view: Option<composer_error::ErrorView>,
    pub(super) turn_timings: turn_timing::TurnTimings,
    pub(super) tool_timings: tool_timing::ToolTimings,
    pub(super) turn_changes: turn_changes::Cache,
}

impl State {
    pub(super) fn waiting_for_frame(&self) -> bool {
        self.watcher.is_some() && self.frame.is_none()
    }

    fn rebind(&mut self) {
        #[cfg(unix)]
        self.preview.take();
        self.frame = None;
        self.last_settlement_check = None;
        self.turn_timings.rebind();
        self.tool_timings = Default::default();
        self.load_error = None;
        self.error_view = None;
        self.watcher.take();
    }
}

type Selection = (Option<usize>, Option<usize>);

pub(super) struct History {
    entries: Vec<Selection>,
    position: usize,
}

impl History {
    pub(super) fn new(project: Option<usize>, session: Option<usize>) -> Self {
        Self {
            entries: vec![(project, session)],
            position: 0,
        }
    }

    fn visit(&mut self, project: Option<usize>, session: Option<usize>) {
        let entry = (project, session);
        if self.entries[self.position] != entry {
            self.entries.truncate(self.position + 1);
            self.entries.push(entry);
            self.position += 1;
        }
    }

    fn target(&self, forward: bool, available: impl Fn(Selection) -> bool) -> Option<usize> {
        let visible = |&i: &usize| available(self.entries[i]);
        if forward {
            (self.position + 1..self.entries.len()).find(visible)
        } else {
            (0..self.position).rev().find(visible)
        }
    }

    fn select(&mut self, position: usize) -> Selection {
        self.position = position;
        self.entries[position]
    }
}

impl Shell {
    pub(super) fn select_project(&mut self, index: usize, cx: &mut Context<Self>) {
        self.composer.welcome_project_picker = false;
        if self.preferences.open_sessions_in_new_tabs {
            self.keep_current_session_tab();
        }
        self.set_project(Some(index), cx);
        self.navigate_session(None, cx);
    }

    pub(super) fn set_project(&mut self, project: Option<usize>, cx: &mut Context<Self>) {
        if self.project != project {
            self.cancel_comment();
            if self.session.is_none() {
                self.composer.config.close_menu();
                self.drafts.finish_composition(self.draft_key());
                self.composer.inputs.reset_layout();
            }
            self.close_session_filter_menu();
            self.clear_attachment_preview();
            self.attachment_panel.images.clear(cx);
            self.runtime.turn_changes = Default::default();
            self.project = project;
            self.layout.auto_hide_empty_changes = true;
            self.reset_resource_catalog();
            self.plugin_ui.suspend_scoped_inspector(true);
            self.navigation_revision += 1;
            self.reset_project_files(cx);
        }
    }

    pub(super) fn select_session(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.snapshot.sessions[index].visible() || self.focus_session_column(index, cx) {
            return;
        }
        self.navigation.selected_in_project = false;
        self.navigation.session_menu = None;
        self.navigation.project_menu = None;
        self.close_session_filter_menu();
        self.composer.welcome_project_picker = false;
        let project = self
            .snapshot
            .projects
            .iter()
            .position(|project| project.id == self.snapshot.sessions[index].project_id);
        self.set_project(project, cx);
        self.navigate_session(Some(index), cx);
        if self.layout.overlay == Some(Overlay::Navigation) {
            self.layout.overlay = None;
        }
    }

    pub(super) fn navigate_session(&mut self, session: Option<usize>, cx: &mut Context<Self>) {
        self.close_resource_catalog();
        self.history.visit(self.project, session);
        self.change_session(session, cx);
    }

    pub(super) fn history_target(&self, forward: bool) -> Option<usize> {
        self.history.target(forward, |(project, session)| {
            project.is_none_or(|project| !self.snapshot.projects[project].removed)
                && session.is_none_or(|session| self.snapshot.sessions[session].visible())
        })
    }

    pub(super) fn step_history(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(position) = self.history_target(forward) else {
            return;
        };
        if let Some(index) = self.history.entries[position].1
            && self.focus_session_column(index, cx)
        {
            return;
        }
        let (project, session) = self.history.select(position);
        self.set_project(project, cx);
        self.change_session(session, cx);
    }

    pub(super) fn change_session(&mut self, session: Option<usize>, cx: &mut Context<Self>) {
        if let Some(index) = session {
            if self.session != session {
                self.take_column_session(index, cx);
            }
            self.queue.restore_local(&self.snapshot, index);
            self.visit_session_result(index);
        } else {
            self.take_column_welcome_draft(cx);
        }
        let changed = self.session != session;
        if !changed && self.runtime.load_error.is_none() {
            self.restore_draft(self.draft_key(), cx);
            cx.notify();
            return;
        }
        if changed {
            let sessions = &self.snapshot.sessions;
            self.session_tabs.follow_selection(
                self.session
                    .and_then(|index| sessions.get(index))
                    .map(|session| session.id.as_str()),
                session
                    .and_then(|index| sessions.get(index))
                    .map(|session| session.id.as_str()),
                self.preferences.open_sessions_in_new_tabs,
            );
            if self.files.tab == project_files::Tab::Attachment {
                self.show_project_tab(project_files::Tab::Files, cx);
            }
            self.clear_attachment_preview();
            self.attachment_panel.images.clear(cx);
            self.runtime.turn_changes = Default::default();
            self.navigation.selected_in_project = false;
            self.transcript.reset_search();
            self.plugin_ui.close_message_menu();
            self.layout.leave_session();
            self.session_context.reset();
            self.session_fork.invalidate_follow();
            self.suspend_question();
            self.cancel_comment();
            self.close_session_management();
            self.creation.cancel_binding();
            self.composer.config.close_menu();
            self.composer.welcome_project_picker = false;
            self.files.cancel_review_check();
            self.plugin_ui.suspend_scoped_inspector(false);
            self.navigation_revision += 1;
            self.drafts.finish_composition(self.draft_key());
            self.composer.inputs.reset_layout();
            if let Some(index) = session {
                self.load_reading_state(index);
            }
            self.save_reading_state(cx.background_executor());
            self.transcript
                .switch(self.session, session, self.node.is_some());
        }
        self.session = session;
        self.restore_draft(self.draft_key(), cx);
        if changed && session.is_none() {
            self.layout.auto_hide_empty_changes = true;
            if self.files.tab == project_files::Tab::Changes && self.files.changes_empty().is_some()
            {
                self.reset_project_files(cx);
            }
        }
        if self.session.is_some() {
            self.read_session_management_capabilities(cx);
        }
        self.rebind_session(cx);
    }

    pub(super) fn rebind_session(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() {
            self.request_remote_health();
        }
        self.navigation.session_shortcut = None;
        self.transcript.earlier.cancel_read();
        self.composer.reset_session();
        self.queue.select();
        self.runtime.rebind();
        self.session_context.clear_observation();
        self.watch_selected_session(cx);
        cx.notify();
    }

    fn watch_selected_session(&mut self, cx: &mut Context<Self>) {
        if let Some((node, index)) = self.node.as_ref().zip(self.session) {
            let session_id = self.snapshot.sessions[index].id.clone();
            let (mut updates, cancel) = node.watch(session_id);
            // Do not make the real subscription wait on the optional disk read.
            #[cfg(unix)]
            if self.transcript.session != Some(index)
                && let Some(read) = node.preview_session(&self.snapshot, index)
            {
                let abort = crate::data::AbortRead(read.abort_handle());
                let display = cx.spawn(async move |this, cx| {
                    let Ok(Some(messages)) = read.await else {
                        return;
                    };
                    let _ = this.update(cx, |shell, cx| {
                        if shell.session == Some(index)
                            && shell.runtime.waiting_for_frame()
                            && shell.runtime.load_error.is_none()
                            && shell.transcript.session != Some(index)
                        {
                            shell.transcript.preview(
                                index,
                                &shell.snapshot.sessions[index].id,
                                messages,
                            );
                            cx.notify();
                        }
                    });
                });
                self.runtime.preview = Some((display, abort));
            }
            let executor = cx.background_executor().clone();
            let display = cx.spawn(async move |this, cx| {
                let mut pending = None;
                let mut next_stream_frame = Instant::now();
                loop {
                    let result = match pending.take() {
                        Some(result) => result,
                        None => match updates.recv().await {
                            Some(result) => result,
                            None => break,
                        },
                    };
                    let (result, stream_interval) = match result {
                        Ok(frame)
                            if frame.event == "message_update"
                                && frame.thinking_boundary.is_none() =>
                        {
                            let wait = next_stream_frame.saturating_duration_since(Instant::now());
                            let frame = if wait.is_zero() {
                                frame
                            } else {
                                let (frame, boundary) = frame
                                    .coalesce_updates(&mut updates, executor.timer(wait))
                                    .await;
                                pending = boundary;
                                frame
                            };
                            let interval = frame.stream_frame_interval();
                            (Ok(frame), interval)
                        }
                        result => (result, Duration::ZERO),
                    };
                    let stop = this
                        .update(cx, |shell, cx| {
                            if shell.session != Some(index) {
                                return true;
                            }
                            #[cfg(unix)]
                            shell.runtime.preview.take();
                            match result {
                                Ok(frame) => shell.apply_frame(index, frame, cx),
                                Err(error) => {
                                    shell.request_remote_health();
                                    shell.runtime.frame = None;
                                    shell.composer.slash_catalog =
                                        composer_commands::SessionCatalog::default();
                                    shell.runtime.tool_timings =
                                        tool_timing::ToolTimings::default();
                                    shell.refresh_activity_clock(cx);
                                    shell.composer.config.close_menu();
                                    shell.composer.config.reset_observation();
                                    shell.session_context.clear_observation();
                                    shell.runtime.load_error = Some(error.to_string());
                                    shell.session_fork.invalidate_follow();
                                    if shell.creation.cancel_binding() {
                                        shell.files.set_review_notice(
                                            "独立审阅会话绑定失败，审阅尚未提交。",
                                        );
                                    }
                                    cx.notify();
                                }
                            }
                            shell.runtime.load_error.is_some()
                        })
                        .unwrap_or(true);
                    if stop {
                        break;
                    }
                    next_stream_frame = Instant::now() + stream_interval;
                }
            });
            self.runtime.watcher = Some((display, crate::data::AbortRead(cancel)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{History, State};

    #[test]
    fn history_skips_hidden_sessions_and_keeps_forward_entries_on_reselection() {
        let mut history = History::new(Some(1), None);
        for session in [1, 2, 3] {
            history.visit(Some(1), Some(session));
        }
        let visible = |(_, session)| session != Some(2);
        let previous = history.target(false, visible).unwrap();
        assert_eq!(history.select(previous), (Some(1), Some(1)));
        history.visit(Some(1), Some(1));
        let next = history.target(true, visible).unwrap();
        assert_eq!(history.select(next), (Some(1), Some(3)));
    }

    #[test]
    fn changing_project_after_back_discards_the_abandoned_path() {
        let mut history = History::new(Some(1), None);
        history.visit(Some(1), Some(2));
        history.select(0);
        history.visit(Some(2), None);
        assert_eq!(history.target(true, |_| true), None);
        assert_eq!(history.target(false, |_| true), Some(0));
        assert_eq!(history.select(0), (Some(1), None));
        assert_eq!(history.target(false, |_| true), None);
    }

    #[test]
    fn rebind_clears_stream_errors_without_reusing_action_numbers() {
        let mut state = State {
            load_error: Some("offline".into()),
            next_action: 41,
            ..State::default()
        };
        state.rebind();
        assert!(state.load_error.is_none());
        assert!(!state.waiting_for_frame());
        assert_eq!(state.next_action, 41);
    }
}
