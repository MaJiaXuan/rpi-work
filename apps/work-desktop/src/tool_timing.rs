use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{Context, Div, Task};
use serde_json::Value;
use work_core::{ConnectionState, MessageBlock, RunPhase, ToolStatus};
use work_viewmodel::conversation::transcript_view::{ActivityItem, ToolView};

use super::{Shell, session_context};
use crate::data::{SessionFrame, ThinkingBoundary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolTiming {
    Running(Option<Instant>),
    Finished(Duration),
}

impl ToolTiming {
    pub(super) fn duration(self, now: Instant) -> Option<Duration> {
        match self {
            Self::Running(start) => Some(now.saturating_duration_since(start?)),
            Self::Finished(elapsed) => Some(elapsed),
        }
    }
}

pub(super) fn format_elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0 => format!("0.{} s", duration.subsec_millis() / 100),
        1..60 => format!("{seconds} s"),
        _ => format!("{}:{:02}", seconds / 60, seconds % 60),
    }
}

#[derive(Default)]
struct Timeline {
    running: HashMap<String, Option<Instant>>,
    finished: HashMap<String, (Instant, Instant)>,
}

impl Timeline {
    fn start(&mut self, id: &str, now: Instant) {
        if !self.finished.contains_key(id) {
            self.running
                .entry(id.to_owned())
                .or_default()
                .get_or_insert(now);
        }
    }

    fn finish(&mut self, id: &str, end: Instant) {
        if let Some(start) = self.running.remove(id).flatten() {
            self.finished.insert(id.to_owned(), (start, end));
        }
    }

    fn finish_all(&mut self, end: Instant) {
        self.finished.extend(
            self.running
                .drain()
                .filter_map(|(id, start)| Some((id, (start?, end)))),
        );
    }

    fn interval(&self, id: &str, running_until: Option<Instant>) -> Option<(Instant, Instant)> {
        match self.running.get(id) {
            Some(start) => Some(((*start)?, running_until?)),
            None => self.finished.get(id).copied(),
        }
    }
}

#[derive(Default)]
pub(super) struct ToolTimings {
    tools: Timeline,
    thinking: Timeline,
    wakeup: Option<(Instant, Task<()>)>,
    last_tick: Option<Instant>,
}

impl ToolTimings {
    pub(super) fn observe(&mut self, frame: &SessionFrame) {
        let run = &frame.projection;
        if run.connection != ConnectionState::Online
            || matches!(run.phase, RunPhase::Ready | RunPhase::Settled(_))
        {
            self.tools.running.clear();
            self.thinking.running.clear();
            self.wakeup = None;
            self.last_tick = None;
            return;
        }
        match &frame.thinking_boundary {
            Some(ThinkingBoundary::Started(key)) => self.thinking.start(key, frame.observed_at),
            Some(ThinkingBoundary::Finished(key)) => self.thinking.finish(key, frame.observed_at),
            Some(ThinkingBoundary::MessageFinished) => self.thinking.finish_all(frame.observed_at),
            None => (),
        }
        match (frame.event.as_str(), &frame.tool_call_id) {
            ("" | "connection_online", _) => {
                for block in &run.blocks {
                    if let MessageBlock::ToolCall {
                        id,
                        status: ToolStatus::Running,
                        ..
                    } = block
                        && !self.tools.finished.contains_key(id)
                    {
                        self.tools.running.entry(id.clone()).or_insert(None);
                    }
                }
            }
            ("tool_execution_start", Some(id)) => {
                self.thinking.finish_all(frame.observed_at);
                self.tools.start(id, frame.observed_at);
            }
            ("tool_execution_end", Some(id)) => self.tools.finish(id, frame.observed_at),
            _ => {}
        }
        if self.tools.running.is_empty() && self.thinking.running.is_empty() {
            self.wakeup = None;
            self.last_tick = None;
        }
    }

    pub(super) fn get(&self, id: &str) -> Option<ToolTiming> {
        self.tools
            .running
            .get(id)
            .copied()
            .map(ToolTiming::Running)
            .or_else(|| {
                let (start, end) = self.tools.finished.get(id)?;
                Some(ToolTiming::Finished(end.saturating_duration_since(*start)))
            })
    }

    #[cfg(test)]
    fn group_duration(
        &self,
        items: &[ActivityItem],
        history: &[Value],
        live: bool,
        now: Instant,
    ) -> Option<Duration> {
        self.group_timing(items, history, live, now)?.duration(now)
    }

    pub(super) fn group_timing(
        &self,
        items: &[ActivityItem],
        history: &[Value],
        live: bool,
        now: Instant,
    ) -> Option<ToolTiming> {
        let running_until = live.then_some(now);
        let mut running = false;
        let intervals = items.iter().map(|item| {
            let (timeline, id) = match item {
                ActivityItem::Tool { block, .. } => (&self.tools, &block.id),
                ActivityItem::Note { key, .. } => (&self.thinking, key),
            };
            running |= timeline.running.contains_key(id);
            timeline.interval(id, running_until)
        });
        if let Some((start, end)) = group_span(intervals) {
            return if running {
                Some(ToolTiming::Running(Some(start)))
            } else {
                end.checked_duration_since(start).map(ToolTiming::Finished)
            };
        }
        if let [ActivityItem::Tool { block, .. }] = items {
            return recorded_tool_duration(block, history)
                .map(|(_, duration)| ToolTiming::Finished(duration));
        }
        let (start, end) = group_span(items.iter().map(|item| {
            let ActivityItem::Tool { block, .. } = item else {
                return None;
            };
            let (result, duration) = recorded_tool_duration(block, history)?;
            let end = Duration::from_millis(result["timestamp"].as_u64()?);
            Some((end.checked_sub(duration)?, end))
        }))?;
        end.checked_sub(start).map(ToolTiming::Finished)
    }

    #[cfg(test)]
    fn any_running(&self) -> bool {
        !self.tools.running.is_empty()
    }

    pub(super) fn is_thinking(&self, key: &str) -> bool {
        self.thinking.running.contains_key(key)
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn tick_pending(&self) -> bool {
        self.wakeup.is_some()
    }

    fn schedule_tick(&mut self, due: Instant, cx: &Context<Shell>) {
        // Coalesce parallel labels and preserve the four-tick-per-second cap.
        let due = self
            .last_tick
            .map_or(due, |last| due.max(last + Duration::from_millis(250)));
        if self
            .wakeup
            .as_ref()
            .is_some_and(|(pending, _)| *pending <= due)
        {
            return;
        }
        let timer = cx
            .background_executor()
            .timer(due.saturating_duration_since(Instant::now()));
        let task = cx.spawn(async move |shell, cx| {
            timer.await;
            let _ = shell.update(cx, |shell, cx| {
                let timings = &mut shell.runtime.tool_timings;
                timings.wakeup = None;
                timings.last_tick = Some(Instant::now());
                shell.repaint_transcript(cx);
            });
        });
        self.wakeup = Some((due, task));
    }
}

impl Shell {
    pub(super) fn tool_duration_label(
        &self,
        timing: ToolTiming,
        reasoning: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let elapsed = timing.duration(Instant::now())?;
        let text = if reasoning {
            session_context::format_run_duration(elapsed)
        } else {
            format_elapsed(elapsed)
        };
        let label = self.text(
            text,
            self.preferences.activity_size() - 2.0,
            self.palette.muted,
        );
        let ToolTiming::Running(Some(start)) = timing else {
            return Some(label);
        };
        // Rows outside the viewport still participate in layout. Only a label
        // inside the scroll clip should rearm the one-shot transcript timer.
        let due = start + next_label_boundary(elapsed, reasoning);
        let owner = cx.weak_entity();
        Some(label.on_children_prepainted(move |bounds, window, cx| {
            let clip = window.content_mask().bounds;
            if crate::background::can_animate(window)
                && !clip.is_empty()
                && bounds.iter().any(|child| child.intersects(&clip))
            {
                let _ = owner.update(cx, |shell, cx| {
                    shell.runtime.tool_timings.schedule_tick(due, cx);
                });
            }
        }))
    }
}

fn next_label_boundary(elapsed: Duration, reasoning: bool) -> Duration {
    let seconds = elapsed.as_secs();
    // Preserve the previous quarter-second cadence while showing fractions.
    let step = if seconds == 0 || (reasoning && seconds < 60) {
        250
    } else {
        1000
    };
    Duration::from_secs(seconds)
        + Duration::from_millis(((elapsed.subsec_millis() / step + 1) * step).into())
}

fn recorded_tool_duration<'a>(
    tool: &ToolView,
    history: &'a [Value],
) -> Option<(&'a Value, Duration)> {
    let result = history.get(tool.result_message?)?;
    let timing = &result["webTiming"];
    (timing["running"].as_bool() == Some(false)).then_some(())?;
    Some((result, Duration::from_millis(timing["elapsedMs"].as_u64()?)))
}

fn group_span<T: Ord>(mut intervals: impl Iterator<Item = Option<(T, T)>>) -> Option<(T, T)> {
    let (mut first, mut last) = intervals.next()??;
    for interval in intervals {
        let (start, end) = interval?;
        first = first.min(start);
        last = last.max(end);
    }
    Some((first, last))
}

#[cfg(test)]
mod tests {
    use super::*;
    use work_core::{RunProjection, SettlementOutcome};

    #[test]
    fn label_wakeups_align_to_the_start_of_each_activity() {
        for (elapsed, tool, reasoning) in [
            (99, 250, 250),
            (250, 500, 500),
            (999, 1_000, 1_000),
            (1_234, 2_000, 1_250),
            (59_999, 60_000, 60_000),
            (60_000, 61_000, 61_000),
        ] {
            let now = Duration::from_millis(elapsed);
            assert_eq!(next_label_boundary(now, false), Duration::from_millis(tool));
            assert_eq!(
                next_label_boundary(now, true),
                Duration::from_millis(reasoning)
            );
        }
    }

    #[test]
    fn elapsed_label_shows_tenths_below_one_second_and_whole_seconds_afterward() {
        for (millis, expected) in [
            (0, "0.0 s"),
            (99, "0.0 s"),
            (100, "0.1 s"),
            (999, "0.9 s"),
            (1_000, "1 s"),
            (1_999, "1 s"),
            (59_999, "59 s"),
            (60_000, "1:00"),
            (61_999, "1:01"),
        ] {
            assert_eq!(format_elapsed(Duration::from_millis(millis)), expected);
        }
    }

    fn frame(now: Instant) -> SessionFrame {
        let mut projection = RunProjection::new("session");
        projection.phase = RunPhase::Tool;
        SessionFrame {
            session_id: "session".into(),
            history: Default::default(),
            message_page: Default::default(),
            settlement: None,
            projection,
            access: None,
            dialogs: vec![],
            pending_resume: false,
            event: String::new(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            observed_at: now,
        }
    }

    fn observe(
        timing: &mut ToolTimings,
        frame: &mut SessionFrame,
        event: &str,
        id: &str,
        at: Instant,
    ) {
        frame.event = event.into();
        frame.tool_call_id = Some(id.into());
        frame.observed_at = at;
        timing.observe(frame);
    }

    fn activity_groups(history: &[Value], blocks: &[MessageBlock]) -> Vec<Vec<ActivityItem>> {
        use work_viewmodel::{
            conversation::transcript_view::{self, Part},
            transcript::TranscriptOrder,
        };

        let rows = TranscriptOrder::default().update("fixture", history, blocks);
        let view = transcript_view::present(&rows, history, blocks, None, None, Default::default());
        view.parts
            .into_iter()
            .filter_map(|part| match part {
                Part::Activity { items, .. } => Some(items),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn collapsed_tool_groups_measure_their_own_span_and_freeze_on_finish() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut timings = ToolTimings::default();
        let mut frame = frame(start);
        let tool = |id: &str| MessageBlock::ToolCall {
            id: id.into(),
            name: "read".into(),
            arguments: "{}".into(),
            output: String::new(),
            status: ToolStatus::Running,
        };
        let blocks = [
            tool("a"),
            tool("b"),
            MessageBlock::Text {
                id: "reply-text-0".into(),
                text: "First tools finished.".into(),
            },
            tool("c"),
        ];
        let Ok([first, second]) = <[Vec<ActivityItem>; 2]>::try_from(activity_groups(&[], &blocks))
        else {
            panic!("expected two activity groups");
        };
        observe(&mut timings, &mut frame, "tool_execution_start", "a", at(2));
        observe(&mut timings, &mut frame, "tool_execution_start", "b", at(3));
        observe(&mut timings, &mut frame, "tool_execution_end", "a", at(5));
        assert_eq!(
            timings.group_duration(&first, &[], true, at(6)),
            Some(Duration::from_secs(4))
        );
        observe(&mut timings, &mut frame, "tool_execution_end", "b", at(7));
        observe(
            &mut timings,
            &mut frame,
            "tool_execution_start",
            "c",
            at(10),
        );
        assert_eq!(
            timings.group_duration(&first, &[], true, at(12)),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            timings.group_duration(&second, &[], true, at(12)),
            Some(Duration::from_secs(2))
        );
        observe(&mut timings, &mut frame, "tool_execution_end", "c", at(13));
        frame.event = "agent_settled".into();
        frame.projection.phase = RunPhase::Settled(SettlementOutcome::Completed);
        timings.observe(&frame);
        assert_eq!(
            timings.group_duration(&first, &[], true, at(20)),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            timings.group_duration(&second, &[], true, at(20)),
            Some(Duration::from_secs(3))
        );
    }

    #[test]
    fn recorded_tool_groups_require_timing_for_every_tool() {
        use serde_json::json;

        let mut history = [
            json!({"role":"assistant","entryId":"reply","content":[
                {"type":"toolCall","id":"a","name":"read","arguments":{}},
                {"type":"toolCall","id":"b","name":"read","arguments":{}}
            ]}),
            json!({"role":"toolResult","toolCallId":"a","timestamp":5000,"content":[],"isError":false,"webTiming":{"running":false,"elapsedMs":3000}}),
            json!({"role":"toolResult","toolCallId":"b","timestamp":7000,"content":[],"isError":false,"webTiming":{"running":false,"elapsedMs":4000}}),
        ];
        let timings = ToolTimings::default();
        let Ok([items]) = <[Vec<ActivityItem>; 1]>::try_from(activity_groups(&history, &[])) else {
            panic!("expected one activity group");
        };
        assert_eq!(
            timings.group_duration(&items, &history, false, Instant::now()),
            Some(Duration::from_secs(5))
        );
        history[2]["webTiming"] = Value::Null;
        assert_eq!(
            timings.group_duration(&items, &history, false, Instant::now()),
            None
        );
    }

    #[test]
    fn reasoning_uses_its_own_stream_boundaries() {
        let start = Instant::now();
        let mut frame = frame(start);
        frame.projection.phase = RunPhase::Text;
        let mut timings = ToolTimings::default();
        let entry = "reply";
        let blocks = [MessageBlock::Thinking {
            id: format!("{entry}-thinking-0"),
            text: "fixture".into(),
        }];
        let Ok([items]) = <[Vec<ActivityItem>; 1]>::try_from(activity_groups(&[], &blocks)) else {
            panic!("expected one reasoning group");
        };
        let boundary = |event| {
            ThinkingBoundary::from_event(
                "message_update",
                &serde_json::json!({
                    "messageId": entry, "assistantMessageEvent": { "type": event, "contentIndex": 0 }
                }),
            )
        };
        frame.thinking_boundary = boundary("thinking_start");
        timings.observe(&frame);
        assert_eq!(
            timings.group_duration(&items, &[], true, start + Duration::from_secs(1)),
            Some(Duration::from_secs(1))
        );
        frame.observed_at += Duration::from_secs(2);
        frame.thinking_boundary = boundary("thinking_end");
        timings.observe(&frame);
        let now = start + Duration::from_secs(12);
        assert_eq!(
            timings.group_duration(&items, &[], true, now),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            timings.group_duration(&items, &[], false, now),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            ToolTimings::default().group_duration(&items, &[], false, now),
            None
        );
    }

    #[test]
    fn message_end_or_tool_start_freezes_reasoning_without_a_thinking_end() {
        use serde_json::json;

        let start = Instant::now();
        let end = start + Duration::from_secs(2);
        let now = end + Duration::from_secs(5);
        let key = concat!("fixture", "-thinking-0");
        let blocks = [MessageBlock::Thinking {
            id: key.into(),
            text: "fixture".into(),
        }];
        let groups = activity_groups(&[], &blocks);
        for event in ["message_end", "tool_execution_start"] {
            let mut timings = ToolTimings::default();
            let mut frame = frame(start);
            frame.thinking_boundary = Some(ThinkingBoundary::Started(key.into()));
            timings.observe(&frame);
            assert!(timings.is_thinking(key));

            frame.thinking_boundary =
                ThinkingBoundary::from_event(event, &json!({"message": {"kind": "assistant"}}));
            observe(&mut timings, &mut frame, event, "command", end);
            assert!(!timings.is_thinking(key));
            assert_eq!(
                timings.group_duration(&groups[0], &[], true, now),
                Some(Duration::from_secs(2))
            );
            if event == "tool_execution_start" {
                assert_eq!(timings.get("command"), Some(ToolTiming::Running(Some(end))));
            }

            frame.observed_at = now;
            frame.event = "message_update".into();
            frame.thinking_boundary = Some(ThinkingBoundary::Started("next-thinking-0".into()));
            timings.observe(&frame);
            assert!(timings.is_thinking("next-thinking-0"));
        }
    }

    #[test]
    fn parallel_tools_keep_their_own_start_and_end() {
        let start = Instant::now();
        let mut frame = frame(start);
        let mut timings = ToolTimings::default();
        let before = start + Duration::from_secs(1);
        let end = start + Duration::from_millis(1500);
        observe(&mut timings, &mut frame, "tool_execution_start", "a", start);
        observe(
            &mut timings,
            &mut frame,
            "tool_execution_start",
            "a",
            before,
        );
        observe(
            &mut timings,
            &mut frame,
            "tool_execution_start",
            "b",
            before,
        );
        observe(
            &mut timings,
            &mut frame,
            "tool_execution_end",
            "orphan",
            end,
        );
        observe(&mut timings, &mut frame, "tool_execution_end", "b", end);
        assert_eq!(timings.get("a"), Some(ToolTiming::Running(Some(start))));
        assert_eq!(
            timings.get("a").and_then(|timing| timing.duration(before)),
            Some(Duration::from_secs(1))
        );
        assert_eq!(timings.get("orphan"), None);
        assert_eq!(
            timings.get("b"),
            Some(ToolTiming::Finished(Duration::from_millis(500)))
        );
        observe(&mut timings, &mut frame, "tool_execution_end", "a", end);
        observe(
            &mut timings,
            &mut frame,
            "tool_execution_end",
            "a",
            end + Duration::from_secs(1),
        );
        assert_eq!(
            timings.get("a"),
            Some(ToolTiming::Finished(Duration::from_millis(1500)))
        );
        assert!(!timings.any_running());
    }

    #[test]
    fn reconnect_and_settlement_do_not_invent_missing_tool_endpoints() {
        let start = Instant::now();
        let mut frame = frame(start);
        let mut timings = ToolTimings::default();
        observe(
            &mut timings,
            &mut frame,
            "tool_execution_start",
            "running",
            start,
        );
        frame.projection.connection = ConnectionState::Reconnecting;
        timings.observe(&frame);
        assert!(!timings.any_running());
        assert_eq!(timings.get("running"), None);

        frame.projection.connection = ConnectionState::Online;
        frame.event = "connection_online".into();
        frame.projection.blocks.push(MessageBlock::ToolCall {
            id: "running".into(),
            name: "read".into(),
            arguments: String::new(),
            output: String::new(),
            status: ToolStatus::Running,
        });
        timings.observe(&frame);
        assert_eq!(timings.get("running"), Some(ToolTiming::Running(None)));
        observe(
            &mut timings,
            &mut frame,
            "tool_execution_start",
            "second",
            start,
        );
        frame.projection.phase = RunPhase::Settled(SettlementOutcome::Interrupted);
        timings.observe(&frame);
        assert_eq!(timings.get("second"), None);
        assert!(!timings.any_running());
    }
}
