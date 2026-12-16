//! Transcript row identity, presentation order and stop-message reconciliation.

use super::message_attachments;
use gpui::SharedString;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use work_client::NoticePhase;
use work_core::{ConnectionState, MessageBlock, RunPhase, RunProjection, SettlementOutcome};
use work_viewmodel::conversation::transcript_view::{ActivityItem, ContentRef, Part};
use work_viewmodel::conversation::{markdown, transcript_view};
use work_viewmodel::session_controls::PendingRequests;
use work_viewmodel::transcript::TranscriptOrder;

/// Keep search and copy independent of the heavier parsed tree. Only measured
/// offscreen, non-streaming rows can discard it. Source stays with the row.
pub(super) struct MessageMarkdown {
    pub(super) copy_text: String,
    short: bool,
    body: std::cell::RefCell<Option<markdown::MarkdownView>>,
}

impl MessageMarkdown {
    pub(super) fn new(mut view: markdown::MarkdownView) -> Rc<Self> {
        Rc::new(Self {
            copy_text: std::mem::take(&mut view.copy_text),
            short: matches!(
                view.nodes.as_slice(),
                [markdown::Node::Element {
                    tag: markdown::Element::P,
                    ..
                }]
            ),
            body: std::cell::RefCell::new(Some(view)),
        })
    }

    pub(super) fn body(&self, source: &str) -> std::cell::Ref<'_, markdown::MarkdownView> {
        if self.body.borrow().is_none() {
            let mut view = markdown::present(source);
            view.copy_text = String::new();
            self.body.replace(Some(view));
        }
        std::cell::Ref::map(self.body.borrow(), |body| body.as_ref().unwrap())
    }
}

pub(super) enum Row {
    User {
        key: String,
        durable_key: bool,
        entry_id: Option<String>,
        sent_time: Option<SharedString>,
        text: String,
        view: Rc<MessageMarkdown>,
        attachments: Vec<message_attachments::UserAttachment>,
    },
    Notice {
        key: String,
        entry_id: Option<String>,
        source: &'static str,
        phase: NoticePhase,
        view: markdown::MarkdownView,
    },
    // Keep the turn anchor for timing, stop messages and file summaries even
    // when its automatic continuation is no longer a live status.
    TurnBoundary {
        key: String,
        entry_id: Option<String>,
    },
    Assistant {
        key: String,
        durable_key: bool,
        source: String,
        streaming: bool,
        view: Rc<MessageMarkdown>,
        attachments: Vec<ContentRef>,
        reply: Option<ReplyActions>,
    },
    Failure {
        key: String,
        detail: String,
    },
    Stopped {
        key: String,
    },
    Activity {
        key: String,
        items: Vec<ActivityItem>,
    },
}

pub(super) struct ReplyActions {
    pub(super) entry_id: Option<String>,
    pub(super) parts: Vec<Rc<MessageMarkdown>>,
}

impl ReplyActions {
    pub(super) fn can_copy(&self) -> bool {
        self.parts
            .iter()
            .any(|part| !part.copy_text.trim().is_empty())
    }
}

impl Row {
    /// Called only for the same immutable history. Measured tools have a
    /// persisted result, so its index identifies the output without rescanning it.
    pub(super) fn activity_changed(&self, next: &Self) -> bool {
        fn identity(item: &ActivityItem) -> (&str, &str, &str, Option<usize>) {
            match item {
                ActivityItem::Note { key, text, .. } => (key, text, "", None),
                ActivityItem::Tool { key, block } => {
                    (key, &block.name, block.status, block.result_message)
                }
            }
        }
        match (self, next) {
            (Self::Activity { items, .. }, Self::Activity { items: other, .. }) => {
                items.iter().map(identity).ne(other.iter().map(identity))
            }
            (Self::Activity { .. }, _) | (_, Self::Activity { .. }) => true,
            _ => false,
        }
    }

    pub(super) fn release_markdown(&self) {
        match self {
            Self::User { view, .. }
            | Self::Assistant {
                view,
                streaming: false,
                ..
            } => {
                view.body.take();
            }
            _ => {}
        }
    }

    // A projected text block has one copy target and no history-owned attachments.
    // Leave tagged reasoning, corrections and changes to sibling blocks to the
    // full conversation presenter. Reparse the whole answer since later Markdown
    // delimiters can change the interpretation of its beginning.
    pub(super) fn append_streaming_text(
        &mut self,
        previous: &[MessageBlock],
        next: &[MessageBlock],
    ) -> bool {
        let Some((
            MessageBlock::Text {
                id: old_id,
                text: old,
            },
            before,
        )) = previous.split_last()
        else {
            return false;
        };
        let Some((MessageBlock::Text { id, text }, after)) = next.split_last() else {
            return false;
        };
        let Self::Assistant {
            key,
            durable_key: false,
            source,
            streaming: true,
            view,
            attachments,
            reply: Some(reply),
        } = self
        else {
            return false;
        };
        if old_id != id
            || key.strip_prefix("text/") != Some(id.as_str())
            || !attachments.is_empty()
            || reply.entry_id.is_some()
            || reply.parts.len() != 1
            || source != old
            || text.trim_start().starts_with('<')
            || !text.starts_with(old)
            || before != after
        {
            return false;
        }
        if text.len() != old.len() {
            source.push_str(&text[old.len()..]);
            *view = MessageMarkdown::new(markdown::present_streaming(source));
            reply.parts[0] = Rc::clone(view);
        }
        true
    }

    pub(super) fn key(&self) -> &str {
        match self {
            Self::User { key, .. }
            | Self::Notice { key, .. }
            | Self::TurnBoundary { key, .. }
            | Self::Assistant { key, .. }
            | Self::Failure { key, .. }
            | Self::Stopped { key }
            | Self::Activity { key, .. } => key,
        }
    }

    pub(super) fn has_durable_key(&self) -> bool {
        match self {
            Self::User { durable_key, .. } | Self::Assistant { durable_key, .. } => *durable_key,
            Self::Notice { entry_id, .. } | Self::TurnBoundary { entry_id, .. } => {
                entry_id.is_some()
            }
            Self::Failure { .. } | Self::Stopped { .. } => false,
            Self::Activity { items, .. } => items.iter().any(
                |item| matches!(item, ActivityItem::Tool { block, .. } if !block.id.is_empty()),
            ),
        }
    }

    pub(super) fn starts_turn(&self) -> bool {
        match self {
            Self::User { .. } | Self::TurnBoundary { .. } => true,
            Self::Notice { phase, .. } => phase.starts_turn(),
            _ => false,
        }
    }

    pub(super) fn is_progress_reply(&self, following: &[Self]) -> bool {
        self.is_short_reply()
            && following
                .iter()
                .find(|row| !row.is_reasoning_only())
                .is_some_and(Self::has_tools)
    }

    pub(super) fn reply_target(&self) -> Option<(&str, &ReplyActions)> {
        match self {
            Self::Assistant {
                key,
                reply: Some(reply),
                ..
            } => Some((key, reply)),
            _ => None,
        }
    }

    fn is_reasoning_only(&self) -> bool {
        matches!(self, Self::Activity { items, .. } if items.iter().all(|item| matches!(item, ActivityItem::Note { .. })))
    }

    fn has_tools(&self) -> bool {
        matches!(self, Self::Activity { items, .. } if items.iter().any(|item| matches!(item, ActivityItem::Tool { .. })))
    }

    fn is_short_reply(&self) -> bool {
        matches!(self, Self::Assistant { view, attachments, .. } if attachments.is_empty()
            && view.short)
    }

    pub(super) fn spacing_before(&self, previous: Option<&Self>, compact: bool) -> f32 {
        let (comfortable, compact_spacing) = match (previous, self) {
            (None, _) | (_, Self::TurnBoundary { .. }) => (0.0, 0.0),
            (Some(_), Self::Failure { .. } | Self::Stopped { .. }) => (6.0, 4.0),
            (Some(Self::User { .. }), Self::User { .. }) => (14.0, 10.0),
            (Some(_), Self::User { .. }) => (28.0, 18.0),
            (Some(Self::User { .. }), _) => (18.0, 12.0),
            (Some(Self::Assistant { .. } | Self::Activity { .. }), Self::Activity { .. }) => {
                (8.0, 6.0)
            }
            (Some(Self::Activity { .. }), Self::Assistant { .. }) => (12.0, 8.0),
            _ => (24.0, 14.0),
        };
        if compact {
            compact_spacing
        } else {
            comfortable
        }
    }
}
pub(super) fn present_rows(
    order: &mut TranscriptOrder,
    scope: &str,
    history: &[Value],
    blocks: &[MessageBlock],
    projection: Option<&RunProjection>,
    pending: PendingRequests,
    previous: &[Row],
) -> Vec<Row> {
    let ordered = order.update(scope, history, blocks);
    let conversation = transcript_view::present_with_history_refs(
        &ordered,
        history,
        blocks,
        projection.map(|run| &run.phase),
        projection.map(|run| &run.connection),
        pending,
        message_attachments::claims,
    );
    let streaming_key = projection
        .filter(|run| run.phase == RunPhase::Text)
        .and_then(|_| blocks.last())
        .filter(|block| {
            matches!(
                block,
                MessageBlock::Text { .. } | MessageBlock::PublicSummary { .. }
            )
        })
        .map(|block| format!("text/{}", block.id()));

    let live_prompt = live_prompt_index(&conversation.parts, projection);
    let mut builder = RowBuilder::new(previous, streaming_key);
    let mut rows: Vec<_> = conversation
        .parts
        .into_iter()
        .enumerate()
        .map(|(index, part)| builder.row(part, live_prompt == Some(index)))
        .collect();
    if let Some(run) =
        projection.filter(|run| run.phase == RunPhase::Settled(SettlementOutcome::Failed))
        && !pending.submitting
        && !pending.awaiting_reply
        && !rows
            .iter()
            .rev()
            .take_while(|row| !row.starts_turn())
            .any(|row| matches!(row, Row::Failure { .. }))
    {
        rows.push(Row::Failure {
            key: "failure/settlement".into(),
            detail: run.settlement_error.clone().unwrap_or_default(),
        });
    }
    let stopped = projection
        .is_some_and(|run| run.phase == RunPhase::Settled(SettlementOutcome::Interrupted))
        && !pending.submitting
        && !pending.awaiting_reply;
    retain_stop_messages(&mut rows, previous, stopped);
    rows
}

// A persisted continuation can only describe the current turn. A later prompt,
// explicit goal status or failure supersedes it even before agent_settled.
fn live_prompt_index(parts: &[Part], projection: Option<&RunProjection>) -> Option<usize> {
    let run = projection?;
    if run.connection != ConnectionState::Online
        || !matches!(
            run.phase,
            RunPhase::Accepted
                | RunPhase::Preparing
                | RunPhase::Text
                | RunPhase::Tool
                | RunPhase::AwaitingInput
        )
    {
        return None;
    }
    parts.iter().rposition(|part| {
        matches!(
            part,
            Part::Message { role: "user", .. } | Part::Notice { .. } | Part::Failure { .. }
        )
    })
}

struct PreviousMessage<'a> {
    source: &'a str,
    streaming: bool,
    view: &'a Rc<MessageMarkdown>,
}

/// Per-update data only. Reuse unchanged Markdown and join replies split by tool calls.
struct RowBuilder<'a> {
    previous: HashMap<&'a str, PreviousMessage<'a>>,
    streaming_key: Option<String>,
    reply_parts: HashMap<String, Vec<Rc<MessageMarkdown>>>,
}

impl<'a> RowBuilder<'a> {
    fn new(previous: &'a [Row], streaming_key: Option<String>) -> Self {
        let previous = previous
            .iter()
            .filter_map(|row| match row {
                Row::User {
                    key, text, view, ..
                } => Some((
                    key.as_str(),
                    PreviousMessage {
                        source: text,
                        streaming: false,
                        view,
                    },
                )),
                Row::Assistant {
                    key,
                    source,
                    streaming,
                    view,
                    ..
                } => Some((
                    key.as_str(),
                    PreviousMessage {
                        source,
                        streaming: *streaming,
                        view,
                    },
                )),
                _ => None,
            })
            .collect();
        Self {
            previous,
            streaming_key,
            reply_parts: HashMap::new(),
        }
    }

    fn markdown(&self, key: &str, text: &str, streaming: Option<bool>) -> Rc<MessageMarkdown> {
        if let Some(previous) = self.previous.get(key)
            && previous.source == text
            && streaming.is_none_or(|mode| mode == previous.streaming)
        {
            return Rc::clone(previous.view);
        }
        MessageMarkdown::new(if streaming == Some(true) {
            markdown::present_streaming(text)
        } else {
            markdown::present(text)
        })
    }

    fn reply(
        &mut self,
        fork_entry_id: Option<String>,
        final_reply_entry_id: Option<String>,
        view: &Rc<MessageMarkdown>,
    ) -> Option<ReplyActions> {
        match fork_entry_id {
            Some(entry) => {
                self.reply_parts
                    .entry(entry)
                    .or_default()
                    .push(Rc::clone(view));
                final_reply_entry_id.and_then(|entry| {
                    let parts = self.reply_parts.remove(&entry)?;
                    Some(ReplyActions {
                        entry_id: Some(entry),
                        parts,
                    })
                })
            }
            None => Some(ReplyActions {
                entry_id: None,
                parts: vec![Rc::clone(view)],
            }),
        }
    }

    fn row(&mut self, part: Part, live_prompt: bool) -> Row {
        match part {
            Part::Message {
                role: "user",
                key,
                reading_key,
                fork_entry_id,
                sent_at_ms,
                mut text,
                attachments,
                ..
            } => {
                let durable_key = reading_key.is_some();
                let key = reading_key.unwrap_or(key);
                let attachments = message_attachments::user_attachments(&mut text, attachments);
                let view = self.markdown(&key, &text, None);
                Row::User {
                    key,
                    durable_key,
                    entry_id: fork_entry_id,
                    sent_time: sent_at_ms
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|utc| {
                            SharedString::from(
                                utc.with_timezone(&chrono::Local)
                                    .format("%H:%M")
                                    .to_string(),
                            )
                        }),
                    text,
                    view,
                    attachments,
                }
            }
            Part::Notice {
                key,
                reading_key,
                entry_id,
                source: "Goal",
                phase: NoticePhase::Continued,
                ..
            } if !live_prompt => Row::TurnBoundary {
                key: reading_key.unwrap_or(key),
                entry_id,
            },
            Part::Notice {
                key,
                reading_key,
                entry_id,
                source,
                phase,
                text,
            } => Row::Notice {
                key: reading_key.unwrap_or(key),
                entry_id,
                source,
                phase,
                view: markdown::present(&text),
            },
            Part::Message {
                key,
                reading_key,
                fork_entry_id,
                rating_entry_id: final_reply_entry_id,
                text,
                attachments,
                ..
            } => {
                let durable_key = reading_key.is_some();
                let key = reading_key.unwrap_or(key);
                let streaming = self.streaming_key.as_deref() == Some(key.as_str());
                let view = self.markdown(&key, &text, Some(streaming));
                let reply = self.reply(fork_entry_id, final_reply_entry_id, &view);
                Row::Assistant {
                    key,
                    durable_key,
                    source: text,
                    streaming,
                    view,
                    attachments,
                    reply,
                }
            }
            Part::Failure { key, detail } => Row::Failure { key, detail },
            Part::Activity { key, items, .. } => Row::Activity { key, items },
        }
    }
}

pub(super) fn retain_stop_messages(rows: &mut Vec<Row>, previous: &[Row], stopped: bool) {
    let previous_stops: HashSet<_> = previous
        .iter()
        .filter_map(|row| match row {
            Row::Stopped { key } => Some(key.as_str()),
            _ => None,
        })
        .collect();
    if !stopped && previous_stops.is_empty() {
        return;
    }
    let mut turn: Option<String> = None;
    let mut inserts = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if row.starts_turn() {
            if let Some(key) = turn.take()
                && previous_stops.contains(key.as_str())
            {
                inserts.push((index, key));
            }
            turn = Some(format!("stopped/{}", row.key()));
        }
    }
    if let Some(key) = turn {
        if stopped || previous_stops.contains(key.as_str()) {
            inserts.push((rows.len(), key));
        }
    } else if stopped {
        inserts.push((rows.len(), "stopped/current".into()));
    }
    for (index, key) in inserts.into_iter().rev() {
        rows.insert(index, Row::Stopped { key });
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use crate::shell::tool_activity::{activity_sections, sole_running_tool};
    use serde_json::json;

    #[test]
    fn streaming_tail_updates_copy_and_falls_back_for_structural_changes() {
        let mut run = RunProjection::new("s");
        run.phase = RunPhase::Text;
        let blocks = |note: &str, text: &str| {
            [
                MessageBlock::Thinking {
                    id: "plan".into(),
                    text: note.into(),
                },
                MessageBlock::Text {
                    id: "reply".into(),
                    text: text.into(),
                },
            ]
        };
        let old = blocks("thinking", "**回答");
        let next = blocks("thinking", "**回答** 完成");
        let render = |blocks: &[MessageBlock]| {
            present_rows(
                &mut TranscriptOrder::default(),
                "s",
                &[],
                blocks,
                Some(&run),
                Default::default(),
                &[],
            )
        };
        let mut rows = render(&old);
        let tail = rows.last_mut().unwrap();
        assert!(tail.append_streaming_text(&old, &next));
        let Row::Assistant {
            source,
            view,
            reply: Some(reply),
            ..
        } = tail
        else {
            panic!()
        };
        assert_eq!(source, "**回答** 完成");
        assert!(Rc::ptr_eq(view, &reply.parts[0]));
        let full = render(&next);
        let (_, expected) = full.last().unwrap().reply_target().unwrap();
        assert_eq!(view.copy_text, expected.parts[0].copy_text);
        for changed in [
            blocks("changed", "**回答** 完成。"),
            blocks("thinking", "replacement"),
            blocks("thinking", "<think>hidden</think>visible"),
        ] {
            assert!(!tail.append_streaming_text(&next, &changed));
        }
        let tagged = blocks("thinking", "<think>hidden</think>visible");
        let mut rows = render(&tagged);
        assert!(!rows.last_mut().unwrap().append_streaming_text(
            &tagged,
            &blocks("thinking", "<think>hidden</think>visible more")
        ));
    }

    #[test]
    fn streaming_markdown_is_reused_only_until_the_answer_settles() {
        let source = "**partial";
        let view = MessageMarkdown::new(markdown::present_streaming(source));
        let previous = [Row::Assistant {
            key: "k".into(),
            durable_key: true,
            source: source.into(),
            streaming: true,
            view: view.clone(),
            attachments: Vec::new(),
            reply: None,
        }];
        let builder = RowBuilder::new(&previous, None);
        assert!(Rc::ptr_eq(
            &view,
            &builder.markdown("k", source, Some(true))
        ));
        assert!(!Rc::ptr_eq(
            &view,
            &builder.markdown("k", source, Some(false))
        ));
        assert!(!Rc::ptr_eq(
            &view,
            &builder.markdown("k", "**partial**", Some(true))
        ));
    }

    #[test]
    fn extension_notices_preserve_goal_turns_and_row_identity() {
        let history = [
            json!({"entryId":"goal-start","role":"custom","content":"Internal instructions",
                "data":{"customType":"goal","display":true,"details":{"iteration":1,"title":"Check layout"}}}),
            json!({"entryId":"reply","role":"assistant","content":"Checking the layout."}),
            json!({"entryId":"goal-paused","role":"custom","content":"Paused",
                "data":{"customType":"goal","display":true,"details":{"status":"paused"}}}),
        ];
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "fixture",
            &history,
            &[],
            None,
            Default::default(),
            &[],
        );
        let [started, Row::Assistant { .. }, paused] = rows.as_slice() else {
            panic!("expected the start, assistant reply and status update");
        };
        let Row::Notice {
            source,
            phase,
            view,
            ..
        } = started
        else {
            panic!("expected a generic notice for the Goal start");
        };
        assert_eq!(*source, "Goal");
        assert_eq!(*phase, NoticePhase::Started);
        assert_eq!(view.copy_text.trim(), "Check layout");
        assert_eq!(started.key(), "goal/goal-start");
        assert!(started.has_durable_key());
        assert!(started.starts_turn());
        assert_eq!(paused.key(), "goal/goal-paused");
        assert!(!paused.starts_turn());
    }

    fn continuation(iteration: u64) -> Value {
        json!({"entryId":format!("auto-{iteration}"), "role":"custom","content":"Internal rules",
            "data":{"customType":"goal","display":true,"details":{"iteration":iteration,"title":"Check layout"}}})
    }

    #[test]
    fn automatic_goal_notice_collapses_on_completion_and_stays_hidden_in_history() {
        let history = [
            json!({"entryId":"user","role":"user","content":"Check layout"}),
            continuation(2),
        ];
        let mut order = TranscriptOrder::default();
        let mut present = |run: Option<&RunProjection>, previous: &[Row]| {
            present_rows(
                &mut order,
                "session",
                &history,
                &[],
                run,
                Default::default(),
                previous,
            )
        };
        let mut run = RunProjection::new("session");
        run.phase = RunPhase::Preparing;
        let live = present(Some(&run), &[]);
        assert!(matches!(
            live.last(),
            Some(Row::Notice {
                phase: NoticePhase::Continued,
                ..
            })
        ));
        run.phase = RunPhase::Settled(SettlementOutcome::Completed);
        let done = present(Some(&run), &live);
        assert!(matches!(
            done.as_slice(),
            [Row::User { .. }, Row::TurnBoundary { .. }]
        ));
        assert_eq!(done[1].key(), live[1].key());
        assert!(done[1].has_durable_key() && done[1].starts_turn());
        assert_eq!(done[1].spacing_before(done.first(), false), 0.);
        run.phase = RunPhase::Ready;
        for rows in [present(None, &[]), present(Some(&run), &[])] {
            assert!(matches!(rows.last(), Some(Row::TurnBoundary { .. })));
        }
        run.phase = RunPhase::Settled(SettlementOutcome::Interrupted);
        let stopped = present(Some(&run), &live);
        assert!(
            matches!(stopped.as_slice(), [Row::User { .. }, Row::TurnBoundary { .. }, Row::Stopped { key }] if key == "stopped/goal/auto-2")
        );
        run.phase = RunPhase::Settled(SettlementOutcome::Failed);
        assert!(matches!(
            present(Some(&run), &live).as_slice(),
            [
                Row::User { .. },
                Row::TurnBoundary { .. },
                Row::Failure { .. }
            ]
        ));
    }

    #[test]
    fn only_the_current_automatic_goal_turn_can_show_a_notice() {
        let mut history = vec![
            continuation(2),
            json!({"entryId":"reply","role":"assistant","content":"Checked."}),
            continuation(3),
        ];
        let mut run = RunProjection::new("session");
        run.phase = RunPhase::Tool;
        let present = |history: &[Value]| {
            present_rows(
                &mut TranscriptOrder::default(),
                "session",
                history,
                &[],
                Some(&run),
                Default::default(),
                &[],
            )
        };
        assert!(matches!(
            present(&history).as_slice(),
            [
                Row::TurnBoundary { .. },
                Row::Assistant { .. },
                Row::Notice {
                    phase: NoticePhase::Continued,
                    ..
                }
            ]
        ));
        history.push(json!({"entryId":"done","role":"custom","content":"Goal complete",
            "data":{"customType":"goal","display":true,"details":{"status":"complete","iteration":3}}}));
        assert!(matches!(
            present(&history).as_slice(),
            [
                ..,
                Row::TurnBoundary { .. },
                Row::Notice {
                    phase: NoticePhase::Status,
                    ..
                }
            ]
        ));
        history.pop();
        history.push(json!({"entryId":"user","role":"user","content":"Next request"}));
        assert!(matches!(
            present(&history).as_slice(),
            [.., Row::TurnBoundary { .. }, Row::User { .. }]
        ));
    }

    #[test]
    fn stop_message_appears_at_settlement_and_stays_with_its_turn() {
        let mut order = TranscriptOrder::default();
        let mut run = RunProjection::new("session");
        let mut history = vec![
            json!({"entryId":"first","role":"user","content":"First message"}),
            json!({"entryId":"partial","role":"assistant","content":"Partial reply"}),
        ];
        run.phase = RunPhase::Cancelling;
        let rows = present_rows(
            &mut order,
            "session",
            &history,
            &[],
            Some(&run),
            Default::default(),
            &[],
        );
        assert_eq!(rows.len(), 2);
        run.phase = RunPhase::Settled(SettlementOutcome::Interrupted);
        let stopped = present_rows(
            &mut order,
            "session",
            &history,
            &[],
            Some(&run),
            Default::default(),
            &rows,
        );
        assert!(matches!(
            stopped.as_slice(),
            [Row::User { .. }, Row::Assistant { .. }, Row::Stopped { .. }]
        ));
        let refreshed = present_rows(
            &mut order,
            "session",
            &history,
            &[],
            Some(&run),
            Default::default(),
            &stopped,
        );
        assert_eq!(refreshed.len(), 3);
        history.push(json!({"entryId":"second","role":"user","content":"Next message"}));
        run.phase = RunPhase::Text;
        let next = present_rows(
            &mut order,
            "session",
            &history,
            &[],
            Some(&run),
            Default::default(),
            &refreshed,
        );
        assert!(matches!(
            next.as_slice(),
            [
                Row::User { .. },
                Row::Assistant { .. },
                Row::Stopped { .. },
                Row::User { .. }
            ]
        ));
    }

    #[test]
    fn only_one_active_call_can_own_the_collapsed_groups_percentage() {
        let blocks = [
            ("done", "read", work_core::ToolStatus::Completed),
            (
                "first",
                "functions.delegate_task",
                work_core::ToolStatus::Running,
            ),
            ("second", "bash", work_core::ToolStatus::Running),
        ]
        .map(|(id, name, status)| work_core::MessageBlock::ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: "{}".into(),
            output: String::new(),
            status,
        });
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "sample",
            &[],
            &blocks,
            None,
            Default::default(),
            &[],
        );
        let [Row::Activity { items, .. }] = rows.as_slice() else {
            panic!("expected a single tool group")
        };
        let tools: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                ActivityItem::Tool { block, .. } => Some(block),
                _ => None,
            })
            .collect();
        assert!(sole_running_tool(&tools[..1]).is_none());
        assert_eq!(sole_running_tool(&tools[..2]).unwrap().id, "first");
        assert!(sole_running_tool(&tools).is_none());
    }

    #[test]
    fn sent_user_message_keeps_source_and_reuses_its_markdown_view() {
        let source =
            "First line\nSecond **bold** line\n\n- [Reference](https://example.test/)\n- `code`";
        let history = [json!({"entryId":"person","role":"user","content":source})];
        let mut order = TranscriptOrder::default();
        let present = |order: &mut TranscriptOrder, previous: &[Row]| {
            present_rows(
                order,
                "fixture",
                &history,
                &[],
                None,
                Default::default(),
                previous,
            )
        };
        let rows = present(&mut order, &[]);
        let refreshed = present(&mut order, &rows);
        let ([Row::User { text, view, .. }], [Row::User { view: next, .. }]) =
            (rows.as_slice(), refreshed.as_slice())
        else {
            panic!("expected a user message");
        };
        {
            let rendered = view.body(text);
            let [
                markdown::Node::Element {
                    tag: markdown::Element::P,
                    children,
                    ..
                },
                markdown::Node::Element {
                    tag: markdown::Element::Ul,
                    ..
                },
            ] = rendered.nodes.as_slice()
            else {
                panic!("expected a paragraph and list");
            };
            assert!(
                children
                    .iter()
                    .any(|node| matches!(node, markdown::Node::Text { text } if text == "\n"))
            );
            assert!(children.iter().any(|node| matches!(
                node,
                markdown::Node::Element {
                    tag: markdown::Element::Strong,
                    ..
                }
            )));
        }
        assert_eq!(text, source);
        assert!(Rc::ptr_eq(view, next));
        let copy = view.copy_text.clone();
        let before = serde_json::to_value(&view.body(text).nodes).unwrap();
        rows[0].release_markdown();
        assert!(view.body.borrow().is_none());
        assert_eq!(view.copy_text, copy);
        assert_eq!(
            serde_json::to_value(&next.body(text).nodes).unwrap(),
            before
        );
    }

    #[test]
    fn reasoning_stays_before_reply_and_tools_during_live_history_reconciliation() {
        let mut order = TranscriptOrder::default();
        let blocks = [
            MessageBlock::Thinking {
                id: "work-thinking-0".into(),
                text: "plan".into(),
            },
            MessageBlock::Text {
                id: "work-text-1".into(),
                text: "I'll check the startup path.".into(),
            },
            MessageBlock::ToolCall {
                id: "read".into(),
                name: "read".into(),
                arguments: "{}".into(),
                output: String::new(),
                status: work_core::ToolStatus::Running,
            },
        ];
        let before_tool = present_rows(
            &mut order,
            "fixture",
            &[],
            &blocks[..2],
            None,
            Default::default(),
            &[],
        );
        let live = present_rows(
            &mut order,
            "fixture",
            &[],
            &blocks,
            None,
            Default::default(),
            &before_tool,
        );
        let history = [
            json!({"entryId":"work","role":"assistant","content":[
                {"type":"thinking","thinking":"plan"},
                {"type":"text","text":"I'll check the startup path."},
                {"type":"toolCall","id":"read","name":"read","arguments":{}}
            ]}),
            json!({"entryId":"final","role":"assistant","content":[
                {"type":"thinking","thinking":"summarizing"},
                {"type":"text","text":"The service holds the lock."}
            ]}),
        ];
        let saved = present_rows(
            &mut order,
            "fixture",
            &history,
            &blocks,
            None,
            Default::default(),
            &live,
        );
        assert_eq!(saved.len(), 4);
        for rows in [&before_tool[..], &live[..2], &saved[..2]] {
            assert!(matches!(rows, [reasoning, Row::Assistant { source, .. }]
                if reasoning.is_reasoning_only() && source == "I'll check the startup path."));
        }
        assert!(live[2].has_tools());
        let [
            _,
            _,
            Row::Activity { items, .. },
            Row::Assistant {
                reply: Some(reply), ..
            },
        ] = saved.as_slice()
        else {
            panic!("expected tools, then the final answer");
        };
        assert!(
            matches!(items.as_slice(), [ActivityItem::Tool { .. }, ActivityItem::Note { text, .. }] if text == "summarizing")
        );
        assert_eq!(reply.entry_id.as_deref(), Some("final"));
    }

    #[test]
    fn live_skill_reads_have_a_name_before_a_result_exists() {
        let block = MessageBlock::ToolCall {
            id: "read-skill".into(),
            name: "functions.view_file".into(),
            arguments: json!({"file": r"C:\skills\router\SKILL.md"}).to_string(),
            output: String::new(),
            status: work_core::ToolStatus::Running,
        };
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "live",
            &[],
            &[block],
            None,
            PendingRequests::default(),
            &[],
        );
        let [Row::Activity { items, .. }] = rows.as_slice() else {
            panic!("missing live activity")
        };
        assert!(
            matches!(items.as_slice(), [ActivityItem::Tool { block, .. }] if block.skill_name.as_deref() == Some("router") && block.status == "running")
        );
    }

    #[test]
    fn skill_commands_and_read_cards_are_compact_in_the_desktop_timeline() {
        let expanded = "<skill name=\"router\" location=\"/home/router/SKILL.md\">\nReferences are relative to /home/router.\n\n# Master Skills Router\n</skill>\n\ncheck this";
        let history = [
            json!({"entryId":"prompt","role":"user","content":expanded}),
            json!({"entryId":"reply","role":"assistant","content":[
                {"type":"toolCall","id":"a","name":"read","arguments":{"path":"a.md"}},
                {"type":"toolCall","id":"b","name":"functions.read","arguments":{"path":"/home/router/SKILL.md"}},
                {"type":"toolCall","id":"c","name":"bash","arguments":{}}
            ]}),
            json!({"role":"toolResult","toolCallId":"b","isError":false,"content":"# Master Skills Router"}),
        ];
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "fixture",
            &history,
            &[],
            None,
            PendingRequests::default(),
            &[],
        );
        let [Row::User { text, view, .. }, Row::Activity { items, .. }] = rows.as_slice() else {
            panic!("missing skill invocation or activity");
        };
        assert_eq!(text, "/skill:router check this");
        assert_eq!(view.copy_text, *text);
        let sections: Vec<_> = activity_sections(items).collect();
        assert!(matches!(sections.as_slice(), [
            [ActivityItem::Tool { block: before, .. }],
            [ActivityItem::Tool { block: skill, .. }],
            [ActivityItem::Tool { block: after, .. }],
        ] if before.id == "a" && skill.skill_name.as_deref() == Some("router") && skill.status == "completed" && after.id == "c"));
    }

    #[test]
    fn reasoning_splits_tool_groups_in_transcript_order() {
        let history = [json!({"entryId":"reply","role":"assistant","content":[
            {"type":"thinking","thinking":"before tools"},
            {"type":"toolCall","id":"read","name":"read","arguments":{}},
            {"type":"toolCall","id":"list","name":"ls","arguments":{}},
            {"type":"thinking","thinking":"between tools"},
            {"type":"toolCall","id":"search","name":"search","arguments":{}},
            {"type":"text","text":"final answer"}
        ]})];
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "fixture",
            &history,
            &[],
            None,
            PendingRequests::default(),
            &[],
        );
        let [Row::Activity { items, .. }, Row::Assistant { .. }] = rows.as_slice() else {
            panic!("expected activity followed by the reply");
        };
        let sections: Vec<_> = activity_sections(items).collect();
        assert!(matches!(sections.as_slice(), [
            [ActivityItem::Note { text: first, .. }],
            [ActivityItem::Tool { block: read, .. }, ActivityItem::Tool { block: list, .. }],
            [ActivityItem::Note { text: second, .. }],
            [ActivityItem::Tool { block: search, .. }],
        ] if first == "before tools" && read.id == "read" && list.id == "list" && second == "between tools" && search.id == "search"));
    }
}
