//! The node's default model and explicit reloading of saved provider settings.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{Context, Div, div, prelude::*, px};
use work_core::api::{ProviderAction, ProviderCatalog, ProviderModel, StoredCredential};

use super::{ProviderSearch, Shell};

use super::cards::{MODEL_PAGE, ModelList};

#[derive(Clone, Copy)]
pub(super) enum ReloadStatus {
    Confirm,
    Pending,
    Reloaded,
    NoHosts,
    Blocked,
    Unconfirmed,
}

pub(in crate::shell) fn configured_model_options(
    catalog: &ProviderCatalog,
) -> BTreeMap<(&str, &str), &str> {
    let mut models = BTreeMap::new();
    let mut use_runtime_models = BTreeSet::new();
    for provider in &catalog.providers {
        let saved_models = provider
            .definition
            .as_ref()
            .map_or(&[][..], |definition| definition.models.as_slice());
        if saved_models.is_empty()
            && (provider.configured
                || matches!(
                    provider.stored_credential,
                    StoredCredential::ApiKey | StoredCredential::OAuth
                ))
        {
            use_runtime_models.insert(provider.id.as_str());
        }
        for model in saved_models {
            let label = if model.name.trim().is_empty() {
                &model.id
            } else {
                &model.name
            };
            models.insert((provider.id.as_str(), model.id.as_str()), label.as_str());
        }
    }
    models.extend(
        catalog
            .available_models
            .iter()
            .filter(|model| use_runtime_models.contains(model.provider.as_str()))
            .map(|model| {
                let id = model.id.as_str();
                ((model.provider.as_str(), id), id)
            }),
    );
    models
}

#[derive(Default)]
pub(super) struct DefaultDraft {
    provider: String,
    model: Option<String>,
    thinking: Option<String>,
    choosing_provider: bool,
}

impl DefaultDraft {
    fn from_catalog(catalog: &ProviderCatalog) -> Self {
        let choices = configured_model_options(catalog);
        let saved = catalog.defaults.as_ref();
        let chosen = saved
            .and_then(|d| d.provider.as_deref().zip(d.model.as_deref()))
            .filter(|key| choices.contains_key(key));
        let provider = chosen
            .map(|v| v.0)
            .or_else(|| choices.keys().next().map(|v| v.0))
            .unwrap_or_default();
        Self {
            provider: provider.into(),
            model: chosen.map(|v| v.1.to_owned()),
            ..Self::default()
        }
    }

    fn select_provider(&mut self, provider: String) {
        if provider != self.provider {
            self.provider = provider;
            self.model = None;
            self.thinking = None;
        }
        self.choosing_provider = false;
    }

    fn select_model(&mut self, model: String) {
        if self.model.as_ref() != Some(&model) {
            self.model = Some(model);
            self.thinking = None;
        }
    }

    fn changed(&self, catalog: &ProviderCatalog) -> bool {
        let Some(saved) = &catalog.defaults else {
            return false;
        };
        let Some(model) = &self.model else {
            return false;
        };
        saved.provider.as_ref() != Some(&self.provider)
            || saved.model.as_ref() != Some(model)
            || self.thinking.as_ref().is_some_and(|level| {
                saved.can_set_thinking && saved.thinking_level.as_ref() != Some(level)
            })
    }
}

impl Shell {
    pub(super) fn model_thinking_levels(
        &self,
        model: Option<&ProviderModel>,
        current: bool,
    ) -> Vec<String> {
        if model.is_some_and(|m| m.reasoning == Some(false)) {
            return vec![];
        }
        if let Some(values) = model.and_then(|m| m.supported_thinking_levels.as_ref()) {
            return values.clone();
        }
        if current {
            let levels = self.settings_thinking_levels();
            if !levels.is_empty() {
                return levels;
            }
        }
        if model.is_some_and(|m| m.reasoning == Some(true)) {
            return ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
                .map(str::to_owned)
                .to_vec();
        }
        vec![]
    }

    pub(super) fn thinking_choices(
        &self,
        levels: &[String],
        selected: Option<&str>,
        change: impl Fn(&mut super::Panel, String) + Clone + 'static,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette;
        div()
            .flex()
            .gap_1()
            .flex_wrap()
            .bg(p.subtle)
            .rounded(px(8.))
            .p_1()
            .children(levels.iter().enumerate().map(|(index, item)| {
                let key = item.clone();
                let change = change.clone();
                self.button(("provider-thinking", index), self.thinking_label(item))
                    .tab_index(0)
                    .h(px(28.))
                    .focus(|b| b.border_1().border_color(p.strong_line))
                    .when(selected == Some(item.as_str()), |b| b.bg(p.bg).shadow_sm())
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        change(&mut shell.provider_settings, key.clone());
                        cx.notify();
                    }))
            }))
    }

    pub(super) fn global_default_model_settings(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.provider_settings;
        let p = self.palette;
        let catalog = panel.catalog.as_ref().and_then(|c| c.as_ref().ok());
        let defaults = catalog.and_then(|c| c.defaults.as_ref());
        if let (Some(catalog), Some(draft)) = (catalog, &panel.default_draft) {
            return self.global_default_model_options(catalog, draft, cx);
        }
        let mut label = match defaults {
            Some(d) => match (&d.provider, &d.model) {
                (Some(provider), Some(model)) => format!("{provider} · {model}"),
                (_, Some(model)) => model.clone(),
                _ => self.tr("自动", "Auto").to_owned(),
            },
            None if panel.pending.is_some() => self.tr("读取中…", "Loading…").into(),
            None => self.tr("不可用", "Unavailable").into(),
        };
        if let Some(level) = defaults.and_then(|d| d.thinking_level.as_deref()) {
            label.push_str(" · ");
            label.push_str(self.thinking_label(level));
        }
        let description = self.tr(
            "新会话使用全局默认值，已有会话优先使用自己的设置。",
            "New sessions use these defaults. Existing sessions keep their own selections.",
        );
        let row = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.text(
                        self.tr("全局默认模型", "Global Default Model"),
                        13.,
                        p.muted,
                    ))
                    .child(self.text(label, 15., p.text).truncate())
                    .child(self.text(description, 12., p.muted)),
            )
            .when(
                defaults.is_some() && panel.writable_catalog().is_some(),
                |row| {
                    row.child(
                        self.setting_choice(
                            "select-global-default-model",
                            self.tr("更改", "Change"),
                            false,
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            let panel = &mut shell.provider_settings;
                            let Some(catalog) = panel.writable_catalog() else {
                                return;
                            };
                            panel.default_draft = Some(DefaultDraft::from_catalog(catalog));
                            panel.default_page = 0;
                            panel.init_search(ProviderSearch::DefaultModel, cx);
                            if let Some(input) =
                                panel.search_input_mut(ProviderSearch::DefaultModel)
                            {
                                input.clear();
                                input.focus.focus(window);
                            }
                            shell
                                .settings
                                .content_scroll
                                .set_offset(gpui::point(px(0.), px(0.)));
                            cx.notify();
                        })),
                    )
                },
            );
        self.provider_focus_region("global-default-model-focus", row, cx)
    }

    fn save_default_selection(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let panel = &self.provider_settings;
        let (Some(draft), Some(catalog)) = (&panel.default_draft, panel.writable_catalog()) else {
            return;
        };
        let Some(model) = draft.model.clone() else {
            return;
        };
        let id = draft.provider.clone();
        if !draft.changed(catalog)
            || !configured_model_options(catalog).contains_key(&(id.as_str(), model.as_str()))
        {
            return;
        }
        let thinking = draft.thinking.clone().filter(|_| {
            catalog
                .defaults
                .as_ref()
                .is_some_and(|d| d.can_set_thinking)
        });
        self.write_provider_settings(
            ProviderAction::SetDefaultModel {
                id: id.clone(),
                model: model.clone(),
                thinking_level: thinking.clone(),
            },
            move |catalog| {
                catalog.defaults.as_ref().is_some_and(|d| {
                    d.provider.as_ref() == Some(&id)
                        && d.model.as_ref() == Some(&model)
                        && thinking
                            .as_ref()
                            .is_none_or(|level| d.thinking_level.as_ref() == Some(level))
                })
            },
            window,
            cx,
        );
    }

    fn global_default_model_options(
        &self,
        catalog: &ProviderCatalog,
        draft: &DefaultDraft,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let panel = &self.provider_settings;
        let query = panel.search_query(ProviderSearch::DefaultModel);
        let all = configured_model_options(catalog);
        if all.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .items_start()
                .child(self.text(
                    self.tr(
                        "暂无可选模型，请先添加供应商或刷新列表。",
                        "No models available. Add a provider or refresh the list.",
                    ),
                    13.,
                    p.muted,
                ))
                .child(
                    self.provider_button("no-default-options", self.tr("返回", "Back"))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.provider_settings.leave();
                            shell.focus_settings_title(window);
                            cx.notify();
                        })),
                );
        }
        let mut counts = BTreeMap::new();
        for (provider, _) in all.keys() {
            *counts.entry(*provider).or_insert(0usize) += 1
        }
        let choices = all
            .iter()
            .filter(|((provider, id), name)| {
                *provider == draft.provider
                    && (query.is_empty()
                        || id.to_lowercase().contains(&query)
                        || name.to_lowercase().contains(&query))
            })
            .collect::<Vec<_>>();
        let total = choices.len();
        let pages = total.div_ceil(MODEL_PAGE);
        let page = panel.default_page.min(pages.saturating_sub(1));
        let selected = draft
            .model
            .as_deref()
            .filter(|model| all.contains_key(&(draft.provider.as_str(), *model)));
        let saved = catalog.defaults.as_ref();
        let allow_level = saved.is_some_and(|d| d.can_set_thinking);
        let active = self
            .composer
            .config
            .displayed_observation()
            .map(|o| &o.runtime)
            .filter(|r| self.session.is_some() && r.provider.as_ref() == Some(&draft.provider));
        let entry = panel.provider_entry(&draft.provider);
        let name = super::quick_setup::entry_name(&draft.provider, entry);
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(
                self.text(
                    self.tr("更改全局默认模型", "Change Global Default Model"),
                    17.,
                    p.text,
                )
                .font_weight(gpui::FontWeight::SEMIBOLD),
            )
            .child(self.text(
                self.tr(
                    "仅用于此节点的新会话。保存不会切换正在使用的模型。",
                    "For new sessions on this node. Saving keeps the current session unchanged.",
                ),
                13.,
                p.muted,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_wrap()
                    .child(
                        self.setting_choice("default-provider-choice", "", false)
                            .gap_2()
                            .child(self.provider_logo(&draft.provider))
                            .child(
                                self.text(
                                    format!(
                                        "{name} ({})",
                                        counts.get(draft.provider.as_str()).copied().unwrap_or(0)
                                    ),
                                    13.,
                                    p.text,
                                )
                                .max_w(px(185.))
                                .truncate(),
                            )
                            .child(crate::icons::icon(
                                if draft.choosing_provider {
                                    "chevron-up"
                                } else {
                                    "chevron-down"
                                },
                                13.,
                                p.muted,
                            ))
                            .on_click(cx.listener(|shell, _, _, cx| {
                                if let Some(d) = &mut shell.provider_settings.default_draft {
                                    d.choosing_provider = !d.choosing_provider
                                }
                                cx.notify()
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(175.))
                            .child(self.provider_search(ProviderSearch::DefaultModel, cx)),
                    ),
            );
        if draft.choosing_provider {
            body = body.child(
                div()
                    .id("default-provider-options")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(p.line)
                    .rounded(px(9.))
                    .p_1()
                    .children(
                        counts
                            .into_iter()
                            .enumerate()
                            .map(|(i, (provider, count))| {
                                let id = provider.to_owned();
                                let name = super::quick_setup::entry_name(
                                    provider,
                                    panel.provider_entry(provider),
                                );
                                self.setting_choice(
                                    ("default-provider", i),
                                    "",
                                    provider == draft.provider,
                                )
                                .w_full()
                                .gap_2()
                                .justify_start()
                                .child(self.provider_logo(provider))
                                .child(
                                    self.text(name.to_owned(), 13., p.text)
                                        .flex_1()
                                        .min_w_0()
                                        .truncate(),
                                )
                                .child(self.text(count.to_string(), 12., p.muted))
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        let panel = &mut shell.provider_settings;
                                        if let Some(d) = &mut panel.default_draft {
                                            d.select_provider(id.clone())
                                        }
                                        panel.default_page = 0;
                                        if let Some(input) =
                                            panel.search_input_mut(ProviderSearch::DefaultModel)
                                        {
                                            input.clear();
                                            input.focus.focus(window)
                                        }
                                        cx.notify();
                                    },
                                ))
                            }),
                    ),
            );
        }
        let rows = div()
            .border_1()
            .border_color(p.line)
            .rounded(px(10.))
            .px_3()
            .when(total == 0, |rows| {
                rows.child(
                    self.text(
                        self.tr("没有匹配的模型。", "No matching models."),
                        13.,
                        p.muted,
                    )
                    .py_3(),
                )
            })
            .children(
                choices
                    .into_iter()
                    .skip(page * MODEL_PAGE)
                    .take(MODEL_PAGE)
                    .enumerate()
                    .map(|(i, ((_, id), name))| {
                        let selected = selected == Some(*id);
                        let in_session = active.is_some_and(|r| r.model_id.as_deref() == Some(*id));
                        let model = (*id).to_string();
                        self.button(("global-default-model", i), "")
                            .w_full()
                            .h_auto()
                            .min_h(px(46.))
                            .gap_3()
                            .py_2()
                            .tab_index(0)
                            .when(i > 0, |r| r.border_t_1().border_color(p.line))
                            .focus(|r| r.bg(p.subtle))
                            .child(
                                div()
                                    .size(px(15.))
                                    .rounded_full()
                                    .border_color(if selected { p.text } else { p.strong_line })
                                    .when(selected, |b| b.border(px(5.)))
                                    .when(!selected, |b| b.border_1()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.text((*name).to_owned(), 13., p.text).truncate())
                                    .when(id != name, |col| {
                                        col.child(self.text(model.clone(), 12., p.muted).truncate())
                                    }),
                            )
                            .when(in_session, |r| {
                                r.child(self.text(self.tr("使用中", "In use"), 12., p.success))
                            })
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                if let Some(d) = &mut shell.provider_settings.default_draft {
                                    d.select_model(model.clone());
                                    d.choosing_provider = false;
                                }
                                cx.notify()
                            }))
                    }),
            );
        body = body.child(rows).when(pages > 1, |body| {
            body.child(self.provider_page_controls(ModelList::Default, total, page, cx))
        });
        let mut incompatible_level = false;
        if let Some(id) = selected {
            body = body.child(self.text(
                format!("{} · {name} · {id}", self.tr("已选", "Selected")),
                12.,
                p.muted,
            ));
            let model = entry
                .and_then(|e| e.definition.as_ref())
                .and_then(|d| d.models.iter().find(|m| m.id == id));
            let current = active.is_some_and(|r| r.model_id.as_deref() == Some(id));
            let levels = if allow_level {
                self.model_thinking_levels(model, current)
            } else {
                vec![]
            };
            let selected_level = draft
                .thinking
                .as_deref()
                .or_else(|| saved.and_then(|d| d.thinking_level.as_deref()));
            let choices = self.thinking_choices(
                &levels,
                selected_level,
                |panel, key| {
                    if let Some(d) = &mut panel.default_draft {
                        d.thinking = Some(key);
                    }
                },
                cx,
            );
            if !levels.is_empty() {
                incompatible_level =
                    selected_level.is_some_and(|level| !levels.iter().any(|value| value == level));
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap_2()
                        .child(self.text(
                            self.tr("默认思考等级", "Default Thinking Level"),
                            13.,
                            p.text,
                        ))
                        .child(choices),
                );
            }
        }
        if incompatible_level {
            body = body.child(self.text(
                self.tr(
                    "请为所选模型选择支持的思考等级。",
                    "Choose a supported thinking level for this model.",
                ),
                12.,
                p.muted,
            ));
        }
        let enabled = !incompatible_level
            && selected.is_some()
            && draft.changed(catalog)
            && panel.writable_catalog().is_some();
        body.child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .pt_3()
                .border_t_1()
                .border_color(p.line)
                .child(
                    self.provider_button("cancel-default-model", self.tr("取消", "Cancel"))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.provider_settings.leave();
                            shell.focus_settings_title(window);
                            cx.notify()
                        })),
                )
                .child(
                    self.dialog_button(
                        "save-default-model",
                        self.tr("保存更改", "Save Changes"),
                        enabled,
                        true,
                    )
                    .when(enabled, |b| {
                        b.tab_index(0).on_click(cx.listener(|shell, _, window, cx| {
                            shell.save_default_selection(window, cx)
                        }))
                    }),
                ),
        )
    }

    pub(super) fn provider_reload_button(&self, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let enabled = self.provider_settings.writable_catalog().is_some()
            && !self.provider_settings.editing();
        self.navigation_tooltip(
            self.setting_choice(
                "reload-node-providers",
                self.tr("重载空闲宿主", "Reload Idle Hosts"),
                false,
            )
            .when(!enabled, |button| button.opacity(0.55).tab_stop(false))
            .when(enabled, |button| {
                button.on_click(cx.listener(|shell, _, _, cx| {
                    shell.provider_settings.reload_status = Some(ReloadStatus::Confirm);
                    cx.notify();
                }))
            }),
            self.tr(
                "让空闲会话在下次使用时读取已保存的服务商配置。",
                "Idle sessions read saved provider settings the next time they are used.",
            ),
        )
    }

    pub(super) fn provider_reload_notice(&self, cx: &Context<Self>) -> Option<Div> {
        let message = match self.provider_settings.reload_status? {
            ReloadStatus::Confirm => {
                return Some(div().flex().items_center().flex_wrap().gap_2().p_3().rounded(px(8.)).bg(self.palette.subtle)
                    .child(self.text(self.tr(
                        "空闲会话下次使用时将重新加载配置，正在运行的会话保持不变。",
                        "Idle sessions will read the saved settings on next use. Running sessions are unaffected.",
                    ),13.,self.palette.text).flex_1().min_w(px(180.)))
                    .child(self.provider_button("cancel-provider-reload", self.tr("取消", "Cancel"))
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.provider_settings.reload_status = None;
                            cx.notify();
                        })))
                    .child(self.provider_button("confirm-provider-reload", self.tr("确认重载", "Confirm Reload"))
                        .on_click(cx.listener(|shell, _, _, cx| shell.reload_provider_hosts(cx)))));
            }
            ReloadStatus::Pending => self.tr("正在重载空闲会话宿主…", "Reloading idle session hosts…"),
            ReloadStatus::Reloaded => self.tr("空闲会话宿主已释放，下次使用时会重新读取服务商配置。", "Idle session hosts were released and will read saved provider settings the next time they are used."),
            ReloadStatus::NoHosts => self.tr("节点没有可释放的空闲会话宿主。", "The node had no idle session hosts to release."),
            ReloadStatus::Blocked => self.tr("部分会话宿主暂时无法释放。请等待运行结束和队列清空后重试。", "Some hosts could not be released. Wait for runs to finish and queues to empty before retrying."),
            ReloadStatus::Unconfirmed => self.tr("未能确认节点会话宿主的重载结果。", "Could not confirm the session host reload."),
        };
        Some(self.text(message, 13.0, self.palette.muted))
    }

    fn reload_provider_hosts(&mut self, cx: &mut Context<Self>) {
        if self.provider_settings.writable_catalog().is_none() || self.provider_settings.editing() {
            return;
        }
        let Some(node) = &self.node else { return };
        let work = node.release_idle_session_hosts();
        let panel = &mut self.provider_settings;
        panel.reload_status = Some(ReloadStatus::Pending);
        panel.pending = Some(cx.spawn(async move |this, cx| {
            let result = work.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |shell, cx| {
                let status = match &result {
                    Some(report) if !report.blocked.is_empty() => ReloadStatus::Blocked,
                    Some(report) if !report.released.is_empty() => ReloadStatus::Reloaded,
                    Some(_) => ReloadStatus::NoHosts,
                    None => ReloadStatus::Unconfirmed,
                };
                shell.provider_settings.pending = None;
                shell.provider_settings.reload_status = Some(status);
                if result.is_some_and(|report| {
                    shell.session.is_some_and(|index| {
                        report.released.contains(&shell.snapshot.sessions[index].id)
                    })
                }) {
                    shell.rebind_session(cx);
                } else {
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use work_core::api::{
        ProviderApi, ProviderDefinition, ProviderEntry, ProviderModel, ProviderModelRef,
    };

    #[test]
    fn changing_the_provider_or_model_clears_incompatible_pending_selections() {
        let mut draft = DefaultDraft {
            provider: "one".into(),
            model: Some("first".into()),
            thinking: Some("high".into()),
            choosing_provider: true,
        };
        draft.select_provider("one".into());
        assert!(!draft.choosing_provider);
        assert_eq!(draft.thinking.as_deref(), Some("high"));
        draft.select_model("next".into());
        assert!(draft.thinking.is_none());
        draft.thinking = Some("low".into());
        draft.select_provider("two".into());
        assert!(draft.model.is_none() && draft.thinking.is_none());
    }

    #[test]
    fn default_options_only_show_configured_models() {
        let entry = |id: &str, configured, stored_credential| ProviderEntry {
            id: id.into(),
            definition: None,
            configured,
            config_key_present: false,
            stored_credential,
            diagnostic: None,
        };
        let mut local = entry("local", true, StoredCredential::None);
        local.definition = Some(ProviderDefinition {
            id: local.id.clone(),
            name: "Local server".into(),
            api: ProviderApi::OpenaiCompletions,
            base_url: "http://localhost:11434/v1".into(),
            models: vec![ProviderModel {
                id: "saved-model".into(),
                name: "Saved Model".into(),
                reasoning: Some(false),
                input: None,
                supported_thinking_levels: None,
                context_window: None,
                max_tokens: None,
            }],
        });
        let catalog = ProviderCatalog {
            model_capabilities: true,
            revision: "test".into(),
            providers: vec![
                local,
                entry("deepseek", false, StoredCredential::ApiKey),
                entry("openai-codex", false, StoredCredential::OAuth),
                entry("proxy", true, StoredCredential::None),
            ],
            defaults: None,
            available_models: [
                ("anthropic", "unconfigured"),
                ("local", "saved-model"),
                ("local", "unsaved-model"),
                ("deepseek", "chat"),
                ("openai-codex", "codex"),
                ("proxy", "proxy-model"),
            ]
            .into_iter()
            .map(|(provider, id)| ProviderModelRef {
                provider: provider.into(),
                id: id.into(),
            })
            .collect(),
        };

        assert_eq!(
            configured_model_options(&catalog),
            BTreeMap::from([
                (("deepseek", "chat"), "chat"),
                (("local", "saved-model"), "Saved Model"),
                (("openai-codex", "codex"), "codex"),
                (("proxy", "proxy-model"), "proxy-model"),
            ]),
        );
    }
}
