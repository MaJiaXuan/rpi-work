//! Project selection, session switching and subscription lifetime.

use super::{
    Overlay, Shell, btw, composer_commands, project_files, session_context, tool_timing,
    transcript_history, turn_timing,
};
use gpui::{Context, ScrollHandle};
use std::sync::Arc;
use std::time::{Duration, Instant};

impl Shell {
    pub(super) fn select_project(&mut self, index: usize, cx: &mut Context<Self>) {
        self.welcome_project_picker = false;
        self.set_project(Some(index), cx);
        self.navigate_session(None, cx);
    }

    pub(super) fn set_project(&mut self, project: Option<usize>, cx: &mut Context<Self>) {
        if self.project != project {
            self.cancel_comment();
            if self.session.is_none() {
                self.composer_config.close_menu();
                self.drafts.finish_composition(self.draft_key());
                self.inputs.reset_layout();
            }
            self.close_session_filter_menu();
            self.clear_attachment_preview();
            self.project = project;
            self.auto_hide_empty_changes = true;
            self.reset_resource_catalog();
            self.plugin_ui.suspend_scoped_inspector(true);
            self.navigation_revision += 1;
            self.reset_project_files(cx);
        }
    }

    pub(super) fn select_session(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.snapshot.sessions[index].visible() {
            return;
        }
        self.navigation.selected_in_project = false;
        self.session_menu = None;
        self.project_menu = None;
        self.close_session_filter_menu();
        self.welcome_project_picker = false;
        let project = self
            .snapshot
            .projects
            .iter()
            .position(|project| project.id == self.snapshot.sessions[index].project_id);
        self.set_project(project, cx);
        self.navigate_session(Some(index), cx);
        if self.overlay == Some(Overlay::Navigation) {
            self.overlay = None;
        }
    }

    pub(super) fn navigate_session(&mut self, session: Option<usize>, cx: &mut Context<Self>) {
        self.close_resource_catalog();
        let target = (self.project, session);
        if self.session_history[self.history_position] != target {
            self.session_history.truncate(self.history_position + 1);
            self.session_history.push(target);
            self.history_position += 1;
        }
        self.change_session(session, cx);
    }

    pub(super) fn history_target(&self, forward: bool) -> Option<usize> {
        let available = |&index: &usize| {
            let (project, session) = self.session_history[index];
            project.is_none_or(|project| !self.snapshot.projects[project].removed)
                && session.is_none_or(|session| self.snapshot.sessions[session].visible())
        };
        if forward {
            (self.history_position + 1..self.session_history.len()).find(available)
        } else {
            (0..self.history_position).rev().find(available)
        }
    }

    pub(super) fn step_history(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(position) = self.history_target(forward) else {
            return;
        };
        self.history_position = position;
        let (project, session) = self.session_history[self.history_position];
        self.set_project(project, cx);
        self.change_session(session, cx);
    }

    pub(super) fn change_session(&mut self, session: Option<usize>, cx: &mut Context<Self>) {
        if let Some(index) = session {
            self.queue.restore_local(&self.snapshot, index);
            self.visit_session_result(index);
        }
        let changed = self.session != session;
        if !changed && self.load_error.is_none() {
            self.restore_draft(self.draft_key(), cx);
            cx.notify();
            return;
        }
        if changed {
            if self.files.tab == project_files::Tab::Attachment {
                self.show_project_tab(project_files::Tab::Files, cx);
            }
            self.clear_attachment_preview();
            self.navigation.selected_in_project = false;
            self.transcript_search.reset();
            self.earlier_history = transcript_history::History::default();
            self.plugin_ui.close_message_menu();
            self.user_history.reset();
            self.immersive = false;
            self.immersive_overlay = None;
            self.inspector_fullscreen = false;
            self.session_context.reset();
            self.session_fork.invalidate_follow();
            self.suspend_question();
            self.cancel_comment();
            self.close_session_management();
            self.creation.cancel_binding();
            self.composer_config.close_menu();
            self.welcome_project_picker = false;
            self.files.cancel_review_check();
            self.plugin_ui.suspend_scoped_inspector(false);
            self.navigation_revision += 1;
            self.drafts.finish_composition(self.draft_key());
            self.inputs.reset_layout();
            if let Some(index) = session {
                self.load_reading_state(index);
            }
            self.save_reading_state(cx.background_executor());
            self.reading.switch(
                self.session,
                session,
                &self.transcript_scroll,
                self.node.is_some(),
            );
            self.transcript_scroll = ScrollHandle::new();
            if self.node.is_some() {
                self.transcript_session = None;
                self.rows.clear();
                self.transcript_history = Arc::default();
            }
        }
        self.session = session;
        self.restore_draft(self.draft_key(), cx);
        if changed && session.is_none() {
            self.auto_hide_empty_changes = true;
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
        self.session_shortcut = None;
        self.earlier_history.cancel_read();
        self.slash_catalog = composer_commands::SessionCatalog::default();
        self.btw = btw::Panel::default();
        self.queue.select();
        self.composer_config.reset_session();
        self.frame = None;
        if self.session.is_none() || self.session != self.transcript_session {
            self.run_timing = session_context::RunTiming::default();
        }
        self.turn_timings = turn_timing::TurnTimings::default();
        self.tool_timings = tool_timing::ToolTimings::default();
        self.load_error = None;
        self.conversation_error_view = None;
        self.session_context.clear_observation();
        if let Some((_, request)) = self.watcher.take() {
            request.abort();
        }
        if let Some((node, index)) = self.node.as_ref().zip(self.session) {
            let session_id = self.snapshot.sessions[index].id.clone();
            let (mut updates, cancel) = node.watch(session_id);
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
                            match result {
                                Ok(frame) => shell.apply_frame(index, frame, cx),
                                Err(error) => {
                                    shell.request_remote_health();
                                    shell.frame = None;
                                    shell.slash_catalog =
                                        composer_commands::SessionCatalog::default();
                                    shell.tool_timings = tool_timing::ToolTimings::default();
                                    shell.tool_timings.refresh_elapsed(
                                        shell.run_timing.running_duration().is_some(),
                                        cx,
                                    );
                                    shell.composer_config.close_menu();
                                    shell.composer_config.reset_observation();
                                    shell.session_context.clear_observation();
                                    shell.load_error = Some(error.to_string());
                                    shell.session_fork.invalidate_follow();
                                    if shell.creation.cancel_binding() {
                                        shell.files.set_review_notice(
                                            "独立审阅会话绑定失败，审阅尚未提交。",
                                        );
                                    }
                                }
                            }
                            cx.notify();
                            shell.load_error.is_some()
                        })
                        .unwrap_or(true);
                    if stop {
                        break;
                    }
                    next_stream_frame = Instant::now() + stream_interval;
                }
            });
            self.watcher = Some((display, cancel));
        }
        cx.notify();
    }
}
