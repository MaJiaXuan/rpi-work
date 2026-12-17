//! UI- and transport-independent contracts and state projection for `WorkrPi`.
//!
//! [`api`] defines shared node payloads and a small in-process service boundary.
//! The run projection itself remains independent of wire formats, networking,
//! runtime implementations, and a particular UI.

pub mod api;
pub mod extensions;

use std::collections::{HashMap, HashSet};

/// The lifecycle of one agent run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunPhase {
    Ready,
    Accepted,
    Preparing,
    Text,
    Tool,
    AwaitingInput,
    AwaitingSettlement,
    Cancelling,
    Settled(SettlementOutcome),
}

/// The transport connection is independent from [`RunPhase`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectionState {
    Online,
    Reconnecting,
    Resyncing,
    Offline,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettlementOutcome {
    Completed,
    Failed,
    Interrupted,
    Suspended,
    Compacted,
    Declined,
    Unknown(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ToolStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputMode {
    /// Replace the current partial result with the latest provider snapshot.
    Snapshot,
    /// Append a new log fragment to the existing output.
    Append,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}

pub use work_node_api::{AgentDescriptor, CapabilitySet, TransportIdentity};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MessageBlock {
    PublicSummary {
        id: String,
        text: String,
    },
    Text {
        id: String,
        text: String,
    },
    Failure {
        id: String,
        detail: String,
    },
    /// Model reasoning content. Rendered collapsed and never treated as public prose.
    Thinking {
        id: String,
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: String,
        output: String,
        status: ToolStatus,
    },
}

impl MessageBlock {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::PublicSummary { id, .. }
            | Self::Text { id, .. }
            | Self::Failure { id, .. }
            | Self::Thinking { id, .. }
            | Self::ToolCall { id, .. } => id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EventKind {
    Accepted,
    Preparing {
        summary: String,
    },
    TextDelta {
        block_id: String,
        delta: String,
    },
    TextSnapshot {
        block_id: String,
        text: String,
    },
    ThinkingDelta {
        block_id: String,
        delta: String,
    },
    /// One whole structured message, applied under a single event identity/cursor.
    TextSnapshots {
        message_id: String,
        /// Public text block IDs and replacement text, in content-array order.
        snapshots: Vec<(String, String)>,
        /// Reasoning block IDs and replacement text, in content-array order.
        thinking: Vec<(String, String)>,
        /// Clear absent same-message text slots in place, never shifting block indices.
        /// Empty start/update arrays are non-authoritative; explicit end arrays are not.
        authoritative: bool,
        failure: Option<String>,
    },
    ToolStarted {
        tool_id: String,
        name: String,
        arguments: String,
    },
    ToolOutput {
        tool_id: String,
        content: String,
        mode: OutputMode,
        estimated_progress_percent: Option<u8>,
    },
    ToolFinished {
        reported_progress_percent: Option<u8>,
        tool_id: String,
        result: String,
        error: Option<String>,
    },
    AwaitingInput,
    CompactionProgress {
        active: bool,
    },
    AgentEnd,
    AgentSettled {
        outcome: SettlementOutcome,
        usage: Option<Usage>,
        error: Option<String>,
    },
    CancelRequested,
    ConnectionChanged(ConnectionState),
    /// An event recognized by the transport but not relevant to the run projection.
    Ignored,
    ResyncRequired {
        reason: String,
    },
}

/// A transport-normalized event. `id` is the stable event identity supplied by
/// the client adapter; `seq` is the node/session cursor when available.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    pub id: String,
    pub seq: Option<u64>,
    pub kind: EventKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyResult {
    Applied,
    IgnoredDuplicate,
    IgnoredStale,
    RebuiltForResync,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DelegateProgress {
    Estimated(u8),
    Reported(u8),
}

/// A pure, incrementally updated projection of one run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunProjection {
    pub run_id: String,
    pub generation: u64,
    pub phase: RunPhase,
    pub connection: ConnectionState,
    pub cursor: Option<u64>,
    pub blocks: Vec<MessageBlock>,
    pub usage: Option<Usage>,
    pub settlement_error: Option<String>,
    /// Last observed main-lane progress, if the host reported it.
    pub compaction_active: Option<bool>,
    tool_progress: HashMap<String, DelegateProgress>,
    seen_event_ids: HashSet<String>,
    seen_numeric_event_ids: HashSet<u64>,
}

impl RunProjection {
    pub fn new(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            generation: 0,
            phase: RunPhase::Ready,
            connection: ConnectionState::Online,
            cursor: None,
            blocks: Vec::new(),
            usage: None,
            settlement_error: None,
            compaction_active: None,
            tool_progress: HashMap::new(),
            seen_event_ids: HashSet::new(),
            seen_numeric_event_ids: HashSet::new(),
        }
    }

    /// Copy the observed run state for display without duplicating its replay index.
    /// Continue applying events to the original projection.
    #[must_use]
    pub fn display_snapshot(&self) -> Self {
        Self {
            run_id: self.run_id.clone(),
            generation: self.generation,
            phase: self.phase.clone(),
            connection: self.connection.clone(),
            cursor: self.cursor,
            blocks: self.blocks.clone(),
            usage: self.usage.clone(),
            settlement_error: self.settlement_error.clone(),
            compaction_active: self.compaction_active,
            tool_progress: self.tool_progress.clone(),
            seen_event_ids: HashSet::new(),
            seen_numeric_event_ids: HashSet::new(),
        }
    }

    /// Latest estimate reported for an active call in this run.
    #[must_use]
    pub fn estimated_tool_progress_percent(&self, tool_id: &str) -> Option<u8> {
        match self.delegate_progress(tool_id)? {
            DelegateProgress::Estimated(percent) => Some(percent),
            DelegateProgress::Reported(_) => None,
        }
    }

    #[must_use]
    pub fn delegate_progress(&self, tool_id: &str) -> Option<DelegateProgress> {
        self.tool_progress.get(tool_id).copied()
    }

    /// Apply one normalized event.
    ///
    /// A duplicate event is ignored before touching the projection. A lower or
    /// equal sequence number is also ignored when it has not been seen, which
    /// protects reconnect replay from appending stale data twice. A resync is
    /// the explicit exception: it starts a new local generation and cursor.
    pub fn apply(&mut self, event: Event) -> ApplyResult {
        if matches!(event.kind, EventKind::ResyncRequired { .. }) {
            self.generation = self.generation.saturating_add(1);
            self.phase = RunPhase::Ready;
            self.connection = ConnectionState::Resyncing;
            self.cursor = None;
            self.blocks.clear();
            // Keep the last compaction observation while waiting for the replacement snapshot.
            self.tool_progress.clear();
            self.usage = None;
            self.settlement_error = None;
            self.seen_event_ids.clear();
            self.seen_numeric_event_ids.clear();
            return ApplyResult::RebuiltForResync;
        }

        // Preserve byte-for-byte identity while storing common decimal IDs
        // without a separate heap allocation per event.
        let numeric = match event.id.as_bytes() {
            b"0" => Some(0),
            [b'1'..=b'9', ..] => event.id.parse::<u64>().ok(),
            _ => None,
        };
        let duplicate = match numeric {
            Some(id) => self.seen_numeric_event_ids.contains(&id),
            None => self.seen_event_ids.contains(&event.id),
        };
        if duplicate {
            return ApplyResult::IgnoredDuplicate;
        }
        if let (Some(previous), Some(current)) = (self.cursor, event.seq) {
            if current <= previous {
                return ApplyResult::IgnoredStale;
            }
        }

        if let Some(id) = numeric {
            self.seen_numeric_event_ids.insert(id);
        } else {
            self.seen_event_ids.insert(event.id);
        }
        if let Some(seq) = event.seq {
            self.cursor = Some(seq);
        }
        self.apply_kind(event.kind);
        ApplyResult::Applied
    }

    #[allow(clippy::too_many_lines)] // Keep the exhaustive event transition table together.
    fn apply_kind(&mut self, kind: EventKind) {
        match kind {
            EventKind::Accepted => {
                if self.compaction_active == Some(false)
                    && matches!(self.phase, RunPhase::Settled(_) | RunPhase::Cancelling)
                {
                    self.compaction_active = None;
                }
                self.phase = RunPhase::Accepted;
            }
            EventKind::Preparing { summary } => {
                self.phase = RunPhase::Preparing;
                self.upsert_summary(summary);
            }
            EventKind::TextDelta { block_id, delta } => {
                self.phase = RunPhase::Text;
                match self.find_block_mut(&block_id) {
                    Some(MessageBlock::Text { text, .. }) => text.push_str(&delta),
                    Some(_) => {}
                    None => self.insert_ordered_message_block(MessageBlock::Text {
                        id: block_id,
                        text: delta,
                    }),
                }
            }
            EventKind::TextSnapshot { block_id, text } => {
                self.phase = RunPhase::Text;
                self.upsert_text(block_id, text);
            }
            EventKind::ThinkingDelta { block_id, delta } => {
                self.phase = RunPhase::Text;
                match self.find_block_mut(&block_id) {
                    Some(MessageBlock::Thinking { text, .. }) => text.push_str(&delta),
                    Some(_) => {}
                    None => self.insert_ordered_message_block(MessageBlock::Thinking {
                        id: block_id,
                        text: delta,
                    }),
                }
            }
            EventKind::TextSnapshots {
                message_id,
                snapshots,
                thinking,
                authoritative,
                failure,
            } => {
                self.phase = RunPhase::Text;
                if authoritative {
                    let text_prefix = format!("{message_id}-text-");
                    let thinking_prefix = format!("{message_id}-thinking-");
                    for block in &mut self.blocks {
                        match block {
                            MessageBlock::Text { id, text } => {
                                // Validate the complete suffix so IDs such as m-text-1-child
                                // cannot retire another message's text blocks.
                                if suffix_index(id, &text_prefix).is_some()
                                    && !snapshots.iter().any(|(block_id, _)| block_id == id)
                                {
                                    text.clear();
                                }
                            }
                            MessageBlock::Thinking { id, text }
                                if suffix_index(id, &thinking_prefix).is_some()
                                    && !thinking.iter().any(|(block_id, _)| block_id == id) =>
                            {
                                text.clear();
                            }
                            _ => {}
                        }
                    }
                }
                // Preserve content-array order instead of appending every text
                // slot before every reasoning slot.
                let mut slots: Vec<(String, String, bool)> = snapshots
                    .into_iter()
                    .map(|(block_id, text)| (block_id, text, false))
                    .chain(
                        thinking
                            .into_iter()
                            .map(|(block_id, text)| (block_id, text, true)),
                    )
                    .collect();
                slots.sort_by_key(|(block_id, _, _)| content_index(block_id));
                for (block_id, text, is_thinking) in slots {
                    if is_thinking {
                        self.upsert_thinking(block_id, text);
                    } else {
                        self.upsert_text(block_id, text);
                    }
                }
                if let Some(detail) = failure {
                    let id = format!("{message_id}-failure");
                    if let Some(MessageBlock::Failure {
                        detail: previous, ..
                    }) = self.find_block_mut(&id)
                    {
                        *previous = detail;
                    } else {
                        self.blocks.push(MessageBlock::Failure { id, detail });
                    }
                }
            }
            EventKind::ToolStarted {
                tool_id,
                name,
                arguments,
            } => {
                self.phase = RunPhase::Tool;
                self.tool_progress.remove(&tool_id);
                if let Some(MessageBlock::ToolCall {
                    name: old_name,
                    arguments: old_arguments,
                    status,
                    ..
                }) = self.find_block_mut(&tool_id)
                {
                    if !name.trim().is_empty() {
                        *old_name = name;
                    }
                    *old_arguments = arguments;
                    *status = ToolStatus::Running;
                } else {
                    self.blocks.push(MessageBlock::ToolCall {
                        id: tool_id,
                        name,
                        arguments,
                        output: String::new(),
                        status: ToolStatus::Running,
                    });
                }
            }
            EventKind::ToolOutput {
                tool_id,
                content,
                mode,
                estimated_progress_percent,
            } => {
                self.phase = RunPhase::Tool;
                if let Some(MessageBlock::ToolCall {
                    output,
                    name,
                    status,
                    ..
                }) = self.find_block_mut(&tool_id)
                {
                    let running_delegate = *status == ToolStatus::Running
                        && name.strip_prefix("functions.").unwrap_or(name) == "delegate_task";
                    match mode {
                        OutputMode::Snapshot => *output = content,
                        OutputMode::Append => output.push_str(&content),
                    }
                    if let Some(percent) = estimated_progress_percent
                        .filter(|percent| running_delegate && *percent < 100)
                    {
                        self.tool_progress
                            .insert(tool_id, DelegateProgress::Estimated(percent));
                    }
                }
            }
            EventKind::ToolFinished {
                reported_progress_percent,
                tool_id,
                result,
                error,
            } => {
                self.phase = RunPhase::Tool;
                self.tool_progress.remove(&tool_id);
                if let Some(MessageBlock::ToolCall {
                    name,
                    output,
                    status,
                    ..
                }) = self.find_block_mut(&tool_id)
                {
                    let delegate =
                        name.strip_prefix("functions.").unwrap_or(name) == "delegate_task";
                    *output = result;
                    *status = if error.is_some() {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Completed
                    };
                    if let Some(percent) =
                        reported_progress_percent.filter(|p| delegate && *p <= 100)
                    {
                        self.tool_progress
                            .insert(tool_id, DelegateProgress::Reported(percent));
                    }
                }
            }
            EventKind::AwaitingInput => self.phase = RunPhase::AwaitingInput,
            EventKind::CompactionProgress { active } => self.compaction_active = Some(active),
            EventKind::AgentEnd => self.phase = RunPhase::AwaitingSettlement,
            EventKind::AgentSettled {
                outcome,
                usage,
                error,
            } => {
                self.settlement_error = error;
                self.compaction_active = Some(false);
                self.tool_progress
                    .retain(|_, progress| matches!(progress, DelegateProgress::Reported(_)));
                self.phase = RunPhase::Settled(outcome);
                self.usage = usage;
            }
            EventKind::CancelRequested => {
                self.compaction_active = Some(false);
                self.phase = RunPhase::Cancelling;
            }
            EventKind::ConnectionChanged(connection) => self.connection = connection,
            EventKind::Ignored => {}
            EventKind::ResyncRequired { .. } => unreachable!("handled before deduplication"),
        }
    }

    fn upsert_text(&mut self, block_id: String, text: String) {
        match self.find_block_mut(&block_id) {
            Some(MessageBlock::Text { text: current, .. }) => *current = text,
            Some(_) => {}
            None => self.insert_ordered_message_block(MessageBlock::Text { id: block_id, text }),
        }
    }

    fn upsert_thinking(&mut self, block_id: String, text: String) {
        match self.find_block_mut(&block_id) {
            Some(MessageBlock::Thinking { text: current, .. }) => *current = text,
            Some(_) => {}
            None => {
                self.insert_ordered_message_block(MessageBlock::Thinking { id: block_id, text });
            }
        }
    }

    /// Stream transports may deliver a public snapshot before its reasoning
    /// snapshot. Keep the projection in content order rather than appending
    /// thinking after the final answer merely because it arrived later.
    fn insert_ordered_message_block(&mut self, block: MessageBlock) {
        let Some((message_id, index, kind)) = projected_block_position(block.id()) else {
            self.blocks.push(block);
            return;
        };
        let position = self.blocks.iter().position(|existing| {
            let Some((existing_message, existing_index, existing_kind)) =
                projected_block_position(existing.id())
            else {
                return false;
            };
            existing_message == message_id
                && (existing_index > index || (existing_index == index && existing_kind > kind))
        });
        if let Some(position) = position {
            self.blocks.insert(position, block);
        } else {
            self.blocks.push(block);
        }
    }

    fn upsert_summary(&mut self, text: String) {
        if let Some(MessageBlock::PublicSummary { text: current, .. }) = self
            .blocks
            .iter_mut()
            .find(|block| matches!(block, MessageBlock::PublicSummary { .. }))
        {
            *current = text;
        } else {
            self.blocks.insert(
                0,
                MessageBlock::PublicSummary {
                    id: "public-summary".into(),
                    text,
                },
            );
        }
    }

    fn find_block_mut(&mut self, id: &str) -> Option<&mut MessageBlock> {
        self.blocks.iter_mut().find(|block| block.id() == id)
    }
}

/// Component package protocol, separate from inert Agent extension designs.
pub use work_component_api as components;

/// Return the owner message, content index and kind for streamed assistant
/// blocks. Thinking sorts before public text at the same content index.
fn projected_block_position(id: &str) -> Option<(&str, usize, u8)> {
    [("-thinking-", 0), ("-text-", 1)]
        .iter()
        .find_map(|(suffix, kind)| {
            let (owner, index) = id.rsplit_once(suffix)?;
            Some((owner, index.parse().ok()?, *kind))
        })
}

/// Extract a trailing content-array index such as `m-text-2`; unindexed IDs sort last.
fn content_index(block_id: &str) -> usize {
    block_id
        .rsplit('-')
        .next()
        .and_then(|part| part.parse().ok())
        .unwrap_or(usize::MAX)
}

/// Require a complete numeric suffix so `m-text-1-child` cannot retire slots.
fn suffix_index<'a>(id: &'a str, prefix: &str) -> Option<&'a str> {
    id.strip_prefix(prefix)
        .filter(|index| !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(seq: u64, id: &str, kind: EventKind) -> Event {
        Event {
            id: id.into(),
            seq: Some(seq),
            kind,
        }
    }

    #[test]
    fn display_snapshot_keeps_observation_without_copying_replay_ids() {
        let mut run = RunProjection::new("run");
        let delta = event(
            1,
            "first",
            EventKind::TextDelta {
                block_id: "answer".into(),
                delta: "text".into(),
            },
        );
        assert_eq!(run.apply(delta.clone()), ApplyResult::Applied);
        let snapshot = run.display_snapshot();
        assert_eq!(snapshot.cursor, run.cursor);
        assert_eq!(snapshot.phase, run.phase);
        assert_eq!(snapshot.blocks, run.blocks);
        assert!(snapshot.seen_event_ids.is_empty());
        assert_eq!(run.apply(delta), ApplyResult::IgnoredDuplicate);
    }

    #[test]
    fn decimal_event_ids_keep_exact_spelling_and_duplicate_precedence() {
        let mut run = RunProjection::new("run");
        for (seq, id) in [
            "7",
            "07",
            "+7",
            "18446744073709551615",
            "18446744073709551616",
        ]
        .into_iter()
        .enumerate()
        {
            let entry = event(seq as u64 + 1, id, EventKind::Ignored);
            assert_eq!(run.apply(entry.clone()), ApplyResult::Applied);
            assert_eq!(run.apply(entry), ApplyResult::IgnoredDuplicate);
        }
        let snapshot = run.display_snapshot();
        assert!(snapshot.seen_numeric_event_ids.is_empty());
        assert_eq!(
            run.apply(event(1, "unused", EventKind::Ignored)),
            ApplyResult::IgnoredStale
        );
        assert_eq!(
            run.apply(Event {
                id: "7".into(),
                seq: None,
                kind: EventKind::Ignored
            }),
            ApplyResult::IgnoredDuplicate
        );
        assert_eq!(
            run.apply(event(
                6,
                "resync",
                EventKind::ResyncRequired {
                    reason: "fixture".into()
                }
            )),
            ApplyResult::RebuiltForResync
        );
        assert_eq!(
            run.apply(event(1, "7", EventKind::Ignored)),
            ApplyResult::Applied
        );
    }

    #[test]
    fn thinking_stays_before_public_text_when_streamed_late() {
        let mut run = RunProjection::new("run-1");
        run.apply(event(
            1,
            "text",
            EventKind::TextDelta {
                block_id: "answer-text-0".into(),
                delta: "answer".into(),
            },
        ));
        run.apply(event(
            2,
            "thinking",
            EventKind::ThinkingDelta {
                block_id: "answer-thinking-0".into(),
                delta: "reasoning".into(),
            },
        ));
        assert_eq!(
            run.blocks,
            vec![
                MessageBlock::Thinking {
                    id: "answer-thinking-0".into(),
                    text: "reasoning".into(),
                },
                MessageBlock::Text {
                    id: "answer-text-0".into(),
                    text: "answer".into(),
                },
            ]
        );
    }

    #[test]
    fn an_empty_thinking_delta_reserves_its_slot_before_the_answer() {
        let mut run = RunProjection::new("run-1");
        for (seq, kind) in [
            (
                1,
                EventKind::TextSnapshot {
                    block_id: "reply-text-1".into(),
                    text: "answer".into(),
                },
            ),
            (
                2,
                EventKind::ThinkingDelta {
                    block_id: "reply-thinking-0".into(),
                    delta: String::new(),
                },
            ),
            (
                3,
                EventKind::ThinkingDelta {
                    block_id: "reply-thinking-0".into(),
                    delta: "reasoning".into(),
                },
            ),
        ] {
            run.apply(event(seq, &seq.to_string(), kind));
        }
        assert!(matches!(
            run.blocks.as_slice(),
            [MessageBlock::Thinking { text: reasoning, .. }, MessageBlock::Text { text: answer, .. }]
                if reasoning == "reasoning" && answer == "answer"
        ));
    }

    #[test]
    fn settlement_is_the_only_completion_signal() {
        let mut run = RunProjection::new("run-1");
        run.apply(event(1, "end", EventKind::AgentEnd));
        assert_eq!(run.phase, RunPhase::AwaitingSettlement);

        run.apply(event(
            2,
            "settled",
            EventKind::AgentSettled {
                outcome: SettlementOutcome::Completed,
                usage: None,
                error: None,
            },
        ));
        assert_eq!(run.phase, RunPhase::Settled(SettlementOutcome::Completed));
    }

    #[test]
    fn transport_capabilities_are_explicit_about_protocol_boundaries() {
        assert!(CapabilitySet::http_default().projects);
        assert!(!CapabilitySet::rpc_default().projects);
        assert!(CapabilitySet::http_default().session_load);
        assert!(!CapabilitySet::rpc_default().session_load);
        assert!(!CapabilitySet::acp_default().provider_management);
        assert!(CapabilitySet::rpc_default().supports("prompt"));
        assert!(!CapabilitySet::rpc_default().supports("projects"));
        assert!(!CapabilitySet::acp_default().supports("unknown"));
        let descriptor = AgentDescriptor {
            identity: TransportIdentity::new("acp", Some("1".into()), "stdio"),
            capabilities: CapabilitySet::acp_default(),
        };
        assert!(descriptor.supports("sessions"));
        assert!(!descriptor.supports("files"));
        assert!(!descriptor.supports("session_load"));
        assert!(!descriptor.supports("session_resume"));
    }
}
