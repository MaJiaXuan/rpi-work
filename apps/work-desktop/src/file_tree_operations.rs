//! Scoped project file commands for the file tree.

use gpui::{
    App, ClipboardItem, Context, Div, Entity, Focusable, Task, WeakEntity, Window, div, prelude::*,
};
use gpui_component::{
    Sizable,
    input::{Escape, Input, InputEvent, InputState, RopeExt, SelectToStart},
    menu::{PopupMenu, PopupMenuItem},
};
use work_core::api::{PROJECT_FILE_MUTATE_ACTION, ProjectFileMutation};

use super::{Route, Shell};
use crate::shell::project_files::source_editor::DocumentId;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Scope {
    node: String,
    node_id: Option<String>,
    project: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct CopiedFile {
    kind: String,
    scope: Scope,
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cut_revision: Option<String>,
}

#[derive(Clone, Copy)]
enum ObservedAction {
    Cut,
    Rename,
    Delete,
}

#[derive(Clone)]
enum Operation {
    NewFile(String),
    NewDirectory(String),
    Paste {
        directory: String,
        source: String,
        cut_revision: Option<String>,
    },
    Rename {
        source: String,
        revision: String,
    },
    Delete {
        path: String,
        revision: String,
    },
}

struct Form {
    scope: Scope,
    operation: Operation,
    input: Option<Entity<InputState>>,
    select_name: std::rc::Rc<std::cell::Cell<bool>>,
}

#[derive(Default)]
pub(super) struct Operations {
    form: Option<Form>,
    pending: Option<Task<()>>,
    locked_paths: Vec<String>,
    pub(super) status: Option<(String, bool)>,
}

impl Operations {
    pub(super) fn active(&self) -> bool {
        self.form.is_some() || self.pending.is_some()
    }
}

fn entry_path(directory: &str, name: &str) -> Option<String> {
    if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return None;
    }
    Some(if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    })
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn copy_name(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem}-copy.{extension}"),
        _ => format!("{name}-copy"),
    }
}

impl CopiedFile {
    fn read(cx: &App, scope: &Scope) -> Option<Self> {
        let item = cx.read_from_clipboard()?;
        let file: Self = serde_json::from_str(item.metadata()?).ok()?;
        (file.kind == "workrpi-project-file" && &file.scope == scope).then_some(file)
    }

    fn write(&self, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(
            self.path.clone(),
            self,
        ));
    }
}

impl Operation {
    fn title(&self, shell: &Shell) -> &'static str {
        match self {
            Self::NewFile(_) => shell.tr("新建文件", "New File"),
            Self::NewDirectory(_) => shell.tr("新建文件夹", "New Folder"),
            Self::Paste { .. } => shell.tr("粘贴文件", "Paste File"),
            Self::Rename { .. } => shell.tr("重命名文件", "Rename File"),
            Self::Delete { .. } => shell.tr("删除文件", "Delete File"),
        }
    }

    fn initial_name(&self) -> Option<String> {
        match self {
            Self::NewFile(_) | Self::NewDirectory(_) => Some(String::new()),
            Self::Paste {
                directory,
                source,
                cut_revision: None,
            } if directory == parent(source) => Some(copy_name(basename(source))),
            Self::Paste { source, .. } | Self::Rename { source, .. } => {
                Some(basename(source).into())
            }
            Self::Delete { .. } => None,
        }
    }

    fn request(&self, name: &str) -> Option<ProjectFileMutation> {
        Some(match self {
            Self::NewFile(directory) => ProjectFileMutation::CreateFile {
                path: entry_path(directory, name)?,
            },
            Self::NewDirectory(directory) => ProjectFileMutation::CreateDirectory {
                path: entry_path(directory, name)?,
            },
            Self::Paste {
                directory,
                source,
                cut_revision: None,
            } => ProjectFileMutation::CopyFile {
                source: source.clone(),
                destination: entry_path(directory, name)?,
            },
            Self::Paste {
                directory,
                source,
                cut_revision: Some(revision),
            } if directory != parent(source) => ProjectFileMutation::RenameFile {
                source: source.clone(),
                destination: entry_path(directory, name)?,
                expected_sha256: revision.clone(),
            },
            Self::Paste { .. } => return None,
            Self::Rename { source, revision } => ProjectFileMutation::RenameFile {
                source: source.clone(),
                destination: entry_path(parent(source), name)?,
                expected_sha256: revision.clone(),
            },
            Self::Delete { path, revision } => ProjectFileMutation::DeleteFile {
                path: path.clone(),
                expected_sha256: revision.clone(),
            },
        })
    }

    fn destructive_source(&self) -> Option<&str> {
        match self {
            Self::Rename { source, .. }
            | Self::Delete { path: source, .. }
            | Self::Paste {
                source,
                cut_revision: Some(_),
                ..
            } => Some(source),
            _ => None,
        }
    }
}

impl Shell {
    pub(super) fn tree_scope(&self) -> Option<Scope> {
        self.node.as_ref()?;
        let project = self.snapshot.projects.get(self.project?)?;
        if project.removed || self.files.tree.project.as_ref() != Some(&project.id) {
            return None;
        }
        Some(Scope {
            node: self.snapshot.node.clone(),
            node_id: self.snapshot.node_id.clone(),
            project: project.id.clone(),
        })
    }

    fn tree_writes_available(&self, scope: &Scope) -> bool {
        self.tree_scope().as_ref() == Some(scope)
            && self.can_write_project_file(PROJECT_FILE_MUTATE_ACTION)
            && self.files.tree.operations.pending.is_none()
    }

    pub(super) fn tree_operation_menu(
        &self,
        menu: PopupMenu,
        path: &str,
        directory: bool,
        shell: WeakEntity<Self>,
        cx: &App,
    ) -> PopupMenu {
        let Some(scope) = self.tree_scope() else {
            return menu;
        };
        let enabled = self.tree_writes_available(&scope);
        let mut menu = if path.is_empty() {
            menu
        } else {
            menu.separator()
        };
        if directory {
            let clipboard = CopiedFile::read(cx, &scope)
                .filter(|file| file.cut_revision.is_none() || parent(&file.path) != path);
            let mut operations = vec![
                Operation::NewFile(path.to_owned()),
                Operation::NewDirectory(path.to_owned()),
            ];
            if let Some(clipboard) = clipboard {
                operations.push(Operation::Paste {
                    directory: path.to_owned(),
                    source: clipboard.path,
                    cut_revision: clipboard.cut_revision,
                });
            }
            for operation in operations {
                let target = shell.clone();
                let scope = scope.clone();
                menu = menu.item(
                    PopupMenuItem::new(operation.title(self))
                        .disabled(!enabled)
                        .on_click(move |_, window, cx| {
                            let target = target.clone();
                            let scope = scope.clone();
                            let operation = operation.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = target.update(cx, |shell, cx| {
                                    shell.open_tree_form(scope, operation, window, cx)
                                });
                            });
                        }),
                );
            }
        } else {
            let copied = CopiedFile {
                kind: "workrpi-project-file".into(),
                scope: scope.clone(),
                path: path.to_owned(),
                cut_revision: None,
            };
            menu = menu.item(
                PopupMenuItem::new(self.tr("复制文件", "Copy File"))
                    .on_click(move |_, _, cx| copied.write(cx)),
            );
            for (action, label) in [
                (ObservedAction::Cut, self.tr("剪切文件", "Cut File")),
                (ObservedAction::Rename, self.tr("重命名文件", "Rename File")),
                (ObservedAction::Delete, self.tr("删除文件", "Delete File")),
            ] {
                let target = shell.clone();
                let scope = scope.clone();
                let path = path.to_owned();
                menu = menu.item(PopupMenuItem::new(label).disabled(!enabled).on_click(
                    move |_, window, cx| {
                        let target = target.clone();
                        let scope = scope.clone();
                        let path = path.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = target.update(cx, |shell, cx| {
                                shell.observe_tree_file(scope, path, action, window, cx)
                            });
                        });
                    },
                ));
            }
        }
        menu
    }

    fn open_tree_form(
        &mut self,
        scope: Scope,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tree_writes_available(&scope) {
            return;
        }
        let input = operation.initial_name().map(|name| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(self.tr("名称", "Name"))
                    .default_value(name)
            });
            input.focus_handle(cx).focus(window);
            if matches!(operation, Operation::Rename { .. }) {
                cx.subscribe_in(&input, window, |shell, field, event, window, cx| {
                    let state = &mut shell.files.tree.operations;
                    let Some(form) = &state.form else { return };
                    let Operation::Rename { source, .. } = &form.operation else {
                        return;
                    };
                    if state.pending.is_some() || form.input.as_ref() != Some(field) {
                        return;
                    }
                    match event {
                        InputEvent::PressEnter { secondary: false } => {
                            if field.read(cx).value().as_str() == basename(source) {
                                shell.dismiss_inline_rename(window, cx);
                            } else {
                                shell.submit_tree_operation(cx);
                            }
                        }
                        InputEvent::Blur => {
                            state.form = None;
                            state.status = None;
                            cx.notify();
                        }
                        _ => {}
                    }
                })
                .detach();
            }
            input
        });
        self.files.tree.operations.form = Some(Form {
            scope,
            select_name: std::rc::Rc::new(matches!(operation, Operation::Rename { .. }).into()),
            operation,
            input,
        });
        self.files.tree.operations.status = None;
        cx.notify();
    }

    fn observe_tree_file(
        &mut self,
        scope: Scope,
        path: String,
        action: ObservedAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tree_writes_available(&scope) || self.tree_unsaved(&scope, &path, cx) {
            return;
        }
        let Some(node) = self.node.as_ref() else {
            return;
        };
        let read = node.project_file_revision(scope.project.clone(), path.clone());
        self.files.tree.operations.form = None;
        self.files.tree.operations.status = None;
        self.files.tree.operations.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update_in(cx, |shell, window, cx| {
                if shell.tree_scope().as_ref() != Some(&scope) {
                    return;
                }
                shell.files.tree.operations.pending = None;
                match result {
                    Ok(revision) => {
                        match action {
                            ObservedAction::Cut => {
                                CopiedFile { kind: "workrpi-project-file".into(), scope, path, cut_revision: Some(revision) }.write(cx);
                                shell.files.tree.operations.status = Some((shell.tr("文件已剪切，可粘贴到同一项目的其他目录。", "File cut. Paste it into another folder in this project.").into(), false));
                            }
                            ObservedAction::Delete => shell.open_tree_form(scope, Operation::Delete { path, revision }, window, cx),
                            ObservedAction::Rename => shell.open_tree_form(scope, Operation::Rename { source: path, revision }, window, cx),
                        }
                    }
                    Err(error) => shell.files.tree.operations.status = Some((error, true)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn tree_unsaved(&mut self, scope: &Scope, path: &str, cx: &mut Context<Self>) -> bool {
        let id = DocumentId {
            project: scope.project.clone(),
            path: path.to_owned(),
        };
        if !self
            .files
            .documents
            .get(&id)
            .is_some_and(|doc| doc.retained())
        {
            return false;
        }
        self.files.tree.operations.status = Some((
            self.tr(
                "请先保存或放弃此文件的未保存修改。",
                "Save or discard this file's unsaved changes first.",
            )
            .into(),
            true,
        ));
        cx.notify();
        true
    }

    pub(in crate::shell::project_files) fn tree_file_locked(&self, id: &DocumentId) -> bool {
        self.tree_scope()
            .is_some_and(|scope| scope.project == id.project)
            && self
                .files
                .tree
                .operations
                .locked_paths
                .iter()
                .any(|locked| locked == &id.path)
    }

    fn submit_tree_operation(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.files.tree.operations.form.as_ref() else {
            return;
        };
        let scope = form.scope.clone();
        if !self.tree_writes_available(&scope) {
            return;
        }
        let operation = form.operation.clone();
        let name = form
            .input
            .as_ref()
            .map(|input| input.read(cx).value())
            .unwrap_or_default();
        let Some(request) = operation.request(&name) else {
            self.files.tree.operations.status = Some((
                self.tr("请输入一个有效名称。", "Enter a valid name.")
                    .into(),
                true,
            ));
            cx.notify();
            return;
        };
        if operation
            .destructive_source()
            .is_some_and(|path| self.tree_unsaved(&scope, path, cx))
        {
            return;
        }
        let mut locked_paths: Vec<_> = operation
            .destructive_source()
            .map(str::to_owned)
            .into_iter()
            .collect();
        if let ProjectFileMutation::RenameFile { destination, .. } = &request {
            if self.tree_unsaved(&scope, destination, cx) {
                return;
            }
            locked_paths.push(destination.clone());
        }
        let Some(node) = self.node.as_ref() else {
            return;
        };
        let write = node.mutate_project_file(scope.project.clone(), request.clone());
        self.files.tree.operations.locked_paths = locked_paths;
        self.files.tree.operations.status = None;
        self.files.tree.operations.pending = Some(cx.spawn(async move |this, cx| {
            let result = write
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                if shell.tree_scope().as_ref() != Some(&scope) {
                    return;
                }
                shell.files.tree.operations.pending = None;
                shell.files.tree.operations.locked_paths.clear();
                match result {
                    Ok(()) => {
                        if let Operation::Paste {
                            source,
                            cut_revision: Some(revision),
                            ..
                        } = &operation
                            && let Some(clipboard) = CopiedFile::read(cx, &scope)
                            && &clipboard.path == source
                            && clipboard.cut_revision.as_ref() == Some(revision)
                            && let ProjectFileMutation::RenameFile { destination, .. } = &request
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(destination.clone()));
                        }
                        shell.files.tree.operations.form = None;
                        shell.tree_file_changed(&scope, &request, cx);
                        shell.files.tree.operations.status = Some((
                            shell
                                .tr("文件操作已完成。", "File operation completed.")
                                .into(),
                            false,
                        ));
                    }
                    Err(error) => shell.files.tree.operations.status = Some((error, true)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn tree_file_changed(
        &mut self,
        scope: &Scope,
        request: &ProjectFileMutation,
        cx: &mut Context<Self>,
    ) {
        let mut reload = Vec::new();
        let renamed_or_deleted = match request {
            ProjectFileMutation::CreateFile { path }
            | ProjectFileMutation::CreateDirectory { path } => {
                reload.push(parent(path));
                None
            }
            ProjectFileMutation::CopyFile { destination, .. } => {
                reload.push(parent(destination));
                None
            }
            ProjectFileMutation::RenameFile {
                source,
                destination,
                ..
            } => {
                reload.push(parent(source));
                reload.push(parent(destination));
                Some((source, Some(destination)))
            }
            ProjectFileMutation::DeleteFile { path, .. } => {
                reload.push(parent(path));
                Some((path, None))
            }
        };
        if let Some((source, destination)) = renamed_or_deleted {
            let id = DocumentId {
                project: scope.project.clone(),
                path: source.clone(),
            };
            self.files.documents.remove(&id);
            self.files.show_source.remove(&id);
            if let Some(tabs) = self.files.source_tabs.get_mut(&scope.project) {
                if let Some(destination) = destination {
                    if tabs.paths.contains(source) {
                        tabs.paths.retain(|path| path != destination);
                    }
                    for path in &mut tabs.paths {
                        if path == source {
                            *path = destination.clone();
                        }
                    }
                    if tabs.active.as_ref() == Some(source) {
                        tabs.active = Some(destination.clone());
                    }
                    tabs.revealed.set(None);
                } else {
                    tabs.remove(&std::iter::once(source.as_str()).collect());
                }
                if matches!(&self.files.route, Some(Route::Source(path)) if path == source) {
                    let next = tabs.active.clone().map(Route::Source);
                    self.read_project(next, cx);
                }
            }
        }
        reload.dedup();
        for path in reload {
            if let Some(directory) = self.files.tree.directories.get_mut(path) {
                directory.listing = None;
                directory.pending = None;
                directory.error = None;
                if directory.expanded {
                    self.load_tree_directory(path, None, cx);
                }
            }
        }
    }

    pub(super) fn inline_rename(&self, path: &str, cx: &Context<Self>) -> Option<Div> {
        let state = &self.files.tree.operations;
        let form = state.form.as_ref()?;
        let Operation::Rename { source, .. } = &form.operation else {
            return None;
        };
        if source != path {
            return None;
        }
        let input = form.input.as_ref()?;
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .when(form.select_name.get(), |row| {
                    let input = input.clone();
                    let pending = form.select_name.clone();
                    row.on_children_prepainted(move |_, window, cx| {
                        if !pending.replace(false) {
                            return;
                        }
                        let input = input.clone();
                        // Dispatch selection only after the new input is in the painted focus tree.
                        window.defer(cx, move |window, cx| {
                            let focus = input.focus_handle(cx);
                            if focus.is_focused(window) {
                                input.update(cx, |field, cx| {
                                    let name = field.value();
                                    let stem = std::path::Path::new(name.as_str())
                                        .file_stem()
                                        .and_then(|stem| stem.to_str())
                                        .unwrap_or(&name);
                                    let end = field.text().offset_to_position(stem.len());
                                    field.set_cursor_position(end, window, cx);
                                });
                                focus.dispatch_action(&SelectToStart, window, cx);
                            }
                        });
                    })
                })
                .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                    shell.dismiss_inline_rename(window, cx);
                }))
                .child(Input::new(input).small().disabled(state.pending.is_some()))
                .when_some(state.status.as_ref(), |row, (message, error)| {
                    row.child(self.text(
                        message.clone(),
                        11.0,
                        if *error {
                            self.palette.danger
                        } else {
                            self.palette.muted
                        },
                    ))
                }),
        )
    }

    fn dismiss_inline_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.files.tree.operations;
        if state.pending.is_none() {
            state.form = None;
            state.status = None;
            self.layout.inspector_focus.focus(window);
            cx.notify();
        }
    }

    pub(super) fn tree_operation_control(&self, cx: &Context<Self>) -> Option<Div> {
        let state = &self.files.tree.operations;
        if state
            .form
            .as_ref()
            .is_some_and(|form| matches!(form.operation, Operation::Rename { .. }))
        {
            return None;
        }
        if state.form.is_none() && state.pending.is_none() && state.status.is_none() {
            return None;
        }
        let busy = state.pending.is_some();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .py_1()
                .when_some(state.form.as_ref(), |panel, form| {
                    panel
                        .child(self.text(form.operation.title(self), 12.0, self.palette.text))
                        .when_some(form.input.as_ref(), |panel, input| {
                            panel.child(Input::new(input).disabled(busy))
                        })
                        .when_some(
                            form.operation
                                .destructive_source()
                                .filter(|_| form.input.is_none()),
                            |panel, path| {
                                panel.child(self.project_note(
                                    &format!(
                                        "{} {path}",
                                        self.tr(
                                            "确认删除项目文件",
                                            "Confirm deletion of project file"
                                        )
                                    ),
                                    true,
                                ))
                            },
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .child(
                                    self.navigation_control(
                                        self.button(
                                            "tree-file-confirm",
                                            if form.input.is_none() {
                                                self.tr("确认删除", "Delete File")
                                            } else {
                                                self.tr("确认", "Confirm")
                                            },
                                        ),
                                        !busy,
                                    )
                                    .when(!busy, |button| {
                                        button.on_click(cx.listener(|shell, _, _, cx| {
                                            shell.submit_tree_operation(cx)
                                        }))
                                    }),
                                )
                                .child(
                                    self.navigation_control(
                                        self.button("tree-file-cancel", self.tr("取消", "Cancel")),
                                        !busy,
                                    )
                                    .when(!busy, |button| {
                                        button.on_click(cx.listener(|shell, _, _, cx| {
                                            shell.files.tree.operations.form = None;
                                            shell.files.tree.operations.status = None;
                                            cx.notify();
                                        }))
                                    }),
                                ),
                        )
                })
                .when(busy, |panel| {
                    panel.child(
                        self.project_note(self.tr("正在处理文件…", "Working on the file…"), false),
                    )
                })
                .when_some(state.status.as_ref(), |panel, (text, error)| {
                    panel.child(self.project_note(text, *error))
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_single_components_and_same_directory_copy_has_a_new_name() {
        assert_eq!(
            entry_path("src", "new file.rs"),
            Some("src/new file.rs".into())
        );
        assert_eq!(entry_path("", "README"), Some("README".into()));
        for invalid in ["", "  ", "..", "x/y", "x\\y", "a:b", "line\n"] {
            assert_eq!(entry_path("src", invalid), None, "{invalid:?}");
        }
        assert_eq!(copy_name("main.rs"), "main-copy.rs");
        assert_eq!(copy_name(".env"), ".env-copy");
        assert_eq!(copy_name("README"), "README-copy");
    }
}

#[cfg(test)]
mod cut_tests {
    use super::*;

    #[test]
    fn cut_uses_observed_revision_and_moves_to_another_directory() {
        let paste = |directory: &str| Operation::Paste {
            directory: directory.into(),
            source: "a/original.rs".into(),
            cut_revision: Some("revision".into()),
        };
        assert_eq!(paste("a").request("original.rs"), None);
        assert_eq!(paste("b").destructive_source(), Some("a/original.rs"));
        assert_eq!(
            paste("b").request("original.rs"),
            Some(ProjectFileMutation::RenameFile {
                source: "a/original.rs".into(),
                destination: "b/original.rs".into(),
                expected_sha256: "revision".into(),
            })
        );
    }
}
