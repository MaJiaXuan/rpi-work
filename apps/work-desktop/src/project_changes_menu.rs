//! Context actions for the inspector's Git file list.

use gpui::{ClipboardItem, Context, Div, Stateful, WeakEntity, Window, div, prelude::*, px};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use work_client::GitStatus;
use work_core::api::{ChangedFile, ProjectGitAction};

use super::{DocumentId, Route, Shell, Tab};
use crate::icons::icon;
use crate::shell::change_location::Change;
use crate::shell::git_plugin::{Request, Response};

pub(super) fn change_route(file: &ChangedFile, staged: Option<bool>) -> Option<Route> {
    if file.status == "??" {
        return Some(Route::Source(file.path.clone()));
    }
    (file.staged || file.unstaged).then(|| Route::Diff {
        path: file.path.clone(),
        staged: staged
            .filter(|staged| if *staged { file.staged } else { file.unstaged })
            .unwrap_or(!file.unstaged),
    })
}

fn needs_staging(file: &ChangedFile) -> bool {
    file.unstaged || file.status == "??"
}

fn batch_paths(files: &[ChangedFile], staged: bool) -> Vec<String> {
    files
        .iter()
        .filter(|file| {
            if staged {
                needs_staging(file)
            } else {
                file.staged
            }
        })
        .flat_map(|file| std::iter::once(file.path.clone()).chain(file.original_path.clone()))
        .collect()
}

impl Shell {
    pub(super) fn show_file_changes(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_inspector(window);
        if self.files.tab == Tab::Changes {
            self.read_project(Some(Route::Changes), cx);
        } else {
            self.show_project_tab(Tab::Changes, cx);
        }
        self.files.git_file_notice = None;
        self.files.change_target = Some((path, None));
    }

    pub(super) fn change_selection(&mut self, status: &GitStatus) -> Option<Route> {
        let Some((path, staged)) = self.files.change_target.take() else {
            return status
                .files
                .iter()
                .find_map(|file| change_route(file, None));
        };
        let route = status
            .files
            .iter()
            .find(|file| file.path == path)
            .and_then(|file| change_route(file, staged));
        if route.is_none() && status.is_repository && self.files.git_file_notice.is_none() {
            self.files.git_file_notice = Some((
                self.tr(
                    "此文件没有未提交的变更。",
                    "This file has no uncommitted changes.",
                )
                .into(),
                false,
            ));
        }
        route
    }

    fn stage_checkbox(
        &self,
        id: impl Into<gpui::ElementId>,
        checked: bool,
        partial: bool,
        label: &'static str,
    ) -> Stateful<Div> {
        let p = self.palette;
        let enabled = !self.git_busy();
        let control = self
            .button_frame(id)
            .w(px(22.))
            .h(px(24.))
            .px_0()
            .when(enabled, |button| {
                button.hover(move |style| style.bg(p.hover))
            })
            .when(!enabled, |button| button.opacity(0.5).cursor_default())
            .child(
                div()
                    .size(px(15.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if checked || partial { p.info } else { p.muted })
                    .when(checked || partial, |mark| mark.bg(p.info))
                    .when(partial, |mark| {
                        mark.child(div().w(px(8.)).h(px(2.)).bg(p.bg))
                    })
                    .when(checked && !partial, |mark| {
                        mark.child(icon("check", 13., p.bg))
                    }),
            );
        self.navigation_tooltip(
            self.navigation_control(control, enabled && self.project_keyboard_enabled()),
            label,
        )
    }

    pub(super) fn stage_file_control(
        &self,
        index: usize,
        file: &ChangedFile,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let staged = needs_staging(file);
        let partial = staged && file.staged;
        let label = if partial {
            self.tr(
                "部分已暂存，点击暂存剩余改动",
                "Partially staged. Stage remaining changes",
            )
        } else if staged {
            self.tr("暂存文件", "Stage File")
        } else {
            self.tr("取消暂存", "Unstage File")
        };
        let file = file.clone();
        self.stage_checkbox(("stage-file", index), file.staged, partial, label)
            .on_click(cx.listener(move |shell, _, _, cx| {
                cx.stop_propagation();
                shell.set_file_staged(file.clone(), staged, cx);
            }))
    }

    pub(super) fn stage_all_control(
        &self,
        status: &GitStatus,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let staged = status.files.iter().any(needs_staging);
        let partial = staged && status.files.iter().any(|file| file.staged);
        let label = if staged {
            self.tr("暂存全部变更文件", "Stage All Changed Files")
        } else {
            self.tr("取消全部暂存", "Unstage All Files")
        };
        self.stage_checkbox("stage-all", !staged, partial, label)
            .on_click(cx.listener(move |shell, _, _, cx| shell.set_all_staged(staged, cx)))
    }

    fn set_all_staged(&mut self, staged: bool, cx: &mut Context<Self>) {
        let Some(status) = self.files.changes.as_ref() else {
            return;
        };
        let paths = batch_paths(&status.files, staged);
        if paths.is_empty() {
            return;
        }
        self.apply_staging(ProjectGitAction::SetFilesStaged { paths, staged }, None, cx);
    }

    fn set_file_staged(&mut self, file: ChangedFile, staged: bool, cx: &mut Context<Self>) {
        if !self
            .files
            .changes
            .as_ref()
            .is_some_and(|status| status.files.contains(&file))
        {
            return;
        }
        self.apply_staging(
            ProjectGitAction::SetFileStaged {
                path: file.path.clone(),
                original_path: file.original_path,
                staged,
            },
            Some((file.path, Some(staged))),
            cx,
        );
    }

    fn apply_staging(
        &mut self,
        action: ProjectGitAction,
        target: Option<(String, Option<bool>)>,
        cx: &mut Context<Self>,
    ) {
        if self.git_busy() || self.files.tab != Tab::Changes {
            return;
        }
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        let Some(project) = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .filter(|project| !project.removed)
        else {
            return;
        };
        let project = project.id.clone();
        let node_name = self.snapshot.node.clone();
        let node_id = self.snapshot.node_id.clone();
        let call = node.project_git(project.clone(), Request::Mutate(action));
        self.files.git_file_notice = None;
        self.files.git_file_write = Some(cx.spawn(async move |this, cx| {
            let result = call
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                shell.files.git_file_write = None;
                if shell.snapshot.node != node_name
                    || shell.snapshot.node_id != node_id
                    || shell.files.tab != Tab::Changes
                    || !shell
                        .project
                        .and_then(|index| shell.snapshot.projects.get(index))
                        .is_some_and(|item| item.id == project)
                {
                    shell.update_git_plugin(cx);
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Response::State(state)) => {
                        shell.accept_staging_state(state);
                        shell.refresh_git_changes(cx);
                        shell.files.change_target = target;
                    }
                    Ok(Response::Draft { .. }) => unreachable!("staging returns repository state"),
                    Err(error) => shell.files.git_file_notice = Some((error, true)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn change_file_menu(
        &self,
        menu: PopupMenu,
        file: &ChangedFile,
        shell: WeakEntity<Self>,
    ) -> PopupMenu {
        let path = file.path.clone();
        let mut menu = menu.item(
            PopupMenuItem::new(self.tr("复制相对路径", "Copy Relative Path")).on_click(
                move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                },
            ),
        );
        if let Some(project) = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
        {
            if self.node.as_ref().is_some_and(|node| node.is_local())
                && let Some(scope) = self.project_lookup_scope()
            {
                let root = std::path::PathBuf::from(&project.path);
                let path = file.path.clone();
                let owner = shell.clone();
                menu = menu.item(
                    PopupMenuItem::new(self.tr("在文件管理器中显示", "Reveal in File Manager"))
                        .disabled(Change::Git(file).deleted())
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |shell, cx| {
                                if shell.project_lookup_scope().as_ref() != Some(&scope) {
                                    return;
                                }
                                if let Some(file) = super::local_file(&root, &path) {
                                    cx.reveal_path(&file);
                                } else {
                                    let error = shell.tr(
                                        "无法在本机找到此文件。",
                                        "This file could not be found on this computer.",
                                    );
                                    shell.files.git_file_notice = Some((error.into(), true));
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            let target = DocumentId {
                project: project.id.clone(),
                path: file.path.clone(),
            };
            let shell = shell.clone();
            menu = menu.item(
                PopupMenuItem::new(self.tr("打开当前源码", "Open Current Source")).on_click(
                    move |_, window, cx| {
                        let _ = shell.update(cx, |shell, cx| {
                            shell.open_tool_source(&target.project, &target.path, None, window, cx)
                        });
                    },
                ),
            );
        }
        menu = self.project_history_menu(menu, &file.path, shell.clone());
        if self.node.as_ref().is_some_and(|node| node.is_local()) {
            menu = menu.separator();
            for (staged, available, label) in [
                (true, needs_staging(file), self.tr("暂存文件", "Stage File")),
                (false, file.staged, self.tr("取消暂存", "Unstage File")),
            ] {
                let shell = shell.clone();
                let file = file.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .disabled(!available || self.git_busy())
                        .on_click(move |_, _, cx| {
                            let _ = shell.update(cx, |shell, cx| {
                                shell.set_file_staged(file.clone(), staged, cx)
                            });
                        }),
                );
            }
        }
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_targets_changed_paths_including_partial_renames_and_new_files() {
        let file = |path: &str, status: &str, staged, unstaged| ChangedFile {
            path: path.to_owned(),
            original_path: None,
            status: status.to_owned(),
            staged,
            unstaged,
        };
        let files = [
            file("staged", "M ", true, false),
            file("worktree", " M", false, true),
            file("new", "??", false, false),
            ChangedFile {
                original_path: Some("before".into()),
                ..file("after", "RM", true, true)
            },
        ];
        assert_eq!(
            batch_paths(&files, true),
            ["worktree", "new", "after", "before"]
        );
        assert_eq!(batch_paths(&files, false), ["staged", "after", "before"]);
        assert!(batch_paths(&[], true).is_empty());
    }
}
