//! Live observations for the visible Changes tab. Filesystem events are hints only:
//! the selected node remains authoritative for status, patches and staging state.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{Context, Task};
use notify::{EventKind, RecursiveMode, Watcher as _};
use tokio::sync::mpsc;
use work_client::{ClientError, GitStatus, WorkspaceClient};
use work_core::api::{ChangedFile, ProjectGit};

use super::{Contents, Panel, Route, Shell, Tab, changes_menu};
use crate::data::AbortRead;

const EVENT_CAPACITY: usize = 64;
const COUNT_BATCH: usize = 3;

pub(super) struct Watch {
    wake: mpsc::Sender<Vec<PathBuf>>,
    _task: Task<()>,
}

// Ignore Git's own read-side lock files and temporary objects. Include the final
// index and ref renames so external staging, commits and checkouts are visible.
fn relevant(path: &Path) -> bool {
    let Ok(git) = path.strip_prefix(".git") else {
        return true;
    };
    git == Path::new("index")
        || git == Path::new("HEAD")
        || git.starts_with("refs")
        || git == Path::new("packed-refs")
}

// FSEvents can replay an index rename for subsequent writes to index.lock.
// Reading Git status must not start another refresh of an unchanged index.
fn index_stamp(root: &Path) -> Option<(std::time::SystemTime, u64)> {
    let metadata = root.join(".git/index").symlink_metadata().ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

fn watch_root(
    root: PathBuf,
    wake: mpsc::Sender<Vec<PathBuf>>,
) -> Option<notify::RecommendedWatcher> {
    if !root.is_absolute() {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let base = root.clone();
    let mut index = index_stamp(&base);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else {
            let _ = wake.try_send(Vec::new());
            return;
        };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let paths: Vec<_> = event
            .paths
            .iter()
            .filter_map(|path| {
                let path = path.strip_prefix(&base).ok()?;
                if path == Path::new(".git/index") {
                    let next = index_stamp(&base);
                    if std::mem::replace(&mut index, next) == next {
                        return None;
                    }
                }
                relevant(path).then(|| path.to_owned())
            })
            .collect();
        if !paths.is_empty() || event.need_rescan() {
            let _ = wake.try_send(paths);
        }
    })
    .ok()?;
    watcher.watch(&root, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}

pub(crate) struct Observation {
    status: GitStatus,
    preview: Option<(Route, Result<Contents, String>)>,
    git: Option<ProjectGit>,
}

fn selection(status: &GitStatus, current: Option<&Route>) -> Option<Route> {
    let selected = match current {
        Some(Route::Diff { path, staged }) => Some((path, Some(*staged))),
        Some(Route::Source(path)) => Some((path, None)),
        _ => None,
    };
    selected
        .and_then(|(path, staged)| {
            status
                .files
                .iter()
                .find(|file| &file.path == path)
                .and_then(|file| changes_menu::change_route(file, staged))
        })
        .or_else(|| {
            status
                .files
                .iter()
                .find_map(|file| changes_menu::change_route(file, None))
        })
}

impl Observation {
    pub(crate) async fn read(
        client: &WorkspaceClient,
        project: &str,
        current: Option<&Route>,
        include_git: bool,
    ) -> Result<Self, ClientError> {
        let status = client.git_status(project).await?;
        let preview = async {
            let route = selection(&status, current)?;
            let contents = route
                .clone()
                .read(client, project)
                .await
                .map_err(|e| e.to_string());
            Some((route, contents))
        };
        let git = async {
            if include_git && status.is_repository {
                client.project_git(project).await.ok()
            } else {
                None
            }
        };
        let (preview, git) = tokio::join!(preview, git);
        Ok(Self {
            status,
            preview,
            git,
        })
    }
}

fn same_preview(
    previous: Option<&Result<Contents, String>>,
    next: &Result<Contents, String>,
) -> bool {
    match (previous, next) {
        (Some(Ok(Contents::Diff(a))), Ok(Contents::Diff(b))) => a == b,
        (Some(Ok(Contents::Source(a))), Ok(Contents::Source(b))) => a == b,
        (Some(Ok(Contents::Image(a))), Ok(Contents::Image(b))) => a.bytes == b.bytes,
        (Some(Err(a)), Err(b)) => a == b,
        _ => false,
    }
}

impl Panel {
    fn apply_preview(&mut self, preview: Option<(Route, Result<Contents, String>)>) -> bool {
        let next_route = preview.as_ref().map(|(route, _)| route);
        let same_route = self.route.as_ref() == next_route
            || (next_route.is_none() && matches!(self.route, Some(Route::Changes)));
        if same_route {
            match &preview {
                None if self.result.is_none() => return false,
                Some((_, next)) if same_preview(self.result.as_ref(), next) => return false,
                _ => {}
            }
        } else {
            self.diff_scroll = Default::default();
        }
        self.review_cache.patch.take();
        self.diff_hunk = None;
        self.diff_hunk_offsets = Default::default();
        self.preview = None;
        self.sequence += 1;
        (self.route, self.result) = preview.unzip();
        true
    }
}

impl Shell {
    pub(crate) fn request_changes_refresh(&self) {
        if let Some(watch) = &self.files.changes_watch {
            let _ = watch.wake.try_send(Vec::new());
        }
    }

    pub(in crate::shell) fn sync_changes_watch(&mut self, visible: bool, cx: &mut Context<Self>) {
        let Some((node, project)) = self
            .node
            .as_ref()
            .zip(self.project.and_then(|i| self.snapshot.projects.get(i)))
            .filter(|(node, project)| {
                visible
                    && self.files.tab == Tab::Changes
                    && !self.settings.open
                    && !project.removed
                    && !self.local_node_unavailable()
                    && (node.is_local() || self.remote_online())
            })
        else {
            self.files.changes_watch = None;
            return;
        };
        if self.files.changes_watch.is_some() {
            return;
        }
        let root = node.is_local().then(|| PathBuf::from(&project.path));
        let project = project.id.clone();
        let node_id = self.snapshot.node_id.clone();
        let address = self.snapshot.node.clone();
        let (wake, mut events) = mpsc::channel(EVENT_CAPACITY);
        let signal = wake.clone();
        let background = cx.background_executor().clone();
        let task = cx.spawn(async move |this, cx| {
            let watcher = background
                .spawn(async move { root.and_then(|path| watch_root(path, signal)) })
                .await;
            // Remote projects have no local path. A slow reconciliation also
            // covers missed events and linked worktrees with an external index.
            let interval = Duration::from_secs(if watcher.is_some() { 20 } else { 3 });
            let current = |shell: &Shell| {
                shell.files.tab == Tab::Changes
                    && shell.snapshot.node == address
                    && shell.snapshot.node_id == node_id
                    && shell
                        .project
                        .and_then(|i| shell.snapshot.projects.get(i))
                        .is_some_and(|p| p.id == project && !p.removed)
            };
            let mut immediate = true;
            let mut paths = HashSet::new();
            let mut cursor = 0;
            loop {
                if !immediate
                    && let futures_util::future::Either::Right((Some(batch), _)) =
                        futures_util::future::select(
                            background.timer(interval),
                            Box::pin(events.recv()),
                        )
                        .await
                {
                    paths.extend(batch);
                }
                background.timer(Duration::from_millis(350)).await;
                for _ in 0..EVENT_CAPACITY {
                    let Ok(batch) = events.try_recv() else { break };
                    paths.extend(batch);
                }
                // Busy periods can span a long AI draft or Git operation. Keep only
                // a bounded set of path hints. Status is always read in full.
                if paths.len() > 1024 {
                    paths.clear();
                }
                let Ok(Some(request)) = this.update(cx, |shell, _| {
                    if !current(shell) {
                        return None;
                    }
                    if shell.files.pending.is_some()
                        || shell.git_busy()
                        || shell.files.checking_review()
                    {
                        return Some(None);
                    }
                    let read = shell.node.as_ref()?.observe_project_changes(
                        project.clone(),
                        shell.files.route.clone(),
                        shell.git_plugin_available()
                            && (paths.is_empty()
                                || paths.iter().any(|path| path.starts_with(".git"))),
                    );
                    Some(Some((
                        shell.files.sequence,
                        AbortRead(read.abort_handle()),
                        read,
                    )))
                }) else {
                    break;
                };
                let Some((sequence, _abort, read)) = request else {
                    immediate = true;
                    continue;
                };
                immediate = false;
                let Ok(Ok(observation)) = read.await else {
                    paths.clear();
                    continue;
                };
                let Ok(Some(retry)) = this.update(cx, |shell, cx| {
                    if !current(shell) {
                        return None;
                    }
                    if shell.files.sequence != sequence
                        || shell.git_busy()
                        || shell.files.checking_review()
                    {
                        return Some(true);
                    }
                    shell.apply_changes_observation(observation, &paths, &mut cursor, cx);
                    paths.clear();
                    Some(false)
                }) else {
                    break;
                };
                immediate = retry;
            }
        });
        self.files.changes_watch = Some(Watch { wake, _task: task });
    }

    fn apply_changes_observation(
        &mut self,
        observation: Observation,
        paths: &HashSet<PathBuf>,
        cursor: &mut usize,
        cx: &mut Context<Self>,
    ) {
        let Observation {
            status,
            preview,
            git,
        } = observation;
        if let Some(git) = git.filter(|_| self.git_plugin_available()) {
            self.observe_git_state(git, cx);
        }
        let status_changed = self.files.changes.as_ref() != Some(&status);
        let preview_changed = self.files.apply_preview(preview);
        if status_changed {
            *cursor = 0;
            self.files.changes = Some(status);
            self.observe_line_counts(cx);
        } else {
            // A second edit can leave both Git status columns unchanged. Limit
            // periodic reads of unselected files instead of refetching every patch.
            let selected = match &self.files.route {
                Some(Route::Diff { path, .. }) if preview_changed => Some(path.as_str()),
                _ => None,
            };
            let files = count_targets(status.files, paths, selected, cursor);
            self.read_change_counts(files, cx);
        }
        if preview_changed {
            self.prune_source_documents();
        }
        if preview_changed || status_changed {
            cx.notify();
        }
    }
}

fn count_targets(
    files: Vec<ChangedFile>,
    paths: &HashSet<PathBuf>,
    selected: Option<&str>,
    cursor: &mut usize,
) -> Vec<ChangedFile> {
    let index = paths.iter().any(|path| path.starts_with(".git"));
    let start = *cursor;
    let end = start + COUNT_BATCH;
    if paths.is_empty() {
        *cursor = if end < files.len() { end } else { 0 };
    }
    files
        .into_iter()
        .enumerate()
        .filter_map(|(i, file)| {
            let periodic = paths.is_empty() && (start..end).contains(&i);
            (periodic
                || selected == Some(file.path.as_str())
                || (index && file.staged)
                || paths.contains(Path::new(&file.path)))
            .then_some(file)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};
    use work_client::Diff;

    fn modified(path: &str) -> ChangedFile {
        ChangedFile {
            path: path.into(),
            original_path: None,
            status: " M".into(),
            staged: false,
            unstaged: true,
        }
    }

    fn diff(path: &str, staged: bool) -> Route {
        Route::Diff {
            path: path.into(),
            staged,
        }
    }

    #[test]
    fn refresh_retains_path_and_scope_then_falls_back_as_changes_disappear() {
        let mut status = GitStatus {
            is_repository: true,
            branch: None,
            repository_root: None,
            worktree_path: None,
            files: vec![
                modified("a"),
                ChangedFile {
                    staged: true,
                    status: "MM".into(),
                    ..modified("z")
                },
            ],
        };
        let current = diff("z", true);
        assert!(selection(&status, Some(&current)) == Some(current.clone()));
        status.files[1].staged = false;
        assert!(selection(&status, Some(&current)) == Some(diff("z", false)));
        status.files[1].status = "??".into();
        assert!(
            matches!(selection(&status, Some(&current)), Some(Route::Source(path)) if path == "z")
        );
        status.files.pop();
        assert!(selection(&status, Some(&current)) == Some(diff("a", false)));
        status.files.clear();
        assert!(selection(&status, Some(&current)).is_none());
    }

    #[test]
    fn repeated_edits_update_the_patch_without_resetting_scroll_or_redrawing_identical_data() {
        let mut panel = Panel::default();
        let preview = |patch: &str| {
            Some((
                diff("x", false),
                Ok(Contents::Diff(std::sync::Arc::new(Diff {
                    path: "x".into(),
                    patch: patch.into(),
                    staged: Some(false),
                }))),
            ))
        };
        assert!(panel.apply_preview(preview("first")));
        let offset = point(px(-8.), px(-55.));
        panel.diff_scroll.set_offset(offset);
        panel.changes_scroll.set_offset(offset);
        let sequence = panel.sequence;
        assert!(!panel.apply_preview(preview("first")));
        assert_eq!(sequence, panel.sequence);
        assert!(panel.apply_preview(preview("second")));
        assert_eq!(panel.diff_scroll.offset(), offset);
        assert_eq!(panel.changes_scroll.offset(), offset);
        assert!(panel.apply_preview(None));
        assert!(panel.result.is_none() && panel.route.is_none());
        assert_eq!(panel.diff_scroll.offset(), Default::default());
    }

    #[test]
    fn count_reads_target_affected_paths_and_rotate_across_unchanged_status() {
        let files = (0..8)
            .map(|i| modified(&format!("{i}.txt")))
            .collect::<Vec<_>>();
        let mut cursor = 0;
        let paths = HashSet::from([PathBuf::from("4.txt")]);
        assert_eq!(
            count_targets(files.clone(), &paths, Some("7.txt"), &mut cursor),
            [files[4].clone(), files[7].clone()]
        );
        let mut observed = Vec::new();
        for _ in 0..3 {
            let batch = count_targets(files.clone(), &HashSet::new(), None, &mut cursor);
            assert!(batch.len() <= COUNT_BATCH);
            observed.extend(batch);
        }
        assert_eq!(observed, files);
        assert_eq!(cursor, 0);
    }

    #[test]
    fn git_read_side_effects_do_not_trigger_more_observations() {
        for path in [".git/index.lock", ".git/objects/ab/cdef", ".git/logs/HEAD"] {
            assert!(!relevant(Path::new(path)));
        }
        for path in [
            ".git/index",
            ".git/refs/heads/main",
            ".git/HEAD",
            "src/main.rs",
            ".gitignore",
        ] {
            assert!(relevant(Path::new(path)));
        }
    }
}
