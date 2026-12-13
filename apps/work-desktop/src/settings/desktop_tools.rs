use gpui::{
    Context, Corner, Div, FontWeight, PromptButton, PromptLevel, Window, div, prelude::*, px,
};
use gpui_component::{
    button::Button,
    menu::{DropdownMenu, PopupMenuItem},
};

use super::{SettingsRow, Shell};
use crate::{icons::icon, shell::desktop_tools::Action};

struct Batch {
    ids: Vec<&'static str>,
    confirm: bool,
}

fn desktop_batch(
    selected: &std::collections::BTreeSet<&'static str>,
    disabled: &std::collections::BTreeSet<String>,
    enable: bool,
    selected_only: bool,
) -> Option<Batch> {
    // A delayed menu action must never override a new selection.
    if selected_only == selected.is_empty() {
        return None;
    }
    let mut ids: Vec<_> = Action::ALL
        .iter()
        .map(|action| action.id())
        .filter(|id| !selected_only || selected.contains(id))
        .collect();
    let confirm = !enable && ids.len() == Action::ALL.len();
    ids.retain(|id| disabled.contains(*id) == enable);
    (!ids.is_empty()).then_some(Batch { ids, confirm })
}

impl Shell {
    fn set_desktop_actions_enabled(
        &mut self,
        actions: impl IntoIterator<Item = &'static str>,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let disabled = &mut self.preferences.disabled_desktop_actions;
        let previous = disabled.clone();
        for id in actions {
            if enabled {
                disabled.remove(id);
            } else {
                disabled.insert(id.to_owned());
            }
        }
        if *disabled != previous {
            self.save_device_preferences();
            if self.device_preferences_save_failed() {
                self.preferences.disabled_desktop_actions = previous;
            }
        }
        cx.notify();
    }

    fn tool_check(&self, checked: bool) -> Div {
        let palette = self.palette;
        div()
            .size(px(15.0))
            .flex_none()
            .rounded(px(3.0))
            .border_1()
            .border_color(if checked {
                palette.text
            } else {
                palette.strong_line
            })
            .flex()
            .items_center()
            .justify_center()
            .when(checked, |v| {
                v.bg(palette.text).child(icon("check", 12.0, palette.bg))
            })
    }

    pub(super) fn desktop_tool_rows(&self, width: f32, cx: &Context<Self>) -> Vec<SettingsRow> {
        let palette = self.palette;
        let narrow = width < 560.0;
        Action::ALL
            .iter()
            .copied()
            .map(|action| {
                let id = action.id();
                let (zh, en) = action.description();
                let enabled = !self.preferences.disabled_desktop_actions.contains(id);
                let selected = self.settings.selected_desktop_actions.contains(id);
                let check = self
                    .button((gpui::ElementId::from("select-desktop-action"), id), "")
                    .px_0()
                    .w(px(30.0))
                    .tab_index(0)
                    .focus(|button| button.bg(palette.hover))
                    .child(self.tool_check(selected))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        let selection = &mut shell.settings.selected_desktop_actions;
                        if !selection.remove(id) {
                            selection.insert(id);
                        }
                        cx.notify();
                    }));
                let description = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_2()
                    .when(narrow, |cell| cell.flex_col().gap_1())
                    .when(!narrow, |cell| cell.items_center())
                    .child(
                        self.text(id, 13.0, palette.text)
                            .font_weight(FontWeight::MEDIUM)
                            .when(!narrow, |name| name.w(px(166.0)).flex_none()),
                    )
                    .child(self.text(self.tr(zh, en), 12.0, palette.muted).min_w_0());
                let row =
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .border_t_1()
                        .border_color(palette.line)
                        .py_2()
                        .child(self.navigation_tooltip(
                            check,
                            format!("{} {id}", self.tr("选择", "Select")),
                        ))
                        .child(description)
                        .child(self.setting_switch(id, enabled).on_click(cx.listener(
                            move |shell, _, _, cx| {
                                shell.set_desktop_actions_enabled([id], !enabled, cx);
                            },
                        )));
                SettingsRow(None, row.into_any_element())
            })
            .collect()
    }

    pub(super) fn desktop_tool_bulk_controls(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let selected = self.settings.selected_desktop_actions.len();
        let total = Action::ALL.len();
        let enabled = Action::ALL
            .iter()
            .filter(|action| {
                !self
                    .preferences
                    .disabled_desktop_actions
                    .contains(action.id())
            })
            .count();
        let bar = div().flex().flex_wrap().items_center().gap_2();
        if selected != 0 {
            let action = |enable: bool| {
                let (id, label) = if enable {
                    (
                        "desktop-actions-enable-selected",
                        self.tr("启用所选", "Enable selected"),
                    )
                } else {
                    (
                        "desktop-actions-disable-selected",
                        self.tr("停用所选", "Disable selected"),
                    )
                };
                self.setting_choice(id, &format!("{label} ({selected})"), false)
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.apply_desktop_batch(enable, true, window, cx)
                    }))
            };
            return bar
                .child(
                    self.setting_choice(
                        "desktop-actions-clear",
                        self.tr("取消选择", "Clear selection"),
                        false,
                    )
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.settings.selected_desktop_actions.clear();
                        cx.notify();
                    })),
                )
                .child(div().flex_1())
                .child(action(true))
                .child(action(false));
        }

        let shell = cx.weak_entity();
        let options = [
            (true, self.tr("全部启用", "Enable all"), enabled == total),
            (false, self.tr("全部停用", "Disable all"), enabled == 0),
        ];
        bar.child(
            self.setting_choice(
                "desktop-actions-select-all",
                self.tr("全选", "Select all"),
                false,
            )
            .on_click(cx.listener(|shell, _, _, cx| {
                shell
                    .settings
                    .selected_desktop_actions
                    .extend(Action::ALL.iter().map(|action| action.id()));
                cx.notify();
            })),
        )
        .child(
            self.text(
                format!("{} {enabled}/{total}", self.tr("已启用", "Enabled")),
                12.,
                palette.muted,
            )
            .flex_1(),
        )
        .child(
            Button::new("desktop-actions-more")
                .label(self.tr("更多", "More"))
                .h(self.settings_choice_height())
                .dropdown_menu_with_anchor(Corner::BottomRight, move |menu, _, _| {
                    options
                        .into_iter()
                        .fold(menu, |menu, (enable, label, disabled)| {
                            let shell = shell.clone();
                            menu.item(PopupMenuItem::new(label).disabled(disabled).on_click(
                                move |_, window, cx| {
                                    let _ = shell.update(cx, |shell, cx| {
                                        shell.apply_desktop_batch(enable, false, window, cx)
                                    });
                                },
                            ))
                        })
                }),
        )
    }

    fn apply_desktop_batch(
        &mut self,
        enable: bool,
        selected_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Batch { ids, confirm }) = desktop_batch(
            &self.settings.selected_desktop_actions,
            &self.preferences.disabled_desktop_actions,
            enable,
            selected_only,
        ) else {
            return;
        };
        if confirm {
            let count = ids.len();
            let answer = window.prompt(
                PromptLevel::Warning,
                self.tr("停用全部桌面工具？", "Disable all desktop tools?"),
                Some(&format!(
                    "{} {count}",
                    self.tr("将停用的工具数量", "Tools to disable")
                )),
                &[
                    PromptButton::ok(self.tr("全部停用", "Disable all")),
                    PromptButton::cancel(self.tr("取消", "Cancel")),
                ],
                cx,
            );
            cx.spawn(async move |this, cx| {
                if answer.await == Ok(0) {
                    let _ = this.update(cx, |shell, cx| {
                        shell.set_desktop_actions_enabled(ids, false, cx)
                    });
                }
            })
            .detach();
        } else {
            self.set_desktop_actions_enabled(ids, enable, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn selection_limits_batch_and_rejects_stale_menu_commands() {
        let selected: BTreeSet<_> = Action::ALL.iter().take(2).map(|a| a.id()).collect();
        let disabled = BTreeSet::new();
        let batch = desktop_batch(&selected, &disabled, false, true).unwrap();
        assert!(!batch.confirm);
        assert_eq!(batch.ids.into_iter().collect::<BTreeSet<_>>(), selected);
        assert!(desktop_batch(&selected, &disabled, false, false).is_none());
        assert!(desktop_batch(&BTreeSet::new(), &disabled, false, true).is_none());
    }

    #[test]
    fn disable_all_confirms_only_changes_even_when_selected_manually() {
        let all: BTreeSet<_> = Action::ALL.iter().map(|a| a.id()).collect();
        let disabled = BTreeSet::from([Action::ALL[0].id().to_owned()]);
        for selected in [&all, &BTreeSet::new()] {
            let batch = desktop_batch(selected, &disabled, false, !selected.is_empty()).unwrap();
            assert!(batch.confirm);
            assert_eq!(batch.ids.len(), all.len() - 1);
            assert!(!batch.ids.contains(&Action::ALL[0].id()));
        }
        let enable = desktop_batch(&all, &disabled, true, true).unwrap();
        assert!(!enable.confirm);
        assert_eq!(enable.ids, vec![Action::ALL[0].id()]);
    }
}
