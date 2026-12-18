//! Run observations, frame updates and session controls.

use super::{Shell, composer_commands, composer_config, draft_storage::DraftKey, session_filter};
use crate::data::SessionFrame;
use crate::prompt::Draft;
use gpui::{Context, SharedString, Window};
use std::time::Duration;
use work_core::{ConnectionState, MessageBlock, RunPhase, SettlementOutcome};
use work_viewmodel::session_controls::{
    PendingRequests, SessionControls, SessionObservation, controls,
};

// Only consecutive deltas for the same text block leave session chrome unchanged.
fn streaming_text(frame: &SessionFrame) -> Option<&str> {
    if frame.event != "message_update"
        || frame.projection.phase != RunPhase::Text
        || frame.projection.connection != ConnectionState::Online
        || frame.pending_resume
        || !frame.dialogs.is_empty()
        || frame.thinking_boundary.is_some()
        || frame.tool_call_id.is_some()
        || frame.compaction_active.is_some()
        || frame.projection.compaction_active == Some(true)
    {
        return None;
    }
    match frame.projection.blocks.last()? {
        MessageBlock::Text { id, .. } => Some(id),
        _ => None,
    }
}

fn fresh_settlement<'a>(
    frame: &'a SessionFrame,
    previous: Option<&SessionFrame>,
) -> Option<&'a SettlementOutcome> {
    let RunPhase::Settled(outcome) = &frame.projection.phase else {
        return None;
    };
    let previous = previous.filter(|previous| previous.session_id == frame.session_id);
    let newer = previous
        .and_then(|previous| previous.projection.cursor)
        .zip(
            frame
                .settlement
                .as_ref()
                .and_then(|settlement| settlement.seq),
        )
        .is_some_and(|(cursor, seq)| seq > cursor);
    match frame.event.as_str() {
        "agent_settled"
            if newer
                || previous.is_none_or(|p| !matches!(p.projection.phase, RunPhase::Settled(_))) =>
        {
            Some(outcome)
        }
        // Reconnection can deliver the new result in a snapshot instead of as a live event.
        "" | "connection_online" if newer => Some(outcome),
        _ => None,
    }
}

impl Shell {
    pub(crate) fn update_window_activity(&mut self, window: &Window) {
        self.window_active = window.is_window_active();
        if !self.window_active {
            self.composer.inputs.stop_blink();
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        if self.window_active {
            self.update_tray_menu();
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub(super) fn update_tray_menu(&self) {
        #[cfg(target_os = "linux")]
        use crate::linux_tray as tray;
        #[cfg(target_os = "windows")]
        use crate::windows_tray as tray;
        tray::set_menu_labels(crate::background::Labels {
            open: self.tr("打开 WorkrPi", "Open WorkrPi"),
            enter: self.tr("进入后台模式…", "Enter Background Mode…"),
            quit: self.tr("退出 WorkrPi", "Quit WorkrPi"),
            #[cfg(target_os = "windows")]
            running: self.tr("后台运行中", "Running in the background"),
        });
    }

    fn show_finish_notice(&mut self, outcome: &SettlementOutcome, cx: &mut Context<Self>) {
        let Some(result) = session_filter::ResultLabel::from_outcome(outcome) else {
            return;
        };
        if result != session_filter::ResultLabel::Interrupted {
            self.show_workbench_notice(
                self.task_result_message(result),
                Duration::from_secs(3),
                cx,
            );
        }
    }

    pub(super) fn show_workbench_notice(
        &mut self,
        message: impl Into<SharedString>,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        let timer = cx.background_executor().timer(duration);
        let expiry = cx.spawn(async move |shell, cx| {
            timer.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.finish_notice = None;
                cx.notify();
            });
        });
        self.finish_notice = Some((message.into(), expiry));
        cx.notify();
    }

    pub(super) fn observe_requests(
        &mut self,
        index: usize,
        frame: &SessionFrame,
        cx: &mut Context<Self>,
    ) {
        if self
            .runtime
            .actions
            .get_mut(&index)
            .is_some_and(|request| request.observe(frame))
        {
            self.runtime.actions.remove(&index);
        }

        let draft = self.drafts.edit(DraftKey::Session(index));
        if let Some((after, through)) =
            draft.observe(&frame.event, &frame.projection, frame.settlement.as_deref())
        {
            self.verify_settlement(index, frame.session_id.clone(), after, through, cx);
        }
    }

    pub(super) fn verify_settlement(
        &mut self,
        index: usize,
        id: String,
        after: u64,
        through: u64,
        cx: &mut Context<Self>,
    ) {
        if let Some(node) = &self.node {
            let read = node.confirm_prompt_settlement(id.clone(), after, through);
            cx.spawn(async move |this, cx| {
                if matches!(read.await, Ok(true)) {
                    let _ = this.update(cx, |shell, cx| {
                        if shell
                            .snapshot
                            .sessions
                            .get(index)
                            .is_some_and(|session| session.id == id)
                            && let Some(draft) = shell.drafts.get_mut(&DraftKey::Session(index))
                        {
                            draft.confirm_settlement(Some(after));
                            if shell.session == Some(index) {
                                shell.send_deferred_prompt(cx);
                            }
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }

    fn observe_session_frame(
        &mut self,
        index: usize,
        frame: &SessionFrame,
        cx: &mut Context<Self>,
    ) {
        match frame.event.as_str() {
            "" | "connection_online" if frame.projection.connection == ConnectionState::Online => {
                self.observe_remote_health(true, self.remote_health_revision(), cx);
            }
            "connection_offline" | "connection_reconnecting" | "resync_required"
                if self.runtime.frame.as_ref().is_none_or(|previous| {
                    previous.projection.connection == ConnectionState::Online
                }) =>
            {
                // A lost session stream can also mean that only its host exited.
                self.request_remote_health();
            }
            _ => {}
        }
        if frame.event == "agent_start" {
            self.runtime.error_view = None;
            if let Some(draft) = self.drafts.get_mut(&DraftKey::Session(index)) {
                draft.rejection = None;
            }
        } else if frame.event == "connection_online" {
            self.clear_offline_error();
        }
        if matches!(
            frame.event.as_str(),
            "tool_execution_end" | "agent_settled" | "connection_online"
        ) {
            self.request_changes_refresh();
        }
        // Keep the catalog as the single source of system alerts, even if the
        // live event and a periodic refresh arrive together.
        if matches!(
            frame.event.as_str(),
            "ui_dialog_request" | "ui_dialog_closed"
        ) {
            self.request_session_catalog_refresh();
        }
        self.runtime.turn_timings.observe(index, frame);
        self.runtime.tool_timings.observe(frame);
        self.refresh_activity_clock(cx);
        if let Some(outcome) = fresh_settlement(frame, self.runtime.frame.as_ref()) {
            self.request_session_catalog_refresh();
            if self.window_active && self.preferences.notify_finish {
                self.show_finish_notice(outcome, cx);
            }
        }
        if frame.projection.connection != ConnectionState::Online {
            self.session_fork.invalidate_follow();
            self.session_context.clear_observation();
        }
        if frame.projection.connection == ConnectionState::Online {
            self.reconcile_questions(index, &frame.dialogs);
        }
    }

    fn trace_session_event(&self, event: &str) {
        if std::env::var_os("RPI_GPUI_TRACE").is_some() {
            if event.is_empty() {
                eprintln!(
                    "session loaded: {} transcript rows",
                    self.transcript.rows.len()
                );
            } else if matches!(
                event,
                "message_update"
                    | "agent_settled"
                    | "agent_start"
                    | "ui_dialog_request"
                    | "ui_dialog_closed"
                    | "connection_reconnecting"
                    | "connection_online"
            ) {
                eprintln!("session event: {}", event);
            }
        }
    }

    pub(super) fn repaint_transcript(&self, cx: &mut Context<Self>) {
        let target = if self.uses_transcript_cache() {
            self.transcript.view.entity_id()
        } else {
            self.composer.inputs.repaint.entity_id()
        };
        gpui::App::notify(cx, target);
    }

    pub(super) fn apply_frame(
        &mut self,
        index: usize,
        frame: SessionFrame,
        cx: &mut Context<Self>,
    ) {
        let text_only = streaming_text(&frame).is_some_and(|id| {
            self.runtime.frame.as_ref().is_some_and(|previous| {
                streaming_text(previous) == Some(id)
                    && previous.session_id == frame.session_id
                    && previous.projection.run_id == frame.projection.run_id
                    && previous.projection.generation == frame.projection.generation
                    && previous.projection.blocks.len() == frame.projection.blocks.len()
                    && previous.access == frame.access
            })
        }) && !self.creation.awaiting_bind()
            && !self.runtime.actions.contains_key(&index)
            && !self.queue.operation_pending(index)
            && !self.queue.has_deferred(index)
            && !self.composer.config.has_pending_choices(self.session);

        self.observe_session_frame(index, &frame, cx);
        self.queue.observe(index, &frame);
        self.observe_requests(index, &frame, cx);
        let pending = self.pending_session_requests();
        let previous = self.runtime.frame.as_ref().filter(|_| text_only);
        let change = self.transcript.refresh(&frame, pending, previous);
        self.transcript.session = Some(index);
        self.refresh_transcript_search(change);
        self.trace_session_event(&frame.event);
        let final_access = matches!(frame.event.as_str(), "" | "access" | "connection_online");
        let refresh_queue = final_access
            || matches!(frame.event.as_str(), "agent_start" | "turn_end")
            || (frame.event == "agent_settled"
                && (self.queue.has_deferred(index)
                    || self.queue.immediate_rows().next().is_some()));
        let refresh_config = final_access;
        let clear_config = frame.access.is_none();
        if matches!(
            frame.event.as_str(),
            "connection_offline" | "connection_reconnecting" | "resync_required"
        ) {
            self.composer.slash_catalog = composer_commands::SessionCatalog::default();
        }
        let refresh_usage = final_access
            || matches!(
                frame.event.as_str(),
                "agent_start" | "message_end" | "turn_end" | "agent_settled"
            )
            || frame.compaction_active == Some(false);
        let refresh_turn_timing = final_access || frame.event == "agent_settled";
        let compaction_finished_while_reconnecting = frame.event == "connection_online"
            && self
                .runtime
                .frame
                .as_ref()
                .is_some_and(|previous| previous.projection.compaction_active == Some(true))
            && frame.projection.compaction_active != Some(true);
        let read_compaction = frame.compaction_active == Some(false)
            || compaction_finished_while_reconnecting
            || (final_access || frame.event == "agent_settled")
                && frame.projection.phase == RunPhase::Settled(SettlementOutcome::Compacted);
        self.runtime.frame = Some(frame);
        if clear_config {
            self.composer.goal.reset();
        } else if self.runtime.frame.as_ref().is_some_and(|frame| {
            matches!(
                frame.event.as_str(),
                "agent_start" | "agent_settled" | "connection_online"
            )
        }) {
            self.refresh_goal(cx);
        }
        if read_compaction {
            self.refresh_compaction_details(cx);
        }
        if refresh_turn_timing {
            self.refresh_turn_timings(cx);
        }
        if refresh_usage {
            self.refresh_session_usage(cx);
        }
        if final_access && !clear_config {
            self.observe_slash_commands(cx);
        }
        if refresh_queue {
            self.refresh_queue(cx);
        }
        self.complete_binding(index, final_access, cx);
        if final_access {
            self.complete_session_shortcut(cx);
        }
        if refresh_config {
            self.observe_config(cx);
        } else if clear_config {
            self.composer.config.reset_observation();
        }
        self.send_deferred_prompt(cx);
        if text_only {
            self.status_clock.update(cx, |clock, _| clock.text_update());
            self.repaint_transcript(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn pending_session_requests(&self) -> PendingRequests {
        self.pending_for(self.session)
    }

    pub(super) fn pending_for(&self, session: Option<usize>) -> PendingRequests {
        let key = session
            .map(DraftKey::Session)
            .unwrap_or_else(|| self.draft_key());
        let mut pending = self
            .drafts
            .get(&key)
            .map(Draft::pending)
            .unwrap_or_default();
        pending.configuring |= self.provider_settings.reloading();
        pending.submitting |= (session == self.session && self.files.checking_review())
            || self.session_management.blocks_session(session)
            || self.session_fork.blocks_session(session);
        if let Some(index) = session {
            if let Some(request) = self.runtime.actions.get(&index) {
                request.apply_pending(&mut pending);
            }
            self.composer.config.pending(index, &mut pending);
            self.queue.pending(index, &mut pending);
            pending.submitting |= self.closing_agent.as_ref().is_some_and(|id| {
                self.snapshot
                    .sessions
                    .get(index)
                    .is_some_and(|s| s.id == *id)
            });
        }
        pending
    }

    pub(super) fn session_controls(&self) -> SessionControls {
        self.controls_for(
            self.session,
            self.runtime.frame.as_ref(),
            self.composer.config.observed.as_ref(),
        )
    }

    pub(super) fn controls_for(
        &self,
        session: Option<usize>,
        frame: Option<&SessionFrame>,
        config: Option<&composer_config::Observed>,
    ) -> SessionControls {
        if self.local_node_unavailable() {
            return SessionControls::default();
        }
        let mut controls = controls(&SessionObservation {
            projection: frame.map(|frame| &frame.projection),
            access: frame.and_then(|frame| frame.access.as_ref()),
            configuration: config.map(|config| &config.schema),
            runtime: config.map(|config| &config.runtime),
            has_dialogs: frame.is_some_and(|frame| !frame.dialogs.is_empty()),
            pending_resume: frame.is_some_and(|frame| frame.pending_resume),
            pending: self.pending_for(session),
        });
        if self.composer.config.has_pending_choices(session) {
            controls.send = false;
            controls.resume_pending = controls.resume_pending.map(|_| false);
        }
        controls
    }
}
