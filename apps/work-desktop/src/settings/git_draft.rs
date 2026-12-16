use gpui::{Context, Div, Entity, Focusable, Task, div, prelude::*, px};
use gpui_component::input::{Input, InputState};

use super::{Shell, file::valid_commit_instructions};
use crate::{icons::icon, shell::provider_settings::configured_model_options};

#[derive(Default)]
pub(super) struct Controls {
    pub(super) instructions: Option<Entity<InputState>>,
    invalid_instructions: bool,
    models: Option<ModelList>,
}

enum ModelList {
    Loading { _request: Task<()> },
    Ready(Vec<(String, String)>),
    Unavailable,
}

impl Shell {
    pub(super) fn git_instruction_controls(&self, cx: &Context<Self>) -> Div {
        let instructions = &self.preferences.git_panel.commit_instructions;
        let mut row = div().flex().items_center().gap_2().min_w_0();
        if let Some(input) = &self.settings.git_draft.instructions {
            row = row
                .child(div().flex_1().min_w_0().child(Input::new(input)))
                .child(
                    self.navigation_tooltip(
                        self.setting_choice("settings-git-instructions", "", false)
                            .child(icon("check", 16., self.palette.text))
                            .on_click(cx.listener(|shell, _, _, cx| {
                                if let Some(input) = &shell.settings.git_draft.instructions {
                                    let text = input.read(cx).value();
                                    if !valid_commit_instructions(&text) {
                                        shell.settings.git_draft.invalid_instructions = true;
                                        cx.notify();
                                        return;
                                    }
                                    shell.settings.git_draft.instructions = None;
                                    shell.preferences.git_panel.commit_instructions =
                                        if text.trim().is_empty() {
                                            String::new()
                                        } else {
                                            text.to_string()
                                        };
                                    shell.save_device_preferences();
                                    cx.notify();
                                }
                            })),
                        self.tr("保存草稿指令", "Save draft instructions"),
                    ),
                )
                .child(
                    self.navigation_tooltip(
                        self.icon_button("cancel-git-instructions", "x", 28.)
                            .tab_index(0)
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.settings.git_draft.instructions = None;
                                cx.notify();
                            })),
                        self.tr("取消编辑", "Cancel editing"),
                    ),
                );
        } else {
            let summary = instructions
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or(self.tr("默认指令", "Default instructions"));
            row = row
                .child(
                    self.navigation_tooltip(
                        self.setting_choice("settings-git-instructions", "", false)
                            .flex_1()
                            .min_w_0()
                            .justify_between()
                            .child(
                                self.text(summary.to_owned(), 13., self.palette.text)
                                    .truncate(),
                            )
                            .child(icon("pencil", 14., self.palette.muted))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                let value = shell.preferences.git_panel.commit_instructions.clone();
                                let input = cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .multi_line(true)
                                        .rows(3)
                                        .default_value(value)
                                });
                                input.focus_handle(cx).focus(window);
                                shell.settings.git_draft.invalid_instructions = false;
                                shell.settings.git_draft.instructions = Some(input);
                                cx.notify();
                            })),
                        self.tr("编辑草稿指令", "Edit draft instructions"),
                    ),
                )
                .when(!instructions.is_empty(), |row| {
                    row.child(
                        self.navigation_tooltip(
                            self.icon_button("reset-git-instructions", "trash", 28.)
                                .tab_index(0)
                                .on_click(cx.listener(|shell, _, _, cx| {
                                    shell.preferences.git_panel.commit_instructions.clear();
                                    shell.save_device_preferences();
                                    cx.notify();
                                })),
                            self.tr(
                                "清除自定义指令，恢复默认指令",
                                "Clear custom instructions and restore defaults",
                            ),
                        ),
                    )
                });
        }
        div().flex().flex_col().gap_1().child(row).when(
            self.settings.git_draft.instructions.is_some()
                && self.settings.git_draft.invalid_instructions,
            |body| {
                body.child(self.text(
                    self.tr(
                        "草稿指令最多为 8192 个 UTF-8 字节，且不能包含 NUL。",
                        "Instructions must fit in 8192 UTF-8 bytes and contain no NUL characters.",
                    ),
                    12.,
                    self.palette.danger,
                ))
            },
        )
    }

    fn load_git_draft_models(&mut self, cx: &mut Context<Self>) {
        let Some(node) = &self.node else {
            self.settings.git_draft.models = Some(ModelList::Unavailable);
            cx.notify();
            return;
        };
        let origin = self.navigation_node_key();
        let read = node.read_provider_catalog();
        let request = cx.spawn(async move |shell, cx| {
            let result = read.await.ok().and_then(Result::ok);
            let _ = shell.update(cx, |shell, cx| {
                shell.settings.git_draft.models = Some(match result {
                    Some(catalog) if origin == shell.navigation_node_key() => ModelList::Ready(
                        configured_model_options(&catalog)
                            .into_keys()
                            .map(|(provider, id)| (provider.to_owned(), id.to_owned()))
                            .collect(),
                    ),
                    _ => ModelList::Unavailable,
                });
                cx.notify();
            });
        });
        self.settings.git_draft.models = Some(ModelList::Loading { _request: request });
        cx.notify();
    }

    pub(super) fn git_model_controls(&self, cx: &Context<Self>) -> Div {
        let selected = self.preferences.git_panel.commit_model.as_ref();
        let follow = self.tr("跟随会话或默认模型", "Follow session or default");
        let title = selected
            .map(|(provider, id)| format!("{provider} · {id}"))
            .unwrap_or_else(|| follow.to_owned());
        let picker = &self.settings.git_draft.models;
        let trigger = self
            .setting_choice("settings-git-model", "", picker.is_some())
            .min_w_0()
            .max_w_full()
            .gap_2()
            .child(self.text(title.clone(), 13., self.palette.text).truncate())
            .child(icon("chevron-down", 14., self.palette.muted))
            .on_click(cx.listener(|shell, _, _, cx| {
                if shell.settings.git_draft.models.take().is_none() {
                    shell.load_git_draft_models(cx);
                } else {
                    cx.notify();
                }
            }));
        let body = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .min_w_0()
            .child(self.navigation_tooltip(trigger, title));
        let Some(models) = picker else {
            return body;
        };
        let option = |index, label: String, value: Option<(String, String)>| {
            self.navigation_tooltip(
                self.setting_choice(("git-model-option", index), "", selected == value.as_ref())
                    .w_full()
                    .justify_start()
                    .child(self.text(label.clone(), 13., self.palette.text).truncate())
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.preferences.git_panel.commit_model = value.clone();
                        shell.settings.git_draft.models = None;
                        shell.save_device_preferences();
                        cx.notify();
                    })),
                label,
            )
        };
        let mut list = div()
            .id("git-draft-model-options")
            .flex()
            .flex_col()
            .w_full()
            .gap_1()
            .max_h(px(220.))
            .overflow_y_scroll()
            .child(option(0usize, follow.to_owned(), None));
        match models {
            ModelList::Ready(models) if !models.is_empty() => {
                list = list.children(models.iter().enumerate().map(|(index, model)| {
                    option(
                        index + 1,
                        format!("{} · {}", model.0, model.1),
                        Some(model.clone()),
                    )
                }));
            }
            _ => {
                let message = match models {
                    ModelList::Loading { .. } => self.tr("正在读取模型…", "Loading models…"),
                    ModelList::Ready(_) => self.tr(
                        "此节点没有已配置的模型。",
                        "No configured models on this node.",
                    ),
                    ModelList::Unavailable => self.tr(
                        "无法读取此节点的模型。",
                        "Could not load this node’s models.",
                    ),
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(self.text(message, 12., self.palette.muted))
                        .when(matches!(models, ModelList::Unavailable), |row| {
                            row.child(
                                self.navigation_tooltip(
                                    self.icon_button("retry-git-models", "refresh-cw", 28.)
                                        .tab_index(0)
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            shell.load_git_draft_models(cx)
                                        })),
                                    self.tr("重新读取模型", "Reload models"),
                                ),
                            )
                        }),
                );
            }
        }
        body.child(list)
    }
}
