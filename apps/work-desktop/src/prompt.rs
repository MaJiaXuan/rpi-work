use rpi_extcore::prompt::{PromptBlock, PromptContent};
use serde_json::Value;
use std::sync::Arc;
use work_client::SessionSettlement;
use work_core::api::realtime::OperationRef;
use work_core::{ConnectionState, RunPhase, RunProjection, SettlementOutcome};
use work_viewmodel::{diff_view::DraftFeedback, session_controls::PendingRequests};

use crate::shell::{
    attachments::{Attachment, MAX_PROJECT_TOTAL},
    editor::Buffer,
};

const MAX_FEEDBACK: usize = 32;
const MAX_DRAFT: usize = 32_000;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Feedback {
    #[serde(skip)]
    pub id: u64,
    pub diff: Option<DiffAnchor>,
    pub location: String,
    pub comment: String,
    message: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct DiffAnchor {
    pub path: String,
    pub staged: bool,
    pub index: usize,
    pub revision: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileReference {
    pub(crate) revision: Option<String>,
    #[serde(skip)]
    pub(crate) id: u64,
    pub(crate) path: String,
    #[serde(skip)]
    message: String,
}

#[derive(Default)]
pub struct Draft {
    pub input: Buffer,
    pub(crate) confirm_restored_delivery: bool,
    pub(crate) missing_attachments: bool,
    pub feedback: Vec<Feedback>,
    next_feedback: u64,
    pub(crate) references: Vec<FileReference>,
    next_reference: u64,
    pub attachments: Vec<Attachment>,
    pub attachment_notice: Option<String>,
    next_attachment: u64,
    request: Option<Submission>,
    pub(crate) rejection: Option<String>,
    pub notice: Option<String>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct SubmittedDraft {
    revision: u64,
    last_feedback: Option<u64>,
    last_reference: Option<u64>,
    last_attachment: Option<u64>,
}

struct Submission {
    kind: &'static str,
    after: Option<u64>,
    previous_settlement: Option<Arc<SessionSettlement>>,
    native_request: Option<Value>,
    stage: Stage,
    draft: Option<SubmittedDraft>,
    saw_activity: bool,
    settled: bool,
}

enum Stage {
    Sending,
    Accepted,
    Unknown(Option<OperationRef>),
}

impl Draft {
    pub fn add_attachments(&mut self, mut files: Vec<Attachment>) {
        self.attachment_notice = self.try_add_attachments(&mut files).err();
    }

    pub(crate) fn try_add_attachments(
        &mut self,
        files: &mut Vec<Attachment>,
    ) -> Result<(), String> {
        if files.is_empty() {
            return Ok(());
        }
        if self.attachments.len() + files.len() >= rpi_extcore::prompt::MAX_CONTENT_BLOCKS {
            return Err("每条消息最多添加 63 个附件。".into());
        }
        if self
            .attachments
            .iter()
            .chain(files.iter())
            .map(Attachment::project_bytes)
            .sum::<usize>()
            > MAX_PROJECT_TOTAL
        {
            return Err("项目附件总大小超过 48 MiB。".into());
        }
        let blocks = self
            .attachments
            .iter()
            .chain(files.iter())
            .map(|file| file.block.as_ref().clone())
            .collect();
        PromptContent::new(blocks)?;
        for file in files.iter_mut() {
            self.next_attachment += 1;
            file.id = self.next_attachment;
        }
        self.attachments.append(files);
        Ok(())
    }

    pub(crate) fn load_sent_message(&mut self, text: &str, attachments: Vec<Attachment>) {
        let end = self.input.text.encode_utf16().count();
        self.input.replace(Some(0..end), text);
        self.attachments.clear();
        self.references.clear();
        self.feedback.clear();
        self.attachment_notice = None;
        if !attachments.is_empty() {
            self.add_attachments(attachments);
        }
        self.confirm_restored_delivery = false;
        self.missing_attachments = false;
        self.rejection = None;
        self.notice = None;
    }

    pub(crate) fn restore_queued(&mut self, data: &Value) -> bool {
        let mut text = Vec::new();
        let mut attachments = Vec::new();
        let mut incomplete = false;
        for message in ["steer", "followUp"]
            .iter()
            .filter_map(|key| data[*key].as_array())
            .flatten()
        {
            if let Some(value) = message["text"].as_str().filter(|value| !value.is_empty()) {
                text.push(value);
            }
            for image in message["images"].as_array().into_iter().flatten() {
                let (Some(data), Some(media_type)) =
                    (image["data"].as_str(), image["mediaType"].as_str())
                else {
                    incomplete = true;
                    continue;
                };
                attachments.push(Attachment::inline(
                    format!("恢复的图片 {}", attachments.len() + 1),
                    PromptBlock::Image {
                        data: data.into(),
                        mime_type: media_type.into(),
                    },
                ));
            }
        }
        let previous_attachments = self.attachments.len();
        self.input.append_paragraphs(&text.join("\n\n"));
        if !attachments.is_empty() {
            self.add_attachments(attachments);
            incomplete |= self.attachment_notice.is_some();
        }
        if incomplete {
            self.attachment_notice = Some("部分返还的队列图片超出草稿附件限制或格式无效。".into());
        }
        !incomplete && (!text.is_empty() || self.attachments.len() > previous_attachments)
    }

    pub fn add_feedback(&mut self, item: DraftFeedback<'_>) -> bool {
        self.push_feedback(
            Some(DiffAnchor {
                path: item.path.into(),
                staged: item.staged,
                index: item.index,
                revision: item.revision,
            }),
            item.location,
            item.comment.into(),
            item.message,
        )
    }

    pub fn add_page_feedback(&mut self, location: String, comment: &str) -> bool {
        let comment = comment.trim();
        let message = format!("页面批注 · {location}\n{comment}");
        self.push_feedback(None, location, comment.into(), message)
    }

    fn push_feedback(
        &mut self,
        diff: Option<DiffAnchor>,
        location: String,
        comment: String,
        message: String,
    ) -> bool {
        let separator = usize::from(self.message_parts().next().is_some()) * 2;
        if self.feedback.len() >= MAX_FEEDBACK
            || self.message_size() + separator + message.encode_utf16().count() > MAX_DRAFT
        {
            return false;
        }
        self.next_feedback += 1;
        self.feedback.push(Feedback {
            id: self.next_feedback,
            diff,
            location,
            comment,
            message,
        });
        true
    }

    pub(crate) fn add_file_reference(&mut self, path: &str) -> bool {
        if self.references.iter().any(|item| item.path == path) {
            return true;
        }
        let message = format!(
            "引用项目文件 · {}",
            serde_json::Value::String(path.to_owned())
        );
        if self.references.len() >= MAX_FEEDBACK
            || self.message_size() + 2 + message.encode_utf16().count() > MAX_DRAFT
        {
            self.attachment_notice = Some("项目文件引用或消息长度已达上限。".into());
            return false;
        }
        self.next_reference += 1;
        self.references.push(FileReference {
            id: self.next_reference,
            revision: None,
            path: path.to_owned(),
            message,
        });
        self.attachment_notice = None;
        true
    }

    // Reassign local IDs so later edits and partial submission use the same
    // ordering as a freshly composed draft. Text may have grown beyond the
    // combined limit since the last chip was added, so restore it last.
    pub(crate) fn restore_chips(
        &mut self,
        references: Vec<FileReference>,
        feedback: Vec<Feedback>,
    ) -> bool {
        for reference in references {
            if !self.add_file_reference(&reference.path) {
                return false;
            }
            self.references.last_mut().unwrap().revision = reference.revision;
        }
        for item in feedback {
            if !self.push_feedback(item.diff, item.location, item.comment, item.message) {
                return false;
            }
        }
        true
    }

    fn message_parts(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.input.text.as_str())
            .chain(self.references.iter().map(|item| item.message.as_str()))
            .chain(self.feedback.iter().map(|item| item.message.as_str()))
            .filter(|text| !text.is_empty())
    }

    fn message_size(&self) -> usize {
        self.message_parts()
            .map(|text| text.encode_utf16().count() + 2)
            .sum::<usize>()
            .saturating_sub(2)
    }

    pub fn message_over_limit(&self) -> bool {
        (!self.feedback.is_empty() || !self.references.is_empty())
            && self.message_size() > MAX_DRAFT
    }

    pub fn has_content(&self) -> bool {
        self.input.has_content()
            || !self.references.is_empty()
            || !self.feedback.is_empty()
            || !self.attachments.is_empty()
    }

    pub fn can_send(&self) -> bool {
        !self.confirm_restored_delivery
            && !self.missing_attachments
            && self.input.is_committed()
            && self.has_content()
            && !self.message_over_limit()
    }

    pub fn message(&self) -> String {
        self.message_parts().collect::<Vec<_>>().join("\n\n")
    }

    pub fn begin(
        &mut self,
        include_draft: bool,
        kind: &'static str,
        after: Option<u64>,
        previous_settlement: Option<Arc<SessionSettlement>>,
    ) {
        self.rejection = None;
        self.notice = None;
        if include_draft {
            self.attachment_notice = None;
        }
        self.request = Some(Submission {
            kind,
            after,
            previous_settlement,
            native_request: None,
            stage: Stage::Sending,
            draft: include_draft.then(|| self.submitted()),
            saw_activity: false,
            settled: false,
        });
    }

    pub(crate) fn last_attachment(&self) -> Option<u64> {
        self.attachments.last().map(|item| item.id)
    }

    pub(crate) fn submitted(&self) -> SubmittedDraft {
        SubmittedDraft {
            revision: self.input.revision,
            last_feedback: self.feedback.last().map(|item| item.id),
            last_reference: self.references.last().map(|item| item.id),
            last_attachment: self.attachments.last().map(|item| item.id),
        }
    }

    pub(crate) fn clear_submitted(&mut self, draft: SubmittedDraft) {
        if self.input.revision == draft.revision {
            self.input.clear_after_send();
        }
        if let Some(last) = draft.last_feedback {
            self.feedback.retain(|item| item.id > last);
        }
        if let Some(last) = draft.last_reference {
            self.references.retain(|item| item.id > last);
        }
        if let Some(last) = draft.last_attachment {
            self.attachments.retain(|item| item.id > last);
        }
    }

    #[cfg(test)]
    pub fn accept(&mut self) {
        self.accept_request(None);
    }

    pub(crate) fn accept_request(&mut self, native_request: Option<Value>) {
        let Some(request) = &mut self.request else {
            return;
        };
        let submitted = request.draft.take();
        request.native_request = native_request;
        request.stage = Stage::Accepted;
        if request.settled || request.kind == "execute_command" {
            self.request = None;
        }
        if let Some(submitted) = submitted {
            self.clear_submitted(submitted);
        }
        self.rejection = None;
        self.notice = None;
    }

    pub fn reject(&mut self, reason: String) {
        self.request = None;
        self.rejection = Some(reason);
        self.notice = None;
    }

    pub fn unknown(&mut self, operation: Option<OperationRef>) {
        if let Some(request) = &mut self.request {
            request.stage = Stage::Unknown(operation);
        }
        self.notice = Some("发送结果未知，草稿已保留".into());
    }

    pub(crate) fn delivery_unconfirmed(&self) -> bool {
        self.request.as_ref().is_some_and(|request| {
            request.draft.is_some() && matches!(request.stage, Stage::Sending | Stage::Unknown(_))
        })
    }

    pub fn request_kind(&self) -> Option<&'static str> {
        self.request.as_ref().map(|request| request.kind)
    }

    pub fn receipt(&self) -> Option<&OperationRef> {
        match &self.request.as_ref()?.stage {
            Stage::Unknown(operation) => operation.as_ref(),
            _ => None,
        }
    }

    pub fn pending(&self) -> PendingRequests {
        let stage = self.request.as_ref().map(|request| &request.stage);
        PendingRequests {
            submitting: matches!(stage, Some(Stage::Sending)),
            awaiting_reply: matches!(stage, Some(Stage::Accepted)),
            uncertain: matches!(stage, Some(Stage::Unknown(_))),
            ..Default::default()
        }
    }

    pub fn confirm_settlement(&mut self, after: Option<u64>) {
        if let Some(request) = self
            .request
            .as_mut()
            .filter(|request| request.after == after)
        {
            request.settled = true;
            if matches!(request.stage, Stage::Accepted) {
                self.request = None;
            }
        }
    }

    pub fn observe(
        &mut self,
        event: &str,
        run: &RunProjection,
        settlement: Option<&SessionSettlement>,
    ) -> Option<(u64, u64)> {
        let request = self.request.as_mut()?;
        if request.settled || run.connection != ConnectionState::Online {
            return None;
        }
        let terminal =
            matches!(run.phase, RunPhase::Settled(_)) && run.compaction_active != Some(true);
        // Native /compact can settle without an assistant message or agent_start.
        let compact_settled = request.kind == "compact"
            && event == "agent_settled"
            && matches!(
                run.phase,
                RunPhase::Settled(SettlementOutcome::Compacted | SettlementOutcome::Declined)
            );
        if terminal && matches!(event, "agent_settled" | "connection_online" | "") {
            let gap = request
                .after
                .zip(run.cursor)
                .filter(|(after, through)| through > after);
            if event != "agent_settled" && request.after.is_some() {
                let (after, through) = gap?;
                match settlement.and_then(|current| {
                    new_settlement(
                        current,
                        request.previous_settlement.as_deref(),
                        after,
                        through,
                    )
                }) {
                    Some(false) => return None,
                    Some(true) => {}
                    // A first prompt may begin at a nonzero cursor with no prior
                    // settlement. Its native response ID can still prove ownership
                    // when a long turn has fallen out of the replay buffer.
                    None if settlement.is_some_and(|current| {
                        current.seq.is_none()
                            && current.request_id.is_some()
                            && current.request_id == request.native_request
                            && request
                                .previous_settlement
                                .as_ref()
                                .is_none_or(|old| old.request_id != current.request_id)
                    }) => {}
                    // Older hosts may report identical settlements without an ID.
                    None => return gap,
                }
            } else if !request.saw_activity
                && !compact_settled
                && !(event == "agent_settled" && gap.is_some())
            {
                // A reconnect snapshot can contain the previous turn's settlement.
                // Verify a settlement inside the new cursor range before unlocking.
                return gap;
            }
            let after = request.after;
            self.confirm_settlement(after);
        } else if !matches!(run.phase, RunPhase::Ready | RunPhase::Settled(_))
            && !matches!(event, "" | "access" | "connection_online")
        {
            request.saw_activity = true;
        }
        None
    }
}

fn new_settlement(
    current: &SessionSettlement,
    previous: Option<&SessionSettlement>,
    after: u64,
    through: u64,
) -> Option<bool> {
    if let Some(seq) = current.seq {
        return Some(after < seq && seq <= through);
    }
    // A non-empty cursor can also lack a usable baseline on an older host.
    if after != 0 && previous.is_none() {
        return None;
    }
    settlement_identity_changed(current, previous)
}

pub(crate) fn settlement_identity_changed(
    current: &SessionSettlement,
    previous: Option<&SessionSettlement>,
) -> Option<bool> {
    let Some(previous) = previous else {
        return (current.run_id.is_some()
            || current.execution_id.is_some()
            || current.request_id.is_some())
        .then_some(true);
    };
    let mut comparable = [
        previous
            .run_id
            .as_ref()
            .zip(current.run_id.as_ref())
            .map(|(a, b)| a != b),
        previous
            .execution_id
            .as_ref()
            .zip(current.execution_id.as_ref())
            .map(|(a, b)| a != b),
        previous
            .request_id
            .as_ref()
            .zip(current.request_id.as_ref())
            .map(|(a, b)| a != b),
    ]
    .into_iter()
    .flatten();
    let changed = comparable.next()?;
    comparable.all(|other| changed == other).then_some(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use work_core::SettlementOutcome;

    fn run(phase: RunPhase) -> RunProjection {
        let mut run = RunProjection::new("session");
        run.phase = phase;
        run
    }
    const COMPLETED: RunPhase = RunPhase::Settled(SettlementOutcome::Completed);

    #[test]
    fn draft_content_is_independent_of_send_admission() {
        let mut draft = Draft::default();
        draft.input.replace(None, " \n\t");
        assert!(!draft.has_content());
        draft.input.replace(None, "next message");
        draft.confirm_restored_delivery = true;
        assert!(draft.has_content());
        assert!(!draft.can_send());
    }

    #[test]
    fn recovery_compaction_does_not_consume_a_rejected_draft() {
        use rpi_extcore::prompt::PromptBlock;
        let mut draft = Draft::default();
        draft.input.replace(None, "keep this draft");
        draft.add_attachments(vec![Attachment::inline(
            "note".into(),
            PromptBlock::Text {
                text: "attached".into(),
            },
        )]);
        assert!(draft.add_file_reference("src/main.rs"));
        let message = draft.message();
        draft.begin(true, "prompt", None, None);
        draft.reject("context_length_exceeded".into());
        assert_eq!(draft.rejection.as_deref(), Some("context_length_exceeded"));
        assert!(!draft.pending().uncertain);
        draft.begin(false, "compact", None, None);
        assert!(draft.rejection.is_none());
        draft.accept();
        assert_eq!(draft.message(), message);
        assert_eq!(draft.attachments.len(), 1);
        assert_eq!(draft.references.len(), 1);
    }

    #[test]
    fn manual_compaction_can_settle_without_streamed_activity() {
        for outcome in [SettlementOutcome::Compacted, SettlementOutcome::Declined] {
            let mut draft = Draft::default();
            draft.begin(false, "compact", None, None);
            draft.observe("agent_settled", &run(RunPhase::Settled(outcome)), None);
            draft.accept();
            assert!(draft.request_kind().is_none());
        }
    }

    #[test]
    fn acceptance_requires_new_activity_and_settlement() {
        let mut draft = Draft::default();
        draft.input.replace(None, "hello");
        draft.begin(true, "prompt", None, None);
        draft.accept();
        draft.observe("", &run(RunPhase::Accepted), None);
        draft.observe("connection_online", &run(COMPLETED), None);
        assert!(draft.pending().awaiting_reply);
        draft.observe("agent_start", &run(RunPhase::Accepted), None);
        draft.observe("agent_settled", &run(COMPLETED), None);
        assert!(!draft.pending().awaiting_reply);
        assert!(draft.input.text.is_empty());
    }

    #[test]
    fn recovering_a_missed_settlement_still_requires_the_original_acknowledgement() {
        let mut draft = Draft::default();
        draft.input.replace(None, "keep this message");
        draft.begin(true, "prompt", Some(8), None);
        draft.unknown(None);
        let mut run = RunProjection::new("session");
        run.phase = COMPLETED;
        run.cursor = Some(8);
        assert_eq!(draft.observe("connection_online", &run, None), None);
        run.cursor = Some(15);
        assert_eq!(
            draft.observe("connection_online", &run, None),
            Some((8, 15))
        );
        draft.confirm_settlement(Some(4));
        assert!(draft.observe("", &run, None).is_some());
        draft.confirm_settlement(Some(8));
        assert!(draft.pending().uncertain);
        assert_eq!(draft.input.text, "keep this message");
        draft.accept();
        assert!(!draft.pending().awaiting_reply);
        assert!(draft.input.text.is_empty());

        draft.begin(true, "prompt", Some(15), None);
        draft.accept();
        draft.confirm_settlement(Some(8));
        assert!(draft.pending().awaiting_reply);
        run.cursor = Some(16);
        assert_eq!(draft.observe("agent_settled", &run, None), None);
        assert!(!draft.pending().awaiting_reply);
    }

    fn native_settlement(id: &str) -> SessionSettlement {
        SessionSettlement {
            run_id: Some(format!("run-{id}")),
            execution_id: Some(format!("execution-{id}")),
            request_id: Some(Value::String(format!("native-{id}"))),
            seq: None,
        }
    }

    #[test]
    fn recovered_auto_compacted_prompt_finishes_without_replaying_its_event_history() {
        let previous = Arc::new(native_settlement("previous"));
        let current = native_settlement("current");
        let mut draft = Draft::default();
        draft.begin(true, "prompt", Some(16), Some(previous.clone()));
        draft.accept();
        let mut frame = run(RunPhase::Accepted);
        frame.cursor = Some(19);
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&previous)),
            None
        );
        assert!(draft.pending().awaiting_reply);
        frame.phase = COMPLETED;
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&previous)),
            None
        );
        assert!(draft.pending().awaiting_reply);
        frame.cursor = Some(700);
        frame.compaction_active = Some(true);
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&current)),
            None
        );
        assert!(draft.pending().awaiting_reply);
        frame.compaction_active = None;
        frame.connection = ConnectionState::Reconnecting;
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&current)),
            None
        );
        assert!(draft.pending().awaiting_reply);
        frame.connection = ConnectionState::Online;
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&current)),
            None
        );
        assert!(draft.request.is_none());
    }

    #[test]
    fn recovered_native_settlement_keeps_the_draft_until_the_work_receipt_is_known() {
        let mut draft = Draft::default();
        draft.input.replace(None, "recover my prompt");
        draft.begin(true, "prompt", Some(0), None);
        let receipt = OperationRef {
            owner_epoch: "node".into(),
            operation_id: "work-outer-id".into(),
        };
        draft.unknown(Some(receipt.clone()));
        let mut frame = run(COMPLETED);
        frame.cursor = Some(16);
        assert_eq!(
            draft.observe("", &frame, Some(&native_settlement("inner-id"))),
            None
        );
        assert_eq!(draft.receipt(), Some(&receipt));
        assert!(draft.pending().uncertain);
        assert_eq!(draft.input.text, "recover my prompt");
        draft.accept();
        assert!(draft.request.is_none());
        assert!(draft.input.text.is_empty());
    }

    #[test]
    fn settlement_sequences_are_authoritative_and_ambiguous_identities_require_replay() {
        let previous = Arc::new(native_settlement("previous"));
        let mut draft = Draft::default();
        draft.begin(true, "prompt", Some(16), Some(previous.clone()));
        draft.accept();
        let mut frame = run(COMPLETED);
        frame.cursor = Some(32);
        let mut missing_baseline = Draft::default();
        missing_baseline.begin(true, "prompt", Some(16), None);
        missing_baseline.accept();
        assert_eq!(
            missing_baseline.observe("connection_online", &frame, Some(&previous)),
            Some((16, 32))
        );
        assert!(missing_baseline.pending().awaiting_reply);
        let mut anonymous = SessionSettlement {
            seq: None,
            run_id: None,
            execution_id: None,
            request_id: None,
        };
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&anonymous)),
            Some((16, 32))
        );
        // An older host can put a non-settlement in latestSettlement. Even
        // seeing agent_start before disconnecting cannot authenticate that record.
        draft.observe("agent_start", &run(RunPhase::Accepted), None);
        assert_eq!(
            draft.observe("connection_online", &frame, None),
            Some((16, 32))
        );
        assert!(draft.pending().awaiting_reply);
        let mut conflicting = native_settlement("different");
        conflicting.execution_id = previous.execution_id.clone();
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&conflicting)),
            Some((16, 32))
        );
        conflicting.seq = Some(5);
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&conflicting)),
            None
        );
        assert!(draft.pending().awaiting_reply);
        anonymous.seq = Some(33);
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&anonymous)),
            None
        );
        assert!(draft.pending().awaiting_reply);
        let mut reused = native_settlement("previous");
        reused.seq = Some(32);
        assert_eq!(
            draft.observe("connection_online", &frame, Some(&reused)),
            None
        );
        assert!(draft.request.is_none());
    }

    #[test]
    fn acceptance_removes_only_feedback_in_the_submitted_draft() {
        use work_viewmodel::diff_view::feedback_draft;

        let patch = "--- a/file.rs\n+++ b/file.rs\n@@ -1 +1 @@\n-before\n+after\n";
        let feedback =
            |comment| feedback_draft(patch, patch, "file.rs", false, 4, comment).unwrap();
        let mut draft = Draft::default();
        assert!(draft.add_feedback(feedback("first")));
        assert!(draft.can_send());
        draft.begin(false, "prompt", None, None);
        draft.accept();
        assert_eq!(draft.feedback.len(), 1);
        draft.begin(true, "prompt", None, None);
        assert!(draft.add_feedback(feedback("later")));
        draft.accept();
        assert_eq!(draft.feedback.len(), 1);
        assert!(draft.message().ends_with("later"));
    }

    #[test]
    fn acknowledgement_retains_references_added_after_submission() {
        let mut draft = Draft::default();
        draft.input.replace(None, "请检查");
        assert!(draft.add_file_reference("src/my file.rs"));
        assert!(draft.add_file_reference("src/my file.rs"));
        assert_eq!(draft.references.len(), 1);
        assert_eq!(
            draft.message(),
            "请检查\n\n引用项目文件 · \"src/my file.rs\""
        );
        draft.begin(true, "prompt", None, None);
        assert!(draft.add_file_reference("src/second.rs"));
        draft.accept();
        assert_eq!(draft.input.text, "");
        assert_eq!(draft.references.len(), 1);
        assert_eq!(draft.references[0].path, "src/second.rs");
    }

    #[test]
    fn acknowledgement_retains_attachments_added_after_submission() {
        use rpi_extcore::prompt::PromptBlock;
        let item =
            |name: &str| Attachment::inline(name.into(), PromptBlock::Text { text: name.into() });
        let mut draft = Draft::default();
        draft.add_attachments(vec![item("first")]);
        assert!(draft.can_send());
        draft.begin(true, "prompt", None, None);
        draft.add_attachments(vec![item("later")]);
        draft.unknown(None);
        assert_eq!(draft.attachments.len(), 2);
        draft.accept();
        assert_eq!(draft.attachments.len(), 1);
        assert_eq!(draft.attachments[0].name, "later");
    }

    #[test]
    fn loading_a_sent_text_message_replaces_the_draft_without_an_attachment_error() {
        let mut draft = Draft::default();
        draft.input.replace(None, "另一个草稿");
        assert!(draft.add_file_reference("src/old.rs"));
        draft.attachment_notice = Some("old error".into());
        draft.confirm_restored_delivery = true;

        draft.load_sent_message("发送过的消息", vec![]);

        assert_eq!(draft.message(), "发送过的消息");
        assert!(draft.references.is_empty());
        assert!(draft.attachment_notice.is_none());
        assert!(draft.can_send());
        assert!(!draft.pending().submitting);
    }

    #[test]
    fn late_acceptance_preserves_edits_and_observed_settlement() {
        let mut draft = Draft::default();
        draft.input.replace(None, "hello");
        draft.begin(true, "prompt", None, None);
        draft.input.replace(None, " again");
        draft.observe("agent_start", &run(RunPhase::Accepted), None);
        draft.observe("connection_online", &run(COMPLETED), None);
        draft.unknown(None);
        assert!(draft.pending().uncertain);
        draft.accept();
        assert_eq!(draft.input.text, "hello again");
        assert!(draft.request.is_none());
    }
}
