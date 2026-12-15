//! The composer has a single picker. Browsing another Agent must never
//! change the binding, start a process, or send the current draft.
use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    Bounds, Context, Div, Entity, EntityInputHandler, Focusable, Pixels, ScrollStrategy, Task,
    UniformListScrollHandle, Window, div, img, prelude::*, px, uniform_list,
};
use gpui_component::input::{self, Input, InputEvent, InputState};
use work_core::api::AgentBackendOption;

use super::{Choice, Choices, ConfigField, Menu, RuntimeState, Shell, acp, field_index};
use crate::{
    data::AbortRead,
    icons::icon,
    shell::settings::{agent_name, local_agents},
};

type Options = Option<Result<Choices, String>>;

pub(super) struct Picker {
    input: Entity<InputState>,
    active: String,
    tab: String,
    pending_model: Option<Choice>,
    agents: Vec<AgentBackendOption>,
    models: Options,
    pub(super) levels: Menu,
    pub(super) defaults: RuntimeState,
    rows: Vec<Row>,
    cursor: Option<usize>,
    scroll: UniformListScrollHandle,
    tasks: Vec<Task<()>>,
    width: Pixels,
    height: Pixels,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Row {
    Agent(usize),
    Model(usize),
}

fn agent_list(catalog: Option<Vec<AgentBackendOption>>, current: &str) -> Vec<AgentBackendOption> {
    let known = catalog.is_some();
    let mut catalog = catalog.unwrap_or_default();
    let mut agents = Vec::new();
    for (id, name) in local_agents() {
        let entry = catalog
            .iter()
            .position(|b| b.id == id)
            .map(|i| catalog.remove(i));
        agents.push(AgentBackendOption {
            id: id.into(),
            name: name.into(),
            available: id == "rpi" || entry.as_ref().map_or(!known, |b| b.available),
            reason: entry.and_then(|b| b.reason),
        });
    }
    for entry in catalog {
        if !entry.id.trim().is_empty() && !agents.iter().any(|b| b.id == entry.id) {
            agents.push(entry);
        }
    }
    if !agents.iter().any(|b| b.id == current) {
        agents.push(AgentBackendOption {
            id: current.into(),
            name: current.into(),
            available: true,
            reason: None,
        });
    }
    agents
}

fn model_details(choice: &Choice) -> (&str, &str) {
    match choice {
        Choice::Model { id, provider } => (id, provider),
        Choice::Agent { value, .. } => (value, ""),
        Choice::Thinking(_) => unreachable!(),
    }
}

fn rows(query: &str, agents: &[AgentBackendOption], models: &[(Choice, String)]) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let mut results = Vec::new();
    if !query.is_empty() {
        results.extend(
            agents
                .iter()
                .enumerate()
                .filter(|(_, b)| {
                    b.id.to_lowercase().contains(&query) || b.name.to_lowercase().contains(&query)
                })
                .map(|(i, _)| Row::Agent(i)),
        );
        // "Pi" is also a substring of "RPI". Enter should choose the exact match.
        results.sort_by_key(|row| match row {
            Row::Agent(i) => {
                !agents[*i].id.eq_ignore_ascii_case(&query)
                    && !agents[*i].name.eq_ignore_ascii_case(&query)
            }
            Row::Model(_) => true,
        });
    }
    results.extend(
        models
            .iter()
            .enumerate()
            .filter(|(_, (choice, label))| {
                if query.is_empty() {
                    return true;
                }
                let (id, provider) = model_details(choice);
                let terms = format!("{provider} {id} {label}").to_lowercase();
                query.split_whitespace().all(|term| terms.contains(term))
            })
            .map(|(i, _)| Row::Model(i)),
    );
    results
}

impl Picker {
    fn filter(&mut self, cx: &Context<Shell>) {
        let query = self.input.read(cx).value();
        let models = self
            .models
            .as_ref()
            .and_then(|r| r.as_deref().ok())
            .unwrap_or_default();
        let visible = self.tab == self.active || !query.trim().is_empty();
        self.rows = if visible {
            rows(&query, &self.agents, models)
        } else {
            vec![]
        };
        self.cursor = None;
        let current = (visible && query.trim().is_empty())
            .then(|| {
                models.iter().position(|(choice, _)| {
                    self.pending_model.as_ref().map_or_else(
                        || choice.matches(&self.defaults),
                        |pending| pending == choice,
                    )
                })
            })
            .flatten();
        if let Some(i) = current {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        } else {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    fn navigate(&mut self, down: bool) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let index = match (self.cursor, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.cursor = Some(index);
        self.scroll.scroll_to_item(
            index,
            if down {
                ScrollStrategy::Bottom
            } else {
                ScrollStrategy::Top
            },
        );
    }

    fn model(&self, index: usize) -> Option<&(Choice, String)> {
        self.models.as_ref()?.as_ref().ok()?.get(index)
    }

    fn selected(&self, shell: &Shell, choice: &Choice) -> bool {
        if let Some(pending) = shell.composer_choice(choice.field()) {
            return pending == choice;
        }
        choice.matches(&self.defaults)
    }
}

impl Shell {
    pub(super) fn composer_backend(&self) -> &str {
        if self.session.is_some() {
            self.composer
                .config
                .displayed_observation()
                .map_or("…", |o| o.backend.as_str())
        } else {
            &self.preferences.agent_backend
        }
    }

    pub(super) fn agent_icon(&self, backend: &str) -> Div {
        let p = self.palette;
        let slot = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(20.));
        match backend {
            "rpi" => slot.child(img("branding/rpi-256.png").size(px(20.))),
            "claude" => slot.child(icon("providers/claude", 18., gpui::rgb(0xd97757).into())),
            "codex" => slot.child(icon("providers/openai", 18., p.text)),
            "pi" => slot.child(img("branding/pi.svg").size(px(16.))),
            "opencode" => slot.child(icon("agent-opencode", 18., p.text)),
            "…" => slot.child(icon("clock", 16., p.muted)),
            _ => slot.child(icon("terminal-square", 17., p.muted)),
        }
    }

    pub(in crate::shell) fn toggle_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.config.close_menu() {
            self.focus_composer(window);
            cx.notify();
            return;
        }
        let placeholder = self.tr(
            "搜索模型、供应商或智能体…",
            "Search models, providers or Agents…",
        );
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe(&input, |shell, field, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(picker) = shell
                    .composer
                    .config
                    .menu
                    .as_mut()
                    .filter(|p| p.input == field)
            {
                picker.filter(cx);
                cx.notify();
            }
        })
        .detach();
        input.focus_handle(cx).focus(window);
        let active = self.composer_backend().to_owned();
        let mut picker = Picker {
            input,
            pending_model: self.composer_choice(ConfigField::Model).cloned(),
            active: active.clone(),
            tab: active.clone(),
            agents: agent_list(None, &active),
            models: Some(Ok(vec![])),
            levels: Menu {
                field: ConfigField::Thinking,
                choices: Some(Ok(vec![])),
                dragging_level: None,
            },
            defaults: self
                .composer
                .config
                .displayed_observation()
                .map(|o| o.runtime.clone())
                .unwrap_or_default(),
            rows: vec![],
            cursor: None,
            scroll: Default::default(),
            tasks: vec![],
            width: (window.viewport_size().width - px(16.)).min(px(416.)),
            height: (window.viewport_size().height - px(126.)).clamp(px(108.), px(216.)),
        };
        if let Some(node) = self.node.as_ref() {
            let read = node.read_agent_backends();
            let abort = AbortRead(read.abort_handle());
            picker.tasks.push(cx.spawn(async move |this, cx| {
                let _abort = abort;
                let Ok(Ok(catalog)) = read.await else {
                    return;
                };
                let _ = this.update(cx, |shell, cx| {
                    if let Some(menu) = shell.composer.config.menu.as_mut() {
                        menu.agents = agent_list(Some(catalog), &active);
                        if !menu.input.read(cx).value().trim().is_empty() {
                            menu.filter(cx);
                        }
                        cx.notify();
                    }
                });
            }));
        }
        if self.can_start_welcome_session() && picker.tab == "rpi" {
            self.load_welcome_picker(&mut picker, cx);
        } else if self.session.is_some() {
            for field in [ConfigField::Model, ConfigField::Thinking] {
                if self.can_choose_config(field) {
                    self.load_picker_field(&mut picker, field, cx);
                }
            }
        }
        picker.filter(cx);
        self.composer.config.menu = Some(picker);
        cx.notify();
    }

    fn load_welcome_picker(&self, picker: &mut Picker, cx: &mut Context<Self>) {
        let Some((project, node)) = self.project.zip(self.node.as_ref()) else {
            return;
        };
        let read = node.read_provider_catalog();
        let abort = AbortRead(read.abort_handle());
        let revision = self.navigation_revision;
        picker.models = None;
        picker.levels.choices = None;
        picker.tasks.push(cx.spawn(async move |this, cx| {
            let _abort = abort;
            let result = read
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |shell, cx| {
                if shell.session.is_some()
                    || shell.project != Some(project)
                    || shell.navigation_revision != revision
                {
                    return;
                }
                let panel = &mut shell.composer.config;
                let Some(menu) = panel.menu.as_mut() else {
                    return;
                };
                match result {
                    Ok(catalog) => {
                        if let Some(d) = &catalog.defaults {
                            menu.defaults.model_id = d.model.clone();
                            menu.defaults.provider = d.provider.clone();
                            menu.defaults.thinking_level = d.thinking_level.clone();
                        }
                        menu.models = Some(Ok(panel.welcome.options(
                            project,
                            &catalog,
                            ConfigField::Model,
                        )));
                        menu.levels.choices = Some(Ok(panel.welcome.options(
                            project,
                            &catalog,
                            ConfigField::Thinking,
                        )));
                    }
                    Err(e) => {
                        menu.models = Some(Err(e));
                        menu.levels.choices = Some(Ok(vec![]));
                    }
                }
                menu.filter(cx);
                cx.notify();
            });
        }));
    }

    fn load_picker_field(&self, picker: &mut Picker, field: ConfigField, cx: &mut Context<Self>) {
        let panel = &self.composer.config;
        let target = if field == ConfigField::Model {
            &mut picker.models
        } else {
            &mut picker.levels.choices
        };
        if let Some(o) = panel
            .displayed_observation()
            .filter(|o| o.schema.protocol == "acp")
        {
            *target = Some(Ok(acp::options(&o.schema, field)));
            return;
        }
        *target = panel.cached_choices[field_index(field)].clone().map(Ok);
        let Some((node, id)) = self.config_observation_target() else {
            return;
        };
        let read = node.config_choices(id.to_owned(), field);
        let abort = AbortRead(read.abort_handle());
        picker.tasks.push(cx.spawn(async move |this, cx| {
            let _abort = abort;
            let result = read
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |shell, cx| {
                let panel = &mut shell.composer.config;
                let Some(menu) = panel.menu.as_mut() else {
                    return;
                };
                let cached = &mut panel.cached_choices[field_index(field)];
                if let Ok(items) = &result {
                    *cached = Some(items.clone());
                }
                let options = Some(result.or_else(|e| cached.clone().ok_or(e)));
                if field == ConfigField::Model {
                    menu.models = options;
                    menu.filter(cx);
                } else {
                    menu.levels.dragging_level = None;
                    menu.levels.choices = options;
                }
                cx.notify();
            });
        }));
    }

    fn pick_row(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.composer.config.menu.as_mut() else {
            return;
        };
        match row {
            Row::Agent(i) => {
                let Some(agent) = menu.agents.get(i) else {
                    return;
                };
                menu.tab.clone_from(&agent.id);
                menu.input
                    .update(cx, |state, cx| state.set_value("", window, cx));
                menu.input.focus_handle(cx).focus(window);
                menu.filter(cx);
                cx.notify();
            }
            Row::Model(i) => {
                if let Some((choice, _)) = menu.model(i) {
                    let choice = choice.clone();
                    self.choose_composer_config(choice, window, cx);
                }
            }
        }
    }

    fn dismiss_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.config.close_menu() {
            self.focus_composer(window);
            cx.notify();
        }
    }

    fn picker_search(&self, menu: &Picker, cx: &Context<Self>) -> Div {
        let p = self.palette;
        div()
            .flex()
            .items_center()
            .h(px(38.))
            .flex_none()
            .px(px(11.))
            .gap_2()
            .border_b_1()
            .border_color(p.line)
            .child(icon("search", 15., p.muted).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // Single-line Input propagates Enter. Consume it even if there is
                    // no visible result so it cannot insert a newline or send a draft.
                    .on_action(cx.listener(|shell, action: &input::Enter, window, cx| {
                        if !action.secondary
                            && let Some(picker) = shell.composer.config.menu.as_ref()
                        {
                            let index = picker.cursor.or_else(|| {
                                (!picker.input.read(cx).value().trim().is_empty()).then_some(0)
                            });
                            if let Some(row) = index.and_then(|i| picker.rows.get(i)).copied() {
                                shell.pick_row(row, window, cx);
                            }
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|shell, _: &input::MoveDown, _, cx| {
                        if let Some(menu) = shell.composer.config.menu.as_mut() {
                            menu.navigate(true);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|shell, _: &input::MoveUp, _, cx| {
                        if let Some(menu) = shell.composer.config.menu.as_mut() {
                            menu.navigate(false);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        Input::new(&menu.input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .cleanable(true),
                    ),
            )
    }

    pub(super) fn config_menu(
        &self,
        menu: &Picker,
        trigger_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let searching = !menu.input.read(cx).value().trim().is_empty();
        let active = self.composer_backend();
        let preview = menu.tab != active || (self.session.is_none() && active != "rpi");
        let backend = if searching { active } else { menu.tab.as_str() };
        let settings_backend = backend.to_owned();
        let name = agent_name(backend);
        let rail = div()
            .id("picker-agents")
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .w(px(42.))
            .items_center()
            .gap(px(2.))
            .py(px(5.))
            .border_r_1()
            .border_color(p.line)
            .overflow_y_scroll()
            .children(menu.agents.iter().enumerate().map(|(i, a)| {
                let selected = a.id == backend;
                let label = if a.id == active {
                    format!("{} · {}", a.name, self.tr("当前智能体", "Current Agent"))
                } else if !a.available {
                    format!("{} · {}", a.name, self.tr("未配置", "Not configured"))
                } else {
                    a.name.clone()
                };
                self.navigation_tooltip(
                    self.button(("picker-agent", i), "")
                        .debug_selector(|| format!("picker-agent-{}", a.id))
                        .px_0()
                        .size(px(32.))
                        .rounded(px(8.))
                        .tab_index(0)
                        .when(selected, |b| b.bg(p.hover))
                        .when(!a.available && !selected, |b| b.opacity(0.55))
                        .focus(|b| b.border_1().border_color(p.strong_line))
                        .child(self.agent_icon(&a.id))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.pick_row(Row::Agent(i), window, cx)
                        })),
                    label,
                )
            }));
        let body = div().flex().h(menu.height).flex_none().child(rail).child(
            div()
                .flex_1()
                .h_full()
                .min_w_0()
                .when(preview && !searching, |v| {
                    v.child(self.agent_preview(menu, cx))
                })
                .when(!preview || searching, |v| {
                    v.child(self.picker_results(menu, searching, cx))
                }),
        );
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .h(px(42.))
            .pl(px(11.))
            .pr(px(7.))
            .border_t_1()
            .border_color(p.line)
            .when(!preview || searching, |v| {
                v.child(self.picker_level(menu, cx))
            })
            .when(preview && !searching, |v| {
                v.child(self.text(name.to_owned(), 13., p.text).flex_1().truncate())
            })
            .when(self.has_composer_choices() && backend == active, |v| {
                v.child(
                    self.navigation_tooltip(
                        self.icon_button("discard-pending-config", "history-back", 28.)
                            .tab_index(0)
                            .on_click(cx.listener(|shell, _, window, cx| {
                                if let Some(index) = shell.session {
                                    if let Some(update) =
                                        shell.composer.config.updates.get_mut(&index)
                                    {
                                        update.pending_choices = Default::default();
                                        shell.creation.cancel_first_prompt(index);
                                    }
                                } else if let Some(project) = shell.project {
                                    shell.composer.config.welcome.discard(project);
                                }
                                shell.dismiss_picker(window, cx);
                                shell.send_deferred_prompt(cx);
                            })),
                        self.tr("取消待应用设置", "Discard pending settings"),
                    ),
                )
            })
            .child(
                self.navigation_tooltip(
                    self.icon_button("agent-settings", "settings", 28.)
                        .tab_index(0)
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.open_backend_settings(&settings_backend, window, cx);
                        })),
                    format!("{name} · {}", self.tr("智能体设置", "Agent settings")),
                ),
            );
        div()
            .id("config-menu")
            .debug_selector(|| "composer-picker-menu".into())
            .flex()
            .flex_col()
            .w(menu.width)
            .occlude()
            .bg(p.bg)
            .rounded(px(10.))
            .overflow_hidden()
            .border_1()
            .border_color(p.line)
            .shadow_md()
            .capture_action(cx.listener(|shell, _: &input::Escape, window, cx| {
                if let Some(menu) = &shell.composer.config.menu
                    && menu.input.update(cx, |state, cx| {
                        state.marked_text_range(window, cx).is_some()
                    })
                {
                    cx.propagate();
                    return;
                }
                shell.dismiss_picker(window, cx);
                cx.stop_propagation();
            }))
            .on_key_down(
                cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                        shell.dismiss_picker(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }),
            )
            .on_mouse_down_out(
                cx.listener(move |shell, event: &gpui::MouseDownEvent, _, cx| {
                    if !trigger_bounds
                        .get()
                        .is_some_and(|bounds| bounds.contains(&event.position))
                        && shell.composer.config.close_menu()
                    {
                        cx.notify();
                    }
                }),
            )
            .child(self.picker_search(menu, cx))
            .child(body)
            .child(footer)
    }

    fn agent_preview(&self, menu: &Picker, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let id = menu.tab.clone();
        let name = agent_name(&id);
        let available = menu.agents.iter().any(|b| b.id == id && b.available);
        let retry = self.creation.readback_project().is_some();
        let can_create = self.can_create_session() && !retry;
        let hint = if !available {
            self.tr(
                "请先在当前节点配置此智能体。",
                "Set up this Agent on the current node first.",
            )
        } else if retry {
            self.tr(
                "请先核对上次创建的对话。",
                "Verify the last conversation first.",
            )
        } else if self.session.is_some() {
            self.tr(
                "当前对话保持不变。新建后可选择模型。",
                "This conversation stays unchanged. Choose a model in the new one.",
            )
        } else {
            self.tr(
                "连接后可选择模型。草稿会保留。",
                "Connect to choose a model. Your draft will be kept.",
            )
        };
        let title = if !available {
            self.tr("打开设置", "Open settings").to_owned()
        } else if self.session.is_none() && self.composer_backend() == id {
            self.tr("连接并选择模型", "Connect to choose model")
                .to_owned()
        } else {
            format!(
                "{} {name} {}",
                self.tr("用", "Start a"),
                self.tr("新建对话", "conversation")
            )
        };
        div()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_3()
            .gap_2()
            .child(self.agent_icon(&id))
            .child(self.text(hint, 12., p.muted).text_center())
            .child(
                self.dialog_button("connect-agent", &title, !available || can_create, true)
                    .when(!available || can_create, |b| {
                        b.tab_index(0)
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                if available {
                                    shell.dismiss_picker(window, cx);
                                    shell.start_agent_conversation(&id, cx);
                                } else {
                                    shell.open_backend_settings(&id, window, cx);
                                }
                            }))
                    }),
            )
    }

    fn picker_results(&self, menu: &Picker, searching: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        if menu.rows.is_empty() {
            let error = match &menu.models {
                None => self.tr("正在读取模型…", "Loading models…"),
                Some(Err(error)) => error,
                _ if searching => self.tr("没有匹配的模型或智能体", "No matching models or Agents"),
                _ if self.session.is_none() && self.composer_backend() != "rpi" => self.tr(
                    "连接智能体后可搜索模型",
                    "Connect the Agent to search models",
                ),
                _ => self.tr("当前没有可切换的模型", "No selectable models"),
            };
            return div()
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px_3()
                .gap_2()
                .child(self.text(error.to_owned(), 12., p.muted).text_center())
                .when(
                    !searching && menu.models.is_some() && self.composer_backend() == "rpi",
                    |v| {
                        v.child(
                            self.button(
                                "picker-provider-settings",
                                self.tr("管理模型", "Manage models"),
                            )
                            .tab_index(0)
                            .on_click(cx.listener(
                                |shell, _, window, cx| shell.open_provider_settings(window, cx),
                            )),
                        )
                    },
                );
        }
        div().h_full().child(
            uniform_list(
                "picker-models",
                menu.rows.len(),
                cx.processor(|shell, range: Range<usize>, _, cx| {
                    range.filter_map(|i| shell.picker_row(i, cx)).collect()
                }),
            )
            .track_scroll(menu.scroll.clone())
            .w_full()
            .h_full(),
        )
    }

    fn picker_row(&self, i: usize, cx: &Context<Self>) -> Option<Div> {
        let menu = self.composer.config.menu.as_ref()?;
        let p = self.palette;
        let row = *menu.rows.get(i)?;
        let base = div()
            .id(("picker-row", i))
            .debug_selector(|| format!("picker-row-{i}"))
            .flex()
            .h(px(36.))
            .items_center()
            .px(px(11.))
            .gap_2()
            .cursor_pointer()
            .when(menu.cursor == Some(i), |v| v.bg(p.hover))
            .hover(move |v| v.bg(p.hover))
            .on_click(cx.listener(move |shell, _, window, cx| shell.pick_row(row, window, cx)));
        let (element, tip) = match row {
            Row::Agent(index) => {
                let a = menu.agents.get(index)?;
                (
                    base.child(self.agent_icon(&a.id))
                        .child(self.text(a.name.clone(), 13., p.text).flex_1().truncate())
                        .child(self.text(self.tr("智能体", "Agent"), 11., p.muted))
                        .child(icon("chevron-right", 12., p.muted)),
                    a.name.clone(),
                )
            }
            Row::Model(index) => {
                let (choice, label) = menu.model(index)?;
                let (id, provider) = model_details(choice);
                let selected = menu.selected(self, choice);
                let hint = if provider.is_empty() {
                    format!("{label} · {id}")
                } else {
                    format!(
                        "{provider} · {id}\n{}",
                        self.tr(
                            "应用后同时更新全局默认模型",
                            "Applying also updates the global default model"
                        )
                    )
                };
                (
                    base.child(
                        self.text(label.clone(), 13., p.text)
                            .min_w_0()
                            .flex_1()
                            .truncate(),
                    )
                    .when(!provider.is_empty(), |b| {
                        b.child(
                            self.text(provider.to_owned(), 11., p.muted)
                                .max_w(px(104.))
                                .truncate(),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(px(16.))
                            .when(selected, |b| b.child(icon("check", 15., p.text))),
                    ),
                    hint,
                )
            }
        };
        Some(
            div()
                .h(px(36.))
                .child(self.navigation_tooltip(element, tip)),
        )
    }

    fn picker_level(&self, menu: &Picker, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let options = menu
            .levels
            .choices
            .as_ref()
            .and_then(|r| r.as_deref().ok())
            .unwrap_or_default();
        let body = div().flex().flex_1().min_w_0().gap_3().items_center();
        if options.is_empty() {
            let text = match &menu.levels.choices {
                None => self.tr("正在读取思考等级…", "Loading thinking levels…"),
                Some(Err(_)) => self.tr("思考等级读取失败", "Could not load thinking levels"),
                _ => agent_name(self.composer_backend()),
            };
            return body.child(self.text(text.to_owned(), 12., p.muted).truncate());
        }
        let selected = menu.levels.dragging_level.or_else(|| {
            options
                .iter()
                .position(|(choice, _)| menu.selected(self, choice))
        });
        let label = selected
            .and_then(|index| options.get(index))
            .map_or(self.tr("思考", "Thinking"), |(_, label)| {
                self.thinking_label(label)
            });
        let next = selected.map_or(0, |index| (index + 1) % options.len());
        let choice = options[next].0.clone();
        let width = if self.preferences.locale == crate::shell::settings::Locale::ZhCn {
            40.
        } else {
            72.
        };
        body.child(
            self.button("picker-level", "")
                .debug_selector(|| "picker-level".into())
                .w(px(width))
                .h(px(24.))
                .px(px(4.))
                .tab_index(0)
                .child(self.text(label.to_owned(), 12., p.text).truncate())
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.choose_composer_config(choice.clone(), window, cx)
                })),
        )
        .child(self.thinking_track(options, selected, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> Choices {
        ["first", "second"]
            .into_iter()
            .map(|p| {
                (
                    Choice::Model {
                        id: "group/alpha-beta".into(),
                        provider: p.into(),
                    },
                    "Alpha Pro".into(),
                )
            })
            .collect()
    }

    #[test]
    fn search_keeps_provider_identity_and_matches_opaque_ids() {
        let mut models = models();
        models.push((
            Choice::Agent {
                option: "model".into(),
                value: "vendor/123".into(),
                thinking: false,
            },
            "Cloud".into(),
        ));
        assert_eq!(
            rows("  ALPHA pro  ", &[], &models),
            [Row::Model(0), Row::Model(1)]
        );
        assert_eq!(rows("second -BETA", &[], &models), [Row::Model(1)]);
        assert_eq!(rows("Vendor/123", &[], &models), [Row::Model(2)]);
        assert!(rows("no match", &[], &models).is_empty());
    }

    #[test]
    fn rpi_stays_first_and_custom_agents_remain_searchable() {
        let list = agent_list(
            Some(vec![AgentBackendOption {
                id: "custom".into(),
                name: "工作助手".into(),
                available: true,
                reason: None,
            }]),
            "custom",
        );
        assert_eq!(list[0].id, "rpi");
        assert!(list[0].available);
        assert_eq!(list.iter().filter(|a| a.id == "custom").count(), 1);
        assert!(!list.iter().find(|a| a.id == "pi").unwrap().available);
        assert_eq!(rows("助手", &list, &[]), [Row::Agent(list.len() - 1)]);
        assert_eq!(rows("codex", &list, &[]), [Row::Agent(2)]);
        assert_eq!(rows("Pi", &list, &[]), [Row::Agent(4), Row::Agent(0)]);
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn picker_browsing_search_slider_and_keyboard(cx: &mut gpui::TestAppContext) {
        use crate::shell::workbench::Workbench;
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                Shell::new(
                    crate::data::Snapshot::fixture().column_catalog(),
                    Some(crate::data::Node::column_test_node()),
                    window.appearance(),
                    cx,
                )
            });
            crate::prepare_node_view(&view, window, cx, false);
            Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1160.), px(820.)));
        cx.run_until_parked();
        let view = cx.update(|window, cx| {
            Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active()
        });
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell.preferences.agent_backend = "rpi".into();
                shell.select_project(0, cx);
                shell.focus_composer(window);
            })
        });
        cx.run_until_parked();
        cx.simulate_input("draft");
        let open = |cx: &mut gpui::VisualTestContext| {
            let pos = cx.debug_bounds("composer-picker").unwrap().center();
            cx.simulate_click(pos, Default::default());
            cx.run_until_parked();
            cx.update(|_, cx| {
                view.update(cx, |shell, cx| {
                    let menu = shell.composer.config.menu.as_mut().unwrap();
                    menu.tasks.clear();
                    menu.models = Some(Ok(models()));
                    menu.levels.choices = Some(Ok(["low", "medium", "high"]
                        .into_iter()
                        .map(|s| (Choice::Thinking(s.into()), s.into()))
                        .collect()));
                    menu.filter(cx);
                    cx.notify();
                })
            });
            cx.run_until_parked();
        };
        open(cx);
        let bounds = cx.debug_bounds("composer-picker-menu").unwrap();
        let row = cx.debug_bounds("picker-row-0").unwrap();
        let rail = cx.debug_bounds("picker-agent-rpi").unwrap();
        let track = cx.debug_bounds("picker-track").unwrap();
        assert!(
            bounds.contains(&row.center()) && row.left() > rail.right() && row.top() < track.top()
        );
        assert!(row.size.width > px(220.) && track.size.width > px(120.));
        let pi = cx.debug_bounds("picker-agent-pi").unwrap();
        cx.simulate_click(pi.center(), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let shell = view.read(cx);
            assert_eq!(shell.composer.config.menu.as_ref().unwrap().tab, "pi");
            assert_eq!(shell.composer_backend(), "rpi");
            assert!(shell.session.is_none() && !shell.creation.in_flight());
        });
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let shell = view.read(cx);
            assert!(shell.composer.config.menu_open());
            assert!(shell.composer_choice(ConfigField::Model).is_none());
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let shell = view.read(cx);
            assert!(!shell.composer.config.menu_open());
            assert!(shell.composer.inputs.focus.is_focused(window));
        });
        open(cx);
        cx.simulate_input("second");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let menu = view.read(cx).composer.config.menu.as_ref().unwrap();
            assert_eq!(menu.rows, [Row::Model(1)]);
        });
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let shell = view.read(cx);
            assert!(shell.composer_choice(ConfigField::Model) == Some(&models()[1].0));
            assert!(!shell.composer.config.menu_open());
        });
        open(cx);
        let track = cx.debug_bounds("picker-track").unwrap();
        let rail = cx.debug_bounds("picker-rail").unwrap();
        let first = cx.debug_bounds("picker-stop-0").unwrap();
        let last = cx.debug_bounds("picker-stop-2").unwrap();
        assert!(rail.left() < first.center().x - px(2.));
        assert!(rail.right() > last.center().x + px(2.));
        assert_eq!(first.center().y, rail.center().y);
        assert_eq!(last.center().y, rail.center().y);
        cx.simulate_click(track.center(), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let shell = view.read(cx);
            assert!(
                shell.composer_choice(ConfigField::Thinking)
                    == Some(&Choice::Thinking("medium".into()))
            );
            assert!(shell.composer.config.menu_open());
            assert!(shell.session.is_none() && !shell.creation.in_flight());
            assert_eq!(
                shell.drafts.get(&shell.draft_key()).unwrap().input.text,
                "draft"
            );
        });
        for (stop, level) in [("picker-stop-0", "low"), ("picker-stop-2", "high")] {
            let bounds = cx.debug_bounds(stop).unwrap();
            cx.simulate_click(bounds.center(), Default::default());
            cx.run_until_parked();
            cx.update(|_, cx| {
                assert!(view.read(cx).composer.config.menu_open());
                assert!(
                    view.read(cx).composer_choice(ConfigField::Thinking)
                        == Some(&Choice::Thinking(level.into()))
                );
            });
        }
        let label = cx.debug_bounds("picker-level").unwrap();
        cx.simulate_click(label.center(), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(view.read(cx).composer.config.menu_open());
            assert!(
                view.read(cx).composer_choice(ConfigField::Thinking)
                    == Some(&Choice::Thinking("low".into()))
            );
        });
        cx.simulate_click(gpui::point(px(4.), px(4.)), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert!(!view.read(cx).composer.config.menu_open()));
    }
}
