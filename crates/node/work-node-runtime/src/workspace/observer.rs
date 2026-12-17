//! Recover the in-flight part of a transcript from the owner's retained events.
use std::collections::HashMap;

use rpi_extcore::host::BufferedEvent;
use work_core::api::events::main_compaction_progress;
use work_node_api::api::SnapshotEvent;

// Remote readers start their subscription after lastSeq. Preserve the latest
// cumulative assistant frame at that boundary even when get_messages only
// returns committed entries. Never replay an isolated delta as a whole reply.
pub(super) fn remote_events(history: Vec<BufferedEvent>, through: u64) -> Vec<SnapshotEvent> {
    retained_events(history, through, false)
        .into_iter()
        .filter(|frame| {
            let event = &frame.event;
            is_compaction_progress(event)
                || (event["type"] == "message_update"
                    && event["message"]["role"] == "assistant"
                    && event["message"]["content"].is_array())
        })
        .collect()
}

fn is_run_boundary(event: &serde_json::Value) -> bool {
    matches!(
        event["type"].as_str(),
        Some("agent_start" | "agent_settled" | "host_closed")
    )
}

fn is_compaction_progress(event: &serde_json::Value) -> bool {
    event["type"] == "compaction_progress" && main_compaction_progress(event).is_some()
}

#[derive(Default)]
struct ActiveTool {
    start: Option<BufferedEvent>,
    update: Option<BufferedEvent>,
}

pub(super) fn live_events(history: Vec<BufferedEvent>, through: u64) -> Vec<SnapshotEvent> {
    retained_events(history, through, true)
}

fn retained_events(
    history: Vec<BufferedEvent>,
    through: u64,
    include_tools: bool,
) -> Vec<SnapshotEvent> {
    let mut assistant = None;
    let mut assistant_finished = false;
    let mut compaction = None;
    let mut tools = HashMap::new();
    for event in history
        .into_iter()
        .rev()
        .filter(|event| event.seq <= through)
    {
        if is_run_boundary(&event.value) {
            break;
        }
        let kind = event.value["type"].as_str();
        let assistant_message =
            matches!(event.value["message"]["role"].as_str(), Some("assistant"));
        match kind {
            Some("compaction_progress")
                if compaction.is_none() && is_compaction_progress(&event.value) =>
            {
                compaction = Some(event);
            }
            Some("message_end") if assistant_message => assistant_finished = true,
            Some("message_start" | "message_update")
                if assistant_message && !assistant_finished =>
            {
                if assistant.is_none() {
                    assistant = Some(event);
                }
            }
            Some("tool_execution_start" | "tool_execution_update" | "tool_execution_end")
                if include_tools =>
            {
                if let Some(id) = event.value["toolCallId"].as_str() {
                    let active = tools.entry(id.to_owned()).or_insert_with(|| {
                        (kind != Some("tool_execution_end")).then(ActiveTool::default)
                    });
                    if let Some(active) = active.as_mut().filter(|tool| tool.start.is_none()) {
                        match kind {
                            Some("tool_execution_start") => active.start = Some(event),
                            Some("tool_execution_update") if active.update.is_none() => {
                                active.update = Some(event);
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // Clients need the declaration before replaying a partial result. The
    // latest update alone has no arguments and cannot create a tool row.
    let mut live: Vec<_> = assistant
        .into_iter()
        .chain(compaction)
        .chain(
            tools
                .into_values()
                .flatten()
                .flat_map(|tool| tool.start.into_iter().chain(tool.update)),
        )
        .collect();
    live.sort_unstable_by_key(|event| event.seq);
    live.into_iter()
        .map(|event| SnapshotEvent {
            seq: event.seq,
            event: event.value,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn event(seq: u64, kind: &str, args: Value) -> BufferedEvent {
        let mut value = args;
        value["type"] = json!(kind);
        BufferedEvent { seq, value }
    }

    #[test]
    fn snapshots_restore_latest_main_lane_compaction_boundary() {
        let history = vec![
            event(1, "agent_start", json!({})),
            event(
                2,
                "compaction_progress",
                json!({"lane":"main","active":true}),
            ),
            event(
                3,
                "compaction_progress",
                json!({"lane":"worker","active":false}),
            ),
            event(
                4,
                "compaction_progress",
                json!({"lane":"main","active":false}),
            ),
            event(5, "agent_settled", json!({})),
        ];
        for (through, seq, active) in [(3, 2, true), (4, 4, false)] {
            let events = live_events(history.clone(), through);
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].seq, seq);
            assert_eq!(main_compaction_progress(&events[0].event), Some(active));
            assert_eq!(remote_events(history.clone(), through), events);
        }
        assert_eq!(remote_events(history.clone(), 5), []);
        assert_eq!(live_events(history, 5), []);
    }

    #[test]
    fn remote_snapshot_includes_only_the_current_partial_assistant_and_compaction() {
        let history = vec![
            event(1, "agent_start", json!({})),
            event(2, "compaction_progress", json!({"active":false})),
            event(3, "tool_execution_start", json!({"toolCallId":"other"})),
            event(
                4,
                "message_update",
                json!({"messageId":"a","eventType":"thinking_delta","delta":"A","message":{"role":"assistant","content":[{"type":"thinking","thinking":"A"}]}}),
            ),
            event(
                5,
                "message_update",
                json!({"messageId":"a","eventType":"text_delta","delta":"B","message":{"role":"assistant","content":[{"type":"thinking","thinking":"A"},{"type":"text","text":"AB"}]}}),
            ),
            event(6, "message_end", json!({"message":{"role":"assistant"}})),
            event(7, "agent_settled", json!({})),
        ];
        for through in [4, 5] {
            let frames = remote_events(history.clone(), through);
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0].seq, 2);
            assert_eq!(frames[1].seq, through);
            assert_eq!(frames[1].event["messageId"], "a");
        }
        assert_eq!(remote_events(history.clone(), 6).len(), 1);
        assert_eq!(remote_events(history, 7), []);
    }

    #[test]
    fn recovers_only_active_rows_at_the_snapshot_boundary() {
        let history = vec![
            event(1, "agent_start", json!({})),
            event(
                2,
                "message_update",
                json!({"message":{"role":"assistant","content":"old"}}),
            ),
            event(
                3,
                "message_end",
                json!({"message":{"role":"assistant","content":"old"}}),
            ),
            event(4, "tool_execution_start", json!({"toolCallId":"finished"})),
            event(5, "tool_execution_end", json!({"toolCallId":"finished"})),
            event(6, "tool_execution_start", json!({"toolCallId":"active"})),
            event(7, "message_start", json!({"message":{"role":"assistant"}})),
            event(
                8,
                "message_update",
                json!({"message":{"role":"assistant","content":"current"}}),
            ),
            event(9, "tool_execution_update", json!({"toolCallId":"active"})),
            event(10, "message_end", json!({"message":{"role":"assistant"}})),
            event(11, "agent_settled", json!({})),
        ];
        let live = live_events(history.clone(), 9);
        assert_eq!(
            live.iter().map(|event| event.seq).collect::<Vec<_>>(),
            [6, 8, 9]
        );
        assert_eq!(live_events(history, 11), []);
    }
}
