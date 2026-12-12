//! The node's default model and explicit reloading of saved provider settings.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{Context, Div, div, prelude::*, px};
use work_core::api::{ProviderAction, ProviderCatalog, StoredCredential};

use super::{ProviderSearch, Shell};

use super::cards::MODEL_PAGE;

#[derive(Clone, Copy)]
pub(super) enum ReloadStatus {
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

impl Shell {
    pub(super) fn global_default_model_settings(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.provider_settings;
        let palette = self.palette;
        let catalog = panel
            .catalog
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let defaults = catalog.and_then(|catalog| catalog.defaults.as_ref());
        let value = match defaults {
            Some(defaults) => match (&defaults.provider, &defaults.model) {
                (Some(provider), Some(model)) => format!("{provider} · {model}"),
                (_, Some(model)) => model.clone(),
                _ => self.tr("自动", "Auto").to_owned(),
            },
            None if panel.pending.is_some() => self.tr("读取中…", "Loading…").to_owned(),
            None => self.tr("不可用", "Unavailable").to_owned(),
        };
        let open = panel.default_model_open;
        let row = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.text(
                        self.tr("全局默认模型", "Global Default Model"),
                        13.0,
                        palette.muted,
                    ))
                    .child(self.text(value, 14.0, palette.text).truncate()),
            )
            .when(
                defaults.is_some() && panel.writable_catalog().is_some(),
                |row| {
                    row.child(
                        self.setting_choice(
                            "select-global-default-model",
                            if open {
                                self.tr("收起", "Close")
                            } else {
                                self.tr("更改", "Change")
                            },
                            open,
                        )
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                let panel = &mut shell.provider_settings;
                                panel.default_model_open = !open;
                                if !open {
                                    panel.init_search(ProviderSearch::DefaultModel, cx);
                                    if let Some(search) =
                                        panel.search_input(ProviderSearch::DefaultModel)
                                    {
                                        search.focus.focus(window);
                                    }
                                }
                                cx.notify();
                            },
                        )),
                    )
                },
            );
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.provider_focus_region("global-default-model-focus", row, cx))
            .child(self.text(
                self.tr(
                    "用于此节点上的新 RPI 会话。",
                    "Used for new RPI conversations on this node.",
                ),
                12.0,
                palette.muted,
            ))
            .when_some(
                catalog.filter(|_| open && panel.writable_catalog().is_some()),
                |section, catalog| section.child(self.global_default_model_options(catalog, cx)),
            )
    }

    fn global_default_model_options(
        &self,
        catalog: &ProviderCatalog,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let query = self
            .provider_settings
            .search_query(ProviderSearch::DefaultModel);
        let choices = configured_model_options(catalog);
        let matching = choices
            .into_iter()
            .filter(|((provider, model), name)| {
                query.is_empty()
                    || [*provider, *model, *name]
                        .iter()
                        .any(|value| value.to_lowercase().contains(&query))
            })
            .collect::<Vec<_>>();
        let pages = matching.len().div_ceil(MODEL_PAGE);
        let page = self
            .provider_settings
            .default_page
            .min(pages.saturating_sub(1));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .p_2()
            .border_1()
            .border_color(palette.line)
            .rounded(px(8.0))
            .child(self.provider_search(ProviderSearch::DefaultModel, cx))
            .when(matching.is_empty(), |list| {
                let message = if query.is_empty() {
                    self.tr("没有已配置的模型。", "No configured models.")
                } else {
                    self.tr("没有匹配的模型。", "No matching models.")
                };
                list.child(self.text(message, 13.0, palette.muted))
            })
            .child(
                div()
                    .id("global-default-model-options")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(px(252.0))
                    .overflow_y_scroll()
                    .children(
                        matching
                            .into_iter()
                            .skip(page * MODEL_PAGE)
                            .take(MODEL_PAGE)
                            .enumerate()
                            .map(|(index, ((provider, model), name))| {
                                let selected = catalog.defaults.as_ref().is_some_and(|defaults| {
                                    defaults.provider.as_deref() == Some(provider)
                                        && defaults.model.as_deref() == Some(model)
                                });
                                let label = if name == model {
                                    format!("{provider} · {model}")
                                } else {
                                    format!("{provider} · {name} ({model})")
                                };
                                let row = self
                                    .setting_choice(("global-default-model", index), "", selected)
                                    .w_full()
                                    .flex_none()
                                    .justify_start()
                                    .child(
                                        self.text(label.clone(), 13.0, palette.text)
                                            .flex_1()
                                            .min_w_0()
                                            .truncate(),
                                    )
                                    .when(selected, |row| {
                                        row.child(crate::icons::icon("check", 14.0, palette.text))
                                    })
                                    .when(!selected, |row| {
                                        let provider = provider.to_owned();
                                        let model = model.to_owned();
                                        row.on_click(cx.listener(move |shell, _, window, cx| {
                                            let id = provider.clone();
                                            let model = model.clone();
                                            shell.write_provider_settings(
                                                ProviderAction::SetDefaultModel {
                                                    id: id.clone(),
                                                    model: model.clone(),
                                                },
                                                move |catalog| {
                                                    catalog.defaults.as_ref().is_some_and(
                                                        |defaults| {
                                                            defaults.provider.as_ref() == Some(&id)
                                                                && defaults.model.as_ref()
                                                                    == Some(&model)
                                                        },
                                                    )
                                                },
                                                window,
                                                cx,
                                            );
                                        }))
                                    });
                                self.navigation_tooltip(row, label)
                            }),
                    ),
            )
            .when(pages > 1, |list| {
                list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            self.text(format!("{} / {}", page + 1, pages), 12., palette.muted)
                                .mr_auto(),
                        )
                        .when(page > 0, |row| {
                            row.child(
                                self.provider_button("default-prev", self.tr("上一页", "Previous"))
                                    .on_click(cx.listener(move |shell, _, _, cx| {
                                        shell.provider_settings.default_page = page - 1;
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(page + 1 < pages, |row| {
                            row.child(
                                self.provider_button("default-next", self.tr("下一页", "Next"))
                                    .on_click(cx.listener(move |shell, _, _, cx| {
                                        shell.provider_settings.default_page = page + 1;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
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
                button.on_click(cx.listener(|shell, _, _, cx| shell.reload_provider_hosts(cx)))
            }),
            self.tr(
                "让空闲会话在下次使用时读取已保存的服务商配置。",
                "Idle sessions read saved provider settings the next time they are used.",
            ),
        )
    }

    pub(super) fn provider_reload_notice(&self) -> Option<Div> {
        let message = match self.provider_settings.reload_status? {
            ReloadStatus::Pending => self.tr("正在重载空闲会话宿主…", "Reloading idle session hosts…"),
            ReloadStatus::Reloaded => self.tr("空闲会话宿主已释放，下次使用时会重新读取服务商配置。", "Idle session hosts were released and will read saved provider settings the next time they are used."),
            ReloadStatus::NoHosts => self.tr("节点没有可释放的空闲会话宿主。", "The node had no idle session hosts to release."),
            ReloadStatus::Blocked => self.tr("部分会话宿主暂时无法释放。请等待运行结束和队列清空后重试。", "Some hosts could not be released. Wait for runs to finish and queues to empty before retrying."),
            ReloadStatus::Unconfirmed => self.tr("未能确认节点会话宿主的重载结果。", "Could not confirm the session host reload."),
        };
        Some(self.text(message, 13.0, self.palette.muted))
    }

    fn reload_provider_hosts(&mut self, cx: &mut Context<Self>) {
        if self.provider_settings.pending.is_some() || self.provider_settings.editing() {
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
