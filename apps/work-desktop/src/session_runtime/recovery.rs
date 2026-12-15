//! The catalog can outpace the selected event stream. Use it as a hint to
//! obtain fresh evidence, never as permission to send or resend a message.
use super::{Context, Duration, Instant, SessionFrame, Shell};
use crate::{data::SessionItem, shell::draft_storage::DraftKey};
use work_core::{ConnectionState, RunPhase, api::SessionActivity};

#[derive(Debug, PartialEq, Eq)]
enum Check {
    Subscribe,
    Replay,
}

fn check(frame: &SessionFrame, row: &SessionItem, awaiting: bool) -> Option<Check> {
    let run = &frame.projection;
    let cursor = run.cursor?;
    let latest = &row.catalog_run;
    if row.id != frame.session_id
        || !row.visible()
        || row.activity != Some(SessionActivity::Inactive)
        || run.connection != ConnectionState::Online
        || !frame.dialogs.is_empty()
        || run.compaction_active == Some(true)
        || latest.cursor < cursor
        || frame.observed_at.elapsed() < Duration::from_secs(4)
    {
        return None;
    }
    let settlement = latest.settlement.as_ref()?;
    if !settlement.is_object()
        || settlement.get("type").is_some_and(|t| t != "agent_settled")
        || settlement.get("lane").is_some_and(|lane| lane != "main")
    {
        return None;
    }
    let active = !matches!(run.phase, RunPhase::Ready | RunPhase::Settled(_));
    if latest.cursor > cursor && (active || awaiting) {
        Some(Check::Subscribe)
    } else if awaiting && matches!(run.phase, RunPhase::Settled(_)) {
        Some(Check::Replay)
    } else {
        None
    }
}

impl Shell {
    pub(in crate::shell) fn check_selected_settlement(
        &mut self,
        listed: &[SessionItem],
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.session else {
            return;
        };
        let Some(frame) = self.runtime.frame.as_ref() else {
            return;
        };
        if self
            .runtime
            .last_settlement_check
            .is_some_and(|last| last.elapsed() < Duration::from_secs(10))
        {
            return;
        }
        let Some(row) = listed.iter().find(|row| row.id == frame.session_id) else {
            return;
        };
        let key = DraftKey::Session(index);
        let awaiting = self
            .drafts
            .get(&key)
            .is_some_and(|draft| draft.pending().awaiting_reply);
        let Some(action) = check(frame, row, awaiting) else {
            return;
        };
        self.runtime.last_settlement_check = Some(Instant::now());
        match action {
            Check::Subscribe => {
                // Replace only the stream. Keep draft, local queue, configuration
                // and the last visible frame until the new subscription is ready.
                self.watch_selected_session(cx);
            }
            Check::Replay => {
                // The first replay may have failed during a reconnect. Retry
                // against this frame's cursor, never against a future turn.
                let Some(draft) = self.drafts.get_mut(&key) else {
                    return;
                };
                if let Some((after, through)) =
                    draft.observe("", &frame.projection, frame.settlement.as_deref())
                {
                    self.verify_settlement(index, row.id.clone(), after, through, cx);
                } else if !draft.pending().awaiting_reply {
                    self.send_deferred_prompt(cx);
                    cx.notify();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{CatalogRun, Snapshot};
    use serde_json::json;
    use work_core::{RunProjection, SettlementOutcome};

    #[test]
    fn inactive_catalog_only_requests_fresh_evidence_for_a_stalled_turn() {
        let mut row = Snapshot::fixture().sessions.remove(0);
        row.activity = Some(SessionActivity::Inactive);
        row.catalog_run = CatalogRun {
            cursor: 700,
            settlement: Some(json!({"type":"agent_settled","lane":"main","outcome":"completed"})),
        };
        let mut projection = RunProjection::new(row.id.clone());
        projection.cursor = Some(699);
        projection.phase = RunPhase::Tool;
        let mut frame = SessionFrame {
            session_id: row.id.clone(),
            projection,
            history: Default::default(),
            message_page: Default::default(),
            settlement: None,
            access: None,
            dialogs: vec![],
            pending_resume: false,
            event: "tool_execution_end".into(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            observed_at: Instant::now(),
        };
        assert_eq!(check(&frame, &row, true), None);
        frame.observed_at -= Duration::from_secs(5);
        assert_eq!(check(&frame, &row, true), Some(Check::Subscribe));
        frame.projection.cursor = Some(700);
        assert_eq!(check(&frame, &row, true), None);
        frame.projection.phase = RunPhase::Settled(SettlementOutcome::Completed);
        assert_eq!(check(&frame, &row, true), Some(Check::Replay));
        assert_eq!(check(&frame, &row, false), None);
        frame.projection.compaction_active = Some(true);
        assert_eq!(check(&frame, &row, true), None);
        frame.projection.compaction_active = None;
        for activity in [
            SessionActivity::Running,
            SessionActivity::AwaitingApproval,
            SessionActivity::Unknown,
        ] {
            row.activity = Some(activity);
            assert_eq!(check(&frame, &row, true), None);
        }
        row.activity = Some(SessionActivity::Inactive);
        row.catalog_run.settlement = Some(json!({"lane":"child"}));
        assert_eq!(check(&frame, &row, true), None);
        row.catalog_run.settlement = None;
        assert_eq!(check(&frame, &row, true), None);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn settlement_after_reconnect_unblocks_the_next_message(cx: &mut gpui::TestAppContext) {
    use crate::data::Snapshot;
    use gpui::AppContext;
    use work_core::{
        AgentDescriptor, CapabilitySet, RunProjection, SettlementOutcome, TransportIdentity,
    };
    use work_viewmodel::session_controls::DraftAction;
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Shell::new(Snapshot::fixture(), None, window.appearance(), cx));
        crate::prepare_node_view(&view, window, cx, false);
        crate::Workbench::root(view, window, cx)
    });
    cx.update(|window, cx| {
        let shell = crate::Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        shell.update(cx, |shell, cx| {
            let index = shell.session.unwrap();
            let key = DraftKey::Session(index);
            let session_id = shell.snapshot.sessions[index].id.clone();
            let draft = shell.drafts.edit(key);
            draft.input.replace(None, "first prompt");
            draft.begin(true, "prompt", Some(12), None);
            draft.accept_request(Some(serde_json::json!("native-42")));
            draft.input.replace(None, "next message");
            let mut projection = RunProjection::new(&session_id);
            projection.phase = RunPhase::Settled(SettlementOutcome::Completed);
            projection.cursor = Some(1012);
            let frame = |request: &str| SessionFrame {
                session_id: session_id.clone(),
                history: Default::default(),
                message_page: Default::default(),
                projection: projection.clone(),
                settlement: Some(std::sync::Arc::new(work_client::SessionSettlement {
                    seq: None,
                    run_id: None,
                    execution_id: None,
                    request_id: Some(serde_json::json!(request)),
                })),
                access: Some(work_client::SessionAccess {
                    descriptor: AgentDescriptor {
                        identity: TransportIdentity::new("rpi", None, "rpc"),
                        capabilities: CapabilitySet::http_default(),
                    },
                    supported_commands: vec!["prompt".into()],
                    snapshot_limit: true,
                    dialog_reply: false,
                    prompt_content: None,
                }),
                dialogs: vec![],
                pending_resume: false,
                event: "connection_online".into(),
                tool_call_id: None,
                thinking_boundary: None,
                compaction_active: None,
                observed_at: Instant::now(),
            };
            shell.apply_frame(index, frame("old"), cx);
            assert!(shell.reply_progress().is_some());
            assert!(!shell.session_controls().send);
            shell.apply_frame(index, frame("native-42"), cx);
            assert!(shell.reply_progress().is_none());
            let controls = shell.session_controls();
            assert!(controls.send, "{}", controls.reason);
            assert_eq!(shell.draft_action(&controls), DraftAction::Send);
            assert_eq!(shell.drafts.get(&key).unwrap().message(), "next message");
        });
    });
}
