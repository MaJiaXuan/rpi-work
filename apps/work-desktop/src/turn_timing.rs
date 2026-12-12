//! Persisted whole-turn durations for the composer footer.

use std::{collections::HashMap, time::Duration};

use gpui::{Context, Task};
use work_client::ClientError;
use work_core::{ConnectionState, RunPhase, SettlementOutcome, api::RunTimingsQuery};

use super::{Row, Shell};
use crate::data::AbortRead;

#[derive(Default)]
pub(super) struct TurnTimings {
    finished: HashMap<String, Duration>,
    requested: Option<String>,
    read: Option<(Task<()>, AbortRead)>,
    unavailable: bool,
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
        self.runtime
            .turn_timings
            .finished
            .get(self.latest_completed_turn_entry()?)
            .copied()
    }

    pub(super) fn refresh_turn_timings(&mut self, cx: &mut Context<Self>) {
        let Some((index, node)) = self.session.zip(self.node.as_ref()) else {
            return;
        };
        if self.runtime.turn_timings.read.is_some() || self.runtime.turn_timings.unavailable {
            return;
        }
        let Some(entry) = self
            .latest_completed_turn_entry()
            .filter(|entry| {
                !self.runtime.turn_timings.finished.contains_key(*entry)
                    && self.runtime.turn_timings.requested.as_deref() != Some(*entry)
            })
            .map(str::to_owned)
        else {
            return;
        };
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
                let state = &mut shell.runtime.turn_timings;
                state.read = None;
                match result {
                    Ok(Ok(timings)) => state.finished.extend(timings.into_iter().map(|timing| {
                        (
                            timing.final_entry_id,
                            Duration::from_millis(timing.elapsed_ms),
                        )
                    })),
                    Ok(Err(ClientError::Unsupported { .. })) => state.unavailable = true,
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
            view: std::rc::Rc::new(work_viewmodel::conversation::markdown::present("")),
            attachments: vec![],
            reply: Some(ReplyActions {
                entry_id: Some(id.into()),
                parts: vec![],
            }),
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
            view: std::rc::Rc::new(work_viewmodel::conversation::markdown::present("")),
            attachments: vec![],
        };
        let rows = [reply("previous"), user, reply("latest")];
        assert_eq!(latest_reply_entry(&rows[..2]), None);
        assert_eq!(latest_reply_entry(&rows), Some("latest"));
    }
}
