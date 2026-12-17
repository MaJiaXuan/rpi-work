//! Snapshot-local coverage only; never a live/body-wide deduplication policy.
use super::{
    CLIENT_ANONYMOUS_ID, CLIENT_CANONICAL_ID, Snapshot, canonical_entry_id, entry_id, message_role,
};
use serde_json::Value;
use std::{borrow::Cow, collections::HashSet};

// Keep persisted slots and order. Event-only rows belong to the projection.
// Duplicate IDs must continue to use the first body with the same role.
pub(super) fn restore_bodies(
    originals: &mut Vec<Value>,
    replayed: Option<Vec<Value>>,
) -> Vec<Value> {
    let mut messages = std::mem::take(originals);
    let source = replayed.as_deref().unwrap_or(&messages);
    let mut first = std::collections::HashMap::with_capacity(source.len());
    for (index, item) in source.iter().enumerate() {
        if let Some(id) = entry_id(item) {
            first.entry((id, message_role(item))).or_insert(index);
        }
    }
    let replacements: Vec<_> = messages
        .iter()
        .enumerate()
        .filter_map(|(index, original)| {
            let key = (entry_id(original)?, message_role(original));
            let &owner = first.get(&key)?;
            (replayed.is_some() || owner != index).then_some((index, owner))
        })
        .collect();
    if let Some(mut replayed) = replayed {
        // Move each first owner and copy only repeated references to it.
        let mut moved = vec![None; replayed.len()];
        for (index, owner) in replacements {
            messages[index] = if let Some(previous) = moved[owner] {
                Value::clone(&messages[previous])
            } else {
                moved[owner] = Some(index);
                replayed[owner].take()
            };
        }
    } else {
        for (index, owner) in replacements {
            messages[index] = messages[owner].clone();
        }
    }
    messages
}

// Value equality compares the complete structure (including images, reasoning,
// tool calls and metadata), independently of object key order. Transport timing
// and ID aliases are excluded; authoritative IDs are checked before this fingerprint.
fn same_message_structure(left: &Value, right: &Value) -> bool {
    let (Some(left), Some(right)) = (left.as_object(), right.as_object()) else {
        return left == right;
    };
    let ignored = |key: &str| {
        matches!(
            key,
            "entryId"
                | "messageId"
                | "id"
                | "webTiming"
                | CLIENT_ANONYMOUS_ID
                | CLIENT_CANONICAL_ID
        )
    };
    let mut matched = 0;
    for (key, value) in left {
        if !ignored(key) {
            if right.get(key) != Some(value) {
                return false;
            }
            matched += 1;
        }
    }
    matched == right.keys().filter(|key| !ignored(key)).count()
}

fn covering_message(
    messages: &[Value],
    used: &[bool],
    incoming: &Value,
    canonical_id: Option<&str>,
) -> Option<usize> {
    let incoming_id = canonical_id.or_else(|| entry_id(incoming));
    let eligible = |index: usize, message: &Value| {
        !used[index] && message_role(message) == message_role(incoming)
    };
    if let Some(id) = incoming_id {
        if let Some(index) = messages
            .iter()
            .enumerate()
            .position(|(index, message)| eligible(index, message) && entry_id(message) == Some(id))
        {
            return Some(index);
        }
    }
    let timestamp = incoming
        .get("timestamp")
        .filter(|value| value.as_f64().is_some_and(f64::is_finite))?;
    messages.iter().enumerate().position(|(index, message)| {
        eligible(index, message)
            && !(entry_id(message).is_some() && incoming_id.is_some())
            && message.get("timestamp") == Some(timestamp)
            && same_message_structure(message, incoming)
    })
}

pub(super) fn covered_events(snapshot: &Snapshot, annotated: &[Cow<'_, Value>]) -> Vec<bool> {
    let mut covered = vec![false; snapshot.events.len()];
    let mut used = vec![false; snapshot.messages.len()];
    let mut segment = Vec::new();
    let mut identity = None;
    let mut tool_results = None;
    for (index, item) in snapshot.events.iter().enumerate() {
        let event = &item.event;
        let kind = event["type"].as_str().unwrap_or_default();
        if matches!(
            kind,
            "operation_accepted" | "agent_start" | "agent_end" | "agent_settled"
        ) {
            segment.clear();
            identity = None;
        }
        if matches!(
            kind,
            "tool_execution_start" | "tool_execution_update" | "tool_execution_end"
        ) {
            // A historical call alone is not a result. Only a persisted result
            // with the same call ID can cover execution events for that call.
            covered[index] = event
                .get("toolCallId")
                .and_then(Value::as_str)
                .is_some_and(|call| {
                    tool_results
                        .get_or_insert_with(|| {
                            snapshot
                                .messages
                                .iter()
                                .filter_map(|message| {
                                    if matches!(
                                        message_role(message),
                                        Some("tool" | "toolResult" | "tool_result")
                                    ) && message
                                        .get("content")
                                        .is_some_and(|value| !value.is_null())
                                    {
                                        message.get("toolCallId")?.as_str()
                                    } else {
                                        None
                                    }
                                })
                                .collect::<HashSet<_>>()
                        })
                        .contains(call)
                });
        }
        if !matches!(kind, "message_start" | "message_update" | "message_end") {
            continue;
        }
        // Compact updates have no raw message, but their normalized identity
        // must still join the segment covered by its complete message_end.
        let Some(message) = event
            .get("message")
            .or_else(|| annotated[index].get("message"))
        else {
            continue;
        };
        let role = message_role(&annotated[index]["message"]).unwrap_or("assistant");
        if !matches!(role, "assistant" | "user") {
            continue;
        }
        let key = (
            role.to_owned(),
            entry_id(&annotated[index]["message"]).map(str::to_owned),
        );
        if kind == "message_start" || identity.as_ref() != Some(&key) {
            segment.clear();
        }
        identity = Some(key);
        segment.push(index);
        // Never discard a partial stream on weak resemblance to history.
        // A complete end confirms coverage of this segment, not adjacent turns.
        if kind == "message_end" {
            // The envelope carries the durable entry ID in native RPC;
            // annotate also preserves an ID seen earlier in this segment.
            let canonical_id = canonical_entry_id(&annotated[index]["message"]);
            if let Some(history_index) =
                covering_message(&snapshot.messages, &used, message, canonical_id)
            {
                used[history_index] = true;
                for &segment_index in &segment {
                    // The persisted row may predate the failure metadata.
                    covered[segment_index] = segment_index != index
                        || work_core::api::events::assistant_failure(message).is_none()
                        || work_core::api::events::assistant_failure(
                            &snapshot.messages[history_index],
                        )
                        .is_some();
                }
            }
            segment.clear();
            identity = None;
        }
    }
    covered
}
