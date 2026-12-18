//! Follow-up delivery and queue controls for the bound session.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
#[path = "queue_background.rs"]
mod background;
#[path = "queue_storage.rs"]
mod storage;
use std::time::Duration;

use gpui::{Context, Div, SharedString, Stateful, Window, div, prelude::*, px, relative};
use rpi_extcore::prompt::PromptBlock;
use serde_json::{Value, json};
use tokio::task::AbortHandle;
use work_client::{ClientError, QueueSnapshot, canonical_entry_id};
use work_core::api::{
    HostResponse, QueueItem, QueueMutation,
    realtime::{OperationOutcome, OperationRef, OperationStatus},
};
use work_core::{ConnectionState, RunPhase, SettlementOutcome};
use work_viewmodel::conversation::{markdown, skill_prompt};
use work_viewmodel::session_controls::{
    ComposerDraft, DraftAction, PendingRequests, SessionControls,
};
use work_viewmodel::session_receipts::{
    ResumeAdmission, command_admission, interpret_receipt, resume_admission,
};

use super::{
    DraftKey, Row, Shell,
    attachments::{Attachment, project_attachment},
    message_attachments::{self, ImageSwatch},
    session_action,
};
use crate::{
    data::SessionFrame,
    icons::icon,
    prompt::{Draft, SubmittedDraft},
};

#[derive(Clone, Copy)]
enum RowAction {
    SendNow { via_files: bool },
    Send { next_turn: bool },
    Edit,
    Remove,
}

impl RowAction {
    fn appearance(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::SendNow { via_files: true } => (
                "arrow-up",
                "立即发送，图片和二进制附件会存入 WorkrPi 的会话附件目录，并以文件路径发送",
                "Send now. WorkrPi stores image and binary copies in the conversation’s attachment folder and sends their file paths.",
            ),
            Self::SendNow { via_files: false } => (
                "arrow-up",
                "立即发送给当前任务，正在执行的工具可能会先完成",
                "Send now to the current task. Running tools may finish first.",
            ),
            Self::Send { next_turn: true } => {
                ("play", "下一轮优先发送", "Send first on the next turn")
            }
            Self::Send { next_turn: false } => ("play", "发送", "Send"),
            Self::Edit => ("pencil", "撤回编辑", "Withdraw and edit"),
            Self::Remove => ("x", "移除排队消息", "Remove queued message"),
        }
    }
}

enum Cancellation {
    Remove,
    Restore(QueuedMessage),
    SendNext(QueuedMessage),
    SendNow(QueuedMessage),
}

enum Action {
    SendNow(u64),
    Enqueue(SubmittedDraft),
    Cancel {
        entry: String,
        purpose: Cancellation,
    },
    Resume {
        after: Option<u64>,
    },
}

impl Action {
    fn command(&self) -> &'static str {
        match self {
            Self::SendNow(_) | Self::Enqueue(_) => "queue_message",
            Self::Cancel { .. } => "cancel_queued",
            Self::Resume { .. } => "resume_pending",
        }
    }

    fn submits_draft(&self) -> bool {
        matches!(self, Self::Enqueue(_))
    }

    fn immediate_admission(&self, result: QueueMutation) -> Option<Result<Admission, String>> {
        if !matches!(self, Self::SendNow(_)) {
            return None;
        }
        match result.accepted? {
            false => Some(Err("节点未接受立即发送请求。".into())),
            true if result.queue.as_deref() == Some("steer") => {
                let id = result.entry_id.filter(|id| !id.trim().is_empty())?;
                Some(Ok(Admission::Immediate(id)))
            }
            true => None,
        }
    }

    fn admission(&self, reply: HostResponse<Value>) -> Option<Result<Admission, String>> {
        if matches!(self, Self::Resume { .. }) {
            return resume_admission(reply).map(|result| {
                result.map(|admission| match admission {
                    ResumeAdmission::Accepted => Admission::Running,
                    ResumeAdmission::Skipped => Admission::NothingToResume,
                })
            });
        }
        if matches!(self, Self::SendNow(_)) && reply.success {
            if reply.response_type != "response" || reply.command != self.command() {
                return None;
            }
            return self.immediate_admission(serde_json::from_value(reply.data?).ok()?);
        }
        let data = reply.data.clone();
        let requires_acceptance = reply.success && matches!(self, Self::Enqueue(_));
        if let Err(error) = command_admission(reply, Some(self.command()), requires_acceptance)? {
            return Some(Err(error));
        }
        if let Self::Cancel { entry, purpose } = self {
            let data = data?;
            if data["entryId"].as_str()? != entry {
                return None;
            }
            return match data["outcome"].as_str()? {
                "cancelled" | "canceled" => Some(Ok(Admission::Complete)),
                "alreadycleared" if !matches!(purpose, Cancellation::Remove) => {
                    Some(Err("这条消息已从队列移除。".into()))
                }
                "alreadycleared" => Some(Ok(Admission::Complete)),
                "alreadyconsumed" => Some(Err("节点已开始处理原排队消息。".into())),
                _ => None,
            };
        }
        Some(Ok(Admission::Complete))
    }

    fn receipt(&self, status: OperationStatus) -> Option<Result<Admission, String>> {
        if let OperationStatus::KnownResult {
            outcome: OperationOutcome::Succeeded { value },
        } = status
        {
            return self.admission(serde_json::from_value(value).ok()?);
        }
        interpret_receipt(status, Some(self.command()), false)?
            .err()
            .map(Err)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Admission {
    Complete,
    Immediate(String),
    Running,
    NothingToResume,
}

enum Stage {
    Preparing,
    Sending,
    Unknown(Option<OperationRef>),
    Running,
}

struct Request {
    action: Action,
    stage: Stage,
    saw_activity: bool,
    settled: bool,
    checking: bool,
}

impl Request {
    fn new(action: Action, stage: Stage) -> Self {
        Self {
            action,
            stage,
            saw_activity: false,
            settled: false,
            checking: false,
        }
    }

    // Neither a late cancellation nor background file preparation may
    // redirect a message into a different turn or a reconnected session.
    fn invalidate_redirect(&mut self) {
        if matches!(self.stage, Stage::Preparing)
            || matches!(
                self.action,
                Action::Cancel {
                    purpose: Cancellation::SendNow(_),
                    ..
                }
            )
        {
            self.settled = true;
        }
    }
}

// The native queue accepts text. Keep attachments with the local entry until
// its session admits the prompt or the user takes it back into the composer.
struct QueuedMessage {
    text: String,
    attachments: Vec<Attachment>,
}

impl QueuedMessage {
    fn needs_project_files(&self) -> bool {
        self.attachments.iter().any(|item| {
            item.project_file.is_some() || matches!(item.block.as_ref(), PromptBlock::Image { .. })
        })
    }

    fn can_send_now(&self, local_project: bool) -> bool {
        (!self.text.trim().is_empty() || !self.attachments.is_empty())
            && !self.text.trim_start().starts_with('/')
            && (local_project || !self.needs_project_files())
    }

    fn from_node(item: &QueueItem) -> Option<Self> {
        if !can_take_node_item(item) {
            return None;
        }
        let content = node_item_content(item);
        let text = if !item.text.trim().is_empty() {
            item.text.clone()
        } else if let Some(text) = content.and_then(Value::as_str) {
            text.to_owned()
        } else {
            content
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let attachments = content
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "image")
            .map(message_attachments::draft_attachment)
            .collect::<Option<Vec<_>>>()?;
        Some(Self { text, attachments })
    }

    fn images(&self) -> impl Iterator<Item = QueuePicture<'_>> {
        self.attachments
            .iter()
            .filter_map(|attachment| match attachment.block.as_ref() {
                PromptBlock::Image { mime_type, data } => {
                    encoded_picture(mime_type, data, Some(&attachment.block))
                }
                PromptBlock::Text { text } => attachment
                    .raster_project_bytes()
                    .map(QueuePicture::Bytes)
                    .or_else(|| staged_picture(text)),
            })
    }

    fn restore(&mut self, draft: &mut Draft) -> Result<(), String> {
        draft.try_add_attachments(&mut self.attachments)?;
        draft.input.append_paragraphs(&self.text);
        draft.attachment_notice = None;
        draft.notice = Some("排队消息已放回草稿。".into());
        Ok(())
    }
}

fn node_message(item: &QueueItem) -> Option<&Value> {
    let message = item.message.as_ref()?;
    Some(message.get("message").unwrap_or(message))
}

// Extensions also enqueue steers. Leave them in the dispatch snapshot and
// let the transcript render their notice only once delivery is confirmed.
fn user_queue_item(item: &QueueItem) -> bool {
    let Some(message) = node_message(item) else {
        return true; // Older nodes only supplied the text preview.
    };
    match message.get("role").or_else(|| message.get("kind")) {
        None => true,
        Some(role) => role == "user" && work_client::extension_notice(message).is_none(),
    }
}

fn node_item_content(item: &QueueItem) -> Option<&Value> {
    node_message(item)?.get("content")
}

// Steer accepts one text string only. Never promote a preview in place of the
// full content, or silently drop a non-text block from a queued message.
fn immediate_node_text(item: &QueueItem) -> Option<&str> {
    (item.queue == "followUp")
        .then(|| plain_text(item))
        .flatten()
}

fn plain_text(item: &QueueItem) -> Option<&str> {
    if !can_take_node_item(item) {
        return None;
    }
    let text = match node_item_content(item) {
        None => &item.text,
        Some(Value::String(text)) => text,
        Some(Value::Array(blocks)) => {
            let [block] = blocks.as_slice() else {
                return None;
            };
            if block["type"] != "text" {
                return None;
            }
            block["text"].as_str()?
        }
        _ => return None,
    };
    (!text.trim().is_empty() && !text.trim_start().starts_with('/')).then_some(text)
}

fn node_item_preview(item: &QueueItem) -> Option<&str> {
    queue_preview_line(&item.text).or_else(|| {
        let content = node_item_content(item)?;
        if let Some(text) = content.as_str() {
            queue_preview_line(text)
        } else {
            content
                .as_array()?
                .iter()
                .find_map(|block| queue_preview_line(block.get("text")?.as_str()?))
        }
    })
}

fn can_take_node_item(item: &QueueItem) -> bool {
    if !user_queue_item(item) {
        return false;
    }
    let Some(content) = node_item_content(item) else {
        return item.message.as_ref().is_none_or(Value::is_null) && !item.text.trim().is_empty();
    };
    if content.is_string() {
        return node_item_preview(item).is_some();
    }
    content.as_array().is_some_and(|blocks| {
        let mut image = false;
        blocks.iter().all(|block| match block["type"].as_str() {
            Some("text") => block["text"].is_string(),
            Some("image")
                if block["data"].as_str().is_some_and(|data| !data.is_empty())
                    && block["mimeType"]
                        .as_str()
                        .or_else(|| block["mediaType"].as_str())
                        .is_some() =>
            {
                image = true;
                true
            }
            _ => false,
        }) && (image || node_item_preview(item).is_some())
    })
}

struct DeferredPrompt {
    record: Option<PathBuf>,
    id: u64,
    message: QueuedMessage,
    label: String,
    priority: bool,
    stage: DeferredStage,
}

impl DeferredPrompt {
    fn send_feedback(&self, submitting: bool) -> Option<SendFeedback> {
        match (&self.stage, self.priority, submitting) {
            (DeferredStage::Waiting, true, _) => Some(SendFeedback::WaitingForTurn),
            (DeferredStage::Sending, true, true) => Some(SendFeedback::Sending),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendFeedback {
    WaitingForTurn,
    Sending,
}

#[derive(Debug, PartialEq, Eq)]
enum DeferredStage {
    Recovered,
    Waiting,
    Sending,
    Paused,
}

#[derive(Clone)]
enum QueueEntry {
    Node(String),
    Deferred(u64),
}

fn queue_preview_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

#[derive(Debug, PartialEq)]
enum QueuePicture<'a> {
    Encoded(&'a str, &'a str, Option<&'a Arc<PromptBlock>>),
    Bytes(&'a Arc<[u8]>),
    Staged(&'a str),
}

fn encoded_picture<'a>(
    mime: &'a str,
    data: &'a str,
    shared: Option<&'a Arc<PromptBlock>>,
) -> Option<QueuePicture<'a>> {
    (!data.is_empty()
        && (matches!(mime, "" | "application/octet-stream")
            || message_attachments::image_format(mime).is_some()))
    .then_some(QueuePicture::Encoded(mime, data, shared))
}

fn staged_picture(text: &str) -> Option<QueuePicture<'_>> {
    let (name, path) = project_attachment(text)?;
    message_attachments::is_raster_filename(name).then_some(QueuePicture::Staged(path))
}

fn queued_images(content: &Value) -> impl Iterator<Item = QueuePicture<'_>> {
    content
        .as_array()
        .map_or(std::slice::from_ref(content), Vec::as_slice)
        .iter()
        .filter_map(|block| {
            if block["type"] == "text" {
                return staged_picture(block["text"].as_str()?);
            }
            if !work_core::api::events::has_image_content(block) {
                return None;
            }
            let mime = block["mimeType"]
                .as_str()
                .or_else(|| block["mediaType"].as_str())
                .unwrap_or_default();
            encoded_picture(mime, block["data"].as_str()?, None)
        })
}

const MAX_DEFERRED_PROMPTS: usize = 8;

// A steer ACK reserves a transcript ID before the next tool boundary. Keep
// the preview out of durable history, edit/fork targets and the follow-up list.
struct ImmediateMessage {
    id: String,
    row: Row,
}

impl ImmediateMessage {
    fn new(id: &str, text: &str, files: Vec<Attachment>) -> Self {
        let mut text = skill_prompt::preview(text).into_owned();
        let attachments = if files.is_empty() {
            message_attachments::user_attachments(&mut text, Vec::new())
        } else {
            files
                .into_iter()
                .map(message_attachments::UserAttachment::from)
                .collect()
        };
        Self {
            id: id.to_owned(),
            row: Row::User {
                key: format!("immediate/{id}"),
                durable_key: false,
                entry_id: None,
                sent_time: None,
                view: super::transcript_rows::MessageMarkdown::new(markdown::present(&text)),
                text,
                attachments,
            },
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    restored: HashSet<usize>,
    recalls: HashMap<usize, PathBuf>,
    workers: HashMap<usize, gpui::Task<()>>,
    deferred: HashMap<usize, VecDeque<DeferredPrompt>>,
    next_deferred_id: u64,
    collapsed: bool,
    requests: HashMap<usize, Request>,
    notices: HashMap<usize, String>,
    skipped_resume: HashSet<usize>,
    snapshot: Option<QueueSnapshot>,
    // Only the current node snapshot can resolve these entry/ordinal pairs.
    // The mounted swatches own the payloads, so hiding them releases the bytes.
    node_images: RefCell<HashMap<(String, usize), Weak<PromptBlock>>>,
    immediate: Vec<ImmediateMessage>,
    read: Option<AbortHandle>,
    read_revision: u64,
    read_failed: bool,
}

impl Panel {
    pub(super) fn restore_local(&mut self, snapshot: &crate::data::Snapshot, index: usize) {
        let Some(dir) = storage::directory(snapshot, index) else {
            return;
        };
        if !self.restored.insert(index) {
            return;
        }
        self.restore_records(index, &dir);
    }

    fn restore_records(&mut self, index: usize, dir: &std::path::Path) {
        let Ok(records) = storage::records(dir) else {
            self.notices.insert(index, "无法读取本机后续消息。".into());
            return;
        };
        for path in records {
            let Ok(message) = storage::load(&path) else {
                self.notices
                    .insert(index, "部分本机后续消息损坏，已保留原文件。".into());
                continue;
            };
            let label = queue_preview_line(&message.text)
                .unwrap_or("附件")
                .to_owned();
            self.push_record(
                index,
                message,
                label,
                false,
                DeferredStage::Recovered,
                Some(path),
            );
        }
    }

    pub(super) fn forget_session(&mut self, snapshot: &crate::data::Snapshot, index: usize) {
        self.workers.remove(&index);
        self.deferred.remove(&index);
        self.recalls.remove(&index);
        self.requests.remove(&index);
        if let Some(dir) = storage::directory(snapshot, index)
            && let Ok(records) = storage::records(&dir)
        {
            for path in records {
                self.remove_record(index, Some(path));
            }
        }
    }

    fn remove_record(&mut self, index: usize, path: Option<PathBuf>) {
        if let Some(path) = path
            && let Err(e) = std::fs::remove_file(path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            self.notices.insert(
                index,
                "无法清理本机记录。重启后请核对历史，避免重复发送。".into(),
            );
        }
    }

    fn node_item(&self, id: &str) -> Option<&QueueItem> {
        self.snapshot
            .as_ref()?
            .items
            .iter()
            .find(|item| item.entry_id == id && user_queue_item(item))
    }

    fn node_image(&self, id: &str, ordinal: usize, mime: &str, data: &str) -> Arc<PromptBlock> {
        let mut images = self.node_images.borrow_mut();
        let slot = images.entry((id.to_owned(), ordinal)).or_default();
        if let Some(block) = slot.upgrade() {
            return block;
        }
        let block = Arc::new(PromptBlock::Image {
            mime_type: mime.to_owned(),
            data: if data.len() <= message_attachments::MAX_IMAGE_BYTES.div_ceil(3) * 4 {
                data.to_owned()
            } else {
                String::new()
            },
        });
        *slot = Arc::downgrade(&block);
        block
    }

    fn entry_images<'a>(
        &'a self,
        index: usize,
        entry: &QueueEntry,
    ) -> Box<dyn Iterator<Item = QueuePicture<'a>> + 'a> {
        match entry {
            QueueEntry::Node(id) => Box::new(
                self.node_item(id)
                    .and_then(node_item_content)
                    .into_iter()
                    .flat_map(queued_images),
            ),
            QueueEntry::Deferred(id) => Box::new(
                self.deferred
                    .get(&index)
                    .and_then(|entries| entries.iter().find(|entry| entry.id == *id))
                    .into_iter()
                    .flat_map(|entry| entry.message.images()),
            ),
        }
    }

    #[cfg(test)]
    fn push_deferred(
        &mut self,
        index: usize,
        message: QueuedMessage,
        label: String,
        priority: bool,
        stage: DeferredStage,
    ) {
        self.push_record(index, message, label, priority, stage, None);
    }

    fn push_record(
        &mut self,
        index: usize,
        message: QueuedMessage,
        label: String,
        priority: bool,
        stage: DeferredStage,
        record: Option<PathBuf>,
    ) {
        self.next_deferred_id = self.next_deferred_id.wrapping_add(1);
        let entry = DeferredPrompt {
            record,
            id: self.next_deferred_id,
            message,
            label,
            priority,
            stage,
        };
        let queue = self.deferred.entry(index).or_default();
        if priority {
            let position = usize::from(
                queue
                    .front()
                    .is_some_and(|first| first.stage == DeferredStage::Sending),
            );
            queue.insert(position, entry);
        } else if entry.stage == DeferredStage::Waiting
            && let Some(pos) = queue
                .iter()
                .position(|e| e.stage == DeferredStage::Recovered)
        {
            queue.insert(pos, entry);
        } else {
            queue.push_back(entry);
        }
    }

    fn sending_now(&self, index: usize, id: u64) -> bool {
        matches!(self.requests.get(&index).map(|r| &r.action), Some(Action::SendNow(target)) if *target == id)
    }

    fn finish_immediate(&mut self, index: usize, id: u64, accepted: bool) -> Option<QueuedMessage> {
        let items = self.deferred.get_mut(&index)?;
        let position = items.iter().position(|item| item.id == id)?;
        if !accepted {
            items[position].stage = DeferredStage::Paused;
            return None;
        }
        let item = items.remove(position)?;
        if items.is_empty() {
            self.deferred.remove(&index);
        }
        self.remove_record(index, item.record);
        Some(item.message)
    }

    fn prioritize(&mut self, index: usize, id: u64) -> bool {
        let Some(queue) = self.deferred.get_mut(&index) else {
            return false;
        };
        let Some(position) = queue
            .iter()
            .position(|entry| entry.id == id && entry.stage != DeferredStage::Sending)
        else {
            return false;
        };
        let mut entry = queue.remove(position).expect("queue position was checked");
        if let Some(path) = &mut entry.record
            && storage::prioritize(path).is_err()
        {
            queue.insert(position, entry);
            self.notices.insert(index, "无法保存本机消息顺序。".into());
            return false;
        }
        entry.priority = true;
        entry.stage = DeferredStage::Waiting;
        let position = usize::from(
            queue
                .front()
                .is_some_and(|first| first.stage == DeferredStage::Sending),
        );
        queue.insert(position, entry);
        true
    }

    fn take_deferred(&mut self, index: usize, position: usize) -> Option<DeferredPrompt> {
        let entries = self.deferred.get_mut(&index)?;
        let entry = entries.remove(position)?;
        if entries.is_empty() {
            self.deferred.remove(&index);
        } else if position == 0
            && entry.stage == DeferredStage::Paused
            && !entries[0].priority
            && entries[0].stage == DeferredStage::Waiting
        {
            entries[0].stage = DeferredStage::Paused;
        }
        self.remove_record(index, entry.record.clone());
        Some(entry)
    }

    fn waiting(&self, index: usize) -> Option<&DeferredPrompt> {
        self.deferred
            .get(&index)?
            .front()
            .filter(|entry| entry.stage == DeferredStage::Waiting)
    }

    // Explicit priority is a new prompt. Ordinary follow-ups yield to both
    // unfinished node work and a pending resume, even after navigation.
    fn can_dispatch(
        &self,
        index: usize,
        controls: &SessionControls,
        snapshot: Option<&QueueSnapshot>,
    ) -> bool {
        controls.send
            && self.waiting(index).is_some_and(|entry| {
                entry.priority
                    || ((controls.resume_pending.is_none() || self.skipped_resume.contains(&index))
                        && (!controls.queue_read
                            || snapshot.is_some_and(|q| q.count == 0 && q.items.is_empty())))
            })
    }

    pub(super) fn has_deferred(&self, index: usize) -> bool {
        self.deferred.contains_key(&index)
    }

    pub(super) fn blocks_composer_send(&self, index: usize) -> bool {
        self.deferred
            .get(&index)
            .and_then(VecDeque::front)
            .is_some_and(|entry| {
                matches!(entry.stage, DeferredStage::Sending | DeferredStage::Waiting)
            })
    }

    pub(super) fn pause_deferred(&mut self, index: usize) {
        if let Some(entry) = self
            .deferred
            .get_mut(&index)
            .into_iter()
            .flatten()
            .find(|entry| entry.stage == DeferredStage::Waiting)
        {
            entry.stage = DeferredStage::Paused;
        }
    }

    pub(super) fn finish_deferred(&mut self, index: usize, accepted: bool) {
        let Some(queue) = self.deferred.get_mut(&index) else {
            return;
        };
        let Some(entry) = queue
            .front_mut()
            .filter(|entry| entry.stage == DeferredStage::Sending)
        else {
            return;
        };
        if accepted {
            let path = queue.pop_front().and_then(|item| item.record);
            if queue.is_empty() {
                self.deferred.remove(&index);
            }
            self.remove_record(index, path);
        } else {
            entry.stage = DeferredStage::Paused;
        }
    }

    pub(super) fn enqueue_unconfirmed(&self, index: usize) -> bool {
        self.requests
            .get(&index)
            .is_some_and(|request| request.action.submits_draft())
    }

    pub(super) fn operation_pending(&self, index: usize) -> bool {
        self.requests.contains_key(&index)
    }

    pub(super) fn resuming(&self, index: usize) -> bool {
        self.requests.get(&index).is_some_and(|request| {
            matches!(request.action, Action::Resume { .. })
                && matches!(request.stage, Stage::Sending | Stage::Running)
                && !request.settled
        })
    }

    fn recalling_to_send(&self, index: usize, id: &str) -> bool {
        self.requests.get(&index).is_some_and(|request| {
            matches!(request.stage, Stage::Sending)
                && matches!(
                    &request.action,
                    Action::Cancel {
                        entry,
                        purpose: Cancellation::SendNext(_),
                    } if entry == id
                )
        })
    }

    pub(super) fn immediate_rows(&self) -> impl Iterator<Item = &Row> + Clone {
        self.immediate.iter().map(|item| &item.row)
    }

    fn show_immediate(&mut self, id: &str, message: QueuedMessage, history: &[Value]) {
        if history
            .iter()
            .any(|entry| canonical_entry_id(entry) == Some(id))
        {
            return;
        }
        let sent = ImmediateMessage::new(id, &message.text, message.attachments);
        // A concurrent queue read may have supplied only a shortened preview.
        if let Some(preview) = self.immediate.iter_mut().find(|item| item.id == id) {
            *preview = sent;
        } else {
            self.immediate.push(sent);
        }
    }

    fn remove_delivered(&mut self, history: &[Value]) {
        if self.immediate.is_empty() && self.snapshot.as_ref().is_none_or(|q| q.items.is_empty()) {
            return;
        }
        // Delivery may precede either the ACK or a stale queue read. Match
        // reserved IDs only, since multiple messages can have identical text.
        let delivered: HashSet<_> = history.iter().filter_map(canonical_entry_id).collect();
        self.immediate
            .retain(|item| !delivered.contains(item.id.as_str()));
        if let Some(snapshot) = &mut self.snapshot {
            let before = snapshot.items.len();
            snapshot
                .items
                .retain(|item| !delivered.contains(item.entry_id.as_str()));
            snapshot.count = snapshot
                .count
                .saturating_sub((before - snapshot.items.len()) as u64);
        }
    }

    fn replace_snapshot(&mut self, snapshot: QueueSnapshot, history: &[Value], busy: bool) {
        self.node_images.get_mut().clear();
        self.snapshot = Some(snapshot);
        self.remove_delivered(history);
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        // A steer can disappear from the node queue just before message_start.
        // Keep it visible across that gap, until delivery or a settled refresh.
        self.immediate.retain(|entry| {
            snapshot
                .items
                .iter()
                .find(|item| item.entry_id == entry.id)
                .map_or(busy, user_queue_item)
        });
        for item in &snapshot.items {
            if item.queue == "steer"
                && !item.entry_id.trim().is_empty()
                && !self.immediate.iter().any(|entry| entry.id == item.entry_id)
                && let Some(text) = plain_text(item)
            {
                self.immediate
                    .push(ImmediateMessage::new(&item.entry_id, text, Vec::new()));
            }
        }
    }

    fn follow_ups(&self) -> impl Iterator<Item = &QueueItem> {
        self.snapshot
            .iter()
            .flat_map(|snapshot| &snapshot.items)
            .filter(|item| user_queue_item(item))
            .filter(|item| !self.immediate.iter().any(|entry| entry.id == item.entry_id))
    }

    // Dispatch still uses the full node snapshot, including pending steers.
    fn follow_up_count(&self) -> Option<u64> {
        let snapshot = self.snapshot.as_ref()?;
        let hidden = snapshot.items.len() - self.follow_ups().count();
        Some(snapshot.count.saturating_sub(hidden as u64))
    }

    pub(super) fn local_count(&self, index: usize) -> usize {
        self.deferred.get(&index).map_or(0, VecDeque::len)
    }

    pub(super) fn pending_count(&self) -> Option<u64> {
        (!self.read_failed).then_some(self.follow_up_count()?)
    }

    fn has_messages(&self, index: usize) -> bool {
        self.has_deferred(index)
            || self.follow_up_count().is_some_and(|count| count > 0)
            || self.follow_ups().next().is_some()
    }

    // Other clients can enqueue or withdraw messages without a run event.
    // Keep watching nonempty node queues after settlement, but never poll
    // just because this desktop has a local draft or deferred message.
    fn should_poll(&self, controls: &SessionControls) -> bool {
        controls.queue_read
            && self.read.is_none()
            && (controls.busy
                || self
                    .snapshot
                    .as_ref()
                    .is_some_and(|queue| queue.count > 0 || !queue.items.is_empty()))
    }

    fn shows_panel(&self, index: usize) -> bool {
        self.has_messages(index) || self.read_failed || self.notice(index).is_some()
    }

    pub(super) fn select(&mut self) {
        for request in self.requests.values_mut() {
            request.invalidate_redirect();
        }
        self.collapsed = false;
        self.node_images.get_mut().clear();
        self.snapshot = None;
        self.immediate.clear();
        self.read_failed = false;
        self.cancel_read();
    }

    fn cancel_read(&mut self) {
        self.read_revision = self.read_revision.wrapping_add(1);
        if let Some(read) = self.read.take() {
            read.abort();
        }
    }

    pub(super) fn pending(&self, index: usize, pending: &mut PendingRequests) {
        if let Some(request) = self.requests.get(&index) {
            pending.submitting |= matches!(request.stage, Stage::Preparing | Stage::Sending);
            pending.uncertain |= matches!(request.stage, Stage::Unknown(_));
            pending.awaiting_reply |= matches!(request.stage, Stage::Running);
        }
    }

    pub(super) fn observe(&mut self, index: usize, frame: &SessionFrame) {
        if (frame.projection.connection != ConnectionState::Online
            || matches!(
                frame.event.as_str(),
                "agent_start" | "agent_settled" | "connection_online" | "resync_required"
            ))
            && let Some(request) = self.requests.get_mut(&index)
        {
            request.invalidate_redirect();
        }
        if frame.projection.connection != ConnectionState::Online {
            self.cancel_read();
            return;
        }
        if matches!(
            frame.event.as_str(),
            "message_start" | "message_end" | "" | "connection_online"
        ) {
            self.remove_delivered(&frame.history);
        }
        self.observe_session(index, frame);
    }

    fn observe_session(&mut self, index: usize, frame: &SessionFrame) {
        if matches!(
            frame.event.as_str(),
            "agent_settled" | "" | "connection_online"
        ) && matches!(
            frame.projection.phase,
            RunPhase::Settled(SettlementOutcome::Interrupted | SettlementOutcome::Suspended)
        ) {
            self.pause_deferred(index);
        }
        if !frame.pending_resume || frame.event == "agent_settled" {
            self.skipped_resume.remove(&index);
        }
        let Some(request) = self.requests.get_mut(&index) else {
            return;
        };
        let Action::Resume { after } = request.action else {
            return;
        };
        // A fresh snapshot may be the first observation after the user returns.
        // The terminal state from before resume must not complete this request.
        let newer = after
            .zip(frame.projection.cursor)
            .is_some_and(|(start, cursor)| cursor > start);
        match frame.projection.phase {
            RunPhase::Settled(_)
                if (request.saw_activity
                    || newer && (!frame.pending_resume || frame.event == "agent_settled"))
                    && matches!(
                        frame.event.as_str(),
                        "agent_settled" | "connection_online" | ""
                    ) =>
            {
                request.settled = true;
                if matches!(request.stage, Stage::Running) {
                    self.requests.remove(&index);
                }
            }
            RunPhase::Ready | RunPhase::Settled(_) => {}
            _ if newer || !matches!(frame.event.as_str(), "" | "access" | "connection_online") => {
                request.saw_activity = true;
            }
            _ => {}
        }
    }

    pub(super) fn clear_notice(&mut self, index: usize) {
        self.notices.remove(&index);
    }

    pub(super) fn notice(&self, index: usize) -> Option<&str> {
        if let Some(request) = self.requests.get(&index) {
            if request.checking {
                return Some("正在核对队列操作回执…");
            }
            return match request.stage {
                Stage::Preparing => Some("正在准备立即发送的附件…"),
                Stage::Sending if !matches!(request.action, Action::Resume { .. }) => {
                    Some("正在等待节点确认队列操作…")
                }
                Stage::Unknown(Some(_)) => Some("队列操作结果未知，请核对回执。"),
                Stage::Unknown(None) => Some("队列操作结果未知，尚无可核对的回执。"),
                Stage::Sending | Stage::Running => None,
            };
        }
        self.notices.get(&index).map(String::as_str)
    }
}

impl Shell {
    pub(super) fn poll_selected_queue(&mut self, cx: &mut Context<Self>) {
        if self.queue.should_poll(&self.session_controls()) {
            self.refresh_queue(cx);
        }
    }

    pub(super) fn refresh_queue(&mut self, cx: &mut Context<Self>) {
        let (Some(node), Some(index), Some(frame)) =
            (&self.node, self.session, &self.runtime.frame)
        else {
            return;
        };
        if !self.session_controls().queue_read {
            return;
        }
        let read = node.read_queue(frame.session_id.clone());
        self.queue.cancel_read();
        let revision = self.queue.read_revision;
        self.queue.read = Some(read.abort_handle());
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, move |shell, cx| {
                if shell.session != Some(index) || shell.queue.read_revision != revision {
                    return;
                }
                shell.queue.read = None;
                shell.queue.read_failed = match result {
                    Ok(Ok(snapshot)) => {
                        let busy = shell.session_controls().busy;
                        // A running task with an unchanged queue needs neither a
                        // redraw nor dispatch. Idle reads still reconcile steers.
                        if busy
                            && !shell.queue.read_failed
                            && shell.queue.snapshot.as_ref() == Some(&snapshot)
                        {
                            return;
                        }
                        let history = shell
                            .runtime
                            .frame
                            .as_ref()
                            .map_or(&[][..], |frame| frame.history.as_slice());
                        shell.queue.replace_snapshot(snapshot, history, busy);
                        false
                    }
                    _ => true,
                };
                shell.send_deferred_prompt(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn queue_available(&self, controls: &SessionControls) -> bool {
        controls.queue
            && self
                .session
                .is_some_and(|index| !self.queue.requests.contains_key(&index))
    }

    pub(super) fn draft_action(&self, controls: &SessionControls) -> DraftAction {
        let Some((index, frame)) = self.session.zip(self.runtime.frame.as_ref()) else {
            return DraftAction::Blocked;
        };
        let key = DraftKey::Session(index);
        let Some(draft) = self.drafts.get(&key) else {
            return DraftAction::Blocked;
        };
        let running = !matches!(
            frame.projection.phase,
            RunPhase::Ready | RunPhase::Settled(_)
        );
        let attachments = !draft.attachments.is_empty();
        let ready = draft.can_send()
            && !self.drafts.loading_attachments(key)
            && (!attachments || self.supports_attachments())
            && if running {
                self.queue_available(controls) && self.pending_text_question().is_none()
            } else {
                !self.queue.blocks_composer_send(index)
            };
        controls.draft_action(&ComposerDraft {
            ready,
            running,
            attachments,
            local_delivery: frame.access.as_ref().is_some_and(|access| {
                access.descriptor.supports("prompt") && access.supports_command("prompt")
            }),
            backlog: self.queue.has_deferred(index),
            pending_model: self.composer.config.has_pending_choices(Some(index)),
        })
    }

    pub(super) fn can_enqueue(&self, controls: &SessionControls) -> bool {
        matches!(
            self.draft_action(controls),
            DraftAction::Queue | DraftAction::Defer
        )
    }

    fn immediate_available(&self, controls: &SessionControls) -> bool {
        self.queue_available(controls)
            && !self.composer.config.has_pending_choices(self.session)
            && self.runtime.frame.as_ref().is_some_and(|frame| {
                frame.dialogs.is_empty()
                    && frame.projection.compaction_active != Some(true)
                    && matches!(
                        frame.projection.phase,
                        RunPhase::Accepted | RunPhase::Preparing | RunPhase::Text | RunPhase::Tool
                    )
            })
    }

    fn send_local_now(&mut self, index: usize, id: u64, cx: &mut Context<Self>) {
        if self.session != Some(index) || !self.immediate_available(&self.session_controls()) {
            return;
        }
        let directory = self.local_attachment_directory(index);
        let Some(entry) = self
            .queue
            .deferred
            .get_mut(&index)
            .and_then(|items| items.iter_mut().find(|entry| entry.id == id))
            .filter(|entry| {
                matches!(entry.stage, DeferredStage::Waiting | DeferredStage::Paused)
                    && entry.message.can_send_now(directory.is_some())
            })
        else {
            return;
        };
        // Keep the durable copy, excluded from automated dispatch until the ACK.
        entry.stage = DeferredStage::Paused;
        let text = entry.message.text.clone();
        if entry.message.attachments.is_empty() {
            self.dispatch_steer(index, id, text, cx);
            return;
        }
        let items = entry.message.attachments.clone();
        self.queue
            .requests
            .insert(index, Request::new(Action::SendNow(id), Stage::Preparing));
        cx.notify();
        let prepare = cx.background_executor().spawn(async move {
            let result = super::attachments::prepare_steer(text, items, directory.as_ref());
            (directory, result)
        });
        cx.spawn(async move |this, cx| {
            let (directory, result) = prepare.await;
            let _ = this.update(cx, |shell, cx| {
                if !shell.queue.sending_now(index, id) {
                    return;
                }
                let Some(request) = shell.queue.requests.remove(&index) else {
                    return;
                };
                let reason = match result {
                    Err(error) => error,
                    Ok(text)
                        if !request.settled
                            && shell.session == Some(index)
                            && shell.local_attachment_directory(index) == directory
                            && shell.immediate_available(&shell.session_controls()) =>
                    {
                        shell.dispatch_steer(index, id, text, cx);
                        return;
                    }
                    Ok(_) => shell
                        .tr(
                            "任务状态已变化，附件消息已保留，未立即发送。",
                            "Task changed. The message and attachments were kept locally.",
                        )
                        .to_owned(),
                };
                shell.queue.notices.insert(index, reason);
                cx.notify();
            });
        })
        .detach();
    }

    fn dispatch_steer(&mut self, index: usize, id: u64, text: String, cx: &mut Context<Self>) {
        self.show_latest_messages();
        self.track_queue_operation(
            index,
            Action::SendNow(id),
            move |node, session| node.send_now(session, text),
            Action::immediate_admission,
            cx,
        );
    }

    fn save_local_message(
        &mut self,
        index: usize,
        message: &QueuedMessage,
        priority: bool,
    ) -> Option<PathBuf> {
        let Some(dir) = storage::directory(&self.snapshot, index) else {
            self.queue.notices.insert(
                index,
                self.tr(
                    "无法确认节点身份或本机存储位置，未移动消息。",
                    "No verified node or local storage. Message unchanged.",
                )
                .into(),
            );
            return None;
        };
        match storage::save(&dir, message, priority) {
            Ok(path) => Some(path),
            Err(error) => {
                self.queue.notices.insert(
                    index,
                    format!("无法保存本机后续消息，原消息已保留。{error}"),
                );
                None
            }
        }
    }

    pub(super) fn enqueue(&mut self, cx: &mut Context<Self>) {
        let route = self.draft_action(&self.session_controls());
        if !matches!(route, DraftAction::Queue | DraftAction::Defer) {
            return;
        }
        let key = self.draft_key();
        let Some((index, draft)) = self.session.zip(self.drafts.get(&key)) else {
            return;
        };
        let message = draft.message();
        let submitted = draft.submitted();
        if route == DraftAction::Queue {
            let action = Action::Enqueue(submitted);
            let payload = json!({"type":action.command(),"message":message,"deliverAs":"followUp"});
            self.start_queue_operation(index, action, payload, cx);
            return;
        }
        let result = if self.queue.local_count(index) >= MAX_DEFERRED_PROMPTS {
            Err(self
                .tr("本机后续消息已满。", "The desktop queue is full.")
                .to_owned())
        } else {
            self.attachment_prompt(index, message.clone(), &draft.attachments)
        };
        if let Err(error) = result {
            self.drafts.edit(key).attachment_notice = Some(error);
            cx.notify();
            return;
        }
        let label = self.queued_label(&message);
        let message = QueuedMessage {
            text: message,
            attachments: draft.attachments.clone(),
        };
        let Some(record) = self.save_local_message(index, &message, false) else {
            cx.notify();
            return;
        };
        self.queue.push_record(
            index,
            message,
            label,
            false,
            DeferredStage::Waiting,
            Some(record),
        );
        let draft = self.drafts.edit(key);
        draft.clear_submitted(submitted);
        draft.attachment_notice = None;
        self.queue.notices.remove(&index);
        self.drafts.persist(key, &self.queue);
        cx.notify();
    }

    fn queued_label(&self, text: &str) -> String {
        queue_preview_line(text)
            .unwrap_or_else(|| self.tr("附件", "Attachments"))
            .to_owned()
    }

    pub(super) fn send_deferred_prompt(&mut self, cx: &mut Context<Self>) {
        self.apply_pending_config(cx);
        let Some(index) = self.session else { return };
        let snapshot = self
            .queue
            .snapshot
            .as_ref()
            .filter(|_| self.queue.read.is_none() && !self.queue.read_failed);
        if !self
            .queue
            .can_dispatch(index, &self.session_controls(), snapshot)
        {
            return;
        }
        let Some(frame) = &self.runtime.frame else {
            return;
        };
        self.dispatch_deferred(
            index,
            self.supports_attachments(),
            frame.projection.cursor,
            frame.settlement.clone(),
            cx,
        );
    }

    fn dispatch_deferred(
        &mut self,
        index: usize,
        attachments: bool,
        cursor: Option<u64>,
        settlement: Option<Arc<work_client::SessionSettlement>>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.queue.waiting(index) else {
            return;
        };
        let input = self.attachment_prompt_for(
            index,
            entry.message.text.clone(),
            &entry.message.attachments,
            attachments,
        );
        let entry = self
            .queue
            .deferred
            .get_mut(&index)
            .and_then(VecDeque::front_mut)
            .expect("queue head was checked");
        match input {
            Ok(input) => {
                entry.stage = DeferredStage::Sending;
                self.dispatch_prompt(index, input, false, cursor, settlement, cx);
            }
            Err(error) => {
                entry.stage = DeferredStage::Paused;
                self.queue.notices.insert(index, error);
                cx.notify();
            }
        }
    }

    fn deferred_row_action(
        &mut self,
        index: usize,
        id: u64,
        action: RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session != Some(index) {
            return;
        }
        if self.queue.sending_now(index, id) {
            return;
        }
        if matches!(action, RowAction::SendNow { .. }) {
            self.send_local_now(index, id, cx);
            return;
        }
        if matches!(action, RowAction::Send { .. }) {
            if self.queue.prioritize(index, id) {
                self.queue.clear_notice(index);
                self.send_deferred_prompt(cx);
            }
            cx.notify();
            return;
        }
        let Some(entries) = self.queue.deferred.get_mut(&index) else {
            return;
        };
        let Some(position) = entries
            .iter()
            .position(|entry| entry.id == id && entry.stage != DeferredStage::Sending)
        else {
            return;
        };
        if matches!(action, RowAction::Edit) {
            let key = DraftKey::Session(index);
            let draft = self.drafts.edit(key);
            if let Err(error) = entries[position].message.restore(draft) {
                self.queue.notices.insert(index, error);
                cx.notify();
                return;
            }
            self.focus_composer(window);
            self.drafts.persist(key, &self.queue);
        }
        self.queue.clear_notice(index);
        self.queue.take_deferred(index, position);
        self.send_deferred_prompt(cx);
        cx.notify();
    }

    fn queued_row_available(
        &self,
        index: usize,
        item: &QueueItem,
        controls: &SessionControls,
    ) -> bool {
        controls.cancel_queued
            && !self.queue.operation_pending(index)
            && !self.queue.read_failed
            && matches!(item.status.as_deref(), None | Some("queued" | "pending"))
    }

    fn queue_row_action(
        &mut self,
        index: usize,
        entry: QueueEntry,
        action: RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = match entry {
            QueueEntry::Deferred(id) => {
                self.deferred_row_action(index, id, action, window, cx);
                return;
            }
            QueueEntry::Node(id) => id,
        };
        let controls = self.session_controls();
        let Some(item) = self.queue.node_item(&id).filter(|item| {
            self.session == Some(index) && self.queued_row_available(index, item, &controls)
        }) else {
            return;
        };
        let purpose = match action {
            RowAction::SendNow { .. } => {
                if !self.immediate_available(&controls) {
                    return;
                }
                let Some(text) = immediate_node_text(item) else {
                    return;
                };
                Cancellation::SendNow(QueuedMessage {
                    text: text.to_owned(),
                    attachments: Vec::new(),
                })
            }
            RowAction::Remove => Cancellation::Remove,
            RowAction::Edit | RowAction::Send { .. } => {
                let Some(message) = QueuedMessage::from_node(item) else {
                    return;
                };
                if matches!(action, RowAction::Edit) {
                    self.focus_composer(window);
                    Cancellation::Restore(message)
                } else {
                    Cancellation::SendNext(message)
                }
            }
        };
        self.cancel_queued(index, id, purpose, cx);
    }

    fn cancel_queued(
        &mut self,
        index: usize,
        entry: String,
        purpose: Cancellation,
        cx: &mut Context<Self>,
    ) {
        // Checkpoint before the node can remove its copy, including a lost cancellation ACK.
        if let Cancellation::SendNext(message)
        | Cancellation::Restore(message)
        | Cancellation::SendNow(message) = &purpose
        {
            let Some(path) = self.save_local_message(index, message, true) else {
                cx.notify();
                return;
            };
            self.queue.recalls.insert(index, path);
        }
        let payload = json!({"type":"cancel_queued","entryId":entry});
        self.start_queue_operation(index, Action::Cancel { entry, purpose }, payload, cx);
    }

    pub(super) fn can_resume_from_composer(&self, controls: &SessionControls) -> bool {
        let key = self.draft_key();
        controls.resume_pending == Some(true)
            && self.session.is_some_and(|index| {
                !self.queue.operation_pending(index) && !self.queue.skipped_resume.contains(&index)
            })
            && !self.drafts.loading_attachments(key)
            && self
                .drafts
                .get(&key)
                .is_none_or(|draft| !draft.has_content() && draft.input.is_committed())
    }

    pub(super) fn resume_from_composer(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self
            .session
            .filter(|_| self.can_resume_from_composer(&self.session_controls()))
        else {
            return;
        };
        let action = Action::Resume {
            after: self
                .runtime
                .frame
                .as_ref()
                .and_then(|frame| frame.projection.cursor),
        };
        self.start_queue_operation(index, action, json!({"type":"resume_pending"}), cx);
    }

    fn start_queue_operation(
        &mut self,
        index: usize,
        action: Action,
        payload: Value,
        cx: &mut Context<Self>,
    ) {
        self.track_queue_operation(
            index,
            action,
            move |node, session| node.queue_command(session, payload),
            Action::admission,
            cx,
        );
    }

    fn track_queue_operation<T: 'static>(
        &mut self,
        index: usize,
        action: Action,
        start: impl FnOnce(
            &crate::data::Node,
            String,
        ) -> tokio::task::JoinHandle<Result<T, ClientError>>,
        admit: fn(&Action, T) -> Option<Result<Admission, String>>,
        cx: &mut Context<Self>,
    ) {
        let (Some(node), Some(session)) = (&self.node, self.snapshot.sessions.get(index)) else {
            return;
        };
        let enqueue = action.submits_draft();
        self.queue.notices.remove(&index);
        self.queue
            .requests
            .insert(index, Request::new(action, Stage::Sending));
        if enqueue {
            self.drafts
                .persist(super::DraftKey::Session(index), &self.queue);
        }
        let task = start(node, session.id.clone());
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, move |shell, cx| {
                let Some(request) = shell.queue.requests.get_mut(&index) else {
                    return;
                };
                let outcome = match reply {
                    Ok(Ok(reply)) => admit(&request.action, reply),
                    Ok(Err(ClientError::OperationOutcomeUnknown { operation })) => {
                        request.stage = Stage::Unknown(Some(operation));
                        cx.notify();
                        return;
                    }
                    Ok(Err(error)) => session_action::rejection(&error).map(Err),
                    _ => None,
                };
                if let Some(outcome) = outcome {
                    shell.finish_queue_operation(index, outcome, cx);
                } else {
                    request.stage = Stage::Unknown(None);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_queue_operation(
        &mut self,
        index: usize,
        outcome: Result<Admission, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut request) = self.queue.requests.remove(&index) else {
            return;
        };
        let mut recall = self.queue.recalls.remove(&index);
        match outcome {
            Ok(Admission::Immediate(entry_id)) => {
                if let Action::SendNow(id) = request.action
                    && let Some(message) = self.queue.finish_immediate(index, id, true)
                    && self.session == Some(index)
                {
                    let history = self
                        .runtime
                        .frame
                        .as_ref()
                        .map_or(&[][..], |frame| frame.history.as_slice());
                    self.queue.show_immediate(&entry_id, message, history);
                }
            }
            Ok(Admission::Complete) => {
                match request.action {
                    Action::SendNow(_) => unreachable!("steer requires an entry ID"),
                    Action::Enqueue(submitted) => {
                        self.request_session_catalog_refresh();
                        self.drafts
                            .edit(super::DraftKey::Session(index))
                            .clear_submitted(submitted);
                    }
                    Action::Cancel { entry, purpose } => {
                        if self.session == Some(index)
                            && let Some(snapshot) = &mut self.queue.snapshot
                            && let Some(position) = snapshot
                                .items
                                .iter()
                                .position(|item| item.entry_id == entry)
                        {
                            snapshot.items.remove(position);
                            snapshot.count = snapshot.count.saturating_sub(1);
                        }
                        match purpose {
                            Cancellation::Restore(mut message) => {
                                let key = DraftKey::Session(index);
                                match message.restore(self.drafts.edit(key)) {
                                    Ok(()) => {
                                        self.drafts.persist(key, &self.queue);
                                    }
                                    Err(error) => {
                                        let label = self.queued_label(&message.text);
                                        self.queue.push_record(
                                            index,
                                            message,
                                            label,
                                            true,
                                            DeferredStage::Paused,
                                            recall.take(),
                                        );
                                        self.queue.notices.insert(
                                            index,
                                            format!("已撤回到本机队列，暂时无法放回草稿。{error}"),
                                        );
                                    }
                                }
                            }
                            Cancellation::SendNow(message) => {
                                let label = self.queued_label(&message.text);
                                self.queue.push_record(
                                    index,
                                    message,
                                    label,
                                    true,
                                    DeferredStage::Paused,
                                    recall.take(),
                                );
                                let id = self.queue.next_deferred_id;
                                if !request.settled
                                    && self.session == Some(index)
                                    && self.immediate_available(&self.session_controls())
                                {
                                    self.send_local_now(index, id, cx);
                                } else {
                                    self.queue.notices.insert(index, self.tr("任务状态已变化，已撤回到本机，未立即发送。","Task changed. The message was kept locally and not sent.").into());
                                }
                            }
                            Cancellation::SendNext(message) => {
                                let label = self.queued_label(&message.text);
                                self.queue.push_record(
                                    index,
                                    message,
                                    label,
                                    true,
                                    DeferredStage::Waiting,
                                    recall.take(),
                                );
                            }
                            Cancellation::Remove => {}
                        }
                    }
                    Action::Resume { .. } => {}
                }
            }
            Ok(Admission::NothingToResume) => {
                if !request.settled {
                    self.queue.skipped_resume.insert(index);
                    self.queue
                        .notices
                        .insert(index, "节点确认没有待恢复的运行。".into());
                }
            }
            Ok(Admission::Running) => {
                if !request.settled {
                    request.stage = Stage::Running;
                    self.queue.requests.insert(index, request);
                }
            }
            Err(error) => {
                if let Action::SendNow(id) = request.action {
                    self.queue.finish_immediate(index, id, false);
                }
                self.queue.notices.insert(index, error);
            }
        }
        self.queue.remove_record(index, recall);
        if self.session == Some(index) {
            self.refresh_queue(cx);
            self.send_deferred_prompt(cx);
        }
        cx.notify();
    }

    fn check_queue_operation(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(node) = self
            .node
            .as_ref()
            .filter(|_| self.session == Some(index) && self.session_controls().online)
        else {
            return;
        };
        let Some(request) = self
            .queue
            .requests
            .get_mut(&index)
            .filter(|request| !request.checking)
        else {
            return;
        };
        let Stage::Unknown(Some(operation)) = &request.stage else {
            return;
        };
        let task = node.receipt(operation.clone());
        request.checking = true;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, move |shell, cx| {
                let Some(request) = shell.queue.requests.get_mut(&index) else {
                    return;
                };
                request.checking = false;
                if let Some(outcome) = result
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|status| request.action.receipt(status))
                {
                    shell.finish_queue_operation(index, outcome, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn queue_row_button(
        &self,
        index: usize,
        entry: QueueEntry,
        action: RowAction,
        enabled: bool,
        feedback: Option<SendFeedback>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let palette = self.palette;
        let (shape, chinese, english) = action.appearance();
        let label = match feedback {
            Some(SendFeedback::WaitingForTurn) => {
                self.tr("等待下一轮发送", "Sending on the next turn")
            }
            Some(SendFeedback::Sending) => self.tr("正在发送", "Sending"),
            None => self.tr(chinese, english),
        };
        let button = self
            .activity_button(shape, enabled)
            .when(feedback.is_some(), |button| {
                button.child(self.status_spinner(
                    "queue-send-spinner",
                    Duration::from_millis(900),
                    icon("spinner", 15.0, palette.muted),
                ))
            })
            .when(feedback.is_none(), |button| {
                button.child(icon(
                    shape,
                    15.0,
                    if enabled { palette.muted } else { palette.line },
                ))
            })
            .when(enabled, |button| {
                button.on_click(cx.listener(move |shell, _, window, cx| {
                    shell.queue_row_action(index, entry.clone(), action, window, cx);
                }))
            });
        self.navigation_tooltip(button, label)
    }

    fn preview_queued_image(
        &mut self,
        index: usize,
        entry: QueueEntry,
        ordinal: usize,
        label: String,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.session != Some(index) {
            return;
        }
        let Some(image) = self.queue.entry_images(index, &entry).nth(ordinal) else {
            return;
        };
        let still_present = move |shell: &Shell| {
            shell.session == Some(index)
                && shell
                    .queue
                    .entry_images(index, &entry)
                    .nth(ordinal)
                    .is_some()
        };
        match image {
            QueuePicture::Encoded(mime, data, _) => self.preview_encoded_image(
                label,
                mime.to_owned(),
                data.to_owned(),
                still_present,
                window,
                cx,
            ),
            QueuePicture::Bytes(bytes) => {
                let bytes = Arc::clone(bytes);
                self.preview_raster_image(
                    label,
                    move || message_attachments::raster_bytes(&bytes),
                    still_present,
                    window,
                    cx,
                );
            }
            QueuePicture::Staged(path) => {
                if let Some(root) = self.local_image_project() {
                    let path = path.to_owned();
                    self.preview_raster_image(
                        label,
                        move || message_attachments::staged_raster(&root, &path),
                        still_present,
                        window,
                        cx,
                    );
                }
            }
        }
    }

    fn queue_image_buttons(
        &self,
        index: usize,
        entry: QueueEntry,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let project = self.local_image_project();
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let image_label = self.tr("图片", "Image");
        let mut images = self
            .queue
            .entry_images(index, &entry)
            .enumerate()
            .filter_map(|(ordinal, image)| {
                let picture = match image {
                    QueuePicture::Encoded(mime, data, shared) => {
                        let block = match (&entry, shared) {
                            (_, Some(block)) => block.clone(),
                            (QueueEntry::Node(id), None) => {
                                self.queue.node_image(id, ordinal, mime, data)
                            }
                            _ => return None,
                        };
                        ImageSwatch::encoded(block, self.palette)
                    }
                    QueuePicture::Bytes(bytes) => {
                        ImageSwatch::bytes(Arc::clone(bytes), self.palette)
                    }
                    QueuePicture::Staged(path) => ImageSwatch::staged(
                        project.as_ref()?.clone(),
                        path.to_owned(),
                        self.palette,
                    ),
                };
                let entry = entry.clone();
                let label = format!("{image_label} {}", ordinal + 1);
                let button = self
                    .navigation_control(
                        self.button(("preview-queued-image", ordinal), ""),
                        keyboard,
                    )
                    .size(px(28.0))
                    .px_0()
                    .child(picture);
                Some(
                    self.navigation_tooltip(button, label.clone())
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.preview_queued_image(
                                index,
                                entry.clone(),
                                ordinal,
                                label.clone(),
                                window,
                                cx,
                            );
                        })),
                )
            })
            .peekable();
        images.peek()?;
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .max_w(relative(0.40))
                .min_w(px(28.0))
                .children(images),
        )
    }

    fn deferred_queue_row(
        &self,
        index: usize,
        entry: &DeferredPrompt,
        controls: &SessionControls,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let palette = self.palette;
        let id = entry.id;
        let target = QueueEntry::Deferred(id);
        let preview = self.queue_image_buttons(index, target.clone(), cx);
        let show_attachment_icon = preview.is_none() && !entry.message.attachments.is_empty();
        let immediate = self.queue.sending_now(index, id);
        let available = entry.stage != DeferredStage::Sending && !immediate;
        let feedback = entry.send_feedback(
            self.drafts
                .get(&DraftKey::Session(index))
                .is_some_and(|draft| draft.pending().submitting),
        );
        div()
            .id(("deferred-prompt", id))
            .flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .min_h(px(34.0))
            .px_2()
            .rounded(px(6.0))
            .bg(palette.bg)
            .children(preview)
            .when(show_attachment_icon, |row| {
                row.child(icon("paperclip", 14.0, palette.muted))
            })
            .child(
                self.text(entry.label.clone(), 13.0, palette.text)
                    .flex_1()
                    .min_w_0()
                    .line_clamp(1)
                    .truncate(),
            )
            .child(
                self.text(
                    match entry.stage {
                        DeferredStage::Recovered => self.tr("本机 · 待核对", "Local · Review"),
                        DeferredStage::Paused
                            if immediate
                                && self.queue.requests.get(&index).is_some_and(|request| {
                                    matches!(request.stage, Stage::Preparing)
                                }) =>
                        {
                            self.tr("准备附件", "Preparing attachments")
                        }
                        DeferredStage::Paused if immediate => {
                            self.tr("等待节点确认", "Awaiting node")
                        }
                        DeferredStage::Paused => self.tr("本机 · 已暂停", "Local · Paused"),
                        DeferredStage::Sending
                            if self
                                .drafts
                                .get(&DraftKey::Session(index))
                                .is_some_and(|d| d.pending().uncertain) =>
                        {
                            self.tr("待核对回执", "Verify delivery")
                        }
                        DeferredStage::Sending => self.tr("本机 · 发送中", "Local · Sending"),
                        DeferredStage::Waiting
                            if self.composer.config.has_pending_choices(Some(index)) =>
                        {
                            self.tr("本机 · 等待配置", "Local · Settings")
                        }
                        DeferredStage::Waiting if entry.priority => {
                            self.tr("本机 · 下一轮", "Local · Next turn")
                        }
                        DeferredStage::Waiting => self.tr("本机待发送", "Local · Waiting"),
                    },
                    11.,
                    palette.muted,
                )
                .flex_none(),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.0))
                    .when(
                        available
                            && entry.stage != DeferredStage::Recovered
                            && entry
                                .message
                                .can_send_now(self.local_attachment_directory(index).is_some())
                            && self.immediate_available(controls),
                        |row| {
                            row.child(self.queue_row_button(
                                index,
                                target.clone(),
                                RowAction::SendNow {
                                    via_files: entry.message.needs_project_files(),
                                },
                                true,
                                None,
                                cx,
                            ))
                        },
                    )
                    .child(self.queue_row_button(
                        index,
                        target.clone(),
                        RowAction::Send {
                            next_turn: controls.busy,
                        },
                        available,
                        feedback,
                        cx,
                    ))
                    .child(self.queue_row_button(
                        index,
                        target.clone(),
                        RowAction::Edit,
                        available,
                        None,
                        cx,
                    ))
                    .child(self.queue_row_button(
                        index,
                        target,
                        RowAction::Remove,
                        available,
                        None,
                        cx,
                    )),
            )
    }

    pub(super) fn activity_button(&self, id: &'static str, enabled: bool) -> Stateful<Div> {
        let palette = self.palette;
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(Self::COMPACT_ICON_SIZE)
            .rounded(px(6.0))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .tab_index(0)
                    .hover(move |style| style.bg(palette.hover))
                    .focus(move |style| style.bg(palette.hover))
            })
    }

    // The goal stays visible below the collapsible, scrollable queue. Both
    // share the composer width and chrome, but only user messages are counted.
    pub(super) fn composer_activity(
        &self,
        controls: &SessionControls,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let index = self.session?;
        let queued = self.queue.shows_panel(index);
        let goal = self.goal_strip(width, cx);
        if !queued && goal.is_none() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .bg(self.palette.side)
                .border_1()
                .border_color(self.palette.line)
                .rounded(px(12.0))
                .p_1()
                .mb_2()
                .when(queued, |panel| {
                    panel.child(self.queue_panel(index, controls, cx))
                })
                .when_some(goal, |panel, goal| {
                    panel.child(goal.when(queued, |row| {
                        row.mt_1()
                            .pt_1()
                            .border_t_1()
                            .border_color(self.palette.line)
                    }))
                }),
        )
    }

    fn queue_panel(&self, index: usize, controls: &SessionControls, cx: &mut Context<Self>) -> Div {
        let panel = div().flex().flex_col();
        let deferred = self.queue.deferred.get(&index);
        let count = self
            .queue
            .follow_up_count()
            .unwrap_or(0)
            .saturating_add(deferred.map_or(0, |queue| queue.len() as u64));
        let non_text = self.tr("非文本消息", "Non-text message");
        let first = deferred
            .and_then(VecDeque::front)
            .filter(|entry| entry.priority)
            .map(|entry| entry.label.as_str())
            .or_else(|| {
                self.queue
                    .follow_ups()
                    .next()
                    .map(|item| node_item_preview(item).unwrap_or(non_text))
            })
            .or_else(|| {
                deferred
                    .and_then(VecDeque::front)
                    .map(|entry| entry.label.as_str())
            });
        let notice = self.queue.notice(index);
        let palette = self.palette;
        let can_check = controls.online
            && self.queue.requests.get(&index).is_some_and(|request| {
                !request.checking && matches!(request.stage, Stage::Unknown(Some(_)))
            });
        let heading = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(icon("list-checks", 15.0, palette.muted))
            .child(self.text("后续消息", 12.0, palette.text).flex_none())
            .when(count > 0, |heading| {
                heading.child(
                    self.text(count.to_string(), 11.0, palette.muted)
                        .flex_none()
                        .rounded_full()
                        .px_2()
                        .bg(palette.bg),
                )
            })
            .when_some(
                first.filter(|_| self.queue.collapsed),
                |heading, preview| {
                    heading.child(
                        self.text(
                            skill_prompt::preview(preview).into_owned(),
                            12.0,
                            palette.muted,
                        )
                        .min_w_0()
                        .line_clamp(1)
                        .truncate(),
                    )
                },
            );
        let mut header = div().flex().flex_wrap().items_center().gap_1();
        header = if first.is_some() {
            header.child(
                self.button("queue-expand", "")
                    .debug_selector(|| "queue-expand".into())
                    .flex_1()
                    .min_w_0()
                    .justify_start()
                    .gap_2()
                    .px_2()
                    .tab_index(0)
                    .focus(|button| button.bg(palette.hover))
                    .child(heading)
                    .child(icon(
                        if self.queue.collapsed {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        13.0,
                        palette.muted,
                    ))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if shell.session == Some(index) {
                            shell.queue.collapsed = !shell.queue.collapsed;
                            cx.notify();
                        }
                    })),
            )
        } else {
            header.when(count > 0, |header| {
                header.child(heading.min_h(px(28.0)).px_2())
            })
        };
        if self.queue.read_failed {
            header = header
                .child(self.text("队列读取失败", 11.0, palette.muted))
                .when(controls.queue_read && self.queue.read.is_none(), |bar| {
                    bar.child(
                        self.button("queue-refresh", "重新读取")
                            .on_click(cx.listener(|shell, _, _, cx| shell.refresh_queue(cx))),
                    )
                });
        }
        if can_check {
            header = header.child(
                self.button("queue-receipt", "核对回执")
                    .tab_index(0)
                    .focus(|button| button.bg(palette.hover))
                    .on_click(
                        cx.listener(move |shell, _, _, cx| shell.check_queue_operation(index, cx)),
                    ),
            );
        }
        panel
            .child(header)
            .when(deferred.is_some_and(|items| items.iter().any(|item| item.stage == DeferredStage::Recovered)), |panel| {
                panel.child(self.text(self.tr("已恢复本机消息，未自动发送。请核对历史、节点队列和模型后逐条发送或移除。", "Local messages restored, not sent. Check history, node queue and model before sending or removing each one."),12.,palette.muted).px_2().py_1())
            })
            .when_some(notice, |panel, notice| {
                panel.child(
                    self.text(notice.to_owned(), 12.0, palette.muted)
                        .px_2()
                        .py_1(),
                )
            })
            .when(first.is_some() && !self.queue.collapsed, |panel| {
                panel.child(
                    div()
                        .id("queue-messages")
                        .debug_selector(|| "queue-messages".into())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .pt_1()
                        .w_full()
                        .px_1()
                        .overflow_y_scroll()
                        .max_h(px(132.0))
                        .children(
                            deferred
                                .into_iter()
                                .flatten()
                                .filter(|entry| entry.priority)
                                .map(|entry| self.deferred_queue_row(index, entry, controls, cx)),
                        )
                        .children(
                            self.queue.follow_ups()
                                .map(|item| {
                                    let available =
                                        self.queued_row_available(index, item, controls);
                                    let editable = available && can_take_node_item(item);
                                    let feedback = self
                                        .queue
                                        .recalling_to_send(index, &item.entry_id)
                                        .then_some(SendFeedback::Sending);
                                    let text = node_item_preview(item).unwrap_or(non_text);
                                    let entry = QueueEntry::Node(item.entry_id.clone());
                                    div()
                                        .id(SharedString::from(format!(
                                            "queue-entry:{}",
                                            item.entry_id
                                        )))
                                        .flex()
                                        .w_full()
                                        .min_h(px(34.0))
                                        .items_center()
                                        .gap_2()
                                        .pl_2()
                                        .pr_1()
                                        .rounded(px(6.0))
                                        .bg(palette.bg)
                                        .children(self.queue_image_buttons(
                                            index,
                                            entry.clone(),
                                            cx,
                                        ))
                                        .child(
                                            self.text(skill_prompt::preview(text).into_owned(), 13.0, palette.text)
                                                .flex_1()
                                                .min_w_0()
                                                .line_clamp(1)
                                                .truncate(),
                                        )
                                        .child(self.text(self.tr("节点已排队", "Node · Queued"), 11., palette.muted).flex_none())
                                        .child(
                                            div()
                                                .flex()
                                                .flex_none()
                                                .items_center()
                                                .gap(px(2.0))
                                                .when(editable && self.immediate_available(controls)
                                                    && immediate_node_text(item).is_some(), |row| {
                                                    row.child(self.queue_row_button(index,entry.clone(),RowAction::SendNow { via_files: false },true,None,cx))
                                                })
                                                .child(self.queue_row_button(
                                                    index,
                                                    entry.clone(),
                                                    RowAction::Send {
                                                        next_turn: controls.busy,
                                                    },
                                                    editable,
                                                    feedback,
                                                    cx,
                                                ))
                                                .child(self.queue_row_button(
                                                    index,
                                                    entry.clone(),
                                                    RowAction::Edit,
                                                    editable,
                                                    None,
                                                    cx,
                                                ))
                                                .child(self.queue_row_button(
                                                    index,
                                                    entry,
                                                    RowAction::Remove,
                                                    available,
                                                    None,
                                                    cx,
                                                )),
                                        )
                                }),
                        )
                        .children(
                            deferred
                                .into_iter()
                                .flatten()
                                .filter(|entry| !entry.priority)
                                .map(|entry| self.deferred_queue_row(index, entry, controls, cx)),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::Draft;
    use work_core::RunProjection;

    fn response(command: &str, data: Value) -> HostResponse<Value> {
        serde_json::from_value(json!({
            "type": "response",
            "success": true,
            "command": command,
            "data": data,
        }))
        .unwrap()
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn goal_and_queue_share_the_composer_without_sharing_scroll_or_count(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{Workbench, data::Snapshot};
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Shell::new(Snapshot::fixture(), None, window.appearance(), cx));
            crate::prepare_node_view(&view, window, cx, false);
            Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1150.), px(840.)));
        cx.run_until_parked();
        let shell = cx.update(|window, cx| {
            let shell = Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            shell.update(cx, |shell, cx| {
                shell.composer.goal.current = Some(
                    serde_json::from_value(json!({
                        "id":"goal","title":"检查移动端性能\n".repeat(100),
                        "status":"active","activeMs":874000
                    }))
                    .unwrap(),
                );
                let items: Vec<_> = (0..6)
                    .map(|i| {
                        json!({
                            "entryId":i.to_string(),"queue":"followUp","text":"Queued task"
                        })
                    })
                    .collect();
                shell.queue.replace_snapshot(
                    serde_json::from_value(json!({
                        "items":items,"count":6
                    }))
                    .unwrap(),
                    &[],
                    false,
                );
                assert_eq!(shell.queue.pending_count(), Some(6));
                cx.notify();
            });
            shell
        });
        cx.run_until_parked();
        for width in [1150., 700.] {
            cx.simulate_resize(gpui::size(px(width), px(840.)));
            cx.run_until_parked();
            let summary = cx.debug_bounds("goal-summary").unwrap();
            let list = cx.debug_bounds("queue-messages").unwrap();
            let clear = cx.debug_bounds("goal-clear").unwrap();
            let pause = cx.debug_bounds("goal-toggle").unwrap();
            let edit = cx.debug_bounds("goal-edit").unwrap();
            assert!(list.bottom() <= summary.top());
            assert!(summary.right() <= clear.left());
            assert!(clear.right() <= pause.left() && pause.right() <= edit.left());
            assert!(edit.right() <= px(width));
            assert!(summary.size.height <= px(28.));
            assert_eq!(clear.size, gpui::size(px(28.), px(28.)));
            assert_eq!(clear.size, edit.size);
            assert_eq!(clear.size, pause.size);
        }
        let expand = cx.debug_bounds("queue-expand").unwrap();
        cx.simulate_click(expand.center(), Default::default());
        cx.run_until_parked();
        // GPUI keeps old debug bounds for unmounted elements. Check the
        // remaining rows and the space reclaimed by the collapsed list.
        let collapsed = cx.debug_bounds("queue-expand").unwrap();
        let summary = cx.debug_bounds("goal-summary").unwrap();
        assert!(collapsed.bottom() <= summary.top());
        assert!(summary.top() - collapsed.bottom() < px(24.));
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                assert!(shell.queue.collapsed);
                assert_eq!(shell.queue.pending_count(), Some(6));
                shell.queue.select();
                assert!(
                    shell
                        .composer_activity(&Default::default(), 500., cx)
                        .is_some()
                );
                cx.notify();
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.composer.reset_session();
                assert!(
                    shell
                        .composer_activity(&Default::default(), 500., cx)
                        .is_none()
                );
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    #[test]
    fn an_empty_queue_hides_the_panel_and_reappears_for_messages_or_read_errors() {
        let mut panel = Panel {
            snapshot: Some(QueueSnapshot {
                count: 0,
                items: vec![],
            }),
            ..Panel::default()
        };
        assert!(!panel.shows_panel(0));

        panel.snapshot.as_mut().unwrap().count = 1;
        assert!(panel.shows_panel(0));
        panel.snapshot.as_mut().unwrap().count = 0;
        assert!(!panel.shows_panel(0));

        panel.read_failed = true;
        assert!(panel.shows_panel(0));
        panel.read_failed = false;
        panel.push_deferred(
            0,
            QueuedMessage {
                text: "later".into(),
                attachments: vec![],
            },
            "later".into(),
            false,
            DeferredStage::Waiting,
        );
        assert!(panel.shows_panel(0));
        panel.take_deferred(0, 0);
        assert!(!panel.shows_panel(0));
    }

    #[test]
    fn mobile_follow_up_appears_and_disappears_without_a_turn_event() {
        let mut panel = Panel::default();
        let mut controls = SessionControls {
            online: true,
            busy: true,
            queue_read: true,
            ..SessionControls::default()
        };
        let empty = QueueSnapshot {
            count: 0,
            items: vec![],
        };
        panel.replace_snapshot(empty.clone(), &[], true);
        assert!(!panel.shows_panel(0));
        assert!(panel.should_poll(&controls));

        let queued: QueueSnapshot = serde_json::from_value(json!({
            "count": 1,
            "items": [{"entryId":"mobile-1", "queue":"followUp", "status":"queued",
                       "text":"From phone", "message":{"role":"user", "content":"From phone"}}]
        }))
        .unwrap();
        panel.replace_snapshot(queued.clone(), &[], true);
        panel.replace_snapshot(queued, &[], true);
        assert!(panel.shows_panel(0));
        assert_eq!(panel.pending_count(), Some(1));
        assert_eq!(
            panel
                .follow_ups()
                .filter_map(node_item_preview)
                .collect::<Vec<_>>(),
            ["From phone"]
        );
        assert_eq!(panel.local_count(0), 0);

        controls.busy = false;
        assert!(panel.should_poll(&controls));
        panel.replace_snapshot(empty, &[], false);
        assert!(!panel.shows_panel(0));
        assert!(!panel.should_poll(&controls));
    }

    #[test]
    fn periodic_queue_reads_require_access_and_never_supersede_an_inflight_read() {
        let mut panel = Panel::default();
        let mut controls = SessionControls {
            busy: true,
            ..SessionControls::default()
        };
        assert!(!panel.should_poll(&controls));
        controls.online = true;
        controls.queue_read = true;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let read = runtime.spawn(std::future::pending::<()>());
        panel.read = Some(read.abort_handle());
        assert!(!panel.should_poll(&controls));
        let revision = panel.read_revision;
        panel.select();
        assert_ne!(panel.read_revision, revision);
        assert!(runtime.block_on(read).unwrap_err().is_cancelled());
        assert!(panel.should_poll(&controls));
    }

    #[test]
    fn a_paused_follow_up_does_not_block_sending_a_new_draft() {
        let mut panel = Panel::default();
        panel.push_deferred(
            0,
            QueuedMessage {
                text: "later".into(),
                attachments: vec![],
            },
            "later".into(),
            false,
            DeferredStage::Waiting,
        );
        assert!(panel.blocks_composer_send(0));
        panel.pause_deferred(0);
        assert!(panel.has_deferred(0));
        assert!(!panel.blocks_composer_send(0));
        let entry = panel.deferred[&0][0].id;
        assert!(panel.prioritize(0, entry));
        assert!(panel.blocks_composer_send(0));
    }

    #[test]
    fn live_delivery_removes_only_its_queue_entry_and_survives_a_stale_read() {
        let stale: QueueSnapshot = serde_json::from_value(json!({
            "count": 2,
            "items": [
                {"entryId":"sent", "queue":"followUp", "text":"Same text", "status":"queued"},
                {"entryId":"next", "queue":"followUp", "text":"Same text", "status":"queued"}
            ]
        }))
        .unwrap();
        let mut panel = Panel::default();
        panel.replace_snapshot(stale.clone(), &[], true);
        let mut frame = SessionFrame {
            session_id: "session".into(),
            history: vec![json!({"entryId":"sent", "role":"user", "content":"Same text"})].into(),
            message_page: Default::default(),
            settlement: None,
            projection: RunProjection::new("session"),
            access: None,
            dialogs: Vec::new(),
            pending_resume: false,
            event: "message_start".into(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            observed_at: std::time::Instant::now(),
        };
        panel.observe(0, &frame);
        assert_eq!(panel.pending_count(), Some(1));
        assert!(panel.node_item("sent").is_none());
        assert!(panel.node_item("next").is_some());

        panel.replace_snapshot(stale, &frame.history, true);
        assert_eq!(panel.pending_count(), Some(1));
        assert!(panel.node_item("sent").is_none());
        assert!(panel.node_item("next").is_some());

        std::sync::Arc::make_mut(&mut frame.history)
            .push(json!({"entryId":"next", "role":"user", "content":"Same text"}));
        panel.observe(0, &frame);
        assert_eq!(panel.pending_count(), Some(0));
        assert!(!panel.shows_panel(0));
    }

    #[test]
    fn a_late_queue_acknowledgement_after_navigation_only_consumes_the_original_entry() {
        let mut panel = Panel::default();
        for (session, label) in [(0, "Original"), (1, "Other conversation")] {
            panel.push_deferred(
                session,
                QueuedMessage {
                    text: label.into(),
                    attachments: vec![],
                },
                label.into(),
                false,
                DeferredStage::Sending,
            );
        }
        panel.select();
        panel.finish_deferred(0, true);
        assert!(!panel.has_deferred(0));
        assert_eq!(panel.deferred[&1][0].message.text, "Other conversation");
        assert_eq!(panel.deferred[&1][0].stage, DeferredStage::Sending);
    }

    #[test]
    fn queue_preview_skips_blank_lines_and_uses_one_line() {
        assert_eq!(
            queue_preview_line("\n \t\r\n 第一行 \r\n第二行"),
            Some("第一行")
        );
        assert_eq!(queue_preview_line("\n \t\n"), None);
    }

    #[test]
    fn queue_swatches_share_only_the_current_snapshot_and_release_hidden_images() {
        let mut panel = Panel::default();
        let snapshot = |data: &str| {
            serde_json::from_value(json!({
                "count": 1,
                "items": [{"entryId":"item", "queue":"followUp", "text":"",
                    "message":{"content":[
                        {"type":"image", "mimeType":"image/png","data":data},
                        {"type":"image", "mimeType":"image/png","data":"other"}
                    ]}
                }]
            }))
            .unwrap()
        };
        let swatch = |panel: &Panel, ordinal| {
            let entry = QueueEntry::Node("item".into());
            let QueuePicture::Encoded(mime, data, None) =
                panel.entry_images(0, &entry).nth(ordinal).unwrap()
            else {
                panic!("missing image");
            };
            panel.node_image("item", ordinal, mime, data)
        };
        panel.replace_snapshot(snapshot("original"), &[], true);
        let first = swatch(&panel, 0);
        assert!(Arc::ptr_eq(&first, &swatch(&panel, 0)));
        let second = swatch(&panel, 1);
        assert_ne!(first, second);
        let weak = Arc::downgrade(&second);
        drop(second);
        assert!(weak.upgrade().is_none());

        panel.replace_snapshot(snapshot("changed"), &[], true);
        let next = swatch(&panel, 0);
        assert_ne!(first, next);
        assert!(Arc::ptr_eq(&next, &swatch(&panel, 0)));
        panel.select();
        assert!(panel.node_images.borrow().is_empty());
    }

    #[test]
    fn queued_preview_lists_only_supported_images_in_message_order() {
        let staged = format!("rpi-attachments/{}/local.webp", "a".repeat(64));
        let content = json!([
            {"type": "text", "text": "Two screenshots"},
            {"type": "image", "mimeType": "image/png", "data": "first"},
            {"type": "image", "mimeType": "image/webp", "data": ""},
            {"type": "image", "mimeType": "image/svg+xml", "data": "unsupported"},
            {"type": "text", "text": format!("\n\n项目附件 · local.webp\n路径：{staged}")},
            {"type": "file", "mediaType": "image/jpeg", "data": "second"},
        ]);
        let images: Vec<_> = queued_images(&content).collect();
        assert_eq!(
            images,
            [
                QueuePicture::Encoded("image/png", "first", None),
                QueuePicture::Staged(&staged),
                QueuePicture::Encoded("image/jpeg", "second", None)
            ]
        );
    }

    #[test]
    fn deferred_prompt_keeps_its_picture_until_the_node_accepts_it() {
        let mut panel = Panel::default();
        let image = Attachment::inline(
            "Screenshot.png".into(),
            PromptBlock::Image {
                mime_type: "image/png".into(),
                data: "fixture".into(),
            },
        );
        panel.push_deferred(
            0,
            QueuedMessage {
                text: String::new(),
                attachments: vec![image],
            },
            "Screenshot".into(),
            false,
            DeferredStage::Sending,
        );
        panel.push_deferred(
            0,
            QueuedMessage {
                text: "Next message".into(),
                attachments: vec![],
            },
            "Next message".into(),
            false,
            DeferredStage::Waiting,
        );
        panel.finish_deferred(0, false);
        let entry = &mut panel.deferred.get_mut(&0).unwrap()[0];
        assert_eq!(entry.stage, DeferredStage::Paused);
        let Some(QueuePicture::Encoded("image/png", "fixture", Some(shared))) =
            entry.message.images().next()
        else {
            panic!("missing deferred image")
        };
        let restored = entry.message.attachments[0].clone();
        assert!(Arc::ptr_eq(shared, &restored.block));
        entry.stage = DeferredStage::Sending;
        panel.pause_deferred(0);
        panel.finish_deferred(0, true);
        assert_eq!(panel.deferred[&0][0].id, 2);
        assert_eq!(panel.deferred[&0][0].stage, DeferredStage::Paused);
        panel.finish_deferred(0, true);
        assert_eq!(panel.deferred[&0].len(), 1);
    }

    #[test]
    fn node_withdrawal_restores_nested_text_and_images_after_cancel() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            &[20, 40, 60, 255],
            1,
            1,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        let item: QueueItem = serde_json::from_value(json!({
            "entryId":"q", "queue":"followUp", "text":"", "status":"queued",
            "message":{"type":"message", "message":{"role":"user", "content":[
                {"type":"text", "text":"Queued text"},
                {"type":"image", "mimeType":"image/png", "data":STANDARD.encode(png)}
            ]}}
        }))
        .unwrap();
        let message = QueuedMessage::from_node(&item).unwrap();
        assert_eq!(node_item_preview(&item), Some("Queued text"));
        let action = Action::Cancel {
            entry: item.entry_id,
            purpose: Cancellation::Restore(message),
        };
        for outcome in ["alreadyconsumed", "alreadycleared"] {
            assert!(matches!(
                action.admission(response(
                    "cancel_queued",
                    json!({"entryId":"q", "outcome":outcome})
                )),
                Some(Err(_))
            ));
        }
        assert_eq!(
            action.admission(response(
                "cancel_queued",
                json!({"entryId":"q", "outcome":"cancelled"})
            )),
            Some(Ok(Admission::Complete))
        );
        let Action::Cancel {
            purpose: Cancellation::Restore(mut message),
            ..
        } = action
        else {
            unreachable!()
        };
        let mut draft = Draft::default();
        draft.input.replace(None, "Existing draft");
        message.restore(&mut draft).unwrap();
        assert_eq!(draft.input.text, "Existing draft\n\nQueued text");
        assert_eq!(draft.attachments.len(), 1);
    }

    #[test]
    fn next_turn_priority_keeps_inflight_head_and_reorders_waiting_messages() {
        let mut panel = Panel::default();
        for (text, stage) in [
            ("In flight", DeferredStage::Sending),
            ("First", DeferredStage::Waiting),
            ("Selected", DeferredStage::Paused),
        ] {
            panel.push_deferred(
                0,
                QueuedMessage {
                    text: text.into(),
                    attachments: vec![],
                },
                text.into(),
                false,
                stage,
            );
        }
        assert!(!panel.prioritize(0, 1));
        assert!(panel.prioritize(0, 3));
        assert_eq!(
            panel.deferred[&0]
                .iter()
                .map(|entry| entry.id)
                .collect::<Vec<_>>(),
            [1, 3, 2]
        );
        panel.finish_deferred(0, true);
        let priority = &mut panel.deferred.get_mut(&0).unwrap()[0];
        assert!(priority.priority);
        assert_eq!(priority.stage, DeferredStage::Waiting);
        assert_eq!(
            priority.send_feedback(false),
            Some(SendFeedback::WaitingForTurn)
        );
        priority.stage = DeferredStage::Sending;
        assert_eq!(priority.send_feedback(true), Some(SendFeedback::Sending));
        assert_eq!(priority.send_feedback(false), None);
        panel.finish_deferred(0, false);
        assert_eq!(panel.deferred[&0][0].send_feedback(false), None);
        assert_eq!(panel.deferred[&0][1].send_feedback(false), None);
    }

    #[test]
    fn immediate_admission_requires_steer_queue_and_new_entry_id() {
        let action = Action::SendNow(7);
        assert!(!action.submits_draft());
        for data in [
            json!({"accepted":true,"queue":"followUp","entryId":"other"}),
            json!({"accepted":true,"queue":"steer"}),
            json!({"accepted":true,"queue":"steer","entryId":""}),
            json!({"queue":"steer","entryId":"a"}),
        ] {
            assert_eq!(action.admission(response("queue_message", data)), None);
        }
        let ack = response(
            "queue_message",
            json!({"accepted":true,"queue":"steer","entryId":"new"}),
        );
        assert_eq!(
            action.admission(ack.clone()),
            Some(Ok(Admission::Immediate("new".into())))
        );
        assert_eq!(
            action.receipt(OperationStatus::KnownResult {
                outcome: OperationOutcome::Succeeded { value: json!(ack) }
            }),
            Some(Ok(Admission::Immediate("new".into())))
        );
        assert!(matches!(
            action.admission(response("queue_message", json!({"accepted":false}))),
            Some(Err(_))
        ));
    }

    fn plain_message(text: &str) -> QueuedMessage {
        QueuedMessage {
            text: text.into(),
            attachments: vec![],
        }
    }

    #[test]
    fn queued_goal_waits_for_its_notice_instead_of_creating_a_user_bubble() {
        let prompt = concat!(
            "Work on the active goal until it is complete.\n\nSource notice\n\n",
            "<goal_objective>\n检查布局\n</goal_objective>\n\n",
            "<goal_id>\nid\n</goal_id>\n\nGoal-mode rules:\nInternal instructions"
        );
        let goal = json!({
            "role":"custom", "kind":"custom", "content":[{"type":"text","text":prompt}],
            "data":{"customType":"goal","display":true,"details":{"goalId":"id","iteration":1}}
        });
        let queued: QueueSnapshot = serde_json::from_value(json!({
            "count":1,"items":[{"entryId":"goal","queue":"steer","status":"queued",
                                 "text":prompt,"message":goal}]
        }))
        .unwrap();
        let mut panel = Panel::default();
        panel.replace_snapshot(queued.clone(), &[], false);
        assert_eq!(panel.immediate_rows().count(), 0);
        assert!(!panel.shows_panel(0));
        assert_eq!(panel.pending_count(), Some(0));
        assert_eq!(panel.snapshot.as_ref().unwrap().count, 1);
        assert!(panel.should_poll(&SessionControls {
            queue_read: true,
            ..Default::default()
        }));

        let mut delivered = goal;
        delivered["entryId"] = json!("goal");
        let history = [delivered];
        panel.replace_snapshot(queued, &history, true);
        assert_eq!(panel.immediate_rows().count(), 0);
        assert!(panel.snapshot.as_ref().unwrap().items.is_empty());
        let rows = crate::shell::present_rows(
            &mut Default::default(),
            "fixture",
            &history,
            &[],
            None,
            Default::default(),
            &[],
        );
        let [Row::Notice { phase, view, .. }] = rows.as_slice() else {
            panic!("expected a single Goal notice after delivery");
        };
        assert_eq!(*phase, work_client::NoticePhase::Started);
        assert_eq!(view.copy_text.trim(), "检查布局");

        // Older goal releases used a user entry. Only the complete template
        // should match, even if the preview had already been restored.
        let mut legacy: QueueSnapshot = serde_json::from_value(json!({
            "count":1, "items":[{"entryId":"old","queue":"steer","text":"preview"}]
        }))
        .unwrap();
        panel.replace_snapshot(legacy.clone(), &[], true);
        assert_eq!(panel.immediate_rows().count(), 1);
        legacy.items[0].message = Some(json!({"role":"user","content":prompt}));
        panel.replace_snapshot(legacy, &[], true);
        assert_eq!(panel.immediate_rows().count(), 0);
        assert!(!panel.shows_panel(0));
    }

    #[test]
    fn wrapped_extension_queue_entries_are_not_editable_follow_ups() {
        let queued: QueueSnapshot = serde_json::from_value(json!({
            "count":3,"items":[
                {"entryId":"hidden","queue":"followUp","text":"internal",
                 "message":{"type":"message","message":{"kind":"custom","content":"internal",
                           "data":{"customType":"other","display":false}}}},
                {"entryId":"later","queue":"followUp","text":"later"},
                {"entryId":"now","queue":"steer","text":"internal",
                 "message":{"role":"user","content":"internal"}}
            ]
        }))
        .unwrap();
        let mut panel = Panel::default();
        panel.replace_snapshot(queued, &[], true);
        assert_eq!(panel.pending_count(), Some(1));
        assert_eq!(panel.follow_ups().next().unwrap().entry_id, "later");
        assert!(panel.node_item("hidden").is_none());
        assert_eq!(panel.immediate_rows().count(), 1);
        assert_eq!(panel.immediate[0].id, "now");
    }

    #[test]
    fn steer_moves_to_the_transcript_once_even_when_delivery_and_ack_race() {
        let snapshot: QueueSnapshot = serde_json::from_value(json!({
            "count": 2, "items": [
                {"entryId":"now","queue":"steer","text":"preview","message":{"content":"same"}},
                {"entryId":"later","queue":"followUp","text":"same"}
            ]
        }))
        .unwrap();
        let history = [json!({"entryId":"now","role":"user","content":"same"})];
        let mut panel = Panel::default();
        panel.show_immediate("now", plain_message("same"), &[]);
        panel.replace_snapshot(snapshot.clone(), &[], true);
        assert_eq!(panel.immediate_rows().count(), 1);
        assert!(matches!(panel.immediate_rows().next(), Some(Row::User {
            text, entry_id: None, durable_key: false, ..
        }) if text == "same"));
        assert_eq!(panel.pending_count(), Some(1));
        assert_eq!(panel.follow_ups().next().unwrap().entry_id, "later");
        assert_eq!(panel.snapshot.as_ref().unwrap().count, 2);
        panel.remove_delivered(&history);
        panel.replace_snapshot(snapshot, &history, true);
        panel.show_immediate("now", plain_message("same"), &history);
        assert_eq!(panel.immediate_rows().count(), 0);
        assert_eq!(panel.pending_count(), Some(1));
        assert!(panel.node_item("later").is_some());
    }

    #[test]
    fn local_steer_body_wins_over_a_short_queue_preview_in_either_order() {
        let short: QueueSnapshot = serde_json::from_value(json!({
            "count": 1, "items": [{"entryId":"a","queue":"steer","text":"first…"}]
        }))
        .unwrap();
        let mut panel = Panel::default();
        panel.replace_snapshot(short.clone(), &[], true);
        panel.show_immediate("a", plain_message("first\nsecond"), &[]);
        panel.replace_snapshot(short, &[], true);
        assert_eq!(panel.immediate_rows().count(), 1);
        assert!(
            matches!(panel.immediate_rows().next(), Some(Row::User { text, .. }) if text == "first\nsecond")
        );
        assert!(!panel.shows_panel(0));
    }

    #[test]
    fn restored_steer_shows_one_attachment_until_history_arrives() {
        let path = format!("rpi-attachments/{}/截图.png", "b".repeat(64));
        let text = format!("检查\n\n项目附件 · 截图.png\n路径：{path}");
        let snapshot: QueueSnapshot = serde_json::from_value(json!({
            "count":1, "items":[{"entryId":"now","queue":"steer","text":"检查…",
                "message":{"content":[{"type":"text","text":text}]}}]
        }))
        .unwrap();
        let history = [json!({"entryId":"now","role":"user","content":text})];
        let mut panel = Panel::default();
        panel.replace_snapshot(snapshot.clone(), &[], true);
        assert!(
            matches!(panel.immediate_rows().next(), Some(Row::User {text, attachments, ..})
            if text == "检查" && attachments.len() == 1)
        );
        panel.remove_delivered(&history);
        panel.replace_snapshot(snapshot, &history, true);
        panel.show_immediate("now", plain_message(&text), &history);
        assert_eq!(panel.immediate_rows().count(), 0);
    }

    #[test]
    fn steers_restore_without_a_queue_panel_and_do_not_leak_across_sessions() {
        let snapshot: QueueSnapshot = serde_json::from_value(json!({
            "count": 2, "items": [
                {"entryId":"a","queue":"steer","text":"same"},
                {"entryId":"b","queue":"steer","text":"same"}
            ]
        }))
        .unwrap();
        let empty = QueueSnapshot {
            count: 0,
            items: vec![],
        };
        let mut panel = Panel::default();
        panel.replace_snapshot(snapshot.clone(), &[], true);
        assert_eq!(panel.pending_count(), Some(0));
        assert!(!panel.shows_panel(0));
        panel.replace_snapshot(empty.clone(), &[], true);
        assert_eq!(panel.immediate_rows().count(), 2);
        panel.remove_delivered(&[json!({"entryId":"a","role":"user","content":"same"})]);
        assert_eq!(panel.immediate.len(), 1);
        assert_eq!(panel.immediate[0].id, "b");
        panel.replace_snapshot(empty, &[], false);
        assert_eq!(panel.immediate_rows().count(), 0);
        panel.replace_snapshot(snapshot, &[], true);
        panel.select();
        assert_eq!(panel.immediate_rows().count(), 0);
    }

    #[test]
    fn node_promotion_uses_full_plain_text_only_and_never_promotes_twice() {
        let mut item: QueueItem = serde_json::from_value(json!({
            "entryId":"p","queue":"followUp","text":"preview",
            "message":{"content":[{"type":"text","text":"full message"}]}
        }))
        .unwrap();
        assert_eq!(immediate_node_text(&item), Some("full message"));
        item.queue = "steer".into();
        assert_eq!(immediate_node_text(&item), None);
        item.queue = "followUp".into();
        item.message = Some(
            json!({"content":[{"type":"text","text":"full message"},{"type":"image","data":"x","mimeType":"image/png"}]}),
        );
        assert_eq!(immediate_node_text(&item), None);
        item.message = Some(json!({"content":"  /compact"}));
        assert_eq!(immediate_node_text(&item), None);
    }

    #[test]
    fn immediate_attachments_require_a_local_project_only_for_file_references() {
        let mut message = QueuedMessage {
            text: String::new(),
            attachments: vec![],
        };
        assert!(!message.can_send_now(true));
        message.attachments.push(Attachment::inline(
            "a.txt".into(),
            PromptBlock::Text {
                text: "\n\n附件 · a.txt\nfirst".into(),
            },
        ));
        assert!(message.can_send_now(false));
        message.attachments.push(Attachment::inline(
            "b.png".into(),
            PromptBlock::Image {
                mime_type: "image/png".into(),
                data: "fixture".into(),
            },
        ));
        assert!(!message.can_send_now(false));
        assert!(message.can_send_now(true));
        message.text = " /compact".into();
        assert!(!message.can_send_now(true));
        message.text.clear();
        let mut panel = Panel::default();
        panel.push_deferred(0, message, "附件".into(), false, DeferredStage::Paused);
        let id = panel.deferred[&0][0].id;
        panel
            .requests
            .insert(0, Request::new(Action::SendNow(id), Stage::Preparing));
        panel.select();
        assert!(panel.requests[&0].settled);
        assert!(panel.finish_immediate(0, id, false).is_none());
        assert_eq!(panel.deferred[&0][0].message.attachments.len(), 2);
        let message = panel.finish_immediate(0, id, true).unwrap();
        panel.show_immediate("now", message, &[]);
        let Some(Row::User {
            text, attachments, ..
        }) = panel.immediate_rows().next()
        else {
            panic!("expected pending user message")
        };
        assert!(text.is_empty());
        assert_eq!(attachments.len(), 2);
        assert_eq!(
            attachments[0].get(&[]).unwrap()["text"],
            "\n\n附件 · a.txt\nfirst"
        );
        assert_eq!(attachments[1].get(&[]).unwrap()["name"], "b.png");
        assert_eq!(attachments[1].get(&[]).unwrap()["data"], "fixture");
    }

    #[test]
    fn late_withdrawal_cannot_redirect_into_another_turn() {
        let mut panel = Panel::default();
        let action = Action::Cancel {
            entry: "before".into(),
            purpose: Cancellation::SendNow(QueuedMessage {
                text: "urgent".into(),
                attachments: vec![],
            }),
        };
        assert!(matches!(
            action.admission(response(
                "cancel_queued",
                json!({"entryId":"before","outcome":"alreadyconsumed"})
            )),
            Some(Err(_))
        ));
        panel.requests.insert(
            0,
            Request {
                action,
                stage: Stage::Sending,
                saw_activity: false,
                settled: false,
                checking: false,
            },
        );
        panel.select();
        assert!(panel.requests[&0].settled);
        assert_eq!(
            panel.requests[&0].action.admission(response(
                "cancel_queued",
                json!({"entryId":"before","outcome":"cancelled"})
            )),
            Some(Ok(Admission::Complete))
        );
    }

    #[test]
    fn immediate_receipt_removes_only_the_selected_local_copy() {
        let mut panel = Panel::default();
        for text in ["keep", "send now"] {
            panel.push_deferred(
                0,
                QueuedMessage {
                    text: text.into(),
                    attachments: vec![],
                },
                text.into(),
                false,
                DeferredStage::Waiting,
            );
        }
        let id = panel.deferred[&0][1].id;
        assert!(panel.finish_immediate(0, id, false).is_none());
        assert_eq!(panel.deferred[&0][1].stage, DeferredStage::Paused);
        assert!(panel.finish_immediate(1, id, true).is_none());
        assert_eq!(panel.local_count(0), 2);
        assert_eq!(
            panel.finish_immediate(0, id, true).unwrap().text,
            "send now"
        );
        assert_eq!(panel.local_count(0), 1);
        assert_eq!(panel.waiting(0).unwrap().message.text, "keep");
    }

    #[test]
    fn queue_acknowledgements_match_command_and_entry() {
        let enqueue = Action::Enqueue(Draft::default().submitted());
        for data in [json!({}), json!({"accepted": "true"})] {
            assert_eq!(enqueue.admission(response("queue_message", data)), None);
        }
        assert_eq!(
            enqueue.admission(response("prompt", json!({"accepted": true}))),
            None
        );
        let accepted = response("queue_message", json!({"accepted": true}));
        assert_eq!(
            enqueue.admission(accepted.clone()),
            Some(Ok(Admission::Complete))
        );
        assert_eq!(
            enqueue.receipt(OperationStatus::KnownResult {
                outcome: OperationOutcome::Succeeded {
                    value: json!(accepted)
                },
            }),
            Some(Ok(Admission::Complete))
        );
        let cancel = Action::Cancel {
            entry: "entry-a".into(),
            purpose: Cancellation::Remove,
        };
        assert_eq!(
            cancel.admission(response(
                "cancel_queued",
                json!({"entryId": "entry-b", "outcome": "cancelled"})
            )),
            None
        );
        assert!(matches!(
            cancel.admission(response(
                "cancel_queued",
                json!({"entryId": "entry-a", "outcome": "alreadyconsumed"})
            )),
            Some(Err(_))
        ));
        assert_eq!(
            Action::Resume { after: None }
                .admission(response("resume_pending", json!({"resumed": false}))),
            Some(Ok(Admission::NothingToResume))
        );
    }

    #[test]
    fn direct_and_recovered_withdrawals_accept_both_node_cancellation_spellings() {
        let action = Action::Cancel {
            entry: "original-entry".into(),
            purpose: Cancellation::Restore(QueuedMessage {
                text: "restore this text".into(),
                attachments: Vec::new(),
            }),
        };
        for spelling in ["cancelled", "canceled"] {
            let reply = response(
                "cancel_queued",
                json!({
                    "entryId": "original-entry", "outcome": spelling, "cancelled": true
                }),
            );
            assert_eq!(
                action.admission(reply.clone()),
                Some(Ok(Admission::Complete))
            );
            assert_eq!(
                action.receipt(OperationStatus::KnownResult {
                    outcome: OperationOutcome::Succeeded {
                        value: json!(reply)
                    },
                }),
                Some(Ok(Admission::Complete))
            );
        }
    }

    #[test]
    fn resume_ignores_old_settlements_and_records_settlement_before_ack() {
        let mut panel = Panel::default();
        panel.requests.insert(
            0,
            Request {
                action: Action::Resume { after: None },
                stage: Stage::Sending,
                saw_activity: false,
                settled: false,
                checking: false,
            },
        );
        let mut frame = SessionFrame {
            session_id: "session".into(),
            history: Default::default(),
            message_page: Default::default(),
            settlement: None,
            projection: RunProjection::new("session"),
            access: None,
            dialogs: Vec::new(),
            pending_resume: true,
            event: "connection_online".into(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            observed_at: std::time::Instant::now(),
        };
        frame.projection.phase = RunPhase::Settled(SettlementOutcome::Interrupted);
        panel.observe(0, &frame);
        assert!(!panel.requests[&0].settled);
        assert!(panel.resuming(0));
        assert!(!panel.shows_panel(0));
        frame.event = "agent_start".into();
        frame.projection.phase = RunPhase::Accepted;
        panel.observe(0, &frame);
        frame.event = "agent_settled".into();
        frame.projection.phase = RunPhase::Settled(SettlementOutcome::Completed);
        panel.observe(0, &frame);
        assert!(panel.requests[&0].settled);
        assert!(!panel.resuming(0));
    }

    #[test]
    fn returning_after_a_resumed_run_finished_releases_the_queue_controls() {
        let mut panel = Panel::default();
        panel.requests.insert(
            0,
            Request {
                action: Action::Resume { after: Some(12) },
                stage: Stage::Running,
                saw_activity: false,
                settled: false,
                checking: false,
            },
        );
        panel.select();
        let mut frame = SessionFrame {
            session_id: "original".into(),
            history: Default::default(),
            message_page: Default::default(),
            settlement: None,
            projection: RunProjection::new("original"),
            access: None,
            dialogs: Vec::new(),
            pending_resume: true,
            event: "connection_online".into(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            observed_at: std::time::Instant::now(),
        };
        frame.projection.cursor = Some(12);
        frame.projection.phase = RunPhase::Settled(SettlementOutcome::Interrupted);
        panel.observe(0, &frame);
        assert!(panel.resuming(0));
        assert!(!panel.shows_panel(0));
        frame.projection.cursor = Some(13);
        panel.observe(0, &frame);
        assert!(panel.operation_pending(0));
        frame.projection.cursor = Some(18);
        frame.projection.phase = RunPhase::Settled(SettlementOutcome::Completed);
        frame.pending_resume = false;
        panel.observe(1, &frame);
        assert!(panel.operation_pending(0));
        frame.event.clear();
        panel.observe(0, &frame);
        assert!(!panel.operation_pending(0));
    }
}
