//! Persisted whole-turn durations for the composer footer.

use std::{collections::HashMap, time::Duration};

use gpui::{Context, Task};
use work_client::ClientError;
use work_core::{ConnectionState, RunPhase, SettlementOutcome, api::RunTimingsQuery};

use super::{Row, Shell, session_context::RunTiming};
use crate::data::{AbortRead, SessionFrame};

#[derive(Default)]
pub(super) struct TurnTimings {
    // Session slots are stable across catalog refreshes. Only the read belongs to the subscription.
    sessions: HashMap<usize, RunTiming>,
    requested: Option<String>,
    read: Option<(Task<()>, AbortRead)>,
    unavailable: bool,
}

impl TurnTimings {
    pub(super) fn rebind(&mut self) {
        self.read = None;
        self.requested = None;
        self.unavailable = false;
    }

    pub(super) fn forget(&mut self, index: usize) {
        self.sessions.remove(&index);
    }

    pub(super) fn observe(&mut self, index: usize, frame: &SessionFrame) {
        self.sessions.entry(index).or_default().observe(frame);
    }

    fn record(&mut self, index: usize, entry: String, duration: Duration) {
        self.sessions.entry(index).or_default().recorded = Some((entry, duration));
    }

    pub(super) fn get(&self, index: usize) -> Option<&RunTiming> {
        self.sessions.get(&index)
    }
}

fn reply_entry(row: &Row) -> Option<&str> {
    match row {
        Row::Assistant {
            reply: Some(reply), ..
        } => reply.entry_id.as_deref(),
        _ => None,
    }
}

fn latest_reply_entry(rows: &[Row]) -> Option<&str> {
    rows.iter()
        .rev()
        .take_while(|row| !row.starts_turn())
        .find_map(reply_entry)
}

impl Shell {
    fn latest_completed_turn_entry(&self) -> Option<&str> {
        let frame = self.runtime.frame.as_ref()?;
        if self.session != self.transcript.session
            || frame.pending_resume
            || frame.projection.connection != ConnectionState::Online
            || !matches!(
                frame.projection.phase,
                RunPhase::Ready | RunPhase::Settled(SettlementOutcome::Completed)
            )
        {
            return None;
        }
        latest_reply_entry(&self.transcript.rows)
    }

    pub(super) fn latest_recorded_turn_duration(&self) -> Option<Duration> {
        let (entry, duration) = self
            .runtime
            .turn_timings
            .get(self.session?)?
            .recorded
            .as_ref()?;
        (self.runtime.waiting_for_frame() || self.latest_completed_turn_entry()? == entry)
            .then_some(*duration)
    }

    pub(super) fn refresh_turn_timings(&mut self, cx: &mut Context<Self>) {
        let Some((index, node)) = self.session.zip(self.node.as_ref()) else {
            return;
        };
        if self.runtime.turn_timings.read.is_some() || self.runtime.turn_timings.unavailable {
            return;
        }
        let Some(entry) = self.latest_completed_turn_entry() else {
            return;
        };
        let state = &self.runtime.turn_timings;
        if state.requested.as_deref() == Some(entry)
            || state
                .get(index)
                .and_then(|run| run.recorded.as_ref())
                .is_some_and(|(id, _)| id == entry)
        {
            return;
        }
        let entry = entry.to_owned();
        let entries = vec![entry.clone()];
        if RunTimingsQuery::validate_entry_ids(&entries).is_err() {
            return;
        }
        self.runtime.turn_timings.requested = Some(entry);
        let work = node.read_turn_timings(self.snapshot.sessions[index].id.clone(), entries);
        let cancel = AbortRead(work.abort_handle());
        let read = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                if shell.session != Some(index) {
                    return;
                }
                shell.runtime.turn_timings.read = None;
                match result {
                    Ok(Ok(timings)) => {
                        if let Some(entry) = shell.latest_completed_turn_entry()
                            && let Some(timing) =
                                timings.into_iter().find(|t| t.final_entry_id == entry)
                        {
                            shell.runtime.turn_timings.record(
                                index,
                                timing.final_entry_id,
                                Duration::from_millis(timing.elapsed_ms),
                            );
                        }
                    }
                    Ok(Err(ClientError::Unsupported { .. })) => {
                        shell.runtime.turn_timings.unavailable = true
                    }
                    _ => (),
                }
                shell.refresh_turn_timings(cx);
                cx.notify();
            });
        });
        self.runtime.turn_timings.read = Some((read, cancel));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::ReplyActions;

    fn reply(id: &str) -> Row {
        Row::Assistant {
            key: id.into(),
            durable_key: true,
            source: String::new(),
            streaming: false,
            view: crate::shell::transcript_rows::MessageMarkdown::new(
                work_viewmodel::conversation::markdown::present(""),
            ),
            attachments: vec![],
            reply: Some(ReplyActions {
                entry_id: Some(id.into()),
                parts: vec![],
            }),
        }
    }

    #[test]
    fn rebind_retains_only_session_scoped_durations_and_clears_the_old_request() {
        let mut timings = TurnTimings::default();
        for index in [1, 2] {
            timings.record(
                index,
                "same-entry".into(),
                Duration::from_millis(index as u64 * 100),
            );
        }
        timings.requested = Some("same-entry".into());
        timings.unavailable = true;
        timings.rebind();
        assert!(timings.requested.is_none());
        assert!(!timings.unavailable);
        for index in [1, 2] {
            assert_eq!(
                timings.get(index).unwrap().recorded.as_ref().unwrap().1,
                Duration::from_millis(index as u64 * 100)
            );
        }
    }

    #[test]
    fn latest_reply_can_have_no_activity_and_never_matches_a_previous_turn() {
        let user = Row::User {
            key: "next-user".into(),
            durable_key: true,
            entry_id: Some("next-user".into()),
            sent_time: None,
            text: String::new(),
            view: crate::shell::transcript_rows::MessageMarkdown::new(
                work_viewmodel::conversation::markdown::present(""),
            ),
            attachments: vec![],
        };
        let rows = [reply("previous"), user, reply("latest")];
        assert_eq!(latest_reply_entry(&rows[..2]), None);
        assert_eq!(latest_reply_entry(&rows), Some("latest"));
    }
}
