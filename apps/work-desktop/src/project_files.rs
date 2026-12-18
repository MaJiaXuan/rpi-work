//! Project directory, source editors and change views.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, Context, Div, ElementId, FontWeight, HighlightStyle, IntoElement,
    Pixels, ScrollHandle, SharedString, StyledText, Task, Window, div, prelude::*, px, relative,
};
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
use work_client::{ClientError, Diff, FileContent, FileListing, GitStatus, WorkspaceClient};
use work_core::api::{ChangedFile, GitFileHistory, ProjectSearchQuery, ProjectSearchResults};
use work_viewmodel::conversation::markdown::FileReference;
use work_viewmodel::diff_view::LineCounts;
use work_viewmodel::{diff_view, file_view};

use super::rich_text::ReadingScroll;
use super::{Overlay, Shell, Sidebar};
use crate::icons::icon;

#[path = "project_changes_list.rs"]
mod changes_list;
#[path = "project_changes_menu.rs"]
mod changes_menu;
#[path = "project_changes_refresh.rs"]
mod changes_refresh;
pub(crate) use changes_refresh::Observation;
#[path = "file_preview.rs"]
mod file_preview;
#[path = "file_tree.rs"]
mod file_tree;
#[path = "project_lookup.rs"]
mod lookup;
#[path = "project_review_cache.rs"]
mod review_cache;
#[path = "source_editor.rs"]
mod source_editor;
pub(super) use file_preview::local_file;
use source_editor::DocumentId;
pub(super) use source_editor::{Edit, Save};

pub(super) const SPLIT_VIEW_WIDTH: f32 = 570.0;
const DEFAULT_FILE_TREE_WIDTH: f32 = 152.0;
const MIN_FILE_TREE_WIDTH: f32 = 120.0;
const MIN_SOURCE_PANE_WIDTH: f32 = 240.0;
const DIFF_HEIGHT: Pixels = px(460.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Files,
    Changes,
    Git,
    Browser(u64),
    Attachment,
    ConversationPreview,
    Search,
    FileHistory,
}

impl Tab {
    pub(super) fn browser_id(self) -> Option<u64> {
        if let Self::Browser(id) = self {
            return Some(id);
        }
        None
    }

    fn root(self) -> Option<Route> {
        match self {
            Self::Files
            | Self::Git
            | Self::Browser(_)
            | Self::Attachment
            | Self::ConversationPreview
            | Self::Search
            | Self::FileHistory => None,
            Self::Changes => Some(Route::Changes),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) enum Route {
    Directory {
        path: String,
        cursor: Option<String>,
    },
    Source(String),
    Changes,
    Search(ProjectSearchQuery),
    FileHistory(String),
    HistoryPatch {
        path: String,
        revision: Option<String>,
    },
    Diff {
        path: String,
        staged: bool,
    },
}

pub(crate) async fn read_source(
    client: &WorkspaceClient,
    id: &str,
    path: String,
    checkout: bool,
) -> Result<Contents, ClientError> {
    if file_preview::image_format(&path).is_some() {
        let image = if checkout {
            client.checkout_image(id, &path).await?
        } else {
            client.image(id, &path).await?
        };
        let preview =
            tokio::task::spawn_blocking(move || file_preview::ImagePreview::decode(image.bytes))
                .await
                .map_err(|error| ClientError::Protocol(error.to_string()))?;
        return Ok(Contents::Image(preview));
    }
    let source = if checkout {
        client.checkout_file(id, &path).await?
    } else {
        client.file(id, &path).await?
    };
    if source.path != path {
        return Err(ClientError::Protocol(
            "file path does not match request".into(),
        ));
    }
    Ok(Contents::Source(source))
}

impl Route {
    pub(crate) async fn read(
        self,
        client: &WorkspaceClient,
        id: &str,
    ) -> Result<Contents, ClientError> {
        match self {
            Self::Directory { path, cursor } => client
                .files_page(id, &path, cursor.as_deref())
                .await
                .map(Contents::Directory),
            Self::Source(path) => read_source(client, id, path, false).await,
            Self::Changes => client.git_status(id).await.map(Contents::Changes),
            Self::Search(query) => client.project_search(id, query).await.map(Contents::Search),
            Self::FileHistory(path) => client
                .git_file_history(id, &path)
                .await
                .map(Contents::FileHistory),
            Self::HistoryPatch { path, revision } => {
                let diff = client.git_file_diff(id, &path, revision.as_deref()).await?;
                if diff.path != path {
                    return Err(ClientError::Protocol(
                        "historical diff does not match request".into(),
                    ));
                }
                Ok(Contents::Diff(Arc::new(diff)))
            }
            Self::Diff { path, staged } => {
                let diff = client.diff(id, &path, staged).await?;
                if diff.path != path || diff.staged.is_some_and(|returned| returned != staged) {
                    return Err(ClientError::Protocol("diff does not match request".into()));
                }
                Ok(Contents::Diff(Arc::new(diff)))
            }
        }
    }
}

pub(crate) enum Contents {
    Directory(FileListing),
    Source(FileContent),
    Image(file_preview::ImagePreview),
    Changes(GitStatus),
    Search(ProjectSearchResults),
    FileHistory(GitFileHistory),
    Diff(Arc<Diff>),
}

pub(crate) async fn read_line_counts(
    client: &WorkspaceClient,
    project: &str,
    files: Vec<ChangedFile>,
    output: tokio::sync::mpsc::Sender<(String, Option<LineCounts>)>,
) {
    let mut remaining = files.into_iter();
    let mut pending = tokio::task::JoinSet::new();
    loop {
        // Keep the preview responsive without sending a request for every file at once.
        for file in remaining.by_ref().take(3 - pending.len()) {
            let client = client.clone();
            let project = project.to_owned();
            pending.spawn(async move {
                let mut counts = LineCounts::default();
                for staged in [true, false]
                    .into_iter()
                    .filter(|scope| if *scope { file.staged } else { file.unstaged })
                {
                    let route = Route::Diff {
                        path: file.path.clone(),
                        staged,
                    };
                    let Ok(Contents::Diff(diff)) = work_viewmodel::config_requests::bounded(
                        "读取 Git 增删统计",
                        route.read(&client, &project),
                    )
                    .await
                    else {
                        return (file.path, None);
                    };
                    let Some(scope) = diff_view::count_changes(&diff.patch) else {
                        return (file.path, None);
                    };
                    counts = counts + scope;
                }
                (file.path, (file.staged || file.unstaged).then_some(counts))
            });
        }
        match pending.join_next().await {
            Some(Ok(counts)) => {
                if output.send(counts).await.is_err() {
                    break;
                }
            }
            Some(_) => {}
            None => break,
        }
    }
}

struct Pending {
    _display: Task<()>,
    request: tokio::task::AbortHandle,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.request.abort();
    }
}

#[derive(Default)]
struct SourceTabs {
    paths: Vec<String>,
    active: Option<String>,
    pinned: HashSet<String>,
    closed: Vec<(String, Option<u32>)>,
    recent: Vec<String>,
    scroll: ScrollHandle,
    revealed: Rc<Cell<Option<(usize, Pixels)>>>,
}

#[derive(Clone, Copy)]
enum CloseSourceTabs {
    Current,
    Others,
    Right,
    All,
}

impl SourceTabs {
    fn close_targets(
        &self,
        path: &str,
        action: CloseSourceTabs,
    ) -> Option<impl Iterator<Item = &String>> {
        let anchor = self.paths.iter().position(|tab| tab == path)?;
        Some(
            self.paths
                .iter()
                .enumerate()
                .filter_map(move |(index, path)| {
                    let close = match action {
                        CloseSourceTabs::Current => index == anchor,
                        CloseSourceTabs::Others => index != anchor,
                        CloseSourceTabs::Right => index > anchor,
                        CloseSourceTabs::All => true,
                    };
                    (close
                        && (matches!(action, CloseSourceTabs::Current)
                            || !self.pinned.contains(path)))
                    .then_some(path)
                }),
        )
    }

    fn remove(&mut self, paths: &HashSet<&str>) -> bool {
        let active_index = self.active.as_ref().and_then(|active| {
            paths.contains(active.as_str()).then(|| {
                self.paths
                    .iter()
                    .take_while(|path| *path != active)
                    .filter(|path| !paths.contains(path.as_str()))
                    .count()
            })
        });
        self.paths.retain(|path| !paths.contains(path.as_str()));
        self.pinned.retain(|path| !paths.contains(path.as_str()));
        self.revealed.set(None);
        if let Some(index) = active_index {
            self.active = self.paths.get(index).or_else(|| self.paths.last()).cloned();
        }
        active_index.is_some()
    }

    fn labels(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        let mut counts = HashMap::new();
        for path in &self.paths {
            let (_, name) = split_source_path(path);
            *counts.entry(name).or_insert(0) += 1;
        }
        self.paths.iter().map(move |path| {
            let (parent, name) = split_source_path(path);
            (name, (counts[name] > 1).then_some(parent))
        })
    }
}

fn split_source_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or((".", path))
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) tab: Tab,
    route: Option<Route>,
    tree: file_tree::Tree,
    search: Option<lookup::Search>,
    history: Option<lookup::History>,
    file_write_capabilities: Option<work_core::api::Capabilities>,
    file_write_capabilities_read: Option<Task<()>>,
    source_tabs: HashMap<String, SourceTabs>,
    documents: source_editor::Documents,
    show_source: HashSet<DocumentId>,
    preview: Option<file_preview::Preview>,
    open_error: Option<String>,
    sequence: u64,
    pub(super) source_line: Option<u32>,
    focus_source_on_load: bool,
    pending: Option<Pending>,
    result: Option<Result<Contents, String>>,
    changes: Option<GitStatus>,
    changes_watch: Option<changes_refresh::Watch>,
    change_target: Option<(String, Option<bool>)>,
    collapsed_change_folders: HashMap<String, HashSet<String>>,
    changes_scroll: ScrollHandle,
    review_cache: review_cache::Cache,
    git_file_write: Option<Task<()>>,
    git_file_notice: Option<(String, bool)>,
    line_counts: HashMap<String, LineCounts>,
    counts_pending: Option<Pending>,
    counts_queued: HashMap<String, ChangedFile>,
    review_check: Option<Pending>,
    review_error: Option<String>,
    diff_scroll: ScrollHandle,
    diff_hunk: Option<usize>,
    diff_hunk_offsets: Rc<RefCell<Vec<Pixels>>>,
}

impl Panel {
    pub(super) fn has_open_document(&self, project: &str, path: &str) -> bool {
        self.documents
            .keys()
            .any(|id| id.project == project && id.path == path)
    }

    pub(super) fn staging_files(&self) -> bool {
        self.git_file_write.is_some()
    }

    pub(super) fn changes_empty(&self) -> Option<bool> {
        self.changes.as_ref().map(|status| status.files.is_empty())
    }

    pub(super) fn line_totals(&self) -> Option<LineCounts> {
        let files = &self.changes.as_ref()?.files;
        if files.is_empty() || files.len() != self.line_counts.len() {
            return None;
        }
        Some(
            self.line_counts
                .values()
                .copied()
                .fold(LineCounts::default(), |sum, counts| sum + counts),
        )
    }

    pub(super) fn cancel_review_check(&mut self) {
        self.review_check = None;
        self.review_error = None;
    }

    pub(super) fn set_review_notice(&mut self, message: impl Into<String>) {
        self.review_error = Some(message.into());
    }

    pub(super) fn clear_review_notice(&mut self) {
        self.review_error = None;
    }

    pub(super) fn checking_review(&self) -> bool {
        self.review_check.is_some()
    }
}

impl Shell {
    pub(super) fn project_keyboard_enabled(&self) -> bool {
        self.navigation_keyboard_enabled() && self.layout.overlay != Some(Overlay::Navigation)
    }

    fn can_write_project_file(&self, action: &str) -> bool {
        self.node
            .as_ref()
            .is_some_and(|node| node.is_local() || self.file_write_capability(action))
            && self
                .project
                .and_then(|index| self.snapshot.projects.get(index))
                .is_some_and(|project| !project.removed)
    }

    fn file_write_capability(&self, action: &str) -> bool {
        self.files
            .file_write_capabilities
            .as_ref()
            .is_some_and(|capabilities| {
                capabilities
                    .supported_actions
                    .iter()
                    .any(|available| available == action)
            })
    }

    fn read_file_write_capabilities(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|node| !node.is_local()) else {
            return;
        };
        if self.files.file_write_capabilities.is_some()
            || self.files.file_write_capabilities_read.is_some()
        {
            return;
        }
        let request = node.read_capabilities();
        self.files.file_write_capabilities_read = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |shell, cx| {
                shell.files.file_write_capabilities_read = None;
                shell.files.file_write_capabilities = result.ok().and_then(Result::ok);
                cx.notify();
            });
        }));
    }

    pub(super) fn reset_project_files(&mut self, cx: &mut Context<Self>) {
        self.files.changes_watch = None;
        self.reset_project_lookup();
        self.update_git_plugin(cx);
        self.files.cancel_review_check();
        self.files.changes_scroll = ScrollHandle::new();
        self.files.changes = None;
        self.files.git_file_notice = None;
        self.files.line_counts.clear();
        self.files.counts_pending = None;
        self.files.counts_queued.clear();
        let route = if self.files.tab == Tab::Files {
            self.read_file_write_capabilities(cx);
            self.prepare_file_tree(cx);
            self.project
                .and_then(|index| self.snapshot.projects.get(index))
                .and_then(|project| self.files.source_tabs.get(&project.id))
                .and_then(|tabs| {
                    tabs.revealed.set(None);
                    tabs.active.clone()
                })
                .map(Route::Source)
        } else {
            self.files.tab.root()
        };
        self.read_project(route, cx);
    }

    pub(super) fn refresh_git_changes(&mut self, cx: &mut Context<Self>) {
        self.files.changes = None;
        self.files.git_file_notice = None;
        self.read_project(Some(Route::Changes), cx);
    }

    fn observe_line_counts(&mut self, cx: &mut Context<Self>) {
        self.files.line_counts.clear();
        self.files.counts_pending = None;
        self.files.counts_queued.clear();
        if let Some(changes) = self.files.changes.as_ref().filter(|s| s.is_repository) {
            self.read_change_counts(changes.files.clone(), cx);
        }
    }

    fn read_change_counts(&mut self, files: Vec<ChangedFile>, cx: &mut Context<Self>) {
        let (Some(node), Some(project)) = (self.node.as_ref(), self.project) else {
            return;
        };
        if files.is_empty() {
            return;
        }
        if self.files.counts_pending.is_some() {
            for file in files {
                self.files.counts_queued.insert(file.path.clone(), file);
            }
            return;
        }
        let (mut updates, request) =
            node.project_line_counts(self.snapshot.projects[project].id.clone(), files);
        let display = cx.spawn(async move |this, cx| {
            while let Some((path, counts)) = updates.recv().await {
                if this
                    .update(cx, |shell, cx| {
                        let previous = match counts {
                            Some(counts) => shell.files.line_counts.insert(path, counts),
                            None => shell.files.line_counts.remove(&path),
                        };
                        if previous != counts {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
            let _ = this.update(cx, |shell, cx| {
                shell.files.counts_pending = None;
                let queued = std::mem::take(&mut shell.files.counts_queued);
                shell.read_change_counts(queued.into_values().collect(), cx);
            });
        });
        self.files.counts_pending = Some(Pending {
            _display: display,
            request,
        });
    }

    pub(super) fn git_line_counts(&self, counts: LineCounts) -> Div {
        div()
            .flex()
            .flex_none()
            .gap(px(6.0))
            .font_family("Menlo")
            .child(self.text(format!("+{}", counts.added), 11.0, self.palette.success))
            .child(self.text(format!("−{}", counts.removed), 11.0, self.palette.danger))
    }

    pub(super) fn open_message_file_link(path: &str, window: &mut Window, cx: &mut gpui::App) {
        let Some(file) = FileReference::parse(path) else {
            return;
        };
        let shell = window
            .root::<gpui_component::Root>()
            .flatten()
            .and_then(|root| crate::workbench(root.read(cx), cx));
        let Some(shell) = shell else {
            return;
        };
        shell.update(cx, |shell, cx| {
            let Some(selected) = shell
                .project
                .and_then(|index| shell.snapshot.projects.get(index))
                .filter(|selected| !selected.removed)
            else {
                return;
            };
            let project = selected.id.clone();
            if file_preview::image_format(&file.path).is_some() && !file.absolute() {
                shell.preview_change_source(&project, &file.path, window, cx);
            } else {
                shell.open_file_reference(&project, &file, window, cx);
            }
        });
    }

    pub(super) fn open_file_reference(
        &mut self,
        project: &str,
        file: &FileReference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if file.absolute() {
            self.preview_checkout(project, file, window, cx);
        } else {
            self.open_tool_source(project, &file.path, file.line, window, cx);
        }
    }

    pub(super) fn open_tool_source(
        &mut self,
        project: &str,
        path: &str,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .is_some_and(|selected| !selected.removed && selected.id == project)
        {
            return;
        }
        self.reveal_inspector(window);
        self.show_project_tab(Tab::Files, cx);
        self.open_source(path, window, cx);
        if self.files.tab != Tab::Files {
            return;
        }
        self.files.source_line = line;
        if line.is_some()
            && let Some(document) = self.active_document_id()
        {
            self.files.show_source.insert(document);
        }
    }

    fn open_source(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(root) = self
            .node
            .as_ref()
            .filter(|node| node.is_local())
            .and_then(|_| {
                self.project
                    .and_then(|index| self.snapshot.projects.get(index))
            })
            .map(|p| std::path::PathBuf::from(&p.path))
            && self.preview_local_document(root, path, window, cx)
        {
            return;
        }
        let Some(project) = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
        else {
            return;
        };
        let project = project.id.clone();
        let tabs = self.files.source_tabs.entry(project.clone()).or_default();
        tabs.revealed.set(None);
        tabs.recent.retain(|item| item != path);
        tabs.recent.insert(0, path.to_owned());
        tabs.recent.truncate(30);
        if !tabs.paths.iter().any(|open| open == path) {
            tabs.paths.push(path.to_owned());
        }
        tabs.active = Some(path.to_owned());
        if self.preferences.follow_source_in_tree {
            self.reveal_source_tree_path(&project, path, cx);
        }
        if matches!(&self.files.route, Some(Route::Source(open)) if open == path) {
            if matches!(self.files.result, Some(Err(_))) {
                self.retry_project_read(cx);
            } else {
                cx.notify();
            }
        } else {
            self.read_project(Some(Route::Source(path.to_owned())), cx);
        }
        self.request_source_focus(window);
    }

    pub(super) fn desktop_documents(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        let project = self
            .project
            .and_then(|i| self.snapshot.projects.get(i))
            .ok_or("No current project")?;
        let tabs = self.files.source_tabs.get(&project.id);
        if action == "files.tabs" {
            return Ok(
                serde_json::json!({"paths":tabs.map_or(&[][..],|t|t.paths.as_slice()),"active":tabs.and_then(|t|t.active.as_ref())}),
            );
        }
        let id = self.active_document_id().ok_or("No active source file")?;
        if action == "files.close" {
            self.close_source_tabs(&id, CloseSourceTabs::Current, window, cx);
            return Ok(serde_json::json!({"status":"close_requested","path":id.path}));
        }
        // A background window may not have rendered since the read finished.
        // Only materialize the matching loaded document, never a pending read.
        if !self.files.documents.contains_key(&id) {
            self.sync_source_editor(window, cx);
        }
        self.desktop_save_document(&id, cx)
    }
    fn reopen_source_tab(&mut self, project: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .is_none_or(|current| current.id != project)
        {
            return;
        }
        if let Some((path, line)) = self
            .files
            .source_tabs
            .get_mut(project)
            .and_then(|tabs| tabs.closed.pop())
        {
            self.open_tool_source(project, &path, line, window, cx);
        }
    }

    fn close_source_tabs(
        &mut self,
        target: &DocumentId,
        action: CloseSourceTabs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .map(|project| &project.id)
            != Some(&target.project)
        {
            return;
        }
        let Some(paths) = self
            .files
            .source_tabs
            .get(&target.project)
            .and_then(|tabs| tabs.close_targets(&target.path, action))
        else {
            return;
        };
        let documents: Vec<_> = paths
            .map(|path| DocumentId {
                project: target.project.clone(),
                path: path.clone(),
            })
            .collect();
        if documents.is_empty() {
            return;
        }
        self.layout.inspector_focus.focus(window);
        let project = target.project.clone();
        self.discard_source_edits(documents, window, cx, move |shell, documents, cx| {
            let Some(tabs) = shell.files.source_tabs.get_mut(&project) else {
                return;
            };
            let paths = documents.iter().map(|id| id.path.as_str()).collect();
            let active_closed = tabs.remove(&paths);
            for id in &documents {
                let line = shell
                    .files
                    .documents
                    .get(id)
                    .map(|document| document.input.read(cx).cursor_position().line + 1);
                tabs.closed.retain(|(path, _)| path != &id.path);
                tabs.closed.push((id.path.clone(), line));
                if tabs.closed.len() > 30 {
                    tabs.closed.remove(0);
                }
                shell.files.documents.remove(id);
                shell.files.show_source.remove(id);
            }
            if active_closed
                && shell.files.tab == Tab::Files
                && shell
                    .project
                    .and_then(|index| shell.snapshot.projects.get(index))
                    .is_some_and(|selected| selected.id == project)
            {
                let next = tabs.active.clone().map(Route::Source);
                shell.read_project(next, cx);
                shell.files.focus_source_on_load = shell.files.route.is_some();
            } else {
                cx.notify();
            }
        });
    }

    fn retry_project_read(&mut self, cx: &mut Context<Self>) {
        if matches!(self.files.result, Some(Err(_))) && self.files.route.is_some() {
            let line = self.files.source_line;
            self.read_project(self.files.route.clone(), cx);
            self.files.focus_source_on_load = matches!(self.files.route, Some(Route::Source(_)));
            self.files.source_line = line;
        }
    }

    fn read_project(&mut self, route: Option<Route>, cx: &mut Context<Self>) {
        self.clear_source_context_menu();
        self.cancel_comment();
        self.files.pending = None;
        self.files.result = None;
        self.files.preview = None;
        self.files.open_error = None;
        self.files.source_line = None;
        self.files.focus_source_on_load = false;
        self.files.change_target = None;
        self.files.review_cache.patch.take();
        self.files.diff_scroll = ScrollHandle::new();
        self.files.diff_hunk = None;
        self.files.diff_hunk_offsets = Rc::default();
        self.files.route = route.clone();
        self.prune_source_documents();
        self.files.sequence += 1;
        cx.notify();
        let Some(route) = route else { return };
        if let Some(draft) = self.retained_source() {
            self.files.result = Some(Ok(draft));
            return;
        }
        let Some(project) = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
        else {
            self.files.result = Some(Err("请先选择项目。".into()));
            return;
        };
        let Some(node) = self.node.as_ref() else {
            self.files.result = Some(Err("连接节点后可读取项目文件。".into()));
            return;
        };
        let work = node.read_project(project.id.clone(), route);
        let request = work.abort_handle();
        let sequence = self.files.sequence;
        let display = cx.spawn(async move |this, cx| {
            let result = match work.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |shell, cx| {
                if shell.files.sequence == sequence {
                    shell.files.pending = None;
                    if let Ok(Contents::Changes(status)) = result {
                        let first = shell.change_selection(&status);
                        shell.files.changes = Some(status);
                        if first.is_some() {
                            shell.read_project(first, cx);
                        } else {
                            cx.notify();
                        }
                        shell.observe_line_counts(cx);
                    } else {
                        shell.files.result = Some(result);
                        cx.notify();
                    }
                }
            });
        });
        self.files.pending = Some(Pending {
            _display: display,
            request,
        });
    }

    pub(super) fn show_project_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let was_plugin = self.plugin_ui.inspector.is_some();
        self.plugin_ui.close_inspector();
        if self.files.tab != tab {
            if self.files.tab == Tab::Search {
                self.files.search = None;
            }
            if self.files.tab == Tab::FileHistory {
                self.files.history = None;
            }
            self.files.tab = tab;
            self.reset_project_files(cx);
        } else if was_plugin {
            cx.notify();
        }
    }

    pub(super) fn project_tabs(&self, cx: &mut Context<Self>) -> Div {
        div().flex().items_center().gap_1().children(
            [
                (Tab::Files, "project-files", "code-xml", "文件"),
                (Tab::Changes, "project-changes", "file-diff", "变更"),
                (
                    Tab::Search,
                    "project-search",
                    "search",
                    self.tr("搜索", "Search"),
                ),
                (
                    Tab::FileHistory,
                    "project-file-history-tab",
                    "clock",
                    self.tr("文件历史", "File History"),
                ),
            ]
            .into_iter()
            .filter(|(tab, ..)| matches!(tab, Tab::Files | Tab::Changes) || *tab == self.files.tab)
            .map(|(tab, id, shape, label)| {
                let palette = self.palette;
                let selected = self.plugin_ui.inspector.is_none()
                    && (self.files.tab == tab
                        || (self.files.tab == Tab::Git && tab == Tab::Changes));
                let color = if selected {
                    palette.text
                } else {
                    palette.muted
                };
                self.navigation_control(self.button_frame(id), self.project_keyboard_enabled())
                    .gap(px(6.0))
                    .child(crate::icons::icon(shape, 15.0, color))
                    .child(self.text(label, 12.0, color))
                    .when(selected, |button| {
                        button.bg(palette.hover).font_weight(FontWeight::MEDIUM)
                    })
                    .when(!selected, |button| {
                        button.hover(|style| style.bg(palette.subtle))
                    })
                    .focus(|style| style.border_color(palette.muted))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.layout.auto_hide_empty_changes = false;
                        this.show_project_tab(tab, cx);
                        cx.notify();
                    }))
            }),
        )
    }

    pub(super) fn project_contents(
        &self,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.files.tab {
            Tab::Search => return self.project_search_view(cx),
            Tab::FileHistory => return self.file_history_view(cx),
            _ => {}
        }
        if matches!(self.files.tab, Tab::Changes | Tab::Git) {
            let git = self.files.tab == Tab::Git && self.git_plugin_available();
            if git {
                return self.git_panel(cx).into_any_element();
            }
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .when(self.git_plugin_available(), |panel| {
                    panel.child(self.git_entry(cx))
                })
                .child(self.review_panel(cx))
                .into_any_element();
        }
        let split = (width >= SPLIT_VIEW_WIDTH).then(|| {
            let limits = MIN_FILE_TREE_WIDTH..=width - MIN_SOURCE_PANE_WIDTH;
            let tree_width = self
                .layout
                .file_tree_width
                .unwrap_or(DEFAULT_FILE_TREE_WIDTH)
                .clamp(*limits.start(), *limits.end());
            (tree_width, limits)
        });
        let content = match &self.files.route {
            Some(Route::Source(path)) => self.project_file_panel(path, cx),
            _ => self.project_note(
                self.tr("选择文件以打开。", "Select a file to open it."),
                false,
            ),
        };
        div()
            .relative()
            .flex()
            .when(split.is_none(), |panel| panel.flex_col())
            .flex_1()
            .min_h_0()
            .child(self.file_tree_element(split.as_ref().map(|(width, _)| *width), height, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .children(self.source_tab_strip(cx))
                    .child(
                        div()
                            .id(("project-source", self.files.sequence))
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .child(content),
                    ),
            )
            .when_some(split, |panel, (width, limits)| {
                panel.child(self.sidebar_divider(Sidebar::FileTree, width, width, limits, cx))
            })
            .into_any_element()
    }

    fn source_tab_strip(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let project = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))?;
        let tabs = self
            .files
            .source_tabs
            .get(&project.id)
            .filter(|tabs| !tabs.paths.is_empty())?;
        let palette = self.palette;
        let keyboard = self.project_keyboard_enabled();
        let active = tabs
            .paths
            .iter()
            .position(|path| Some(path) == tabs.active.as_ref());
        let scroll = tabs.scroll.clone();
        let revealed = tabs.revealed.clone();
        Some(
            div()
                .on_children_prepainted(move |_, window, cx| {
                    if let Some(index) = active {
                        // The next prepaint uses the viewport measured on this frame.
                        let target = Some((index, scroll.bounds().size.width));
                        if revealed.replace(target) != target {
                            scroll.scroll_to_item(index);
                            window.defer(cx, |window, _| window.refresh());
                        }
                    }
                })
                .id("source-tabs")
                .flex()
                .flex_none()
                .min_w_0()
                .overflow_x_scroll()
                .track_scroll(&tabs.scroll)
                .bg(palette.bg)
                .border_b_1()
                .border_color(palette.line)
                .children(tabs.paths.iter().zip(tabs.labels()).enumerate().map(
                    |(index, (path, (name, parent)))| {
                        let selected = active == Some(index);
                        let open = path.clone();
                        let close = DocumentId {
                            project: project.id.clone(),
                            path: path.clone(),
                        };
                        let dirty = self.source_tab_dirty(&close);
                        let pinned = tabs.pinned.contains(path);
                        let can_reopen = !tabs.closed.is_empty();
                        let menu_target = close.clone();
                        let shell = cx.entity().downgrade();
                        let viewport = tabs.scroll.clone();
                        let actions = [
                            (CloseSourceTabs::Current, self.tr("关闭当前", "Close Tab")),
                            (
                                CloseSourceTabs::Others,
                                self.tr("关闭其他", "Close Other Tabs"),
                            ),
                            (
                                CloseSourceTabs::Right,
                                self.tr("关闭右侧", "Close Tabs to the Right"),
                            ),
                            (CloseSourceTabs::All, self.tr("关闭全部", "Close All Tabs")),
                        ]
                        .map(|(action, label)| {
                            (
                                action,
                                label,
                                tabs.close_targets(path, action)
                                    .is_some_and(|mut targets| targets.next().is_some()),
                            )
                        });
                        let row = div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(33.0))
                            .pr_1()
                            .border_b_2()
                            .border_color(if selected {
                                palette.text
                            } else {
                                gpui::transparent_black()
                            })
                            .when(selected, |tab| tab.bg(palette.subtle))
                            .child(
                                self.button(SharedString::from(format!("open-source:{path}")), "")
                                    .h(px(28.0))
                                    .px_2()
                                    .gap(px(5.0))
                                    .justify_start()
                                    .max_w(px(176.0))
                                    .child(
                                        self.text(
                                            if dirty {
                                                format!("● {name}")
                                            } else {
                                                name.to_owned()
                                            },
                                            12.0,
                                            if selected {
                                                palette.text
                                            } else {
                                                palette.muted
                                            },
                                        )
                                        .min_w_0()
                                        .truncate(),
                                    )
                                    .when_some(parent, |button, parent| {
                                        button.child(
                                            self.text(parent.to_owned(), 11.0, palette.muted)
                                                .min_w_0()
                                                .max_w(px(90.0))
                                                .truncate(),
                                        )
                                    })
                                    .tab_index(0)
                                    .tab_stop(keyboard)
                                    .focus(|button| button.bg(palette.hover))
                                    .on_click(cx.listener(move |shell, _, window, cx| {
                                        shell.open_source(&open, window, cx);
                                    })),
                            )
                            .child(
                                self.button(SharedString::from(format!("close-source:{path}")), "")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .px_0()
                                    .child(icon("x", 11.0, palette.muted))
                                    .tab_index(0)
                                    .tab_stop(keyboard)
                                    .focus(|button| button.bg(palette.hover))
                                    .on_click(cx.listener(move |shell, _, window, cx| {
                                        shell.close_source_tabs(
                                            &close,
                                            CloseSourceTabs::Current,
                                            window,
                                            cx,
                                        );
                                    })),
                            );
                        let copy_path = self.tr("复制相对路径", "Copy Relative Path");
                        let locate = self.tr("在文件树中定位", "Reveal in File Tree");
                        let pin = self.tr("固定标签", "Pin Tab");
                        let unpin = self.tr("取消固定", "Unpin Tab");
                        let reopen = self.tr("重新打开已关闭的文件", "Reopen Closed File");
                        let row = row
                            .when(pinned, |row| row.child(icon("pin", 12.0, palette.muted)))
                            .context_menu(move |menu, window, _| {
                                if !keyboard
                                    || !viewport.bounds().contains(&window.mouse_position())
                                {
                                    return menu;
                                }
                                let path = menu_target.path.clone();
                                let target = menu_target.clone();
                                let locate_shell = shell.clone();
                                let pin_shell = shell.clone();
                                let pin_target = target.clone();
                                let reopen_shell = shell.clone();
                                let reopen_project = target.project.clone();
                                let menu = menu
                                    .item(
                                        PopupMenuItem::new(if pinned { unpin } else { pin })
                                            .on_click(move |_, _, cx| {
                                                let _ = pin_shell.update(cx, |shell, cx| {
                                                    if let Some(tabs) = shell
                                                        .files
                                                        .source_tabs
                                                        .get_mut(&pin_target.project)
                                                        && tabs.paths.contains(&pin_target.path)
                                                    {
                                                        if !tabs.pinned.remove(&pin_target.path) {
                                                            tabs.pinned
                                                                .insert(pin_target.path.clone());
                                                        }
                                                        cx.notify();
                                                    }
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(reopen).disabled(!can_reopen).on_click(
                                            move |_, window, cx| {
                                                let shell = reopen_shell.clone();
                                                let project = reopen_project.clone();
                                                window.defer(cx, move |window, cx| {
                                                    let _ = shell.update(cx, |shell, cx| {
                                                        shell
                                                            .reopen_source_tab(&project, window, cx)
                                                    });
                                                });
                                            },
                                        ),
                                    )
                                    .item(PopupMenuItem::new(locate).on_click(
                                        move |_, window, cx| {
                                            let shell = locate_shell.clone();
                                            let target = target.clone();
                                            window.defer(cx, move |window, cx| {
                                                let _ = shell.update(cx, |shell, cx| {
                                                    shell.locate_source_in_tree(
                                                        &target.project,
                                                        &target.path,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new(copy_path).on_click(
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                path.clone(),
                                            ));
                                        },
                                    ))
                                    .separator();
                                actions
                                    .into_iter()
                                    .fold(menu, |menu, (action, label, enabled)| {
                                        let shell = shell.clone();
                                        let target = menu_target.clone();
                                        menu.item(
                                            PopupMenuItem::new(label).disabled(!enabled).on_click(
                                                move |_, window, cx| {
                                                    window.defer(cx, {
                                                        let shell = shell.clone();
                                                        let target = target.clone();
                                                        move |window, cx| {
                                                            let _ =
                                                                shell.update(cx, |shell, cx| {
                                                                    shell.close_source_tabs(
                                                                        &target, action, window, cx,
                                                                    );
                                                                });
                                                        }
                                                    });
                                                },
                                            ),
                                        )
                                    })
                            });
                        div()
                            .id(SharedString::from(format!("source-menu:{path}")))
                            .flex_none()
                            .child(row)
                    },
                ))
                .into_any_element(),
        )
    }

    fn project_toolbar_button(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: &str,
        enabled: bool,
    ) -> gpui::Stateful<Div> {
        self.navigation_tooltip(
            self.navigation_control(
                self.icon_button(id, glyph, 24.0).h(px(24.0)),
                enabled && self.project_keyboard_enabled(),
            )
            .when(!enabled, |button| button.opacity(0.6).cursor_default()),
            label.to_owned(),
        )
    }

    fn file_loading_icon(&self, id: impl Into<ElementId>, size: f32) -> impl IntoElement {
        self.status_spinner(
            id,
            Duration::from_millis(900),
            icon("spinner", size, self.palette.muted),
        )
    }

    fn file_loading_panel(&self) -> AnyElement {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(self.file_loading_icon("project-file-loading", 18.0))
            .into_any_element()
    }

    fn project_note(&self, message: &str, error: bool) -> AnyElement {
        let color = if error {
            self.palette.danger
        } else {
            self.palette.muted
        };
        self.text(message.to_owned(), 13.0, color)
            .p_4()
            .into_any_element()
    }

    fn project_read_error(&self, error: &str, cx: &Context<Self>) -> AnyElement {
        let retry = self.files.route.is_some() && self.node.is_some();
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(self.project_note(error, true))
            .when(retry, |panel| {
                panel.child(
                    self.navigation_control(
                        self.button("retry-project-read", self.tr("重新读取", "Retry")),
                        self.project_keyboard_enabled(),
                    )
                    .ml_4()
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.layout.inspector_focus.focus(window);
                        shell.retry_project_read(cx);
                    })),
                )
            })
            .into_any_element()
    }

    pub(super) fn can_run_review(&self) -> bool {
        self.session_controls().send
            && !self.creation.awaiting_review()
            && (!self.preferences.detached_review
                || (self.can_create_session() && self.creation.readback_project().is_none()))
    }

    pub(super) fn run_review(&mut self, cx: &mut Context<Self>) {
        let Some((node, project)) = self.node.as_ref().zip(self.project) else {
            return;
        };
        if !self.can_run_review() {
            return;
        }
        let detached = self.preferences.detached_review;
        self.files.review_error = None;
        let work = node.read_project(self.snapshot.projects[project].id.clone(), Route::Changes);
        let request = work.abort_handle();
        let display = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                shell.files.review_check = None;
                match result {
                    Ok(Ok(Contents::Changes(status)))
                        if status.is_repository && !status.files.is_empty() =>
                    {
                        if shell.session_controls().send {
                            if detached {
                                if shell.can_create_session()
                                    && shell.creation.readback_project().is_none()
                                {
                                    shell.files.set_review_notice("正在创建独立审阅会话…");
                                    shell.create_session(super::SessionCreation::Review, cx);
                                } else {
                                    shell
                                        .files
                                        .set_review_notice("请先核对现有的会话创建请求。");
                                }
                            } else {
                                shell.send_prompt(true, cx);
                            }
                        } else {
                            shell.files.review_error = Some("会话状态已变化，审阅未提交。".into());
                        }
                    }
                    Ok(Ok(Contents::Changes(status))) => {
                        let notice = if status.is_repository {
                            shell.tr(
                                "工作树没有改动，未提交审阅。",
                                "No working tree changes to review.",
                            )
                        } else {
                            shell.tr(
                                "该项目没有 Git 工作树，未提交审阅。",
                                "This project has no Git working tree to review.",
                            )
                        };
                        shell.drafts.edit(shell.draft_key()).notice = Some(notice.into());
                        if shell.files.tab == Tab::Changes {
                            shell.read_project(None, cx);
                        }
                        shell.files.changes = Some(status);
                        shell.observe_line_counts(cx);
                    }
                    _ => {
                        let notice = shell.tr(
                            "无法读取工作树，请重试。",
                            "Could not read the working tree. Try again.",
                        );
                        shell.files.set_review_notice(notice);
                        shell.drafts.edit(shell.draft_key()).notice = Some(notice.into());
                    }
                }
                cx.notify();
            });
        });
        self.files.review_check = Some(Pending {
            _display: display,
            request,
        });
        cx.notify();
    }

    fn review_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let Some(status) = self.files.changes.as_ref() else {
            return match self.files.result.as_ref() {
                Some(Err(error)) => self.project_read_error(error, cx),
                _ => self.project_note(self.tr("正在读取工作树…", "Loading working tree…"), false),
            };
        };
        if !status.is_repository {
            return self.project_note("该项目没有 Git 工作树。", false);
        }
        let local_git = self.git_plugin_available();
        let commit = local_git.then(|| self.changes_commit_panel(cx));
        let summary = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .h(px(39.0))
            .border_b_1()
            .border_color(palette.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w(px(0.0))
                    .child(icon("git-branch", 13.0, palette.muted))
                    .child(
                        self.text(
                            status
                                .branch
                                .clone()
                                .unwrap_or_else(|| "分离的 HEAD".into()),
                            11.0,
                            palette.muted,
                        )
                        .font_family("Menlo")
                        .truncate(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_none()
                    .child(self.text(
                        format!("{} 个文件已修改", status.files.len()),
                        11.0,
                        palette.muted,
                    ))
                    .when_some(self.files.line_totals(), |summary, counts| {
                        summary.child(self.git_line_counts(counts))
                    }),
            );
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .mt(px(8.0))
            .mb(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .pl(px(7.0))
                    .when(local_git && !status.files.is_empty(), |row| {
                        row.child(self.stage_all_control(status, cx))
                    })
                    .child(self.text(self.tr("变更文件", "Changed Files"), 12.0, palette.text)),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(self.project_toolbar_button("git-layout-settings", "settings", self.tr("自定义 Git 面板", "Customize Git Panel"), true)
                        .on_click(cx.listener(|shell, _, window, cx| shell.open_git_layout_settings(window, cx))))
                    .child(
                        self.project_toolbar_button(
                            "refresh-changes",
                            "refresh-cw",
                            self.tr("刷新变更", "Refresh Changes"),
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.reset_project_files(cx))),
                    )
                    .when(!status.files.is_empty(), |header| {
                        let checking = self.files.checking_review();
                        let can_switch = !checking
                            && !self.creation.in_flight()
                            && !self.creation.awaiting_review();
                        let can_review = self.can_run_review();
                        let (delivery_icon, delivery_hint) = if self.preferences.detached_review {
                            (
                                "compose",
                                self.tr(
                                    "在独立会话审阅，点击切换到当前会话",
                                    "Review in a separate conversation. Click to switch to the current conversation.",
                                ),
                            )
                        } else {
                            (
                                "message-circle",
                                self.tr(
                                    "在当前会话审阅，点击切换到独立会话",
                                    "Review in the current conversation. Click to switch to a separate conversation.",
                                ),
                            )
                        };
                        let (review_icon, review_hint) = if checking {
                            (
                                "spinner",
                                self.tr("正在核对工作树…", "Checking the working tree…"),
                            )
                        } else {
                            ("list-checks", self.tr("运行审阅", "Run Review"))
                        };
                        header
                            .child(
                                self.project_toolbar_button(
                                    "review-delivery",
                                    delivery_icon,
                                    delivery_hint,
                                    can_switch,
                                )
                                .when(can_switch, |button| {
                                    button.on_click(cx.listener(|this, _, window, cx| {
                                        this.preferences.detached_review =
                                            !this.preferences.detached_review;
                                        this.save_preferences(window, cx);
                                    }))
                                }),
                            )
                            .child(
                                self.project_toolbar_button(
                                    "run-review",
                                    review_icon,
                                    review_hint,
                                    can_review,
                                )
                                .when(can_review, |button| {
                                    button.on_click(cx.listener(|this, _, _, cx| this.run_review(cx)))
                                }),
                            )
                    }),
            );
        div()
            .id("project-review")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child(div().px_2().flex_none().child(summary).child(header))
            .child(self.cached_review_scroll(cx))
            .children(commit)
            .into_any_element()
    }

    fn review_scroll(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = self.files.changes.as_ref() else {
            return div().into_any_element();
        };
        let palette = self.palette;
        let local_git = self.git_plugin_available();
        let files = self.changed_file_list(&status.files, local_git, cx);
        let preview = match (&self.files.route, &self.files.result) {
            (Some(Route::Diff { path, staged }), result) => {
                let file = status.files.iter().find(|file| &file.path == path);
                let patch = match result {
                    Some(Ok(Contents::Diff(diff))) => Some(
                        self.files
                            .review_cache
                            .patch
                            .get_or_init(|| review_cache::Prepared::new(diff)),
                    ),
                    _ => None,
                };
                let copy_patch = self.tr("复制补丁", "Copy Patch");
                let caption = div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(38.0))
                    .px(px(9.0))
                    .bg(palette.subtle)
                    .child(
                        self.text(path.clone(), 12.0, palette.text)
                            .font_family("Menlo")
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                    )
                    .children(
                        [
                            (
                                "staged-preview",
                                true,
                                "archive-box",
                                self.tr("查看已暂存差异", "View Staged Diff"),
                            ),
                            (
                                "unstaged-preview",
                                false,
                                "file-diff",
                                self.tr("查看未暂存差异", "View Unstaged Diff"),
                            ),
                        ]
                        .into_iter()
                        .filter(|&(_, scope, _, _)| {
                            file.is_some_and(|file| if scope { file.staged } else { file.unstaged })
                        })
                        .map(|(id, scope, glyph, label)| {
                            let path = path.clone();
                            self.project_toolbar_button(id, glyph, label, true)
                                .when(*staged == scope, |button| {
                                    button.bg(palette.bg).border_1().border_color(palette.line)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.read_project(
                                        Some(Route::Diff {
                                            path: path.clone(),
                                            staged: scope,
                                        }),
                                        cx,
                                    );
                                }))
                        }),
                    )
                    .when_some(patch, |bar, patch| {
                        let copy = patch.original.clone();
                        bar.child(
                            self.project_toolbar_button("copy-patch", "copy", copy_patch, true)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy.patch.clone(),
                                    ))
                                }),
                        )
                    });
                let patch_text = patch.map(|view| view.original.clone());
                let keyboard = self.project_keyboard_enabled();
                let caption = caption.context_menu(move |menu, _, _| {
                    if let Some(patch) = patch_text.clone().filter(|_| keyboard) {
                        menu.item(PopupMenuItem::new(copy_patch).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(patch.patch.clone()));
                        }))
                    } else {
                        menu
                    }
                });
                div()
                    .id(("diff-file", self.files.sequence))
                    .mt(px(15.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(palette.line)
                    .overflow_hidden()
                    .child(caption)
                    .child(match (result, patch) {
                        (Some(Err(error)), _) => self.project_read_error(error, cx),
                        (_, Some(view)) => self.diff_preview(view, *staged, cx),
                        _ => self.project_note("正在读取差异…", false),
                    })
                    .into_any_element()
            }
            (Some(Route::Source(path)), _) => div()
                .id(("review-source", self.files.sequence))
                .flex()
                .flex_col()
                .h(px(420.0))
                .mt(px(15.0))
                .border_1()
                .border_color(palette.line)
                .rounded(px(7.0))
                .overflow_hidden()
                .child(self.project_file_panel(path, cx))
                .into_any_element(),
            (_, Some(Err(error))) => self.project_read_error(error, cx),
            _ => div().into_any_element(),
        };
        div()
            .id("project-review-scroll")
            .track_scroll(&self.files.changes_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pt(px(8.0))
            .pb(px(24.0))
            .when_some(
                self.files.git_file_notice.as_ref(),
                |body, (notice, error)| body.child(self.project_note(notice, *error)),
            )
            .when_some(self.files.review_error.as_deref(), |body, error| {
                body.child(self.project_note(error, true))
            })
            .when(status.files.is_empty(), |body| {
                body.child(self.project_note("工作树没有改动。", false))
            })
            .children(files)
            .child(preview)
            .into_any_element()
    }

    fn diff_preview(
        &self,
        view: &review_cache::Prepared,
        staged: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let diff = &view.original;
        if diff.patch.is_empty() {
            return self.project_note("此范围没有文本差异。", false);
        }
        let palette = self.palette;
        let observed = (self.runtime.frame.is_some() && view.feedback_revision.is_some())
            .then(|| Arc::clone(diff));
        let mut comments = self
            .drafts
            .get(&self.draft_key())
            .into_iter()
            .flat_map(|draft| &draft.feedback)
            .filter_map(|item| {
                let anchor = item.diff.as_ref()?;
                (Some(&anchor.revision) == view.feedback_revision.as_ref()
                    && anchor.path == diff.path
                    && anchor.staged == staged)
                    .then_some((anchor.index, item.comment.as_str()))
            })
            .collect::<Vec<_>>();
        // Retain draft order for multiple comments on the same patch line.
        comments.sort_by_key(|&(index, _)| index);
        let gutter = px((view.gutter_digits as f32 * 7.0 + 8.0).max(23.0));
        let feedback_width = px(22.0);
        let scroll = self.files.diff_scroll.clone();
        let viewport_width = scroll.bounds().size.width;
        let pinned_x = -scroll.offset().x;
        let target = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .map(|project| DocumentId {
                project: project.id.clone(),
                path: diff.path.clone(),
            });
        // Staged line numbers belong to the index. They match the worktree when
        // the file has no unstaged edits.
        let current_lines = !staged
            || self.files.changes.as_ref().is_some_and(|changes| {
                changes
                    .files
                    .iter()
                    .any(|file| file.path == diff.path && !file.unstaged)
            });
        let worktree_exists = self.files.changes.as_ref().is_some_and(|changes| {
            changes
                .files
                .iter()
                .any(|file| file.path == diff.path && !file.status.contains('D'))
        });
        let row_scroll = scroll.clone();
        let hunk_rows = view.hunks.clone();
        let count = hunk_rows.len();
        let offsets = self.files.diff_hunk_offsets.clone();
        // Wrapped comments contribute to row heights. Reuse their measurements
        // only for the same text, patch indices and viewport width.
        let can_window = view.rows.len() > 64;
        let layout = view.layout.clone();
        let geometry = view.geometry(viewport_width, &comments);
        let measure = (can_window && geometry.is_none()).then(|| {
            layout.borrow_mut().take();
            comments
                .iter()
                .map(|&(index, text)| (index, text.to_owned()))
                .collect::<Rc<[_]>>()
        });
        let top = -scroll.offset().y;
        let len = view.rows.len();
        let visible = geometry.as_ref().map_or(0..len, |g| g.visible(top));
        // Keep keyboard targets even for clipped lines when feedback is available.
        let keep_buttons = observed.is_some() && viewport_width > feedback_width;
        let range = if keep_buttons {
            0..len
        } else {
            visible.clone()
        };
        let before = geometry.as_ref().map(|g| g.height(0..range.start));
        let after = geometry.as_ref().map(|g| g.height(range.end..len));
        let rows = range.map(|position| {
            let row = &view.rows[position];
            let index = row.index;
            let clipped = !visible.contains(&position);
            let height = || geometry.as_ref().unwrap().height(position..position + 1);
            let body = row.body.clone();
            if row.kind == "hunk" {
                if clipped {
                    return div().flex_none().h(height());
                }
                return div()
                    .line_height(px(24.0))
                    .text_color(palette.muted)
                    .bg(palette.subtle)
                    .child(div().relative().left(pinned_x).px(px(7.0)).child(body));
            }
            let text = || {
                div()
                    .flex_none()
                    .pl(px(2.0))
                    .pr(px(7.0))
                    .when(view.structured, |text| {
                        text.pl(gutter * 2.0 + px(2.0)).pr(feedback_width + px(7.0))
                    })
                    .child(body)
            };
            // Before the viewport has bounds, only the text and padding of
            // distant rows contribute to the initial width measurement.
            if can_window
                && comments.is_empty()
                && viewport_width == px(0.)
                && top == px(0.)
                && position >= 32
            {
                return text().min_h(px(22.5)).line_height(px(22.5));
            }
            let (background, color) = match row.kind {
                "add" => (palette.diff_add_bg, palette.success),
                "remove" => (palette.diff_remove_bg, palette.danger),
                _ => (palette.bg, palette.text),
            };
            let anchor = row
                .new_number
                .map(|number| ("新", number))
                .or_else(|| row.old_number.map(|number| ("旧", number)));
            let line = if clipped {
                div().relative().flex_none().h(height())
            } else {
                div()
                    .relative()
                    .flex()
                    .min_h(px(22.5))
                    .line_height(px(22.5))
                    .bg(background)
                    .text_color(color)
                    .child(text())
                    .when(view.structured, |line| {
                        line.child(
                            div()
                                .absolute()
                                .left(pinned_x)
                                .top_0()
                                .bottom_0()
                                .flex()
                                .bg(background)
                                .text_size(px(10.0))
                                .text_color(palette.muted)
                                .children([row.old_number, row.new_number].map(|number| {
                                    div().flex().justify_end().w(gutter).pr(px(5.0)).child(
                                        number.map(|number| number.to_string()).unwrap_or_default(),
                                    )
                                })),
                        )
                    })
            }
            .when_some(
                anchor
                    .zip(observed.as_ref())
                    .filter(|_| viewport_width > feedback_width),
                |line, ((side, number), observed)| {
                    let observed = Arc::clone(observed);
                    let scope = if staged { "已暂存" } else { "工作区" };
                    line.child(
                        div()
                            .absolute()
                            .left(pinned_x + viewport_width - feedback_width)
                            .top_0()
                            .bottom_0()
                            .bg(background)
                            .child(
                                self.navigation_tooltip(
                                    self.button(("line-feedback", index), "")
                                        .w(feedback_width)
                                        .h(px(22.0))
                                        .px_0()
                                        .child(icon("plus", 13.0, palette.muted))
                                        .tab_index(0)
                                        .tab_stop(
                                            self.navigation_keyboard_enabled()
                                                && self.layout.overlay.is_none(),
                                        )
                                        .focus(|button| button.bg(palette.hover))
                                        .on_click(cx.listener(move |shell, _, window, cx| {
                                            shell.open_comment(
                                                Arc::clone(&observed),
                                                staged,
                                                index,
                                                format!(
                                                    "{} · {side}行 {number} · {scope}",
                                                    observed.path
                                                ),
                                                window,
                                                cx,
                                            );
                                        })),
                                    "添加行反馈",
                                ),
                            ),
                    )
                },
            );
            if clipped {
                return if target.is_some() && anchor.is_some() {
                    div().child(
                        div()
                            .id(("diff-line-menu", index))
                            .child(line.context_menu(|menu, _, _| menu)),
                    )
                } else {
                    line
                };
            }
            let line = if let (Some(target), Some((side, number))) = (target.as_ref(), anchor) {
                let target = target.clone();
                let shell = cx.entity().downgrade();
                let viewport = row_scroll.clone();
                let jump_line = row.new_number.filter(|_| current_lines);
                let location = format!("{}:{number}", target.path);
                let comment_location = format!(
                    "{} · {side}行 {number} · {}",
                    target.path,
                    if staged { "已暂存" } else { "工作区" }
                );
                let observed = observed.clone();
                let sequence = self.files.sequence;
                let keyboard = self.project_keyboard_enabled();
                let label = if jump_line.is_some() {
                    self.tr("打开源码并跳到此行", "Open Source at This Line")
                } else {
                    self.tr("打开当前源码", "Open Current Source")
                };
                let copy = self.tr("复制路径和行号", "Copy Path and Line");
                let comment = self.tr("添加行批注", "Add Line Comment");
                let has_current_file = row.new_number.is_some() || worktree_exists;
                div()
                    .id(("diff-line-menu", index))
                    .child(line.context_menu(move |mut menu, window, _| {
                        if !keyboard || !viewport.bounds().contains(&window.mouse_position()) {
                            return menu;
                        }
                        if has_current_file {
                            let shell = shell.clone();
                            let target = target.clone();
                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                move |_, window, cx| {
                                    let _ = shell.update(cx, |shell, cx| {
                                        if shell.files.sequence == sequence {
                                            shell.open_tool_source(
                                                &target.project,
                                                &target.path,
                                                jump_line,
                                                window,
                                                cx,
                                            );
                                        }
                                    });
                                },
                            ));
                        }
                        let location = location.clone();
                        menu = menu.item(PopupMenuItem::new(copy).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(location.clone()));
                        }));
                        if let Some(diff) = observed.clone() {
                            let shell = shell.clone();
                            let comment_location = comment_location.clone();
                            menu = menu.item(PopupMenuItem::new(comment).on_click(
                                move |_, window, cx| {
                                    let shell = shell.clone();
                                    let diff = diff.clone();
                                    let location = comment_location.clone();
                                    window.defer(cx, move |window, cx| {
                                        let _ = shell.update(cx, |shell, cx| {
                                            if shell.files.sequence == sequence {
                                                shell.open_comment(
                                                    diff, staged, index, location, window, cx,
                                                );
                                            }
                                        });
                                    });
                                },
                            ));
                        }
                        menu
                    }))
                    .into_any_element()
            } else {
                line.into_any_element()
            };
            let start = comments.partition_point(|&(i, _)| i < index);
            div().flex().flex_col().child(line).children(
                comments[start..]
                    .iter()
                    .take_while(|&&(i, _)| i == index)
                    .map(|&(_, text)| {
                        self.text(text.to_owned(), 11.0, palette.text)
                            .relative()
                            .left(pinned_x)
                            .w(viewport_width)
                            .whitespace_normal()
                            .bg(palette.subtle)
                            .px_2()
                            .py_1()
                    }),
            )
        });
        let body = div()
            .id("diff-scroll")
            .flex()
            .flex_col()
            .items_start()
            .overflow_scroll()
            .track_scroll(&scroll)
            .max_h(DIFF_HEIGHT)
            .border_t_1()
            .border_color(palette.line)
            .child(
                div()
                    .when_some(geometry.as_ref(), |el, g| el.w(g.width))
                    .on_children_prepainted(move |bounds, window, cx| {
                        let width = scroll.bounds().size.width;
                        if let Some(comments) = &measure
                            && (comments.is_empty() || width == viewport_width)
                        {
                            *layout.borrow_mut() = review_cache::Geometry::measure(
                                width,
                                &bounds,
                                Rc::clone(comments),
                            )
                            .map(Rc::new);
                        }
                        if before.is_none()
                            && let Some(first) = bounds.first()
                        {
                            *offsets.borrow_mut() = hunk_rows
                                .iter()
                                .filter_map(|&index| {
                                    bounds.get(index).map(|row| row.top() - first.top())
                                })
                                .collect();
                        }
                        if width != viewport_width
                            || -scroll.offset().x != pinned_x
                            || (can_window && -scroll.offset().y != top)
                        {
                            let review = window.current_view();
                            window.defer(cx, move |_, cx| cx.notify(review));
                        }
                    })
                    .flex()
                    .flex_col()
                    .flex_none()
                    .min_w(relative(1.0))
                    .font_family("Menlo")
                    .text_size(px(11.0))
                    .whitespace_nowrap()
                    .when_some(before.filter(|h| *h > px(0.)), |el, h| {
                        el.child(div().flex_none().h(h))
                    })
                    .children(rows)
                    .when_some(after.filter(|h| *h > px(0.)), |el, h| {
                        el.child(div().flex_none().h(h))
                    }),
            );
        let active = self.files.diff_hunk;
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .when(count > 0, |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .children(
                            [
                                (false, "arrow-up", self.tr("上一处差异", "Previous Change")),
                                (true, "arrow-down", self.tr("下一处差异", "Next Change")),
                            ]
                            .map(|(next, glyph, label)| {
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.icon_button(
                                            if next {
                                                "next-diff-hunk"
                                            } else {
                                                "previous-diff-hunk"
                                            },
                                            glyph,
                                            24.0,
                                        ),
                                        self.project_keyboard_enabled(),
                                    ),
                                    label,
                                )
                                .on_click(cx.listener(
                                    move |shell, _, _, cx| {
                                        let offsets = shell.files.diff_hunk_offsets.borrow();
                                        let len = offsets.len();
                                        if len == 0 {
                                            return;
                                        }
                                        let index = match (shell.files.diff_hunk, next) {
                                            (Some(index), true) => (index + 1) % len,
                                            (Some(index), false) => (index + len - 1) % len,
                                            (None, true) => 0,
                                            (None, false) => len - 1,
                                        };
                                        let scroll = &shell.files.diff_scroll;
                                        scroll.set_offset(gpui::point(
                                            scroll.offset().x,
                                            -offsets[index].min(scroll.max_offset().height),
                                        ));
                                        shell.files.diff_hunk = Some(index);
                                        cx.notify();
                                    },
                                ))
                            }),
                        )
                        .child(self.text(
                            format!(
                                "{} / {count}",
                                active.map_or_else(
                                    || "—".to_owned(),
                                    |index| (index + 1).to_string()
                                )
                            ),
                            11.0,
                            palette.muted,
                        )),
                )
            })
            .child(body)
            .into_any_element()
    }

    fn project_file_panel(&self, path: &str, cx: &Context<Self>) -> AnyElement {
        let text = matches!(&self.files.result, Some(Ok(Contents::Source(_))));
        let rendered = text && self.text_preview_mode(path).is_some();
        let body = match &self.files.result {
            Some(Ok(Contents::Source(_))) if rendered => self.text_preview(),
            Some(Ok(Contents::Source(file))) => self.source_editor_body(cx).unwrap_or_else(|| {
                self.source_viewport(
                    self.source_body(path, &file.content),
                    !file.content.is_empty(),
                )
            }),
            Some(Ok(Contents::Image(image))) => self.image_preview(image),
            Some(Err(error)) => self.project_read_error(error, cx),
            _ => self.file_loading_panel(),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(self.source_header(path, text, rendered, cx))
            .when_some(self.files.open_error.as_deref(), |panel, error| {
                panel.child(self.project_note(error, true))
            })
            .child(body)
            .into_any_element()
    }

    fn source_header(&self, path: &str, text: bool, rendered: bool, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let (parent, name) = split_source_path(path);
        let target = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .map(|project| self.project_target_label(&project.id));
        let location = match (&target, parent) {
            (Some(target), ".") => target.clone(),
            (Some(target), _) => format!("{target} / {parent}"),
            (None, _) => parent.to_owned(),
        };
        let full_path =
            target.map_or_else(|| path.to_owned(), |target| format!("{target} / {path}"));
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(36.0))
            .gap_2()
            .px_2()
            .bg(palette.subtle)
            .border_b_1()
            .border_color(palette.line)
            .child(
                self.navigation_tooltip(
                    div()
                        .id("project-source-path")
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_none()
                                .child(icon("code-xml", 14.0, palette.muted)),
                        )
                        .child(
                            self.text(name.to_owned(), 12.0, palette.text)
                                .min_w_0()
                                .truncate(),
                        )
                        .when(location != ".", |row| {
                            row.child(
                                self.text(location, 11.0, palette.muted)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                        }),
                    full_path,
                ),
            )
            .when(text, |header| {
                header.children(self.preview_switch(path, cx))
            })
            .when(text && !rendered, |header| {
                header.children(self.source_editor_toolbar(cx))
            })
            .child(self.file_open_menu(path, cx))
    }

    fn source_viewport(&self, content: AnyElement, has_code: bool) -> AnyElement {
        let viewport = div()
            .flex()
            .items_start()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(content);
        if has_code {
            ReadingScroll {
                id: "project-source-scroll",
                viewport: viewport.border_1().border_color(gpui::transparent_black()),
                keyboard: self.project_keyboard_enabled(),
                click_to_scroll: false,
                focus: self.palette.muted,
            }
            .into_any_element()
        } else {
            viewport
                .id("project-source-notice")
                .overflow_y_scroll()
                .into_any_element()
        }
    }

    fn source_body(&self, path: &str, source: &str) -> AnyElement {
        if source.is_empty() {
            return self.project_note("内容为空。", false);
        }
        let lines = file_view::present(source, path, false);
        let width = lines.len().to_string().len();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .py_1()
            .font_family("Menlo")
            .text_size(px(12.0))
            .line_height(px(22.8))
            .whitespace_nowrap()
            .text_color(self.palette.text)
            .children(lines.iter().map(|line| {
                self.file_line(line, line.number.map(|number| format!("{number:>width$}")))
            }))
            .into_any_element()
    }

    fn file_line(&self, line: &file_view::FileLine<'_>, gutter: Option<String>) -> Div {
        let mut text = String::new();
        let mut highlights = Vec::new();
        for token in &line.tokens {
            let start = text.len();
            text.push_str(token.text);
            let color = self.palette.code_token(token.class);
            if text.len() > start {
                highlights.push((
                    start..text.len(),
                    HighlightStyle {
                        color: Some(color),
                        ..Default::default()
                    },
                ));
            }
        }
        div()
            .flex()
            .px_3()
            .gap_3()
            .min_h(px(20.0))
            .when_some(gutter, |row, gutter| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(self.palette.muted)
                        .child(gutter),
                )
            })
            .child(
                div()
                    .flex_none()
                    .child(StyledText::new(text).with_highlights(highlights)),
            )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn message_file_links_open_in_the_files_pane_and_reject_escapes(cx: &mut gpui::TestAppContext) {
    use crate::{
        Workbench,
        data::{Node, Snapshot},
    };
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            Shell::new(
                Snapshot::fixture().column_catalog(),
                Some(Node::column_test_node()),
                window.appearance(),
                cx,
            )
        });
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1600.), px(900.)));
    cx.run_until_parked();
    let view = cx.update(|window, cx| {
        Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active()
    });
    cx.update(|window, cx| {
        view.update(cx, |shell, _| shell.project = Some(0));
        Shell::open_message_file_link("docs/article.md#L42", window, cx);
        view.update(cx, |shell, _| {
            assert_eq!(shell.files.tab, Tab::Files);
            assert!(matches!(
                &shell.files.route,
                Some(Route::Source(path)) if path == "docs/article.md"
            ));
        });
        view.update(cx, |shell, _| assert_eq!(shell.files.source_line, Some(42)));
        Shell::open_message_file_link("assets/screenshot.png", window, cx);
        view.update(cx, |shell, cx| {
            assert_eq!(shell.files.tab, Tab::Attachment);
            shell.show_project_tab(Tab::Files, cx);
        });
        Shell::open_message_file_link("../secret.md", window, cx);
        view.update(cx, |shell, _| {
            assert!(matches!(
                &shell.files.route,
                Some(Route::Source(path)) if path == "docs/article.md"
            ));
        });
        Shell::open_message_file_link("/repo B/docs/article.md:12", window, cx);
        view.update(cx, |shell, cx| {
            assert_eq!(shell.files.tab, Tab::Attachment);
            assert!(shell.files.route.is_none());
            let project = &shell.snapshot.projects[0].id;
            let tabs = &shell.files.source_tabs[project];
            assert_eq!(tabs.paths, ["docs/article.md"]);
            assert!(shell.desktop_documents("files.save", window, cx).is_err());
            shell.show_project_tab(Tab::Files, cx);
            assert!(matches!(
                &shell.files.route,
                Some(Route::Source(path)) if path == "docs/article.md"
            ));
            shell.files.file_write_capabilities = Some(
                serde_json::from_value(serde_json::json!({
                    "protocol":"test", "supportedActions":[work_core::api::PROJECT_FILE_SAVE_ACTION]
                }))
                .unwrap(),
            );
            shell.files.pending = None;
            shell.files.result = Some(Ok(Contents::Source(FileContent {
                path: "docs/article.md".into(),
                content: "Original file".into(),
            })));
            let saved = shell.desktop_documents("files.save", window, cx).unwrap();
            assert_eq!(saved["status"], "unchanged");
            assert_eq!(saved["path"], "docs/article.md");
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_file_tabs_uses_the_clicked_tab_and_preserves_the_active_neighbor() {
        for (action, expected_paths, expected_active) in [
            (CloseSourceTabs::Current, &["a", "c", "d"][..], "c"),
            (CloseSourceTabs::Others, &["b"][..], "b"),
            (CloseSourceTabs::Right, &["a", "b"][..], "b"),
        ] {
            let mut tabs = SourceTabs {
                paths: ["a", "b", "c", "d"].map(str::to_owned).to_vec(),
                active: Some(
                    if matches!(action, CloseSourceTabs::Current) {
                        "b"
                    } else {
                        "c"
                    }
                    .into(),
                ),
                ..Default::default()
            };
            let targets: Vec<_> = tabs.close_targets("b", action).unwrap().cloned().collect();
            assert!(tabs.remove(&targets.iter().map(String::as_str).collect()));
            assert_eq!(tabs.paths, expected_paths);
            assert_eq!(tabs.active.as_deref(), Some(expected_active));
        }
        let mut tabs = SourceTabs {
            paths: vec!["a".into(), "b".into()],
            active: Some("a".into()),
            ..Default::default()
        };
        assert!(
            tabs.close_targets("missing", CloseSourceTabs::Current)
                .is_none()
        );
        assert_eq!(
            tabs.close_targets("b", CloseSourceTabs::Right)
                .unwrap()
                .count(),
            0
        );
        assert_eq!(
            tabs.close_targets("b", CloseSourceTabs::All)
                .unwrap()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(!tabs.remove(&HashSet::from(["b"])));
        assert_eq!(tabs.active.as_deref(), Some("a"));
        assert!(tabs.remove(&HashSet::from(["a"])));
        assert!(tabs.active.is_none());
    }

    #[test]
    fn source_tabs_show_parent_only_for_shared_file_names() {
        let mut tabs = SourceTabs {
            paths: ["mod.rs", "src/mod.rs", "tests/mod.rs", "src/main.rs"]
                .map(str::to_owned)
                .to_vec(),
            ..Default::default()
        };
        assert_eq!(
            tabs.labels().collect::<Vec<_>>(),
            [
                ("mod.rs", Some(".")),
                ("mod.rs", Some("src")),
                ("mod.rs", Some("tests")),
                ("main.rs", None),
            ],
        );
        tabs.paths.drain(..2);
        assert_eq!(
            tabs.labels().collect::<Vec<_>>(),
            [("mod.rs", None), ("main.rs", None)],
        );
    }
}
