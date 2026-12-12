//! Run observations, frame updates and session controls.

use super::{
    Shell, composer_commands, composer_config, draft_storage::DraftKey, present_rows,
    session_filter,
};
use crate::data::SessionFrame;
use crate::prompt::Draft;
use gpui::{Context, SharedString, Window};
use std::time::Duration;
use work_core::{ConnectionState, RunPhase, SettlementOutcome};
use work_viewmodel::session_controls::{
    PendingRequests, SessionControls, SessionObservation, controls,
};

impl Shell {
    pub(crate) fn update_window_activity(&mut self, window: &Window) {
        self.window_active = window.is_window_active();
        if !self.window_active {
            self.inputs.stop_blink();
        }
        #[cfg(target_os = "windows")]
        if self.window_active {
            self.update_tray_menu();
        }
    }

    #[cfg(target_os = "windows")]
    pub(super) fn update_tray_menu(&self) {
        crate::windows_tray::set_menu_labels(
            self.tr("打开 WorkrPi", "Open WorkrPi"),
            self.tr("退出 WorkrPi", "Quit WorkrPi"),
        );
    }

    fn show_finish_notice(&mut self, outcome: &SettlementOutcome, cx: &mut Context<Self>) {
        let Some(result) = session_filter::ResultLabel::from_outcome(outcome) else {
            return;
        };
        let message = self.task_result_message(result);
        self.notify_task_result(message, cx);
        if result != session_filter::ResultLabel::Interrupted {
            self.show_workbench_notice(message, Duration::from_secs(3), cx);
        }
    }

    pub(super) fn notify_task_result(&self, message: &'static str, cx: &Context<Self>) {
        if self.preferences.notify_finish && !self.window_active {
            crate::notifications::show(message, cx.background_executor());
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
            .actions
            .get_mut(&index)
            .is_some_and(|request| request.observe(frame))
        {
            self.actions.remove(&index);
        }

        let draft = self.drafts.edit(DraftKey::Session(index));
        if let Some((after, through)) =
            draft.observe(&frame.event, &frame.projection, frame.settlement.as_deref())
            && let Some(node) = &self.node
        {
            let read = node.confirm_prompt_settlement(frame.session_id.clone(), after, through);
            cx.spawn(async move |this, cx| {
                if matches!(read.await, Ok(true)) {
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(draft) = shell.drafts.get_mut(&DraftKey::Session(index)) {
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

    pub(super) fn apply_frame(
        &mut self,
        index: usize,
        frame: SessionFrame,
        cx: &mut Context<Self>,
    ) {
        match frame.event.as_str() {
            "" | "connection_online" if frame.projection.connection == ConnectionState::Online => {
                self.observe_remote_health(true, self.remote_health_revision(), cx);
            }
            "connection_offline" | "connection_reconnecting" | "resync_required"
                if self.frame.as_ref().is_none_or(|previous| {
                    previous.projection.connection == ConnectionState::Online
                }) =>
            {
                // A lost session stream can also mean that only its host exited.
                self.request_remote_health();
            }
            _ => {}
        }
        if frame.event == "agent_start" {
            self.conversation_error_view = None;
            if let Some(draft) = self.drafts.get_mut(&DraftKey::Session(index)) {
                draft.rejection = None;
            }
        } else if frame.event == "connection_online" {
            self.clear_offline_error();
        }
        self.run_timing.observe(&frame);
        self.tool_timings.observe(&frame);
        self.tool_timings
            .refresh_elapsed(self.run_timing.running_duration().is_some(), cx);
        if frame.event == "agent_settled"
            && !self
                .frame
                .as_ref()
                .is_some_and(|previous| matches!(previous.projection.phase, RunPhase::Settled(_)))
            && let RunPhase::Settled(outcome) = &frame.projection.phase
        {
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
        self.queue.observe(index, &frame);
        self.observe_requests(index, &frame, cx);
        let pending = self.pending_session_requests();
        self.transcript_history = self.earlier_history.merge(&frame, &self.transcript_history);
        let rows = present_rows(
            &mut self.order,
            &frame.session_id,
            &self.transcript_history,
            &frame.projection.blocks,
            Some(&frame.projection),
            pending,
            &self.rows,
        );
        self.rows = rows;
        self.transcript_session = Some(index);
        self.refresh_transcript_search(true);
        if std::env::var_os("RPI_GPUI_TRACE").is_some() {
            if frame.event.is_empty() {
                eprintln!("session loaded: {} transcript rows", self.rows.len());
            } else if matches!(
                frame.event.as_str(),
                "message_update"
                    | "agent_settled"
                    | "agent_start"
                    | "ui_dialog_request"
                    | "ui_dialog_closed"
                    | "connection_reconnecting"
                    | "connection_online"
            ) {
                eprintln!("session event: {}", frame.event);
            }
        }
        let final_access = matches!(frame.event.as_str(), "" | "access" | "connection_online");
        let refresh_queue = final_access
            || matches!(frame.event.as_str(), "agent_start" | "turn_end")
            || (self.queue.has_deferred(index) && frame.event == "agent_settled");
        let refresh_config = final_access;
        let clear_config = frame.access.is_none();
        if matches!(
            frame.event.as_str(),
            "connection_offline" | "connection_reconnecting" | "resync_required"
        ) {
            self.slash_catalog = composer_commands::SessionCatalog::default();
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
                .frame
                .as_ref()
                .is_some_and(|previous| previous.projection.compaction_active == Some(true))
            && frame.projection.compaction_active != Some(true);
        let read_compaction = frame.compaction_active == Some(false)
            || compaction_finished_while_reconnecting
            || (final_access || frame.event == "agent_settled")
                && frame.projection.phase == RunPhase::Settled(SettlementOutcome::Compacted);
        self.frame = Some(frame);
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
            self.composer_config.reset_observation();
        }
        self.send_deferred_prompt(cx);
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
            if let Some(request) = self.actions.get(&index) {
                request.apply_pending(&mut pending);
            }
            self.composer_config.pending(index, &mut pending);
            self.queue.pending(index, &mut pending);
        }
        pending
    }

    pub(super) fn session_controls(&self) -> SessionControls {
        self.controls_for(
            self.session,
            self.frame.as_ref(),
            self.composer_config.observed.as_ref(),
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
        if self.composer_config.has_pending_choices(session) {
            controls.send = false;
            controls.resume_pending = controls.resume_pending.map(|_| false);
        }
        controls
    }
}
