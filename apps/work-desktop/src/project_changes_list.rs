//! Changed-file rows for the project inspector.

use std::collections::{BTreeMap, HashSet};

use gpui::{
    AnyElement, Context, Div, ElementId, Hsla, SharedString, Stateful, div, prelude::*, px,
    relative,
};
use gpui_component::menu::ContextMenuExt;
use work_core::api::ChangedFile;

use super::{Route, Shell, changes_menu, split_source_path};
use crate::{icons::icon, theme::Palette};

#[derive(Debug, PartialEq, Eq)]
enum Row<'a> {
    Folder {
        path: &'a str,
        depth: usize,
        open: bool,
    },
    File {
        index: usize,
        depth: usize,
    },
}

#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<&'a str, Folder<'a>>,
    files: Vec<usize>,
}

impl<'a> Folder<'a> {
    fn visible_rows(self, depth: usize, collapsed: &HashSet<String>, rows: &mut Vec<Row<'a>>) {
        for (path, child) in self.folders {
            let open = !collapsed.contains(path);
            rows.push(Row::Folder { path, depth, open });
            if open {
                child.visible_rows(depth + 1, collapsed, rows);
            }
        }
        rows.extend(
            self.files
                .into_iter()
                .map(|index| Row::File { index, depth }),
        );
    }
}

fn list_rows<'a>(
    files: &'a [ChangedFile],
    tree: bool,
    collapsed: &HashSet<String>,
) -> Vec<Row<'a>> {
    let mut indices: Vec<_> = (0..files.len()).collect();
    indices.sort_by_key(|&index| {
        let path = files[index].path.as_str();
        (split_source_path(path).1, path)
    });
    if !tree {
        return indices
            .into_iter()
            .map(|index| Row::File { index, depth: 0 })
            .collect();
    }
    let mut root = Folder::default();
    for index in indices {
        let path = &files[index].path;
        let mut folder = &mut root;
        for (slash, _) in path.match_indices('/') {
            folder = folder.folders.entry(&path[..slash]).or_default();
        }
        folder.files.push(index);
    }
    let mut rows = Vec::with_capacity(files.len());
    root.visible_rows(0, collapsed, &mut rows);
    rows
}

// A two-column Git status can combine an index rename/addition with later edits.
// Keep the structural change visible. Unmerged pairs take precedence over either column.
fn status_marker(status: &str, p: Palette) -> (&'static str, Hsla, &'static str, &'static str) {
    match status {
        "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU" | "conflicted" | "unmerged" => {
            ("circle-alert", p.danger, "合并冲突", "Merge conflict")
        }
        "??" | "untracked" => ("circle-help", p.success, "未跟踪", "Untracked"),
        "!!" | "ignored" => ("eye", p.muted, "已忽略", "Ignored"),
        s if s == "deleted" || s.contains('D') => ("trash", p.danger, "已删除", "Deleted"),
        s if s == "renamed" || s.contains('R') => ("arrow-right", p.info, "已重命名", "Renamed"),
        s if s == "copied" || s.contains('C') => ("copy", p.info, "已复制", "Copied"),
        s if s == "added" || s.contains('A') => ("plus", p.success, "已添加", "Added"),
        s if s == "typechange" || s.contains('T') => (
            "arrow-up-down",
            p.warning,
            "文件类型已变更",
            "File type changed",
        ),
        s if s == "modified" || s.contains('M') => ("pencil", p.warning, "已修改", "Modified"),
        _ => ("file-diff", p.muted, "已变更", "Changed"),
    }
}

impl Shell {
    pub(super) fn changed_file_list(
        &self,
        files: &[ChangedFile],
        local_git: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let tree = self.preferences.git_panel.tree_view;
        let empty = HashSet::new();
        let collapsed = self
            .project
            .and_then(|i| self.snapshot.projects.get(i))
            .and_then(|project| self.files.collapsed_change_folders.get(&project.id))
            .unwrap_or(&empty);
        list_rows(files, tree, collapsed)
            .into_iter()
            .map(|row| match row {
                Row::Folder { path, depth, open } => {
                    let p = self.palette;
                    let id = SharedString::from(format!("change-folder:{path}"));
                    let name = split_source_path(path).1.to_owned();
                    let path = path.to_owned();
                    self.navigation_control(
                        self.change_row(id, depth),
                        self.project_keyboard_enabled(),
                    )
                    .cursor_pointer()
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        11.,
                        p.muted,
                    ))
                    .child(icon("folder", 14., p.muted))
                    .child(self.text(name, 12., p.text).min_w_0().truncate())
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if let Some(project) =
                            shell.project.and_then(|i| shell.snapshot.projects.get(i))
                        {
                            let collapsed = shell
                                .files
                                .collapsed_change_folders
                                .entry(project.id.clone())
                                .or_default();
                            if !collapsed.remove(&path) {
                                collapsed.insert(path.clone());
                            }
                            cx.notify();
                        }
                    }))
                    .into_any_element()
                }
                Row::File { index, depth } => {
                    self.changed_file_row(index, &files[index], depth, local_git, cx)
                }
            })
            .collect()
    }

    fn change_row(&self, id: impl Into<ElementId>, depth: usize) -> Stateful<Div> {
        let p = self.palette;
        div()
            .id(id)
            .flex()
            .items_center()
            .h(px(26.))
            .pl(px(6. + 12. * depth as f32))
            .pr(px(6.))
            .gap(px(5.))
            .rounded(px(4.))
            .hover(move |style| style.bg(p.hover))
    }

    fn changed_file_row(
        &self,
        index: usize,
        file: &ChangedFile,
        depth: usize,
        local_git: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let (parent, name) = split_source_path(&file.path);
        let show_parent = !self.preferences.git_panel.tree_view
            && self.preferences.git_panel.show_directory
            && parent != ".";
        let (glyph, color, chinese, english) = status_marker(&file.status, p);
        let marker = self.navigation_tooltip(
            div()
                .id(("change-status", index))
                .flex_none()
                .child(icon(glyph, 13., color)),
            self.tr(chinese, english),
        );
        let selected = matches!(self.files.route.as_ref(), Some(Route::Diff { path, .. } | Route::Source(path)) if path == &file.path);
        let menu_file = file.clone();
        let shell = cx.entity().downgrade();
        let keyboard = self.project_keyboard_enabled();
        let label = div()
            .id(("change-label", index))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(5.))
            .child(self.text(name.to_owned(), 12., p.text).min_w_0().truncate())
            .when(show_parent, |label| {
                label.child(
                    self.text(parent.to_owned(), 11., p.muted)
                        .max_w(relative(0.45))
                        .min_w_0()
                        .truncate(),
                )
            });
        self.change_row(
            SharedString::from(format!("changed-file:{}", file.path)),
            depth,
        )
        .when(selected, |row| row.bg(p.subtle))
        .when(local_git, |row| {
            row.child(self.stage_file_control(index, file, cx))
        })
        .child(marker)
        .child(self.navigation_tooltip(label, file.path.clone()))
        .when_some(self.files.line_counts.get(&file.path), |row, counts| {
            row.child(self.git_line_counts(*counts))
        })
        .when_some(changes_menu::change_route(file, None), |row, target| {
            row.cursor_pointer().on_click(
                cx.listener(move |this, _, _, cx| this.read_project(Some(target.clone()), cx)),
            )
        })
        .context_menu(move |menu, _, cx| {
            let Some(shell) = shell.upgrade().filter(|_| keyboard) else {
                return menu;
            };
            shell
                .read(cx)
                .change_file_menu(menu, &menu_file, shell.downgrade())
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Row::{File, Folder};

    fn files() -> Vec<ChangedFile> {
        [
            ("src/util/lib.rs", " M", false, true),
            ("tests/lib.rs", "??", false, false),
            ("src/lib.rs", "RM", true, true),
            ("README.md", "A ", true, false),
            ("src/api.rs", "UU", true, true),
            ("src-old/lib.rs", " D", false, true),
        ]
        .into_iter()
        .map(|(path, status, staged, unstaged)| ChangedFile {
            path: path.into(),
            original_path: (status == "RM").then(|| "src/old.rs".into()),
            status: status.into(),
            staged,
            unstaged,
        })
        .collect()
    }

    #[test]
    fn flat_rows_sort_by_filename_then_full_path_and_include_every_change_once() {
        let files = files();
        let collapsed = HashSet::from(["src".to_owned()]);
        assert_eq!(
            list_rows(&files, false, &collapsed),
            [3, 4, 5, 2, 0, 1].map(|index| File { index, depth: 0 })
        );
        assert!(list_rows(&[], false, &collapsed).is_empty());
    }

    #[test]
    fn tree_groups_duplicate_names_under_their_own_parents_and_sorts_folders_first() {
        let files = files();
        assert_eq!(
            list_rows(&files, true, &HashSet::new()),
            [
                Folder {
                    path: "src",
                    depth: 0,
                    open: true
                },
                Folder {
                    path: "src/util",
                    depth: 1,
                    open: true
                },
                File { index: 0, depth: 2 },
                File { index: 4, depth: 1 },
                File { index: 2, depth: 1 },
                Folder {
                    path: "src-old",
                    depth: 0,
                    open: true
                },
                File { index: 5, depth: 1 },
                Folder {
                    path: "tests",
                    depth: 0,
                    open: true
                },
                File { index: 1, depth: 1 },
                File { index: 3, depth: 0 },
            ]
        );
        assert!(list_rows(&[], true, &HashSet::new()).is_empty());
    }

    #[test]
    fn collapse_hides_only_descendants_and_remembers_nested_folders_on_reopen() {
        let files = files();
        let mut collapsed = HashSet::from(["src".to_owned(), "src/util".to_owned()]);
        let rows = list_rows(&files, true, &collapsed);
        assert_eq!(
            rows[0],
            Folder {
                path: "src",
                depth: 0,
                open: false
            }
        );
        assert_eq!(
            rows[1],
            Folder {
                path: "src-old",
                depth: 0,
                open: true
            }
        );
        assert_eq!(rows.len(), 6);
        collapsed.remove("src");
        let rows = list_rows(&files, true, &collapsed);
        assert_eq!(
            rows[1],
            Folder {
                path: "src/util",
                depth: 1,
                open: false
            }
        );
        assert_eq!(rows[2], File { index: 4, depth: 1 });
        assert_eq!(rows.len(), 9);
    }

    #[test]
    fn status_icons_cover_index_worktree_and_conflict_codes() {
        let p = Palette::from_theme(&crate::theme::presets()[0], true, false);
        for (status, icon) in [
            ("??", "circle-help"),
            ("A ", "plus"),
            ("MM", "pencil"),
            (" D", "trash"),
            ("RM", "arrow-right"),
            ("C ", "copy"),
            (" T", "arrow-up-down"),
            ("modified", "pencil"),
            ("AA", "circle-alert"),
            ("UD", "circle-alert"),
            ("DD", "circle-alert"),
            ("UU", "circle-alert"),
            ("", "file-diff"),
        ] {
            let (glyph, _, zh, en) = status_marker(status, p);
            assert_eq!(glyph, icon, "{status}");
            assert_ne!(zh, en);
        }
    }
}
