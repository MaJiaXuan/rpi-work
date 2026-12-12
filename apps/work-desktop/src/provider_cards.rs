//! Provider cards and a model search independent of settings navigation search.

use gpui::{
    ClipboardItem, Context, Div, ElementId, FontWeight, SharedString, Window, div, point,
    prelude::*, px,
};
use work_core::api::{
    CredentialLocation, ProviderApi, ProviderEntry, ProviderModel, StoredCredential,
};

use super::{CredentialChange, Panel, Shell, quick_setup};
use crate::shell::editor::SearchInput;

pub(super) const MODEL_PAGE: usize = 5;

#[derive(Clone, Debug)]
pub(super) enum ModelList {
    Provider(String),
    Default,
    Discovery,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ModelFilter {
    #[default]
    All,
    Recent,
    Favorites,
}

fn page_index(requested: usize, total: usize) -> usize {
    requested.min(total.saturating_sub(1) / MODEL_PAGE)
}

fn matches_provider(provider: &ProviderEntry, query: &str) -> bool {
    query.is_empty()
        || provider.id.to_lowercase().contains(query)
        || provider
            .definition
            .as_ref()
            .and_then(|d| reqwest::Url::parse(&d.base_url).ok())
            .is_some_and(|url| {
                url.host_str()
                    .is_some_and(|host| host.to_lowercase().contains(query))
            })
        || quick_setup::entry_name(&provider.id, Some(provider))
            .to_lowercase()
            .contains(query)
}

impl Shell {
    pub(in crate::shell) fn record_recent_model(&mut self, provider: &str, id: &str) {
        let key = (
            self.navigation_node_key(),
            provider.to_owned(),
            id.to_owned(),
        );
        let recent = &mut self.preferences.recent_models;
        if recent.first() == Some(&key) {
            return;
        }
        recent.retain(|item| item != &key);
        recent.insert(0, key);
        recent.truncate(50);
        self.save_device_preferences();
    }

    pub(super) fn favorite_button(
        &self,
        provider: &str,
        id: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let key = (
            self.navigation_node_key(),
            provider.to_owned(),
            id.to_owned(),
        );
        let favorite = self.preferences.favorite_models.contains(&key);
        self.navigation_tooltip(
            self.button(
                SharedString::from(format!("favorite-model-{provider}-{index}")),
                "",
            )
            .size(px(30.))
            .px_0()
            .tab_index(0)
            .focus(|b| b.bg(self.palette.hover))
            .child(self.text(
                if favorite { "★" } else { "☆" },
                18.,
                if favorite {
                    self.palette.info
                } else {
                    self.palette.muted
                },
            ))
            .on_click(cx.listener(move |shell, _, _, cx| {
                let items = &mut shell.preferences.favorite_models;
                if !items.remove(&key) {
                    items.insert(key.clone());
                }
                shell.save_device_preferences();
                cx.notify();
            })),
            if favorite {
                self.tr("取消收藏", "Remove favorite")
            } else {
                self.tr("收藏模型", "Favorite model")
            },
        )
    }

    pub(super) fn model_filter_bar(
        &self,
        provider: &str,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let active = self
            .provider_settings
            .model_filters
            .get(provider)
            .copied()
            .unwrap_or_default();
        let all = format!("{} {total}", self.tr("全部", "All"));
        div().flex().flex_wrap().gap_1().items_center().children(
            [
                (ModelFilter::All, all.as_str()),
                (ModelFilter::Recent, self.tr("最近使用", "Recent")),
                (ModelFilter::Favorites, self.tr("收藏", "Favorites")),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (filter, title))| {
                let key = provider.to_owned();
                self.setting_choice(
                    SharedString::from(format!("model-filter-{key}-{index}")),
                    title,
                    active == filter,
                )
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell
                        .provider_settings
                        .model_filters
                        .insert(key.clone(), filter);
                    shell.provider_settings.model_pages.remove(&key);
                    cx.notify();
                }))
            }),
        )
    }

    pub(super) fn filtered_models<'a>(
        &self,
        provider: &str,
        models: &'a [ProviderModel],
        query: &str,
    ) -> Vec<(usize, &'a ProviderModel)> {
        let node = self.navigation_node_key();
        let filter = self
            .provider_settings
            .model_filters
            .get(provider)
            .copied()
            .unwrap_or_default();
        let recent = |id: &str| {
            self.preferences
                .recent_models
                .iter()
                .position(|(n, p, m)| n == &node && p == provider && m == id)
        };
        let mut result: Vec<_> = models
            .iter()
            .enumerate()
            .filter(|(_, model)| {
                matches_model(model, query)
                    && match filter {
                        ModelFilter::All => true,
                        ModelFilter::Recent => recent(&model.id).is_some(),
                        ModelFilter::Favorites => self.preferences.favorite_models.contains(&(
                            node.clone(),
                            provider.to_owned(),
                            model.id.clone(),
                        )),
                    }
            })
            .collect();
        if filter == ModelFilter::Recent {
            result.sort_by_key(|(_, m)| recent(&m.id));
        }
        result
    }

    pub(super) fn model_pager(&self, id: &str, total: usize, cx: &mut Context<Self>) -> Div {
        self.provider_page_controls(
            ModelList::Provider(id.to_owned()),
            total,
            self.provider_settings.model_page(id, total),
            cx,
        )
    }

    pub(super) fn provider_page_controls(
        &self,
        list: ModelList,
        total: usize,
        page: usize,
        cx: &Context<Self>,
    ) -> Div {
        let pages = total.div_ceil(MODEL_PAGE);
        if pages <= 1 {
            return div();
        }
        let page = page.min(pages - 1);
        let discovery = matches!(list, ModelList::Discovery);
        let button = |key: &str, label: &str, target: Option<usize>, selected: bool| {
            let target_list = list.clone();
            self.setting_choice(
                SharedString::from(format!("models-page-{list:?}-{key}")),
                label,
                selected,
            )
            .px_2()
            .h(px(30.))
            .when(discovery, |b| {
                b.min_w(px(32.))
                    .h(px(32.))
                    .when(key != "prev" && key != "next", |b| {
                        b.border_color(gpui::transparent_black())
                            .focus(|b| b.border_color(self.palette.strong_line))
                    })
            })
            .when(target.is_none() && !selected, |b| {
                b.opacity(0.45).tab_stop(false)
            })
            .when_some(target, |b, next| {
                b.on_click(cx.listener(move |shell, _, _, cx| {
                    let panel = &mut shell.provider_settings;
                    match &target_list {
                        ModelList::Provider(id) => {
                            panel.model_pages.insert(id.clone(), next);
                        }
                        ModelList::Default => panel.default_page = next,
                        ModelList::Discovery => panel.set_discovery_page(next),
                    }
                    cx.notify();
                }))
            })
        };
        let start = page.saturating_sub(1).min(pages.saturating_sub(3));
        let range = self.text(
            format!(
                "{}–{} / {total}",
                page * MODEL_PAGE + 1,
                ((page + 1) * MODEL_PAGE).min(total)
            ),
            12.,
            self.palette.muted,
        );
        let mut bar = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .when(discovery, |bar| bar.gap_2())
            .child(button(
                "prev",
                self.tr("上一页", "Previous"),
                page.checked_sub(1),
                false,
            ));
        let mut prev = None;
        for i in (0..pages).filter(|&i| i == 0 || i == pages - 1 || (start..start + 3).contains(&i))
        {
            if prev.is_some_and(|old| i > old + 1) {
                bar = bar.child(self.text("…", 12., self.palette.muted));
            }
            let number = (i + 1).to_string();
            bar = bar.child(button(&number, &number, Some(i), i == page));
            prev = Some(i);
        }
        let buttons = bar.child(button(
            "next",
            self.tr("下一页", "Next"),
            (page + 1 < pages).then_some(page + 1),
            false,
        ));
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .child(range)
            .child(buttons.max_w_full())
    }

    pub(super) fn model_switch_button(
        &self,
        provider: &str,
        id: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let choice = crate::shell::composer_config::Choice::Model {
            provider: provider.into(),
            id: id.into(),
        };
        let enabled = self.can_choose_config(work_viewmodel::config_requests::ConfigField::Model)
            && self.provider_settings.pending.is_none()
            && !self.provider_settings.definition_dirty();
        self.navigation_tooltip(
            self.provider_button(
                SharedString::from(format!("switch-provider-{provider}-{index}")),
                self.tr("切换", "Switch"),
            )
            .when(!enabled, |b| b.opacity(0.5).tab_stop(false))
            .when(enabled, |b| {
                b.on_click(cx.listener(move |shell, _, window, cx| {
                    if shell.provider_settings.pending.is_some()
                        || shell.provider_settings.definition_dirty()
                        || !shell
                            .can_choose_config(work_viewmodel::config_requests::ConfigField::Model)
                    {
                        return;
                    }
                    if shell.provider_settings.editing() {
                        shell.provider_settings.leave();
                        shell.search.clear();
                        shell.focus_settings_title(window);
                    }
                    shell.change_config(choice.clone(), cx);
                }))
            }),
            if enabled {
                self.tr(
                    "切换当前会话并更新全局默认模型",
                    "Switch this session and update the global default",
                )
            } else {
                self.tr(
                    "请先保存更改并打开可切换模型的会话",
                    "Save changes and open a session with model switching available",
                )
            },
        )
    }
}
impl Panel {
    pub(super) fn model_page(&self, provider: &str, total: usize) -> usize {
        page_index(self.model_pages.get(provider).copied().unwrap_or(0), total)
    }
    pub(in crate::shell) fn reset_model_page(&mut self, field: ProviderSearch) {
        match field {
            ProviderSearch::Discovery => self.reset_discovery_page(),
            ProviderSearch::Models => {
                self.model_pages.clear();
                self.model_filters.clear();
                self.expanded_provider = None;
                self.search_collapsed = false;
            }
            ProviderSearch::Configured => self.model_pages.clear(),
            ProviderSearch::DefaultModel => self.default_page = 0,
            ProviderSearch::Directory => {}
        }
    }

    // Built-in providers can expose a runtime catalog without an editable definition.
    fn listed_models<'a>(
        &'a self,
        provider: &'a ProviderEntry,
    ) -> std::borrow::Cow<'a, [ProviderModel]> {
        if let Some(d) = &provider.definition
            && !d.models.is_empty()
        {
            return std::borrow::Cow::Borrowed(&d.models);
        }
        let models = self
            .catalog
            .as_ref()
            .and_then(|c| c.as_ref().ok())
            .into_iter()
            .flat_map(|c| &c.available_models)
            .filter(|m| m.provider == provider.id)
            .map(|m| ProviderModel {
                id: m.id.clone(),
                name: String::new(),
                reasoning: None,
                input: None,
                supported_thinking_levels: None,
                context_window: None,
                max_tokens: None,
            })
            .collect();
        std::borrow::Cow::Owned(models)
    }
}

fn matches_model(model: &ProviderModel, query: &str) -> bool {
    model.id.to_lowercase().contains(query) || model.name.to_lowercase().contains(query)
}

fn model_labels(model: &ProviderModel) -> (&str, Option<&str>) {
    let name = model.name.trim();
    if name.is_empty() || name == model.id {
        (&model.id, None)
    } else {
        (name, (!model.id.is_empty()).then_some(model.id.as_str()))
    }
}

pub(super) fn model_capabilities(
    model: &ProviderModel,
    locale: crate::shell::settings::Locale,
) -> String {
    let mut details = Vec::new();
    if let Some(context) = model.context_window {
        details.push(format!(
            "{} {}",
            locale.text("上下文", "Context"),
            work_viewmodel::observability::metrics::grouped(Some(context as f64))
        ));
    }
    if let Some(output) = model.max_tokens {
        details.push(format!(
            "{} {}",
            locale.text("最大输出", "Max output"),
            work_viewmodel::observability::metrics::grouped(Some(output as f64))
        ));
    }
    if let Some(reasoning) = model.reasoning {
        details.push(
            if reasoning {
                locale.text("推理", "Reasoning")
            } else {
                locale.text("推理关闭", "Reasoning off")
            }
            .to_owned(),
        );
    }
    if let Some(levels) = &model.supported_thinking_levels {
        details.push(format!(
            "{} {}",
            locale.text("思考等级", "Thinking levels"),
            if levels.is_empty() {
                locale.text("无", "None").into()
            } else {
                levels.join(", ")
            }
        ));
    }
    if let Some(input) = &model.input {
        details.push(
            if input.iter().any(|item| item == "image") {
                locale.text("图像输入", "Image input")
            } else {
                locale.text("图像输入关闭", "Image input off")
            }
            .to_owned(),
        );
    }
    details.join(" · ")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::shell) enum ProviderSearch {
    Models,
    Directory,
    Discovery,
    DefaultModel,
    Configured,
}

impl ProviderSearch {
    pub(in crate::shell) fn placeholder(self, shell: &Shell) -> &'static str {
        match self {
            Self::Models => shell.tr(
                "搜索供应商、模型 ID 或显示名称 · 每页 5 个",
                "Search providers, model IDs or names · 5 per page",
            ),
            Self::Configured => shell.tr(
                "搜索此供应商的模型 ID 或名称",
                "Search this provider’s models",
            ),
            Self::Directory => shell.tr("搜索供应商", "Search providers"),
            Self::Discovery => shell.tr("搜索模型 ID", "Search model IDs"),
            Self::DefaultModel => shell.tr(
                "在此供应商中搜索模型 ID 或名称",
                "Search this provider by ID or name",
            ),
        }
    }
}

impl Panel {
    pub(super) fn init_search(&mut self, field: ProviderSearch, cx: &Context<Shell>) {
        self.searches[field as usize].get_or_insert_with(|| SearchInput::new(cx));
    }

    pub(in crate::shell) fn search_input(&self, field: ProviderSearch) -> Option<&SearchInput> {
        self.searches[field as usize].as_ref()
    }

    pub(in crate::shell) fn search_input_mut(
        &mut self,
        field: ProviderSearch,
    ) -> Option<&mut SearchInput> {
        self.searches[field as usize].as_mut()
    }

    pub(in crate::shell) fn focused_search(&self, window: &Window) -> Option<ProviderSearch> {
        let fields: &[ProviderSearch] = if self.choosing_provider() {
            &[ProviderSearch::Directory]
        } else if self.editing() {
            &[ProviderSearch::Discovery, ProviderSearch::Configured]
        } else {
            &[ProviderSearch::DefaultModel, ProviderSearch::Models]
        };
        fields.iter().copied().find(|field| {
            self.search_input(*field)
                .is_some_and(|input| input.focus.is_focused(window))
        })
    }

    pub(super) fn search_query(&self, field: ProviderSearch) -> String {
        self.search_input(field)
            .map_or_else(String::new, |input| input.buffer.text.trim().to_lowercase())
    }
}

impl Shell {
    /// Reveal the focused group after Tab without adding another scroll container.
    pub(super) fn provider_focus_region(
        &self,
        id: impl Into<ElementId>,
        child: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        let focus = self
            .provider_settings
            .focus_regions
            .borrow_mut()
            .entry(id.into())
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let requested = self.provider_settings.reveal_focus.clone();
        let scroll = if self.provider_settings.editing() {
            self.provider_settings.modal_scroll.clone()
        } else {
            self.settings.content_scroll.clone()
        };
        div()
            .min_w_0()
            .track_focus(&focus)
            .tab_index(0)
            .tab_stop(false)
            .on_children_prepainted(move |children, window, cx| {
                if !requested.get() || !focus.contains_focused(window, cx) {
                    return;
                }
                let Some(bounds) = children.first() else {
                    return;
                };
                requested.set(false);
                let viewport = scroll.bounds();
                let top = viewport.top() + px(8.0);
                let bottom = viewport.bottom() - px(8.0);
                let delta = if bounds.top() < top {
                    top - bounds.top()
                } else if bounds.bottom() > bottom {
                    bottom - bounds.bottom()
                } else {
                    px(0.0)
                };
                if delta != px(0.0) {
                    let scroll = scroll.clone();
                    window.defer(cx, move |window, _| {
                        scroll.set_offset(point(px(0.0), scroll.offset().y + delta));
                        window.refresh();
                    });
                }
            })
            .child(child)
    }

    pub(in crate::shell) fn clear_provider_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.provider_settings.default_draft.is_some()
            && self
                .provider_settings
                .search_query(ProviderSearch::DefaultModel)
                .is_empty()
        {
            self.provider_settings.leave();
            self.focus_settings_title(window);
            cx.notify();
            return true;
        }
        let Some(field) = self.provider_settings.focused_search(window) else {
            return false;
        };
        let Some(input) = self.provider_settings.search_input_mut(field) else {
            return false;
        };
        if input.buffer.text.is_empty() {
            return false;
        }
        input.clear();
        self.provider_settings.reset_model_page(field);
        cx.notify();
        true
    }

    pub(super) fn provider_search(&self, field: ProviderSearch, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(140.0))
                    .flex()
                    .items_center()
                    .min_h(px(36.0))
                    .gap_2()
                    .px_2()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(palette.line)
                    .child(crate::icons::icon("search", 14.0, palette.muted).flex_none())
                    .child(self.provider_search_element(field, cx)),
            )
            .when(
                !self.provider_settings.search_query(field).is_empty(),
                |row| {
                    row.child(
                        self.provider_button(
                            ("clear-provider-search", field as usize),
                            self.tr("清除搜索", "Clear Search"),
                        )
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                if let Some(input) = shell.provider_settings.search_input_mut(field)
                                {
                                    input.clear();
                                    input.focus.focus(window);
                                }
                                shell.provider_settings.reset_model_page(field);
                                cx.notify();
                            },
                        )),
                    )
                },
            );
        self.provider_focus_region(("provider-search-region", field as usize), row, cx)
    }

    pub(super) fn provider_cards(
        &self,
        providers: &[ProviderEntry],
        cx: &mut Context<Self>,
    ) -> Div {
        let query = self.provider_settings.search_query(ProviderSearch::Models);
        let matching: Vec<_> = providers
            .iter()
            .filter(|provider| {
                matches_provider(provider, &query)
                    || self
                        .provider_settings
                        .listed_models(provider)
                        .iter()
                        .any(|m| matches_model(m, &query))
            })
            .collect();
        let panel = &self.provider_settings;
        let expanded = panel.expanded_provider.as_deref().or_else(|| {
            if query.is_empty() || panel.search_collapsed {
                return None;
            }
            matching
                .iter()
                .find(|p| !matches_provider(p, &query))
                .map(|p| p.id.as_str())
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(!query.is_empty(), |list| {
                let count: usize = matching
                    .iter()
                    .map(|provider| {
                        let models = self.provider_settings.listed_models(provider);
                        if matches_provider(provider, &query) {
                            models.len()
                        } else {
                            models.iter().filter(|m| matches_model(m, &query)).count()
                        }
                    })
                    .sum();
                list.child(self.text(
                    format!("{} {}", count, self.tr("个匹配模型", "matching models")),
                    12.0,
                    self.palette.muted,
                ))
            })
            .when(matching.is_empty(), |body| {
                body.child(self.text(
                    self.tr(
                        "没有匹配的模型。请尝试其他 ID 或显示名称，或清除搜索。",
                        "No matching models. Try another ID or display name, or clear the search.",
                    ),
                    13.0,
                    self.palette.muted,
                ))
            })
            .children(matching.into_iter().map(|provider| {
                self.provider_card(provider, &query, expanded == Some(&provider.id), cx)
            }))
    }

    fn provider_card(
        &self,
        provider: &ProviderEntry,
        query: &str,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let name = quick_setup::entry_name(&provider.id, Some(provider));
        let current = self.session.is_some()
            && self
                .composer
                .config
                .observed
                .as_ref()
                .is_some_and(|observed| {
                    observed.runtime.provider.as_deref() == Some(provider.id.as_str())
                });
        let model_query = if matches_provider(provider, query) {
            ""
        } else {
            query
        };
        let models = self.provider_settings.listed_models(provider);
        let count = models
            .iter()
            .filter(|m| matches_model(m, model_query))
            .count();
        let count_label = if count == models.len() {
            format!("{count} {}", self.tr("个模型", "models"))
        } else {
            format!("{count} / {} {}", models.len(), self.tr("个模型", "models"))
        };
        let host = provider.definition.as_ref().and_then(|d| {
            reqwest::Url::parse(&d.base_url)
                .ok()?
                .host_str()
                .map(str::to_owned)
        });
        let status = match provider.stored_credential {
            StoredCredential::OAuth => Some(self.tr("已保存订阅授权", "Subscription saved")),
            StoredCredential::ApiKey => Some(self.tr("已保存 API Key", "API key saved")),
            StoredCredential::Other => Some(self.tr("已保存凭据", "Credentials saved")),
            StoredCredential::None if provider.config_key_present => {
                Some(self.tr("已配置凭据", "Credentials configured"))
            }
            StoredCredential::None => None,
        };
        let id = provider.id.clone();
        let open = cx
            .listener(move |shell, _, window, cx| shell.open_provider_management(&id, window, cx));
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .px_3()
            .py_2()
            .child(
                self.button(
                    SharedString::from(format!("manage-provider-{}", provider.id)),
                    "",
                )
                .flex_1()
                .min_w_0()
                .h_auto()
                .min_h(px(40.0))
                .justify_start()
                .gap_2()
                .px_0()
                .tab_index(0)
                .focus(|style| style.bg(palette.hover))
                .child(self.provider_logo(&provider.id))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            self.text(name.to_owned(), 14.0, palette.text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate(),
                        )
                        .when_some(host, |col, host| {
                            col.child(self.text(host, 12.0, palette.muted).truncate())
                        }),
                )
                .on_click(open),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .when(current, |bar| {
                        bar.child(self.text(self.tr("本会话使用中", "In use"), 11.0, palette.muted))
                    })
                    .when_some(status, |bar, status| {
                        bar.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().size(px(5.0)).rounded_full().bg(palette.success))
                                .child(self.text(status, 11.0, palette.muted)),
                        )
                    })
                    .when(provider.diagnostic.is_some(), |bar| {
                        bar.child(crate::icons::icon("circle-alert", 14.0, palette.danger))
                    })
                    .when(count > 0, |bar| {
                        let id = provider.id.clone();
                        bar.child(
                            self.button(
                                SharedString::from(format!("toggle-provider-models-{id}")),
                                "",
                            )
                            .gap_1()
                            .tab_index(0)
                            .focus(|style| style.bg(palette.hover))
                            .child(self.text(count_label, 12.0, palette.text))
                            .child(crate::icons::icon(
                                if expanded {
                                    "chevron-up"
                                } else {
                                    "chevron-down"
                                },
                                12.0,
                                palette.muted,
                            ))
                            .on_click(cx.listener(
                                move |shell, _, _, cx| {
                                    let panel = &mut shell.provider_settings;
                                    panel.expanded_provider = (!expanded).then(|| id.clone());
                                    panel.search_collapsed = expanded;
                                    panel.model_filters.remove(&id);
                                    panel.model_pages.remove(&id);
                                    cx.notify();
                                },
                            )),
                        )
                    })
                    .child(
                        self.provider_icon_action(
                            SharedString::from(format!("provider-management-{}", provider.id)),
                            "chevron-right",
                            self.tr("管理供应商", "Manage Provider").to_owned(),
                        )
                        .on_click(cx.listener({
                            let id = provider.id.clone();
                            move |shell, _, window, cx| {
                                shell.open_provider_management(&id, window, cx)
                            }
                        })),
                    ),
            );
        div()
            .min_w_0()
            .flex_none()
            .rounded(px(10.0))
            .border_1()
            .border_color(palette.line)
            .overflow_hidden()
            .child(self.provider_focus_region(
                SharedString::from(format!("provider-heading-region-{}", provider.id)),
                header,
                cx,
            ))
            .when(
                expanded && count > 0 && !self.provider_settings.editing(),
                |row| {
                    row.child(
                        div()
                            .border_t_1()
                            .border_color(palette.line)
                            .px_3()
                            .pb_2()
                            .child(self.provider_models(provider, model_query, cx)),
                    )
                },
            )
    }

    pub(super) fn provider_model_identity(&self, model: &ProviderModel) -> Div {
        let (title, id) = model_labels(model);
        let title = if title.is_empty() {
            self.tr("未填写模型 ID", "Model ID is empty")
        } else {
            title
        };
        let mut capabilities = vec![];
        if let Some(context) = model.context_window {
            capabilities.push(if context >= 1000 && context % 1000 == 0 {
                format!("{}K", context / 1000)
            } else {
                work_viewmodel::observability::metrics::grouped(Some(context as f64))
            });
        }
        if model.reasoning == Some(true) {
            capabilities.push(self.tr("推理", "Reasoning").to_owned());
        }
        if model
            .input
            .as_ref()
            .is_some_and(|modes| modes.iter().any(|mode| mode == "image"))
        {
            capabilities.push(self.tr("图像", "Vision").to_owned());
        }
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        self.text(title.to_owned(), 13.0, self.palette.text)
                            .w_full()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate(),
                    )
                    .when_some(id, |col, id| {
                        col.child(
                            self.text(id.to_owned(), 12., self.palette.muted)
                                .w_full()
                                .truncate(),
                        )
                    }),
            )
            .when(!capabilities.is_empty(), |row| {
                row.child(
                    self.text(capabilities.join(" · "), 12., self.palette.muted)
                        .max_w(gpui::relative(0.52))
                        .truncate(),
                )
            })
    }

    pub(super) fn model_details(&self, model: &ProviderModel) -> String {
        let details = model_capabilities(model, self.preferences.locale);
        if details.is_empty() {
            model.id.clone()
        } else {
            format!("{} · {details}", model.id)
        }
    }

    pub(super) fn default_model_for(&self, provider: &str) -> Option<&str> {
        let defaults = self
            .provider_settings
            .catalog
            .as_ref()?
            .as_ref()
            .ok()?
            .defaults
            .as_ref()?;
        (defaults.provider.as_deref() == Some(provider))
            .then_some(defaults.model.as_deref())
            .flatten()
    }

    pub(super) fn provider_credential_status(&self, provider: &ProviderEntry) -> Div {
        let palette = self.palette;
        let stored = match provider.stored_credential {
            StoredCredential::None => self.tr(
                "授权文件：未保存凭据",
                "Authorization file: no saved credentials",
            ),
            StoredCredential::ApiKey => self.tr(
                "授权文件：API Key 已保存  ••••••••",
                "Authorization file: API key saved  ••••••••",
            ),
            StoredCredential::OAuth => self.tr(
                "授权文件：订阅登录已保存  ••••••••",
                "Authorization file: subscription sign-in saved  ••••••••",
            ),
            StoredCredential::Other => self.tr(
                "授权文件：凭据已保存  •••••••••",
                "Authorization file: credentials saved  ••••••••",
            ),
        };
        div().flex().flex_col().gap_1()
            .child(self.text(stored, 13.0, palette.text))
            .when(provider.config_key_present, |status| status.child(self.text(
                self.tr("服务商配置：已配置凭据来源", "Provider configuration: credential source configured"), 13.0, palette.text,
            )))
            .when(provider.stored_credential == StoredCredential::None && !provider.config_key_present, |status| status.child(self.text(
                self.tr("可添加 API Key；节点也可能使用环境变量或其他运行配置。", "Add an API key. The node may also use environment variables or other runtime settings."), 12.0, palette.muted,
            )))
    }

    pub(super) fn provider_management_actions(
        &self,
        provider: &ProviderEntry,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let writable = self.provider_settings.writable_catalog().is_some();
        let dirty = self.provider_settings.definition_dirty();
        let can_act = writable && !dirty;
        let actions = div()
            .flex()
            .flex_col()
            .gap_2()
            .border_t_1()
            .border_color(palette.line)
            .pt_3()
            .child(
                self.text(self.tr("授权", "Authorization"), 14.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(self.provider_credential_status(provider))
            .when(!writable, |body| {
                body.child(self.text(
                    self.tr("当前配置为只读。", "These settings are read-only."),
                    12.0,
                    palette.muted,
                ))
            })
            .when(dirty, |body| {
                body.child(self.text(
                    self.tr(
                        "先应用或放弃当前编辑，再管理已保存的授权。",
                        "Apply or discard your edits before managing saved authorization.",
                    ),
                    12.0,
                    palette.muted,
                ))
            })
            .when(writable, |body| {
                body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(self.provider_definition_actions(provider, can_act, cx))
                        .children(self.provider_subscription_action(provider, can_act, cx))
                        .children(
                            [
                                (
                                    "provider-key",
                                    if provider.stored_credential == StoredCredential::None {
                                        self.tr("添加授权 API Key", "Add Authorization API Key")
                                    } else {
                                        self.tr("更换授权 API Key", "Replace Authorization API Key")
                                    },
                                    CredentialChange::SetKey,
                                ),
                                (
                                    "provider-clear-stored",
                                    self.tr(
                                        "删除授权文件中的凭据",
                                        "Delete Authorization Credentials",
                                    ),
                                    CredentialChange::Clear(CredentialLocation::Stored),
                                ),
                                (
                                    "provider-clear-config",
                                    self.tr(
                                        "删除服务商配置中的凭据",
                                        "Delete Configuration Credentials",
                                    ),
                                    CredentialChange::Clear(CredentialLocation::Config),
                                ),
                            ]
                            .into_iter()
                            .filter(|(_, _, change)| change.available(provider))
                            .map(|(button, label, change)| {
                                let id = provider.id.clone();
                                self.provider_button(
                                    SharedString::from(format!("{button}-{id}")),
                                    label,
                                )
                                .when(matches!(change, CredentialChange::Clear(_)), |button| {
                                    button
                                        .border_color(palette.danger)
                                        .text_color(palette.danger)
                                })
                                .when(!can_act, |button| button.opacity(0.55).tab_stop(false))
                                .when(can_act, |button| {
                                    button.on_click(cx.listener(move |shell, _, window, cx| {
                                        shell.open_credential_editor(&id, change, window, cx)
                                    }))
                                })
                            }),
                        ),
                )
            });
        self.provider_focus_region("provider-authorization-region", actions, cx)
    }

    pub(super) fn provider_connection_summary(
        &self,
        definition: &work_core::api::ProviderDefinition,
    ) -> Div {
        let palette = self.palette;
        let protocol = match definition.api {
            ProviderApi::AnthropicMessages => "Anthropic Messages",
            ProviderApi::OpenaiCompletions => "OpenAI Completions",
            ProviderApi::OpenaiResponses => "OpenAI Responses",
        };
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.text(protocol, 13.0, palette.text))
            .child(
                self.text(definition.base_url.clone(), 12.0, palette.muted)
                    .font_family(crate::shell::rich_text::CODE_FONT)
                    .truncate(),
            )
    }

    pub(super) fn provider_models(
        &self,
        provider: &ProviderEntry,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let current_model = self
            .composer
            .config
            .observed
            .as_ref()
            .filter(|observed| {
                self.session.is_some()
                    && observed.runtime.provider.as_deref() == Some(provider.id.as_str())
            })
            .and_then(|observed| observed.runtime.model_id.as_deref());
        let listed = self.provider_settings.listed_models(provider);
        let mut models = if self.provider_settings.editing() {
            self.filtered_models(&provider.id, &listed, query)
        } else {
            listed
                .iter()
                .enumerate()
                .filter(|(_, m)| matches_model(m, query))
                .collect()
        };
        let default_model = self.default_model_for(&provider.id);
        if !self.provider_settings.editing()
            || self.provider_settings.model_filters.get(&provider.id) != Some(&ModelFilter::Recent)
        {
            models.sort_by_key(|(_, model)| {
                (
                    Some(model.id.as_str()) != default_model,
                    Some(model.id.as_str()) != current_model,
                )
            });
        }
        let count = models.len();
        let page = self.provider_settings.model_page(&provider.id, count);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .when(self.provider_settings.editing(), |list| {
                list.child(self.model_filter_bar(&provider.id, listed.len(), cx))
            })
            .when(!self.provider_settings.editing(), |list| {
                let id = provider.id.clone();
                list.child(self.provider_session_controls(&id, cx)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(self.text(
                            if count > MODEL_PAGE {
                                self.tr(
                                    "每页最多 5 个，可搜索或翻页。",
                                    "Up to 5 per page. Search or change pages.",
                                )
                            } else {
                                self.tr(
                                    "可在上方搜索模型名称或 ID。",
                                    "Search above by model name or ID.",
                                )
                            },
                            12.,
                            palette.muted,
                        ))
                        .child(
                            self.button(
                                SharedString::from(format!("open-all-models-{id}")),
                                self.tr("管理全部模型", "Manage all models"),
                            )
                            .tab_index(0)
                            .gap_1()
                            .child(crate::icons::icon("arrow-right", 13., palette.muted))
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    shell.open_provider_management(&id, window, cx)
                                },
                            )),
                        ),
                )
            })
            .when(
                count > MODEL_PAGE && self.provider_settings.editing(),
                |list| {
                    list.child(self.text(
                        self.tr(
                            "每页最多 5 个，可搜索或翻页。",
                            "Up to 5 per page. Search or page through the list.",
                        ),
                        12.,
                        palette.muted,
                    ))
                },
            )
            .when(count == 0, |list| {
                list.child(self.text(
                    if !query.is_empty() || !listed.is_empty() {
                        self.tr("没有匹配的模型。", "No matching models.")
                    } else if provider.definition.is_none() {
                        self.tr(
                            "节点暂未返回此供应商的模型，请检查授权后刷新模型列表。",
                            "No models returned by the node. Check the credentials and refresh the list.",
                        )
                    } else {
                        self.tr(
                            "尚未添加模型。可获取模型列表，或手动填写 Model ID。",
                            "No models yet. Fetch the model list or enter a model ID manually.",
                        )
                    },
                    12.0,
                    palette.muted,
                ))
            })
            .children(
                models
                    .into_iter()
                    .skip(page * MODEL_PAGE)
                    .take(MODEL_PAGE)
                    .map(|(index, model)| {
                        let copy_id = model.id.clone();
                        let is_default = default_model == Some(model.id.as_str());
                        let in_session = Some(model.id.as_str()) == current_model;
                        let row = div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .py_2()
                            .flex_wrap()
                            .border_t_1()
                            .border_color(palette.line)
                            .child(
                                self.navigation_tooltip(
                                    self.provider_model_identity(model)
                                        .min_w(px(115.))
                                        .id(("model-details", index)),
                                    self.model_details(model),
                                ),
                            )
                            .when(is_default || in_session, |row| {
                                let status = match (is_default, in_session) {
                                    (true, true) => {
                                        self.tr("全局默认 · 本会话", "Default · This session")
                                    }
                                    (true, false) => self.tr("全局默认", "Global default"),
                                    _ => self.tr("本会话", "This session"),
                                };
                                row.child(self.text(status, 11.0, palette.muted).flex_none())
                            })
                            .child(self.favorite_button(&provider.id, &model.id, index, cx))
                            .when(
                                !self.provider_settings.editing()
                                    && provider.definition.as_ref().is_some_and(|d| {
                                        d.models.get(index).is_some_and(|m| m.id == model.id)
                                    })
                                    && self.provider_settings.writable_catalog().is_some(),
                                |row| {
                                    let id = provider.id.clone();
                                    row.child(
                                        self.provider_icon_action(
                                            SharedString::from(format!("edit-model-{id}-{index}")),
                                            "pencil",
                                            self.tr("编辑模型", "Edit model").to_owned(),
                                        )
                                        .on_click(
                                            cx.listener(move |shell, _, window, cx| {
                                                shell.edit_saved_provider_model(
                                                    &id, index, window, cx,
                                                )
                                            }),
                                        ),
                                    )
                                },
                            )
                            .when(!in_session && self.session.is_some(), |row| {
                                row.child(self.model_switch_button(
                                    &provider.id,
                                    &model.id,
                                    index,
                                    cx,
                                ))
                            })
                            .child(
                                self.provider_icon_action(
                                    SharedString::from(format!(
                                        "copy-provider-model-{}-{index}",
                                        provider.id
                                    )),
                                    "copy",
                                    format!(
                                        "{} · {}",
                                        self.tr("复制模型 ID", "Copy model ID"),
                                        model.id
                                    ),
                                )
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_id.clone(),
                                        ));
                                    },
                                )),
                            );
                        self.provider_focus_region(
                            SharedString::from(format!(
                                "provider-model-region-{}-{index}",
                                provider.id
                            )),
                            row,
                            cx,
                        )
                    }),
            )
            .when(count > MODEL_PAGE, |list| {
                list.child(self.model_pager(&provider.id, count, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_pages_are_bounded_and_clamp_after_filtering() {
        for (total, page) in [(0, 0), (5, 0), (6, 1), (10, 1), (11, 2), (128, 25)] {
            assert_eq!(page_index(usize::MAX, total), page);
        }
    }
    #[test]
    fn configured_model_labels_show_the_id_once_and_keep_distinct_names() {
        let mut model = ProviderModel {
            id: "auto/gpt-6.2-sol".into(),
            name: "auto/gpt-6.2-sol".into(),
            reasoning: Some(true),
            input: None,
            supported_thinking_levels: None,
            context_window: None,
            max_tokens: None,
        };
        assert_eq!(model_labels(&model), ("auto/gpt-6.2-sol", None));
        model.name = "  ".into();
        assert_eq!(model_labels(&model), ("auto/gpt-6.2-sol", None));
        model.name = "Studio".into();
        assert_eq!(model_labels(&model), ("Studio", Some("auto/gpt-6.2-sol")));
    }

    #[test]
    fn capability_summary_displays_declared_levels_in_order_and_hides_unknown_fields() {
        let mut model: ProviderModel =
            serde_json::from_value(serde_json::json!({"id":"reasoner"})).unwrap();
        let locale = crate::shell::settings::Locale::EnUs;
        assert_eq!(model_capabilities(&model, locale), "");
        model.supported_thinking_levels = Some(
            [
                "Minimal",
                "low",
                "medium",
                "high",
                "xhigh",
                "ultra",
                "persistent",
            ]
            .map(String::from)
            .to_vec(),
        );
        model.input = Some(vec!["text".into(), "image".into()]);
        assert_eq!(
            model_capabilities(&model, locale),
            "Thinking levels Minimal, low, medium, high, xhigh, ultra, persistent · Image input"
        );
    }

    #[test]
    fn model_search_matches_exact_ids_and_display_names_without_case_sensitivity() {
        let model = ProviderModel {
            id: "group/Cheap-First".into(),
            name: "快速模型 Alpha".into(),
            reasoning: Some(false),
            input: None,
            supported_thinking_levels: None,
            context_window: None,
            max_tokens: None,
        };
        assert!(matches_model(&model, "group/cheap"));
        assert!(matches_model(&model, "快速模型"));
        assert!(matches_model(&model, "alpha"));
        assert!(!matches_model(&model, "unknown"));
        assert!(matches_model(&model, ""));
    }
}
