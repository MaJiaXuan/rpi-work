//! Device-local recovery for committed composer drafts.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

use gpui::{BackgroundExecutor, Context};
use serde::{Deserialize, Serialize};

use super::{Shell, message_queue, session_storage};
use super::{
    attachment_storage,
    attachments::{Attachment, FileOrigin},
};
use crate::data::Snapshot as Workspace;
use crate::prompt::{Draft, Feedback, FileReference};

#[path = "draft_verification.rs"]
mod verification;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum DraftKey {
    Session(usize),
    NewConversation(Option<usize>),
}

impl DraftKey {
    pub(super) fn composer_id(self) -> gpui::ElementId {
        match self {
            Self::Session(index) => ("session-composer", index).into(),
            Self::NewConversation(Some(index)) => ("project-composer", index).into(),
            Self::NewConversation(None) => "welcome-composer".into(),
        }
    }
}

/// Drafts belong to a node, not to the currently selected session. Attachment
/// reads and disk checkpoints use the same key as the text they accompany.
#[derive(Default)]
pub(super) struct Drafts {
    items: HashMap<DraftKey, Draft>,
    selecting: HashSet<DraftKey>,
    storage: Option<Storage>,
}

struct Storage {
    directory: PathBuf,
    entries: HashMap<DraftKey, Checkpoint>,
}

type DraftWriter = session_storage::CheckpointWriter<Snapshot>;

#[derive(Default, Serialize, Deserialize)]
struct Document {
    text: String,
    unconfirmed: bool,
    #[serde(default)]
    references: Vec<FileReference>,
    #[serde(default)]
    feedback: Vec<Feedback>,
    #[serde(default)]
    origins: Vec<Option<FileOrigin>>,
    #[serde(default)]
    assets: Option<String>,
    #[serde(default)]
    missing_attachments: bool,
}

#[derive(Default)]
pub(super) struct Snapshot {
    document: Document,
    assets: Option<Arc<Assets>>,
}

// A typing checkpoint shares the existing immutable file. Only a change
// to the ordered list of attachment IDs needs another binary write.
struct Assets {
    path: OnceLock<PathBuf>,
    files: Vec<Attachment>,
}

#[derive(Default, PartialEq, Eq)]
struct Revision {
    input: Option<u64>,
    attachments: Vec<u64>,
    feedback: Vec<u64>,
    references: Vec<(u64, bool)>,
    unconfirmed: bool,
    missing: bool,
}

impl Revision {
    fn of(draft: &Draft, queued: bool) -> Self {
        Self {
            input: (!draft.input.text.is_empty()).then_some(draft.input.revision),
            attachments: draft.attachments.iter().map(|a| a.id).collect(),
            feedback: draft.feedback.iter().map(|f| f.id).collect(),
            references: draft
                .references
                .iter()
                .map(|r| (r.id, r.revision.is_some()))
                .collect(),
            unconfirmed: draft.confirm_restored_delivery || draft.delivery_unconfirmed() || queued,
            missing: draft.missing_attachments,
        }
    }
}

struct Checkpoint {
    writer: DraftWriter,
    requested: Revision,
    assets: Option<Arc<Assets>>,
}

impl Drafts {
    pub(super) fn transfer(&mut self, from: DraftKey, destination: &mut Self, to: DraftKey) {
        if let Some(draft) = self.items.remove(&from) {
            destination.items.insert(to, draft);
        }
        if let (Some(source), Some(target)) = (&mut self.storage, &mut destination.storage)
            && let Some(checkpoint) = source.entries.remove(&from)
        {
            target.entries.insert(to, checkpoint);
        }
    }

    pub(super) fn new(persistent: bool) -> Self {
        Self {
            storage: persistent
                .then(|| session_storage::directory("gpui-drafts"))
                .flatten()
                .map(|directory| Storage {
                    directory,
                    entries: HashMap::new(),
                }),
            ..Self::default()
        }
    }

    pub(super) fn get(&self, key: &DraftKey) -> Option<&Draft> {
        self.items.get(key)
    }

    pub(super) fn get_mut(&mut self, key: &DraftKey) -> Option<&mut Draft> {
        self.items.get_mut(key)
    }

    pub(super) fn edit(&mut self, key: DraftKey) -> &mut Draft {
        self.items.entry(key).or_default()
    }

    pub(super) fn finish_composition(&mut self, key: DraftKey) {
        if let Some(draft) = self.get_mut(&key) {
            draft.input.finish_composition();
        }
    }

    pub(super) fn begin_attachments(&mut self, key: DraftKey) -> bool {
        self.selecting.insert(key)
    }

    pub(super) fn finish_attachments(&mut self, key: DraftKey) -> bool {
        self.selecting.remove(&key)
    }

    pub(super) fn loading_attachments(&self, key: DraftKey) -> bool {
        self.selecting.contains(&key)
    }

    pub(super) fn save_failed(&self, key: DraftKey) -> bool {
        self.storage
            .as_ref()
            .and_then(|s| s.entries.get(&key))
            .is_some_and(|entry| entry.writer.failed())
    }

    pub(super) fn persist(&mut self, key: DraftKey, queue: &message_queue::Panel) -> bool {
        self.save(key, queue, None)
    }

    fn save(
        &mut self,
        key: DraftKey,
        queue: &message_queue::Panel,
        executor: Option<&BackgroundExecutor>,
    ) -> bool {
        self.storage
            .as_mut()
            .and_then(|s| s.entries.get_mut(&key))
            .is_none_or(|entry| {
                entry.save(
                    self.items.get(&key),
                    enqueue_unconfirmed(queue, key),
                    executor,
                )
            })
    }

    pub(super) fn writers(&self) -> impl Iterator<Item = DraftWriter> + '_ {
        self.storage
            .iter()
            .flat_map(|storage| storage.entries.values().map(|entry| entry.writer.clone()))
    }
}

fn asset_path(path: &Path, name: &str) -> io::Result<PathBuf> {
    let file = Path::new(name);
    if file.file_name().and_then(|s| s.to_str()) != Some(name)
        || !name.starts_with("draft-")
        || file.extension().is_none_or(|ext| ext != "pending")
    {
        return Err(io::Error::other("invalid draft asset path"));
    }
    Ok(path.with_extension("assets").join(file))
}

fn read(path: &Path) -> io::Result<Option<(Draft, Option<Arc<Assets>>)>> {
    let Some(value) = session_storage::read(path)? else {
        return Ok(None);
    };
    let doc: Document = serde_json::from_value(value)?;
    let mut draft = Draft::default();
    if !draft.restore_chips(doc.references, doc.feedback) {
        return Err(io::Error::other("invalid draft chips"));
    }
    draft.input.replace(None, &doc.text);
    draft.confirm_restored_delivery = doc.unconfirmed;
    draft.missing_attachments = doc.missing_attachments;
    let mut assets = None;
    if let Some(name) = doc.assets {
        let result = asset_path(path, &name).and_then(|file| {
            let (text, mut files) = attachment_storage::load(&file)?;
            if !text.is_empty() || files.is_empty() || files.len() != doc.origins.len() {
                return Err(io::Error::other("inconsistent draft assets"));
            }
            for (item, origin) in files.iter_mut().zip(doc.origins) {
                item.origin = origin;
            }
            draft
                .try_add_attachments(&mut files)
                .map_err(io::Error::other)?;
            Ok(file)
        });
        match result {
            Ok(file) => {
                assets = Some(Arc::new(Assets {
                    path: OnceLock::from(file),
                    files: vec![],
                }))
            }
            Err(_) => draft.missing_attachments = true,
        }
    } else if !doc.origins.is_empty() {
        draft.missing_attachments = true;
    }
    Ok(Some((draft, assets)))
}

fn write(path: &Path, snapshot: &Snapshot) -> io::Result<()> {
    let dir = path.with_extension("assets");
    let doc = &snapshot.document;
    let mut keep = None;
    if doc.text.is_empty()
        && doc.references.is_empty()
        && doc.feedback.is_empty()
        && !doc.missing_attachments
        && snapshot.assets.is_none()
    {
        match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            result => result?,
        }
    } else {
        let mut json = serde_json::to_value(doc)?;
        if let Some(assets) = &snapshot.assets {
            if assets.path.get().is_none() {
                let file = attachment_storage::save(&dir, "draft-", "", &assets.files)?;
                let _ = assets.path.set(file);
            }
            let file = assets.path.get().unwrap();
            if !file.is_file() {
                return Err(io::Error::other("draft assets unavailable"));
            }
            json["assets"] = serde_json::to_value(file.file_name().unwrap().to_str())?;
            keep = Some(file);
        }
        session_storage::write(path, &json)?;
    }
    // Publish the new document before retiring the old payload.
    for file in attachment_storage::records(&dir)? {
        if Some(&file) != keep {
            fs::remove_file(file)?;
        }
    }
    if keep.is_none() {
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

impl Drafts {
    /// Register the checkpoint once. Only a disk restore needs verification.
    fn restore(&mut self, key: DraftKey, snapshot: &Workspace) -> Option<String> {
        let storage = self.storage.as_mut()?;
        if storage.entries.contains_key(&key) {
            return None;
        }
        let node = session_storage::node_scope(snapshot)?;
        let (project, session) = match key {
            DraftKey::Session(index) => {
                let session = &snapshot.sessions[index];
                (session.project_id.as_str(), Some(session.id.as_str()))
            }
            DraftKey::NewConversation(Some(index)) => (snapshot.projects[index].id.as_str(), None),
            DraftKey::NewConversation(None) => return None,
        };
        let path = session_storage::file(&storage.directory, &node, project, session);
        let mut requested = Revision::default();
        let mut assets = None;
        let mut restored = false;
        if let std::collections::hash_map::Entry::Vacant(entry) = self.items.entry(key) {
            match read(&path) {
                Ok(Some((draft, files))) => {
                    requested = Revision::of(&draft, false);
                    entry.insert(draft);
                    assets = files;
                    restored = true;
                }
                Ok(None) => {}
                Err(error) => {
                    eprintln!("Could not restore composer draft: {error}");
                    entry.insert(Draft::default()).attachment_notice =
                        Some("无法读取本机草稿，请核对后再编辑。".into());
                }
            }
        }
        storage.entries.insert(
            key,
            Checkpoint {
                writer: DraftWriter::new(path, write, "composer draft"),
                requested,
                assets,
            },
        );
        restored.then(|| project.to_owned())
    }

    fn remove_session(&mut self, index: usize, snapshot: &Workspace) {
        let key = DraftKey::Session(index);
        self.selecting.remove(&key);
        self.items.remove(&key);
        if let (Some(storage), Some(node)) =
            (&mut self.storage, session_storage::node_scope(snapshot))
        {
            let session = &snapshot.sessions[index];
            let path = session_storage::file(
                &storage.directory,
                &node,
                &session.project_id,
                Some(&session.id),
            );
            if let Some(entry) = storage.entries.remove(&key) {
                entry.writer.write_now(Snapshot::default());
            } else if let Err(error) = write(&path, &Snapshot::default()) {
                eprintln!("Could not remove deleted session draft: {error}");
            }
        }
    }

    fn persist_all(&mut self, queue: &message_queue::Panel, executor: &BackgroundExecutor) {
        if let Some(storage) = &mut self.storage {
            for (&key, entry) in &mut storage.entries {
                entry.save(
                    self.items.get(&key),
                    enqueue_unconfirmed(queue, key),
                    Some(executor),
                );
            }
        }
    }

    pub(super) fn bind_welcome(
        &mut self,
        project: usize,
        index: usize,
        snapshot: &Workspace,
        queue: &message_queue::Panel,
    ) {
        let from = DraftKey::NewConversation(Some(project));
        let to = DraftKey::Session(index);
        let Some(mut draft) = self.items.remove(&from) else {
            return;
        };
        draft.input.finish_composition();
        self.items.insert(to, draft);
        // Register the destination without loading over the transferred draft.
        self.restore(to, snapshot);
        if self.persist(to, queue) {
            self.persist(from, queue);
        } else if let Some(storage) = &mut self.storage {
            // Do not let a later autosave erase the only durable copy.
            storage.entries.remove(&from);
        }
    }
}

impl Shell {
    pub(super) fn restore_draft(&mut self, key: DraftKey, cx: &mut Context<Self>) {
        if let Some(project) = self.drafts.restore(key, &self.snapshot) {
            self.verify_restored_draft(key, project, cx);
        }
    }

    pub(super) fn remove_session_draft(&mut self, index: usize) {
        self.runtime.turn_timings.forget(index);
        self.queue.forget_session(&self.snapshot, index);
        self.question_drafts.reconcile(index, &[]);
        self.drafts.remove_session(index, &self.snapshot);
    }

    pub(super) fn persist_active_draft(&mut self, executor: &BackgroundExecutor) {
        self.drafts
            .save(self.draft_key(), &self.queue, Some(executor));
    }

    pub(super) fn persist_drafts(&mut self, executor: &BackgroundExecutor) {
        self.drafts.persist_all(&self.queue, executor);
    }
}

fn enqueue_unconfirmed(queue: &message_queue::Panel, key: DraftKey) -> bool {
    match key {
        DraftKey::Session(index) => queue.enqueue_unconfirmed(index),
        _ => false,
    }
}

impl Checkpoint {
    fn save(
        &mut self,
        draft: Option<&Draft>,
        queued: bool,
        executor: Option<&BackgroundExecutor>,
    ) -> bool {
        if draft.is_some_and(|draft| !draft.input.is_committed()) {
            return true;
        }
        let next = draft.map(|d| Revision::of(d, queued)).unwrap_or_default();
        if self.requested == next
            && (executor.is_some() || !self.writer.busy())
            && !self.writer.failed()
        {
            return true;
        }
        if self.requested.attachments != next.attachments {
            self.assets = draft.filter(|d| !d.attachments.is_empty()).map(|d| {
                Arc::new(Assets {
                    path: OnceLock::new(),
                    files: d.attachments.clone(),
                })
            });
        }
        self.requested = next;
        let value = draft
            .map(|draft| Snapshot {
                document: Document {
                    text: draft.input.text.clone(),
                    unconfirmed: self.requested.unconfirmed,
                    references: draft.references.clone(),
                    feedback: draft.feedback.clone(),
                    origins: draft.attachments.iter().map(|a| a.origin.clone()).collect(),
                    assets: None,
                    missing_attachments: draft.missing_attachments,
                },
                assets: self.assets.clone(),
            })
            .unwrap_or_default();
        if let Some(executor) = executor {
            self.writer
                .enqueue_after(value, executor, Duration::from_millis(250));
            true
        } else {
            self.writer.write_now(value)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::attachments::load_file;
    use rpi_extcore::prompt::PromptBlock;
    use serde_json::json;
    use work_viewmodel::diff_view::DraftFeedback;

    fn stored_drafts(directory: &Path) -> Drafts {
        Drafts {
            storage: Some(Storage {
                directory: directory.into(),
                entries: HashMap::new(),
            }),
            ..Drafts::default()
        }
    }

    #[test]
    fn binding_moves_only_the_originating_project_draft_in_memory_and_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::fixture();
        workspace.node_id = Some("alpha".into());
        let mut drafts = stored_drafts(dir.path());
        let queue = message_queue::Panel::default();
        let from = DraftKey::NewConversation(Some(0));
        let other = DraftKey::NewConversation(Some(1));
        let to = DraftKey::Session(0);
        for (key, value) in [(from, "message"), (other, "unrelated")] {
            drafts.restore(key, &workspace);
            drafts.edit(key).input.replace(None, value);
            assert!(drafts.persist(key, &queue));
        }
        drafts.bind_welcome(0, 0, &workspace, &queue);
        let mut restored = stored_drafts(dir.path());
        for key in [from, other, to] {
            restored.restore(key, &workspace);
        }
        for state in [drafts, restored] {
            assert!(state.get(&from).is_none());
            assert_eq!(state.get(&to).unwrap().message(), "message");
            assert_eq!(state.get(&other).unwrap().message(), "unrelated");
        }
    }

    #[test]
    fn deleting_a_session_invalidates_its_attachment_picker_only() {
        let mut drafts = Drafts::default();
        let key = DraftKey::Session(0);
        let other = DraftKey::Session(1);
        assert!(drafts.begin_attachments(key));
        assert!(!drafts.begin_attachments(key));
        assert!(drafts.begin_attachments(other));
        drafts.remove_session(0, &Workspace::fixture());
        assert!(!drafts.finish_attachments(key));
        assert!(drafts.loading_attachments(other));
        assert!(drafts.finish_attachments(other));
    }

    fn checkpoint(path: &Path) -> Checkpoint {
        Checkpoint {
            writer: DraftWriter::new(path.into(), write, "test"),
            requested: Revision::default(),
            assets: None,
        }
    }

    #[test]
    fn saves_by_node_project_and_session_and_removes_cleared_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = session_storage::file(dir.path(), "node:alpha", "project", Some("session"));
        let other_node = session_storage::file(dir.path(), "node:beta", "project", Some("session"));
        let other_project =
            session_storage::file(dir.path(), "node:alpha", "other", Some("session"));
        let welcome = session_storage::file(dir.path(), "node:alpha", "project", None);
        assert!(read(&path).unwrap().is_none());
        session_storage::write(
            &path,
            &json!({"text":"中文草稿\nsecond line","unconfirmed":true}),
        )
        .unwrap();
        let (mut draft, _) = read(&path).unwrap().unwrap();
        assert_eq!(draft.input.text, "中文草稿\nsecond line");
        assert!(!draft.can_send());
        assert!(draft.confirm_restored_delivery);
        assert!(read(&other_node).unwrap().is_none());
        assert!(read(&other_project).unwrap().is_none());
        draft.load_sent_message("新会话", vec![]);
        assert!(checkpoint(&welcome).save(Some(&draft), false, None));
        write(&path, &Snapshot::default()).unwrap();
        assert!(read(&path).unwrap().is_none());
        assert_eq!(read(&welcome).unwrap().unwrap().0.input.text, "新会话");
    }

    #[test]
    fn chip_only_draft_round_trips_and_saves_middle_removals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.json");
        let mut entry = checkpoint(&path);
        let mut draft = Draft::default();
        assert!(draft.add_file_reference("src/中文 test.rs"));
        assert!(draft.add_page_feedback("header".into(), "first"));
        assert!(draft.add_page_feedback("footer".into(), "middle"));
        assert!(draft.add_feedback(DraftFeedback {
            path: "src/main.rs",
            staged: true,
            index: 5,
            revision: "version-a".into(),
            location: "main.rs · 1".into(),
            comment: "检查",
            message: "行内反馈 · main.rs\n  original line\n检查".into()
        }));
        assert!(entry.save(Some(&draft), false, None));
        draft.references[0].revision = Some("file-v1".into());
        assert!(entry.save(Some(&draft), false, None));
        draft.feedback.remove(1);
        assert!(entry.save(Some(&draft), false, None));
        let (mut restored, _) = read(&path).unwrap().unwrap();
        assert_eq!(restored.message(), draft.message());
        assert_eq!(restored.references[0].revision.as_deref(), Some("file-v1"));
        let anchor = restored.feedback[1].diff.as_ref().unwrap();
        assert!(anchor.staged);
        assert_eq!((anchor.index, anchor.revision.as_str()), (5, "version-a"));
        let sent = restored.submitted();
        assert!(restored.add_page_feedback("new".into(), "after"));
        assert!(restored.add_file_reference("new.rs"));
        restored.clear_submitted(sent);
        assert_eq!(restored.references[0].path, "new.rs");
        assert_eq!(restored.feedback[0].comment, "after");
    }

    #[test]
    fn assets_survive_source_changes_and_are_reused_until_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.json");
        let source = dir.path().join("a.pdf");
        let mut entry = checkpoint(&path);
        let mut draft = Draft::default();
        fs::write(&source, b"%PDF-old").unwrap();
        let pdf = load_file(source.clone(), true, &mut 0).unwrap();
        let png=Attachment::inline("截图.png".into(),PromptBlock::Image{mime_type:"image/png".into(),data:"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAwUBAScY42YAAAAASUVORK5CYII=".into()});
        draft.add_attachments(vec![pdf, png]);
        assert!(entry.save(Some(&draft), false, None));
        let assets = path.with_extension("assets");
        let before = attachment_storage::records(&assets).unwrap();
        assert_eq!(before.len(), 1);
        let (saved, _) = read(&path).unwrap().unwrap();
        assert_eq!(saved.attachments.len(), 2);
        assert!(saved.attachments[0].origin.as_ref().unwrap().unchanged());
        assert_eq!(saved.attachments[1].block, draft.attachments[1].block);
        draft.input.replace(None, "check");
        assert!(entry.save(Some(&draft), true, None));
        assert_eq!(attachment_storage::records(&assets).unwrap(), before);
        fs::write(&source, b"%PDF-changed").unwrap();
        let (saved, _) = read(&path).unwrap().unwrap();
        assert!(saved.confirm_restored_delivery);
        assert!(!saved.attachments[0].origin.as_ref().unwrap().unchanged());
        assert_eq!(
            saved.attachments[0].project_file.as_deref().unwrap(),
            b"%PDF-old"
        );
        draft.attachments.remove(0);
        assert!(entry.save(Some(&draft), false, None));
        assert!(!before[0].exists());
        assert_eq!(
            read(&path).unwrap().unwrap().0.attachments[0].name,
            "截图.png"
        );
        draft.clear_submitted(draft.submitted());
        assert!(entry.save(Some(&draft), false, None));
        assert!(!path.exists());
        assert!(!assets.exists());
    }

    #[test]
    fn failed_document_write_keeps_the_previous_attachment_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.json");
        let mut entry = checkpoint(&path);
        let mut draft = Draft::default();
        draft.add_attachments(vec![Attachment::inline(
            "old.txt".into(),
            PromptBlock::Text {
                text: "original".into(),
            },
        )]);
        assert!(entry.save(Some(&draft), false, None));
        draft.attachments.clear();
        draft.input.replace(None, &"x".repeat(1024 * 1024));
        assert!(!entry.save(Some(&draft), false, None));
        assert_eq!(
            read(&path).unwrap().unwrap().0.attachments[0].name,
            "old.txt"
        );
        draft.input.clear_after_send();
        assert!(entry.save(Some(&draft), false, None));
        assert!(!path.with_extension("assets").exists());
    }

    #[test]
    fn corrupt_cache_preserves_text_and_requires_explicit_removal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.json");
        let mut entry = checkpoint(&path);
        let mut draft = Draft::default();
        draft.input.replace(None, "保留正文");
        draft.add_attachments(vec![Attachment::inline(
            "a.txt".into(),
            PromptBlock::Text { text: "abc".into() },
        )]);
        assert!(entry.save(Some(&draft), false, None));
        let file = attachment_storage::records(&path.with_extension("assets"))
            .unwrap()
            .pop()
            .unwrap();
        fs::write(&file, b"truncated").unwrap();
        let (mut saved, _) = read(&path).unwrap().unwrap();
        assert!(saved.missing_attachments);
        assert_eq!(saved.input.text, "保留正文");
        assert!(!saved.can_send());
        saved.missing_attachments = false;
        assert!(saved.can_send());
        assert!(entry.save(Some(&saved), false, None));
        assert!(!file.exists());
        assert!(asset_path(&path, "../draft-other.pending").is_err());
    }
}
