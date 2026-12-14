use std::collections::HashMap;

use gpui::{
    ClipboardItem, Context, DismissEvent, Div, Entity, Hsla, ScrollHandle, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use work_client::FileListing;
use work_core::api::FileEntry;

use super::{Contents, Pending, Route, Shell};
use crate::{icons::icon, shell::file_format::FileFormat, theme::Palette};

#[path = "file_tree_cache.rs"]
mod cache;

#[path = "file_tree_operations.rs"]
mod operations;

#[derive(Default)]
pub(super) struct Tree {
    view: std::cell::OnceCell<Entity<cache::View>>,
    project: Option<String>,
    directories: HashMap<String, Directory>,
    scroll: ScrollHandle,
    reveal: Option<String>,
    reveal_error: bool,
    context_menu: Option<Subscription>,
    operations: operations::Operations,
}

#[derive(Default)]
struct Directory {
    expanded: bool,
    listing: Option<FileListing>,
    pending: Option<Pending>,
    error: Option<String>,
}

fn directory_descendant(parent: &str, path: &str) -> bool {
    !path.is_empty()
        && (parent.is_empty()
            || path
                .strip_prefix(parent)
                .is_some_and(|suffix| suffix.starts_with('/')))
}

fn entry_icon(name: &str, folder: bool, open: bool, palette: Palette) -> (&'static str, Hsla) {
    if folder {
        let shape = if open {
            "icons/folder-open.svg"
        } else {
            "folder"
        };
        return (shape, palette.warning);
    }
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        ".gitignore" | ".gitattributes" | ".gitmodules" => return ("git-branch", palette.warning),
        "dockerfile" | "containerfile" | "makefile" | "cmakelists.txt" | ".editorconfig"
        | ".env" => {
            return ("settings", palette.info);
        }
        "readme" | "license" | "copying" => return ("icons/book-open.svg", palette.muted),
        _ if name.starts_with(".env.") => return ("settings", palette.info),
        _ => {}
    }
    let extension = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    match extension {
        "md" | "markdown" | "mkd" | "mdown" | "rst" | "adoc" => {
            ("icons/book-open.svg", palette.info)
        }
        "txt" | "log" => ("file-text", palette.muted),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "avif" | "heic"
        | "tif" | "tiff" => ("image", palette.success),
        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "opus" | "aiff" => {
            ("headphones", palette.markdown_keyword)
        }
        "mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v" => ("film", palette.markdown_keyword),
        "json" | "jsonc" | "jsonl" | "ipynb" => ("braces", palette.warning),
        "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "lock" | "properties" => {
            ("settings", palette.info)
        }
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" => {
            ("terminal-square", palette.success)
        }
        "html" | "htm" => ("globe", palette.info),
        "css" | "scss" | "sass" | "less" => ("icons/palette.svg", palette.markdown_keyword),
        "sql" | "db" | "sqlite" | "sqlite3" => ("database", palette.info),
        "diff" | "patch" => ("file-diff", palette.success),
        "rs" => ("file-code", palette.warning),
        "py" | "pyi" | "go" => ("file-code", palette.info),
        "js" | "jsx" | "mjs" | "cjs" => ("code-xml", palette.warning),
        "ts" | "tsx" | "mts" | "cts" => ("code-xml", palette.info),
        "c" | "h" | "cpp" | "cc" | "hpp" | "cs" | "java" | "kt" | "swift" | "rb" | "php"
        | "lua" | "vue" | "svelte" | "zig" | "dart" | "xml" => {
            ("file-code", palette.markdown_keyword)
        }
        _ => match FileFormat::detect(&name, "") {
            FileFormat::Generic => ("icons/file.svg", palette.muted),
            format => (
                format.icon(),
                format.accent(palette).unwrap_or(palette.muted),
            ),
        },
    }
}

impl Shell {
    pub(super) fn prepare_file_tree(&mut self, cx: &mut Context<Self>) {
        let project = self
            .project
            .and_then(|index| self.snapshot.projects.get(index));
        let Some(project) = project.filter(|_| self.node.is_some()) else {
            self.files.tree = Tree::default();
            return;
        };
        if self.files.tree.project.as_ref() == Some(&project.id) {
            return;
        }
        self.files.tree = Tree {
            project: Some(project.id.clone()),
            ..Tree::default()
        };
        self.reload_file_tree(cx);
    }

    fn reload_file_tree(&mut self, cx: &mut Context<Self>) {
        self.files.tree.reveal = None;
        self.files.tree.reveal_error = false;
        self.files.tree.context_menu = None;
        self.files.tree.directories.clear();
        self.files
            .tree
            .directories
            .entry(String::new())
            .or_default()
            .expanded = true;
        self.load_tree_directory("", None, cx);
    }

    fn toggle_tree_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        self.files.tree.reveal = None;
        let directory = self
            .files
            .tree
            .directories
            .entry(path.to_owned())
            .or_default();
        directory.expanded = !directory.expanded;
        if directory.expanded && directory.pending.is_none() && directory.listing.is_none() {
            self.load_tree_directory(path, None, cx);
        }
        cx.notify();
    }

    fn load_tree_directory(&mut self, path: &str, cursor: Option<String>, cx: &mut Context<Self>) {
        let (Some(node), Some(project)) = (&self.node, self.files.tree.project.clone()) else {
            return;
        };
        let Some(directory) = self.files.tree.directories.get_mut(path) else {
            return;
        };
        if directory.pending.is_some() {
            return;
        }
        directory.error = None;
        let path = path.to_owned();
        let read = node.read_project(
            project.clone(),
            Route::Directory {
                path: path.clone(),
                cursor: cursor.clone(),
            },
        );
        let request = read.abort_handle();
        let display = cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(Ok(Contents::Directory(listing))) => Ok(listing),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
                _ => unreachable!("directory reads only return listings"),
            };
            let _ = this.update(cx, |shell, cx| {
                if shell.files.tree.project.as_ref() != Some(&project) {
                    return;
                }
                let Some(directory) = shell.files.tree.directories.get_mut(&path) else {
                    return;
                };
                directory.pending = None;
                match result {
                    Ok(page) => match directory.listing.as_mut().filter(|_| cursor.is_some()) {
                        Some(listing) => {
                            listing.entries.extend(page.entries);
                            listing.pagination = page.pagination;
                        }
                        None => directory.listing = Some(page),
                    },
                    Err(error) => directory.error = Some(error),
                }
                shell.advance_tree_reveal(cx);
                cx.notify();
            });
        });
        directory.pending = Some(Pending {
            _display: display,
            request,
        });
        cx.notify();
    }

    pub(in crate::shell) fn locate_source_in_tree(
        &mut self,
        project: &str,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tool_source(project, path, None, window, cx);
        self.reveal_source_tree_path(project, path, cx);
    }

    pub(super) fn reveal_source_tree_path(
        &mut self,
        project: &str,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        if self.files.tree.project.as_deref() != Some(project) {
            return;
        }
        self.files.tree.reveal = Some(path.to_owned());
        self.files.tree.reveal_error = false;
        self.advance_tree_reveal(cx);
        cx.notify();
    }

    fn advance_tree_reveal(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.files.tree.reveal.clone() else {
            return;
        };
        let mut parent = "";
        let ancestors = target.match_indices('/').map(|(index, _)| &target[..index]);
        for entry in ancestors.chain(std::iter::once(target.as_str())) {
            let directory = self
                .files
                .tree
                .directories
                .entry(parent.to_owned())
                .or_default();
            directory.expanded = true;
            if directory.pending.is_some() || directory.error.is_some() {
                return;
            }
            match &directory.listing {
                None => return self.load_tree_directory(parent, None, cx),
                Some(listing)
                    if listing.entries.iter().any(|item| {
                        item.path == entry && (entry == target || item.kind == "directory")
                    }) =>
                {
                    parent = entry
                }
                Some(listing) => {
                    if let Some(cursor) = listing
                        .pagination
                        .as_ref()
                        .and_then(|page| page.next_cursor.clone())
                    {
                        return self.load_tree_directory(parent, Some(cursor), cx);
                    }
                    self.files.tree.reveal = None;
                    self.files.tree.reveal_error = true;
                    return;
                }
            }
        }
    }

    fn suppress_tree_tooltips(&mut self, menu: &Entity<PopupMenu>, cx: &mut Context<Self>) {
        self.files.tree.context_menu =
            Some(cx.subscribe(menu, |shell, _, _: &DismissEvent, cx| {
                shell.files.tree.context_menu = None;
                cx.notify();
            }));
        cx.notify();
    }

    fn file_tree_menu(
        &self,
        menu: PopupMenu,
        entry: &FileEntry,
        shell: gpui::WeakEntity<Self>,
        cx: &gpui::App,
    ) -> PopupMenu {
        let relative = entry.path.clone();
        let mut menu = menu.item(
            PopupMenuItem::new(self.tr("复制相对路径", "Copy Relative Path")).on_click(
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(relative.clone())),
            ),
        );
        if entry.kind == "directory" {
            return self.tree_directory_menu(menu, &entry.path, shell, cx);
        }
        if entry.kind != "file" {
            return menu;
        }
        let Some(project) = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
        else {
            return menu;
        };
        let Some(scope) = self.tree_scope() else {
            return menu;
        };
        let operation_shell = shell.clone();
        let changes_shell = shell.clone();
        let changes_scope = scope.clone();
        let change_path = entry.path.clone();
        menu = menu.item(
            PopupMenuItem::new(self.tr("查看此文件的变更", "View File Changes")).on_click(
                move |_, window, cx| {
                    let _ = changes_shell.update(cx, |shell, cx| {
                        if shell.tree_scope().as_ref() == Some(&changes_scope) {
                            shell.show_file_changes(change_path.clone(), window, cx);
                        }
                    });
                },
            ),
        );
        let draft = self.draft_key();
        if self
            .session
            .and_then(|index| self.snapshot.sessions.get(index))
            .is_some_and(|session| {
                session.project_id == project.id && !session.deleted && !session.project_removed
            })
        {
            let path = entry.path.clone();
            menu = menu.item(
                PopupMenuItem::new(self.tr("添加到当前会话", "Add to Conversation")).on_click(
                    move |_, window, cx| {
                        let _ = shell.update(cx, |shell, cx| {
                            if shell.draft_key() == draft
                                && shell.tree_scope().as_ref() == Some(&scope)
                            {
                                shell.drafts.edit(draft).add_file_reference(&path);
                                shell.track_reference(&path, cx);
                                if shell.layout.overlay.is_none() {
                                    shell.focus_composer(window);
                                }
                                cx.notify();
                            }
                        });
                    },
                ),
            );
        }
        if self.node.as_ref().is_some_and(|node| node.is_local()) {
            let root = std::path::PathBuf::from(&project.path);
            for (label, action) in [
                (self.tr("复制绝对路径", "Copy Absolute Path"), 0),
                (self.tr("用默认应用打开", "Open in Default App"), 1),
                (self.tr("在文件管理器中显示", "Reveal in File Manager"), 2),
            ] {
                let root = root.clone();
                let path = entry.path.clone();
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    if let Some(path) = super::local_file(&root, &path) {
                        match action {
                            0 => cx.write_to_clipboard(ClipboardItem::new_string(
                                path.to_string_lossy().into_owned(),
                            )),
                            1 => cx.open_with_system(&path),
                            _ => cx.reveal_path(&path),
                        }
                    }
                }));
            }
        }
        let menu = self.project_history_menu(menu, &entry.path, operation_shell.clone());
        self.tree_operation_menu(menu, &entry.path, false, operation_shell, cx)
    }

    fn tree_directory_menu(
        &self,
        menu: PopupMenu,
        path: &str,
        shell: gpui::WeakEntity<Self>,
        cx: &gpui::App,
    ) -> PopupMenu {
        let Some(scope) = self.tree_scope() else {
            return menu;
        };
        let has_expanded = self
            .files
            .tree
            .directories
            .iter()
            .any(|(name, directory)| directory.expanded && directory_descendant(path, name));
        let mut menu = menu;
        if has_expanded {
            let owner = shell.clone();
            let target = path.to_owned();
            let scope = scope.clone();
            menu = menu.item(
                PopupMenuItem::new(self.tr("折叠子目录", "Collapse Subfolders")).on_click(
                    move |_, _, cx| {
                        let _ = owner.update(cx, |shell, cx| {
                            if shell.tree_scope().as_ref() == Some(&scope) {
                                shell.files.tree.reveal = None;
                                for (path, directory) in &mut shell.files.tree.directories {
                                    if directory_descendant(&target, path) {
                                        directory.expanded = false;
                                    }
                                }
                                cx.notify();
                            }
                        });
                    },
                ),
            );
        }
        if let Some(project) = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .filter(|_| self.node.as_ref().is_some_and(|node| node.is_local()))
        {
            let root = std::path::PathBuf::from(&project.path);
            let target = path.to_owned();
            let owner = shell.clone();
            let reveal_scope = scope.clone();
            let reveal_root = root.clone();
            let reveal_target = target.clone();
            menu = menu.item(
                PopupMenuItem::new(self.tr("在文件管理器中显示", "Reveal in File Manager"))
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |shell, cx| {
                            if shell.tree_scope().as_ref() == Some(&reveal_scope)
                                && let Some(path) = super::file_preview::local_directory(
                                    &reveal_root,
                                    &reveal_target,
                                )
                            {
                                cx.reveal_path(&path);
                            }
                        });
                    }),
            );
            let owner = shell.clone();
            menu = menu.item(
                PopupMenuItem::new(self.tr("在终端中打开", "Open in Terminal")).on_click(
                    move |_, _, cx| {
                        let _ = owner.update(cx, |shell, cx| {
                            if shell.tree_scope().as_ref() != Some(&scope) {
                                return;
                            }
                            let result = super::file_preview::local_directory(&root, &target)
                                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
                                .and_then(|path| work_host::open_project_terminal(&path));
                            if let Err(error) = result {
                                shell.files.tree.operations.status = Some((
                                    format!(
                                        "{} {error}",
                                        shell.tr("无法打开终端。", "Could not open a terminal.")
                                    ),
                                    true,
                                ));
                                cx.notify();
                            }
                        });
                    },
                ),
            );
        }
        let search_shell = shell.clone();
        let directory = path.to_owned();
        let search_scope = self.project_lookup_scope();
        menu = menu.item(
            PopupMenuItem::new(if path.is_empty() {
                self.tr("在项目中查找", "Find in Project")
            } else {
                self.tr("在此目录中查找", "Find in Folder")
            })
            .on_click(move |_, window, cx| {
                let search_shell = search_shell.clone();
                let directory = directory.clone();
                let search_scope = search_scope.clone();
                window.defer(cx, move |window, cx| {
                    let _ = search_shell.update(cx, |shell, cx| {
                        if shell.project_lookup_scope() == search_scope {
                            shell.open_project_search(
                                work_core::api::ProjectSearchMode::Text,
                                directory,
                                window,
                                cx,
                            );
                        }
                    });
                });
            }),
        );
        if path.is_empty() {
            let follow = self.preferences.follow_source_in_tree;
            let state_shell = shell.clone();
            menu = menu.item(
                PopupMenuItem::new(if follow {
                    self.tr("关闭跟随当前文件", "Stop Following Active File")
                } else {
                    self.tr("跟随当前文件", "Follow Active File")
                })
                .on_click(move |_, _, cx| {
                    let _ = state_shell.update(cx, |shell, cx| {
                        shell.preferences.follow_source_in_tree = !follow;
                        shell.save_device_preferences();
                        if !follow && let Some(id) = shell.active_document_id() {
                            shell.reveal_source_tree_path(&id.project, &id.path, cx);
                        }
                        cx.notify();
                    });
                }),
            );
            if let Some(scope) = self.project_lookup_scope() {
                let project = scope.project.clone();
                let can_reopen = self
                    .files
                    .source_tabs
                    .get(&project)
                    .is_some_and(|tabs| !tabs.closed.is_empty());
                let reopen_shell = shell.clone();
                menu = menu.item(
                    PopupMenuItem::new(self.tr("重新打开已关闭的文件", "Reopen Closed File"))
                        .disabled(!can_reopen)
                        .on_click(move |_, window, cx| {
                            let shell = reopen_shell.clone();
                            let project = project.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = shell.update(cx, |shell, cx| {
                                    shell.reopen_source_tab(&project, window, cx)
                                });
                            });
                        }),
                );
            }
        }
        self.tree_operation_menu(menu, path, true, shell, cx)
    }

    fn file_tree(&self, width: Option<f32>, height: f32, cx: &Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let keyboard = self.project_keyboard_enabled();
        // Reserve space for the row padding, file icon, and at least 30 px of name.
        let indent_step = width.map_or(12.0, |width| ((width - 90.0) / 6.0).clamp(0.0, 12.0));
        let project = self
            .project
            .and_then(|index| self.snapshot.projects.get(index));
        let active = match &self.files.route {
            Some(Route::Source(path)) => Some(path.as_str()),
            _ => None,
        };
        let shell = cx.entity().downgrade();
        div()
            .id("project-file-tree")
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .border_color(palette.line)
            .when_some(width, |tree, width| tree.w(px(width)).h_full().border_r_1())
            .when(width.is_none(), |tree| {
                tree.w_full()
                    .max_h(px((height * 0.32).min(215.0)))
                    .border_b_1()
            })
            .child(
                div()
                    .id("project-file-tree-header")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .context_menu(move |menu, _, cx| {
                        let Some(shell) = shell.upgrade().filter(|_| keyboard) else {
                            return menu;
                        };
                        let menu =
                            shell
                                .read(cx)
                                .tree_directory_menu(menu, "", shell.downgrade(), cx);
                        if !menu.is_empty() {
                            let view = cx.entity();
                            shell.update(cx, |shell, cx| shell.suppress_tree_tooltips(&view, cx));
                        }
                        menu
                    })
                    .child(
                        self.text(
                            project
                                .map_or(self.tr("项目文件", "Project Files"), |project| {
                                    &project.name
                                })
                                .to_owned(),
                            12.0,
                            palette.text,
                        )
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                    )
                    .when(self.files.tree.project.is_some(), |header| {
                        header.child(
                            self.project_toolbar_button(
                                "refresh-file-tree",
                                "refresh-cw",
                                self.tr("刷新文件树", "Refresh File Tree"),
                                true,
                            )
                            .on_click(cx.listener(
                                |shell, _, _, cx| {
                                    shell.files.file_write_capabilities = None;
                                    shell.read_file_write_capabilities(cx);
                                    shell.reload_file_tree(cx);
                                    if let Some(route @ Route::Source(_)) =
                                        shell.files.route.clone()
                                    {
                                        shell.read_project(Some(route), cx);
                                    }
                                },
                            )),
                        )
                    }),
            )
            .child(
                div()
                    .id("project-file-tree-scroll")
                    .flex_auto()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.files.tree.scroll)
                    .px_2()
                    .pb_2()
                    .children(self.tree_operation_control(cx))
                    .when(self.files.tree.reveal_error, |tree| {
                        tree.child(self.project_note(
                            self.tr(
                                "文件树中未找到此文件。",
                                "File not found in the project tree.",
                            ),
                            true,
                        ))
                    })
                    .child(if project.is_none() {
                        self.project_note("请先选择项目。", false)
                    } else if self.node.is_none() {
                        self.project_note("连接节点后可读取项目文件。", false)
                    } else {
                        self.tree_directory("", 0, indent_step, active, cx)
                            .into_any_element()
                    }),
            )
    }

    fn tree_directory(
        &self,
        path: &str,
        depth: usize,
        indent_step: f32,
        active: Option<&str>,
        cx: &Context<Self>,
    ) -> Div {
        let Some(directory) = self
            .files
            .tree
            .directories
            .get(path)
            .filter(|directory| directory.expanded)
        else {
            return div();
        };
        let palette = self.palette;
        let keyboard = self.project_keyboard_enabled();
        let listing = directory.listing.as_ref();
        let next = listing
            .and_then(|listing| listing.pagination.as_ref())
            .and_then(|page| page.next_cursor.clone());
        div()
            .children(
                listing
                    .into_iter()
                    .flat_map(|listing| &listing.entries)
                    .map(|entry| {
                        let entry_path = entry.path.clone();
                        let folder = entry.kind == "directory";
                        let expanded = self
                            .files
                            .tree
                            .directories
                            .get(&entry_path)
                            .filter(|directory| folder && directory.expanded);
                        let open = expanded.is_some();
                        let loading = expanded.is_some_and(|directory| {
                            directory.pending.is_some() && directory.listing.is_none()
                        });
                        let (shape, color) = entry_icon(&entry.name, folder, open, palette);
                        let id = SharedString::from(format!("tree-entry:{entry_path}"));
                        let indent = 6.0 + depth.min(6) as f32 * indent_step;
                        if let Some(editor) = self.inline_rename(&entry_path, cx) {
                            return div().id(id).flex().items_center().pl(px(indent))
                                .gap_1().child(div().w(px(10.0))).child(icon(shape, 14.0, color))
                                .child(editor);
                        }
                        let menu_entry = entry.clone();
                        let shell = cx.entity().downgrade();
                        let scroll = self.files.tree.scroll.clone();
                        let menu_scroll = scroll.clone();
                        let reveal = self.files.tree.reveal.as_deref() == Some(entry.path.as_str());
                        let reveal_path = entry.path.clone();
                        div()
                            .id(SharedString::from(format!("tree-menu:{}", entry.path)))
                            .child(div().flex().items_center().child(
                                    self.button(id, "")
                                        .flex_1()
                                        .min_w_0()
                                        .pl(px(indent))
                                        .gap_1()
                                        .justify_start()
                                        .when(active == Some(entry_path.as_str()), |row| {
                                            row.bg(palette.subtle)
                                        })
                                        .tab_index(0)
                                        .tab_stop(keyboard)
                                        .focus(|row| row.bg(palette.hover))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_none()
                                                .items_center()
                                                .gap(px(2.0))
                                                .child(div().size(px(10.0)).when(
                                                    folder,
                                                    |marker| {
                                                        if loading {
                                                            marker.child(self.file_loading_icon(
                                                                SharedString::from(format!(
                                                                    "tree-entry-loading:{entry_path}"
                                                                )),
                                                                10.0,
                                                            ))
                                                        } else {
                                                            marker.child(icon(
                                                                if open {
                                                                    "chevron-down"
                                                                } else {
                                                                    "chevron-right"
                                                                },
                                                                10.0,
                                                                palette.muted,
                                                            ))
                                                        }
                                                    },
                                                ))
                                                .child(icon(shape, 14.0, color)),
                                        )
                                        .child(
                                            self.text(entry.name.clone(), 12.0, palette.text)
                                                .min_w_0()
                                                .truncate(),
                                        )
                                        .on_click(cx.listener(move |shell, _, window, cx| {
                                            if folder {
                                                shell.toggle_tree_directory(&entry_path, cx);
                                            } else {
                                                shell.open_source(&entry_path, window, cx);
                                            }
                                        }))
                                        .when(self.files.tree.context_menu.is_none(), |row| {
                                            self.navigation_tooltip(row, entry.path.clone())
                                        }),
                            ).when(reveal, |row| {
                                let shell = cx.entity().downgrade();
                                row.on_children_prepainted(move |bounds, window, cx| {
                                    let viewport = scroll.bounds();
                                    if let Some(bounds) = bounds.first().filter(|_| viewport.size.height > px(0.0)) {
                                        let delta = if bounds.top() < viewport.top() {
                                            viewport.top() - bounds.top()
                                        } else {
                                            (viewport.bottom() - bounds.bottom()).min(px(0.0))
                                        };
                                        let mut offset = scroll.offset();
                                        offset.y = (offset.y + delta).min(px(0.0));
                                        scroll.set_offset(offset);
                                        let path = reveal_path.clone();
                                        let shell = shell.clone();
                                        window.defer(cx, move |_, cx| {
                                            let _ = shell.update(cx, |shell, cx| {
                                                if shell.files.tree.reveal.as_ref() == Some(&path) {
                                                    shell.files.tree.reveal = None;
                                                    cx.notify();
                                                }
                                            });
                                        });
                                    }
                                })
                            }).context_menu(move |menu, window, cx| {
                                if !keyboard || !menu_scroll.bounds().contains(&window.mouse_position()) {
                                    return menu;
                                }
                                let Some(shell) = shell.upgrade() else { return menu };
                                let menu = shell.read(cx).file_tree_menu(menu, &menu_entry, shell.downgrade(), cx);
                                if !menu.is_empty() {
                                    let view = cx.entity();
                                    shell.update(cx, |shell, cx| shell.suppress_tree_tooltips(&view, cx));
                                }
                                menu
                            }))
                            .when(open, |branch| {
                                branch.child(self.tree_directory(
                                    &entry.path,
                                    depth + 1,
                                    indent_step,
                                    active,
                                    cx,
                                ))
                            })
                    }),
            )
            .when(
                directory.pending.is_some() && (path.is_empty() || listing.is_some()),
                |body| {
                    body.child(div().p_1().child(self.file_loading_icon(
                        SharedString::from(format!("tree-page-loading:{path}")),
                        14.0,
                    )))
                },
            )
            .when_some(directory.error.as_ref(), |body, error| {
                body.child(self.project_note(error, true))
            })
            .when(
                listing.is_some_and(|listing| listing.entries.is_empty())
                    && directory.pending.is_none(),
                |body| body.child(self.text("目录为空。", 12.0, palette.muted).p_1()),
            )
            .when(
                directory.pending.is_none() && (next.is_some() || directory.error.is_some()),
                |body| {
                    let id = SharedString::from(format!("tree-page:{path}"));
                    let path = path.to_owned();
                    body.child(
                        self.button(
                            id,
                            if directory.error.is_some() {
                                "重试"
                            } else {
                                "加载更多"
                            },
                        )
                        .tab_index(0)
                        .tab_stop(keyboard)
                        .focus(|button| button.bg(palette.hover))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.load_tree_directory(&path, next.clone(), cx)
                        })),
                    )
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource;

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn change_folder_buttons_open_sources_without_triggering_the_diff(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::Tab;
        use crate::data::{Node, Snapshot};
        use serde_json::json;
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let mut snapshot = Snapshot::fixture();
            snapshot.projects[0].path = "/work/app".into();
            snapshot.projects[1].path = "/work/plugins".into();
            snapshot.blocks.clear();
            snapshot.history = std::sync::Arc::new(vec![
                json!({"entryId":"u", "role":"user", "content":"Edit files"}),
                json!({"entryId":"a", "role":"assistant", "content":[
                    {"type":"toolCall","id":"edit","name":"edit","arguments":{"path":"docs/intro.md"}}
                ]}),
                json!({"entryId":"r","role":"toolResult","toolCallId":"edit","toolName":"edit","isError":false,
                    "details":{"patch":concat!(
                        "--- /work/app/docs/intro.md\n+++ /work/app/docs/intro.md\n@@ -1 +1 @@\n-old\n+new\n",
                        "--- /work/plugins/docs/intro.md\n+++ /work/plugins/docs/intro.md\n@@ -1 +1 @@\n-one\n+two\n"
                    )},"content":[{"type":"text","text":"ok"}]}),
                json!({"entryId":"done", "role":"assistant", "content":"Done"}),
            ]);
            let view = cx.new(|cx| Shell::new(snapshot, None, window.appearance(), cx));
            crate::prepare_node_view(&view, window, cx, false);
            view.update(cx, |shell, cx| {
                shell.node = Some(Node::column_test_node());
                shell.preferences = Default::default();
                shell.preferences.follow_source_in_tree = false;
                shell.preferences.git_panel.tree_view = false;
                shell.files.tab = Tab::Changes;
                shell.files.changes = Some(work_client::GitStatus {
                    is_repository: true, branch: None, repository_root: None, worktree_path: None,
                    files: vec![work_core::api::ChangedFile {
                        path: "src/main.rs".into(), original_path: None,
                        status: " M".into(), staged: false, unstaged: true,
                    }],
                });
                shell.reveal_inspector(window);
                cx.notify();
            });
            crate::Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1600.), px(900.)));
        cx.run_until_parked();
        let view = cx.update(|window, cx| {
            crate::Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active()
        });
        // Cached transcript frames reuse hitboxes without rebuilding debug selectors.
        let buttons = [
            ("change-source/src/main.rs", Some("src/main.rs")),
            ("turn-source/docs/intro.md", Some("docs/intro.md")),
            ("turn-source//work/plugins/docs/intro.md", None),
        ]
        .map(|(selector, expected)| {
            let button = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            assert!(button.size.width >= px(22.));
            (button.center(), expected)
        });
        for (point, expected) in buttons {
            cx.simulate_click(point, Default::default());
            cx.run_until_parked();
            cx.update(|_, cx| {
                let shell = view.read(cx);
                assert_eq!((shell.project, shell.session), (Some(0), Some(0)));
                if let Some(expected) = expected {
                    assert_eq!(shell.files.tab, Tab::Files);
                    assert!(
                        matches!(&shell.files.route, Some(Route::Source(path)) if path == expected)
                    );
                    assert_eq!(shell.files.tree.reveal.as_deref(), Some(expected));
                } else {
                    assert_eq!(shell.files.tab, Tab::Attachment);
                }
            });
        }
    }

    #[test]
    fn collapsing_a_directory_does_not_match_siblings_with_the_same_prefix() {
        assert!(directory_descendant("src", "src/nested"));
        assert!(directory_descendant("", "src/nested"));
        assert!(!directory_descendant("src", "src"));
        assert!(!directory_descendant("src", "src-other/nested"));
        assert!(!directory_descendant("", ""));
    }

    #[test]
    fn tree_icons_use_file_type_and_folder_state() {
        let cases = [
            ("reports.pdf", true, false, "folder"),
            ("reports.pdf", true, true, "icons/folder-open.svg"),
            ("main.rs", false, false, "file-code"),
            ("banner.PNG", false, false, "image"),
            ("README.MD", false, false, "icons/book-open.svg"),
            (".env.local", false, false, "settings"),
            ("package.json", false, false, "braces"),
            (".gitignore", false, false, "git-branch"),
            ("run.sh", false, false, "terminal-square"),
            ("catalog.sqlite", false, false, "database"),
            ("clip.webm", false, false, "film"),
            ("notes.pdf", false, false, "file-pdf"),
            ("backup.tar.gz", false, false, "archive-box"),
            ("data.unrecognized", false, false, "icons/file.svg"),
        ];
        for dark in [false, true] {
            let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), dark, false);
            for (name, folder, open, expected) in cases {
                let (shape, _) = entry_icon(name, folder, open, palette);
                assert_eq!(shape, expected, "{name}");
                assert!(
                    crate::icons::Icons.load(shape).unwrap().is_some(),
                    "{shape}"
                );
            }
            assert_ne!(
                entry_icon("file.js", false, false, palette).1,
                entry_icon("file.ts", false, false, palette).1
            );
        }
    }
}
