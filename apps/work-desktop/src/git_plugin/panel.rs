//! Git inspector controls, editor, and commit history.

use gpui::{Context, Div, FontWeight, IntoElement, Stateful, div, prelude::*, px};
use work_core::api::{GitCommit, ProjectGit, ProjectGitAction};

use super::{Form, Request, Shell, Tab};
use crate::icons::icon;

impl Shell {
    pub(in crate::shell) fn git_entry(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .justify_end()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(self.palette.line)
            .child(
                self.git_icon_button(
                    "git-open",
                    "git-branch",
                    self.tr("Git 快捷操作", "Git Actions"),
                    true,
                )
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.show_project_tab(Tab::Git, cx);
                    cx.notify();
                })),
            )
    }

    pub(in crate::shell) fn git_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let plugin = &self.git_plugin;
        let palette = self.palette;
        div()
            .id("project-git-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .gap_3()
            .child(self.git_panel_header(cx))
            .when_some(plugin.state.as_ref(), |panel, state| {
                panel
                    .child(self.git_current_branch(state))
                    .child(self.git_action_buttons(state, cx))
                    .child(self.text(
                        format!(
                            "{} · {}",
                            self.tr("已暂存文件", "Staged Files"),
                            state.staged
                        ),
                        12.0,
                        palette.muted,
                    ))
            })
            .when_some(plugin.form, |panel, form| {
                panel.child(self.git_action_form(form, cx))
            })
            .when(
                self.git_busy() && plugin.form != Some(Form::Commit),
                |panel| panel.child(self.text(self.tr("处理中…", "Working…"), 12.0, palette.muted)),
            )
            .when_some(plugin.notice, |panel, notice| {
                panel.child(self.text(notice, 12.0, palette.success))
            })
            .when_some(plugin.error.as_ref(), |panel, error| {
                panel.child(self.text(error.clone(), 12.0, palette.danger))
            })
            .when_some(plugin.state.as_ref(), |panel, state| {
                panel.child(self.git_history(&state.commits))
            })
    }

    fn git_button(&self, id: &'static str, label: &str, enabled: bool) -> Stateful<Div> {
        self.dialog_button(id, label, enabled, false)
            .tab_index(0)
            .tab_stop(enabled && self.project_keyboard_enabled())
    }

    fn git_icon_button(
        &self,
        id: &'static str,
        glyph: &'static str,
        tooltip: impl Into<gpui::SharedString>,
        enabled: bool,
    ) -> Stateful<Div> {
        let button = self
            .navigation_control(
                self.button_frame(id)
                    .w(px(28.))
                    .px_0()
                    .when(enabled, |button| {
                        button.hover(|style| style.bg(self.palette.hover))
                    })
                    .child(icon(
                        glyph,
                        16.,
                        if enabled {
                            self.palette.text
                        } else {
                            self.palette.muted
                        },
                    )),
                enabled && self.project_keyboard_enabled(),
            )
            .when(!enabled, |button| button.opacity(0.55).cursor_default());
        self.navigation_tooltip(button, tooltip)
    }

    fn git_action_hint(&self, action: &str) -> String {
        self.git_plugin.project.as_deref().map_or_else(
            || action.to_owned(),
            |id| format!("{action} · {}", self.project_target_label(id)),
        )
    }

    fn git_panel_header(&self, cx: &mut Context<Self>) -> Div {
        let can_refresh = !self.git_busy();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                self.text("Git", 15.0, self.palette.text)
                    .font_weight(FontWeight::MEDIUM)
                    .flex_none(),
            )
            .when_some(self.git_plugin.project.as_deref(), |row, id| {
                row.child(
                    self.target_caption("git-target", self.project_target_label(id))
                        .flex_1(),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        self.git_icon_button(
                            "git-back",
                            "chevron-left",
                            self.tr("返回变更", "Back to Changes"),
                            true,
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.show_project_tab(Tab::Changes, cx);
                            shell.inspector_focus.focus(window);
                            cx.notify();
                        })),
                    )
                    .child(
                        self.git_icon_button(
                            "git-refresh",
                            "refresh-cw",
                            self.tr("刷新 Git 状态", "Refresh Git Status"),
                            can_refresh,
                        )
                        .when(can_refresh, |button| {
                            button.on_click(cx.listener(|shell, _, _, cx| {
                                shell.request_git(Request::Refresh, cx);
                            }))
                        }),
                    ),
            )
    }

    fn git_current_branch(&self, state: &ProjectGit) -> Div {
        let palette = self.palette;
        let branch = state
            .branch
            .as_deref()
            .unwrap_or(self.tr("分离的 HEAD", "Detached HEAD"));
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("git-branch", 14.0, palette.muted))
            .child(self.text(branch.to_owned(), 13.0, palette.text).truncate())
            .when_some(state.upstream.as_ref(), |row, upstream| {
                row.child(self.text(upstream.clone(), 11.0, palette.muted).truncate())
            })
    }

    fn git_action_buttons(&self, state: &ProjectGit, cx: &mut Context<Self>) -> Div {
        let plugin = &self.git_plugin;
        let available = !self.git_busy() && plugin.form.is_none();
        let can_pull = available && state.upstream.is_some();
        let can_push = available && plugin.push_target().is_some();
        let can_commit = available && plugin.can_commit();
        let no_upstream = self.tr("当前分支未配置上游", "This branch has no upstream");
        let pull_hint = if state.upstream.is_some() {
            self.tr("仅快进拉取当前分支", "Fast-forward the current branch")
        } else {
            no_upstream
        };
        let push_hint = state.upstream.as_ref().map_or_else(
            || no_upstream.to_owned(),
            |upstream| {
                format!(
                    "{} · {upstream}",
                    self.git_action_hint(self.tr("推送", "Push"))
                )
            },
        );
        let (commit_hint, draft_hint) = if state.index_tree.is_none() {
            (
                self.tr(
                    "提交（请先解决暂存区冲突）",
                    "Commit (resolve index conflicts first)",
                ),
                self.tr(
                    "AI 拟稿（请先解决暂存区冲突）",
                    "Draft with AI (resolve index conflicts first)",
                ),
            )
        } else if state.staged == 0 {
            (
                self.tr("提交（请先暂存改动）", "Commit (stage changes first)"),
                self.tr(
                    "AI 拟稿（请先暂存改动）",
                    "Draft with AI (stage changes first)",
                ),
            )
        } else {
            (
                self.tr("提交", "Commit"),
                self.tr(
                    "用 AI 根据暂存差异生成提交说明",
                    "Draft a commit message from the staged diff with AI",
                ),
            )
        };
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                self.git_icon_button("git-pull", "arrow-down", pull_hint, can_pull)
                    .when(can_pull, |button| {
                        button.on_click(cx.listener(|shell, _, _, cx| {
                            shell.request_git(Request::Mutate(ProjectGitAction::Pull), cx);
                        }))
                    }),
            )
            .child(
                self.git_icon_button("git-push", "arrow-up", push_hint, can_push)
                    .when(can_push, |button| {
                        button.on_click(cx.listener(|shell, _, _, cx| shell.push_git_branch(cx)))
                    }),
            )
            .child(
                self.git_icon_button(
                    "git-branch",
                    "git-branch",
                    self.tr("新建分支", "New Branch"),
                    available,
                )
                .when(available, |button| {
                    button.on_click(cx.listener(|shell, _, window, cx| {
                        shell.edit_git_form(Form::Branch, window, cx);
                    }))
                }),
            )
            .child(
                self.git_icon_button(
                    "git-commit",
                    "git-commit",
                    self.git_action_hint(commit_hint),
                    can_commit,
                )
                .when(can_commit, |button| {
                    button.on_click(cx.listener(|shell, _, window, cx| {
                        shell.edit_git_form(Form::Commit, window, cx);
                    }))
                }),
            )
            .child(
                self.git_icon_button("git-quick-draft", "sparkles", draft_hint, can_commit)
                    .when(can_commit, |button| {
                        button.on_click(cx.listener(|shell, _, window, cx| {
                            shell.edit_git_form(Form::Commit, window, cx);
                            shell.draft_git_commit(cx);
                        }))
                    }),
            )
    }

    pub(in crate::shell) fn changes_commit_panel(&self, cx: &mut Context<Self>) -> Div {
        let plugin = &self.git_plugin;
        div()
            .mt_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.git_action_form(Form::Commit, cx))
            .when_some(plugin.notice, |panel, notice| {
                panel.child(self.text(notice, 12., self.palette.success))
            })
            .when_some(plugin.error.as_ref(), |panel, error| {
                panel.child(self.text(error.clone(), 12., self.palette.danger))
            })
    }

    fn commit_hint(&self) -> Option<&'static str> {
        let plugin = &self.git_plugin;
        if self.files.staging_files() {
            return Some(self.tr("正在更新暂存区…", "Updating staged files…"));
        }
        if plugin.busy {
            return Some(self.tr("处理中…", "Working…"));
        }
        let state = plugin.state.as_ref()?;
        if state.index_tree.is_none() {
            Some(self.tr("请先解决暂存区冲突", "Resolve index conflicts first"))
        } else if state.staged == 0 {
            Some(if self.files.changes_empty() == Some(true) {
                self.tr("没有可提交的改动", "No changes to commit")
            } else {
                self.tr(
                    "在变更文件列表中勾选要暂存的文件",
                    "Select files in Changes to stage them",
                )
            })
        } else if plugin.stale_draft() {
            Some(self.tr(
                "暂存内容已变化，请重新拟稿或清空说明后手动填写。",
                "Staged changes changed. Regenerate or clear the message and retype it.",
            ))
        } else if !plugin.input.buffer.can_send() {
            Some(self.tr(
                "请输入提交说明或使用 AI 拟稿",
                "Enter a message or draft it with AI",
            ))
        } else if plugin.push_target().is_none() {
            Some(self.tr(
                "未配置上游或没有历史提交，仅可本地提交。",
                "No upstream or previous commit. Only local commit is available.",
            ))
        } else {
            None
        }
    }

    fn git_action_form(&self, form: Form, cx: &mut Context<Self>) -> Div {
        let plugin = &self.git_plugin;
        let palette = self.palette;
        let commit = form == Form::Commit;
        let inline = self.files.tab == Tab::Changes;
        let ready = !self.git_busy();
        let can_draft = ready && plugin.can_commit() && plugin.input.buffer.is_committed();
        let can_submit = ready
            && plugin.input.buffer.can_send()
            && (!commit || (plugin.can_commit() && !plugin.stale_draft()));
        let target = plugin.push_target();
        let can_push = can_submit && target.is_some();
        let label = if commit {
            self.tr("提交说明", "Commit Message")
        } else {
            self.tr("分支名称", "Branch Name")
        };
        let confirm = if !commit {
            self.tr("创建并切换", "Create and Switch")
        } else if inline {
            self.tr("提交", "Commit")
        } else {
            self.tr("提交暂存改动", "Commit Staged Changes")
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(
                self.text(label, 12., palette.text)
                    .font_weight(FontWeight::MEDIUM),
            )
            .when_some(plugin.state.as_ref().filter(|_| inline), |row, state| {
                row.child(self.text(
                    format!("{} · {}", self.tr("已暂存", "Staged"), state.staged),
                    12.,
                    palette.muted,
                ))
            })
            .when(!inline || plugin.input.buffer.has_content(), |row| {
                let hint = if inline {
                    self.tr("清空提交说明", "Clear Commit Message")
                } else {
                    self.tr("取消", "Cancel")
                };
                row.child(self.git_icon_button("git-cancel", "x", hint, ready).when(
                    ready,
                    |button| {
                        button.on_click(cx.listener(move |shell, _, window, cx| {
                            if inline {
                                shell.git_plugin.close_form();
                                shell.git_plugin.input.focus.focus(window);
                                cx.notify();
                            } else {
                                shell.cancel_git_form(window, cx);
                            }
                        }))
                    },
                ))
            });
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                self.dialog_button("git-confirm", confirm, can_submit, can_submit)
                    .when(can_submit, |button| {
                        button.bg(palette.info).border_color(palette.info)
                    })
                    .tab_index(0)
                    .tab_stop(can_submit && self.project_keyboard_enabled())
                    .when(can_submit, |button| {
                        button.on_click(cx.listener(|shell, _, _, cx| shell.submit_git_form(cx)))
                    }),
            )
            .when(commit, |row| {
                let hint = target.map_or_else(
                    || {
                        self.tr(
                            "需要已配置上游的分支及提交历史",
                            "An upstream and commit history are required",
                        )
                        .to_owned()
                    },
                    |(branch, upstream)| format!("{branch} → {upstream}"),
                );
                row.child(
                    self.navigation_tooltip(
                        self.git_button(
                            "git-commit-push",
                            self.tr("提交并推送", "Commit and Push"),
                            can_push,
                        )
                        .when(can_push, |button| {
                            button.on_click(cx.listener(|shell, _, _, cx| {
                                shell.submit_git_form_with_push(true, cx)
                            }))
                        }),
                        hint,
                    ),
                )
                .child(
                    self.navigation_tooltip(
                        self.git_button("git-draft", self.tr("AI 拟稿", "AI Draft"), can_draft)
                            .when(can_draft, |button| {
                                button.on_click(
                                    cx.listener(|shell, _, _, cx| shell.draft_git_commit(cx)),
                                )
                            }),
                        self.tr(
                            "根据暂存差异生成提交说明",
                            "Generate a message from staged changes",
                        ),
                    ),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .rounded(px(8.))
            .border_1()
            .border_color(palette.line)
            .p_2()
            .child(header)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .w_full()
                    .border_1()
                    .border_color(palette.strong_line)
                    .rounded(px(6.))
                    .px_1()
                    .child(self.git_editor(cx)),
            )
            .child(buttons)
            .when(commit, |form| {
                form.when_some(self.commit_hint(), |form, hint| {
                    form.child(self.text(hint, 12., palette.info))
                })
                .when_some(target.filter(|_| can_push), |form, (branch, upstream)| {
                    form.child(
                        self.text(format!("{branch} → {upstream}"), 11., palette.muted)
                            .truncate(),
                    )
                })
                .child(self.text(
                    self.tr(
                        "AI 拟稿会将暂存差异发送给当前或默认模型。",
                        "AI drafting sends the staged diff to the current or default model.",
                    ),
                    11.,
                    palette.muted,
                ))
            })
    }

    fn git_history(&self, commits: &[GitCommit]) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(palette.line)
            .pt_3()
            .child(
                self.text(self.tr("提交历史", "Commit History"), 13.0, palette.text)
                    .font_weight(FontWeight::MEDIUM),
            )
            .when(commits.is_empty(), |history| {
                history.child(
                    self.text(
                        self.tr("当前分支暂无提交", "No commits on this branch"),
                        12.0,
                        palette.muted,
                    )
                    .mt_2(),
                )
            })
            .children(commits.iter().map(|entry| {
                let short = entry.id.get(..8).unwrap_or(&entry.id);
                let date = entry.date.get(..10).unwrap_or(&entry.date);
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .py_2()
                    .border_b_1()
                    .border_color(palette.line)
                    .child(self.text(entry.subject.clone(), 13.0, palette.text))
                    .child(
                        self.text(
                            format!("{short} · {} · {date}", entry.author),
                            11.0,
                            palette.muted,
                        )
                        .truncate(),
                    )
            }))
    }
}
