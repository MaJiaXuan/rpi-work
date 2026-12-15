//! GPUI outlets and host actions for registered desktop plugins.
#[cfg(unix)]
mod chromium;
mod interactive;
mod project_entries;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyElement, ClipboardItem, Context, Div, FocusHandle, SharedString, Task, Window, div,
    prelude::*, px,
};
use serde_json::Value;
use work_host::plugins::Preferences;
use work_plugin_api::{
    Contribution, UiAction, UiField, UiIcon, UiMetric, UiScope, UiSlot,
    slots::{HOST_SLOT_OWNER, SlotComponentId, SlotManifest, SlotMountId, SlotResolver},
};
use work_viewmodel::{
    conversation::markdown::MarkdownView,
    observability::metrics::{Context as Usage, Metrics},
};

use super::super::{Overlay, Shell, static_html, tool_progress::Progress};

pub(super) const HOST_OUTLETS: &[(UiSlot, &str)] = &[
    (UiSlot::HomeCards, "home-cards"),
    (UiSlot::SidebarFooterActions, "sidebar-footer"),
    (UiSlot::ComposerControls, "composer-controls"),
    (UiSlot::SessionRowMenu, "session-row-menu"),
    (UiSlot::SessionTitleView, "session-view"),
    (UiSlot::InspectorMenu, "inspector-menu"),
    (UiSlot::MarkdownCodeBlock, "markdown-code-block"),
    (UiSlot::MarkdownCodeAfter, "markdown-code-after"),
];

fn action_icon_path(icon: UiIcon) -> &'static str {
    match icon {
        UiIcon::Clock => "clock",
        UiIcon::ChartColumn => "chart-column",
        UiIcon::Workflow => "workflow",
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::shell) struct Key {
    pub plugin: String,
    pub contribution: String,
}

#[derive(Clone, PartialEq)]
pub(in crate::shell) struct ProjectDestination {
    slot: UiSlot,
    source: Key,
    revision: u64,
    target: String,
    pub title: String,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Binding {
    scope: UiScope,
    node: String,
    project: Option<String>,
    session: Option<String>,
}

impl Binding {
    fn follows_session(&self) -> bool {
        matches!(
            self.scope,
            UiScope::Device | UiScope::Project | UiScope::SessionMaybe
        )
    }

    fn same_optional_workspace(&self, next: &Self) -> bool {
        self.scope == UiScope::SessionMaybe
            && next.scope == self.scope
            && self.node == next.node
            && (self.project == next.project || self.project.is_none())
    }

    fn extends_optional_binding(&self, next: &Self) -> bool {
        self.same_optional_workspace(next)
            && ((self.session.is_none() && next.session.is_some())
                || (self.session == next.session
                    && self.project.is_none()
                    && next.project.is_some()))
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(in crate::shell) struct Surface {
    key: Key,
    binding: Binding,
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct Root {
    component: Key,
    binding: Binding,
    key: Option<String>,
}

#[derive(Default)]
pub(super) struct NestedState(RefCell<NestedFrame>);

#[derive(Default)]
struct NestedFrame {
    resolver: SlotResolver,
    registrations: HashMap<String, (String, SlotManifest)>,
    roots: HashMap<Root, SlotMountId>,
    visible: HashSet<Root>,
    children: HashMap<SlotMountId, Binding>,
    visible_children: HashSet<SlotMountId>,
}

impl NestedState {
    pub(super) fn register(&mut self, registrations: HashMap<String, (String, SlotManifest)>) {
        let frame = self.0.get_mut();
        for plugin in frame.registrations.keys() {
            if !registrations.contains_key(plugin) {
                frame.resolver.remove_plugin(plugin);
            }
        }
        for (plugin, registration) in &registrations {
            if frame.registrations.get(plugin) != Some(registration) {
                let _ = frame.resolver.set_plugin(plugin, registration.1.clone());
            }
        }
        frame.registrations = registrations;
        frame
            .roots
            .retain(|_, mount| frame.resolver.is_mounted(*mount));
        frame
            .children
            .retain(|mount, _| frame.resolver.is_mounted(*mount));
    }

    pub(super) fn begin_frame(&mut self) {
        let frame = self.0.get_mut();
        frame.visible.clear();
        frame.visible_children.clear();
    }

    pub(super) fn end_frame(&mut self) {
        let frame = self.0.get_mut();
        frame.roots.retain(|root, mount| {
            let visible = frame.visible.contains(root);
            if !visible {
                frame.resolver.unmount(*mount);
            }
            visible
        });
        frame.children.retain(|id, _| {
            let visible = frame.visible_children.contains(id);
            if !visible && frame.resolver.is_mounted(*id) {
                frame.resolver.unmount(*id);
            }
            visible && frame.resolver.is_mounted(*id)
        });
    }

    fn root(frame: &mut NestedFrame, root: Root) -> Option<SlotMountId> {
        let mount = if let Some(mount) = frame.roots.get(&root) {
            *mount
        } else {
            let previous = if root.binding.scope == UiScope::SessionMaybe {
                let mut no_session = root.clone();
                no_session.binding.session = None;
                let mut no_project = root.clone();
                no_project.binding.project = None;
                let mut unbound = no_project.clone();
                unbound.binding.session = None;
                [no_session, no_project, unbound]
                    .into_iter()
                    .find_map(|old| {
                        old.binding
                            .extends_optional_binding(&root.binding)
                            .then(|| frame.roots.remove(&old))
                            .flatten()
                    })
            } else {
                None
            };
            let mount = match previous {
                Some(mount) => mount,
                None => frame
                    .resolver
                    .mount_root(SlotComponentId {
                        plugin: root.component.plugin.clone(),
                        component: root.component.contribution.clone(),
                    })
                    .ok()?,
            };
            frame.roots.insert(root.clone(), mount);
            mount
        };
        frame.visible.insert(root);
        Some(mount)
    }

    fn is_mounted(&self, mount: SlotMountId) -> bool {
        self.0.borrow().resolver.is_mounted(mount)
    }
}

#[derive(Default)]
pub(in crate::shell) struct State {
    pub inspector: Option<Surface>,
    browser_target: Option<BrowserTarget>,
    project_action: Option<String>,
    project_entries: project_entries::Entries,
    #[cfg(feature = "agent-flow-preview")]
    session_links: HashMap<(Key, String, String), (u64, String)>,
    // Closing a tab only affects this workbench. Keep its openPanel target registered.
    closed_tabs: HashSet<Key>,
    inspector_document: Option<InspectorDocument>,
    pub settings: Option<Surface>,
    menu: Option<(Binding, String)>,
    view_trigger: OnceCell<FocusHandle>,
    inspector_trigger: OnceCell<FocusHandle>,
    pub(in crate::shell) view_menu: bool,
    pub(in crate::shell) inspector_menu: bool,
    pub(in crate::shell) pinned: bool,
    usage: OnceCell<(Usage, Metrics)>,
    error: Option<String>,
    pub(in crate::shell) saving: bool,
}

struct BrowserTarget {
    id: u64,
    navigation: u64,
    revision: u64,
    epoch: u64,
    origin: String,
    key: Key,
}

struct InspectorDocument {
    surface: Surface,
    revision: u64,
    navigation: u64,
    request: Arc<()>,
    result: Option<Result<Option<Document>, String>>,
    #[cfg(unix)]
    chromium: Option<gpui::Entity<chromium::View>>,
    _load: Task<()>,
}

enum Document {
    Static(MarkdownView),
    Interactive(Box<interactive::Panel>),
}

impl State {
    pub(in crate::shell) fn close_inspector(&mut self) {
        self.inspector = None;
        self.browser_target = None;
        self.project_action = None;
        self.project_entries.reset_selection();
        self.inspector_document = None;
        self.inspector_menu = false;
        self.pinned = false;
    }

    pub(in crate::shell) fn suspend_inspector(&mut self) {
        if let Some(document) = &mut self.inspector_document {
            document.sync_mount(false);
        }
    }

    pub(in crate::shell) fn suspend_scoped_inspector(&mut self, project_changed: bool) {
        if project_changed {
            self.project_entries = Default::default();
            self.project_action = None;
        }
        self.view_menu = false;
        self.inspector_menu = false;
        if self.inspector.as_ref().is_some_and(|surface| {
            surface.binding.project.is_some()
                && (project_changed || !surface.binding.follows_session())
        }) {
            self.suspend_inspector();
        }
    }

    pub(in crate::shell) fn dismiss_header_menu(&mut self, window: &mut Window) -> bool {
        let trigger = if std::mem::take(&mut self.inspector_menu) {
            &self.inspector_trigger
        } else if std::mem::take(&mut self.view_menu) {
            &self.view_trigger
        } else {
            return false;
        };
        if let Some(focus) = trigger.get() {
            focus.focus(window);
        }
        true
    }

    pub(in crate::shell) fn close_message_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }
}

#[derive(Clone, Copy, Default)]
pub(in crate::shell) struct Input<'a> {
    pub instance: Option<&'a str>,
    pub message: Option<&'a str>,
    pub tool: Option<&'a str>,
}

#[derive(Clone, Copy, Default)]
struct NestedInput<'a> {
    key: Option<&'a str>,
    session_row: Option<&'a str>,
    tool_progress: Option<Progress>,
}

struct MessageInput {
    row: String,
    text: Option<String>,
}

#[derive(Clone, Default)]
pub(in crate::shell) struct DevicePreferences(pub Preferences);

impl gpui::Global for DevicePreferences {}

pub(super) struct Entry<'a> {
    pub plugin: &'a str,
    pub view: &'a Contribution,
}

impl Entry<'_> {
    fn key(&self) -> Key {
        let Contribution::Ui { id, .. } = self.view else {
            unreachable!("only UI contributions are indexed")
        };
        Key {
            plugin: self.plugin.to_owned(),
            contribution: id.clone(),
        }
    }
}

impl Shell {
    fn plugin_binding(&self, scope: UiScope) -> Option<Binding> {
        self.plugin_binding_for(scope, self.project, self.session)
    }

    fn plugin_binding_for(
        &self,
        scope: UiScope,
        project: Option<usize>,
        session: Option<usize>,
    ) -> Option<Binding> {
        if scope == UiScope::Device {
            return Some(Binding {
                scope,
                node: String::new(),
                project: None,
                session: None,
            });
        }
        let project = project
            .and_then(|index| self.snapshot.projects.get(index))
            .filter(|project| !project.removed)
            .map(|project| project.id.clone());
        if project.is_none() && scope != UiScope::SessionMaybe {
            return None;
        }
        let session = if matches!(scope, UiScope::Session | UiScope::SessionMaybe) {
            session
                .and_then(|index| self.snapshot.sessions.get(index))
                .filter(|session| {
                    !session.deleted
                        && (project.as_ref() == Some(&session.project_id)
                            || (scope == UiScope::SessionMaybe && project.is_none()))
                })
                .map(|session| session.id.clone())
        } else {
            None
        };
        if scope == UiScope::Session && session.is_none() {
            return None;
        }
        let node = self
            .snapshot
            .node_id
            .as_ref()
            .unwrap_or(&self.snapshot.node)
            .clone();
        Some(Binding {
            scope,
            node,
            project,
            session,
        })
    }

    fn plugin_surface(&self, surface: &Surface, slot: UiSlot) -> Option<Entry<'_>> {
        let entry = self.desktop_plugins.entry(&surface.key, slot)?;
        let Contribution::Ui { scope, .. } = entry.view else {
            return None;
        };
        (self.plugin_binding(*scope)? == surface.binding).then_some(entry)
    }

    fn plugin_metric(&self, metric: UiMetric) -> Option<String> {
        let (context, metrics) = self.plugin_ui.usage.get_or_init(|| {
            let (context, metrics, _) = self.composer_usage();
            (context, metrics)
        });
        match metric {
            UiMetric::InputTokens => metrics.input.map(|value| super::super::tokens(Some(value))),
            UiMetric::OutputTokens => metrics
                .output
                .map(|value| super::super::tokens(Some(value))),
            UiMetric::ContextPercent => context
                .percent
                .map(|value| super::super::percent(Some(value))),
        }
    }

    pub(in crate::shell) fn plugin_items(
        &self,
        slot: UiSlot,
        input: Input<'_>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        self.plugin_items_with_default(slot, input, Vec::new(), cx)
    }

    pub(in crate::shell) fn plugin_items_with_default(
        &self,
        slot: UiSlot,
        input: Input<'_>,
        mut elements: Vec<AnyElement>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        elements.extend(self.desktop_plugins.entries(slot).filter_map(|entry| {
            let Contribution::Ui {
                title,
                scope,
                text,
                metric,
                tool,
                icon,
                action,
                ..
            } = entry.view
            else {
                return None;
            };
            let binding = if slot == UiSlot::SessionRowMenu {
                self.session_row_plugin_binding(*scope, input.instance?)?
            } else {
                self.plugin_binding(*scope)?
            };
            if tool.as_deref().is_some_and(|name| Some(name) != input.tool)
                || (matches!(action, Some(UiAction::CopyMessage {}))
                    && input.message.is_none_or(|text| text.trim().is_empty()))
            {
                return None;
            }
            let key = entry.key();
            if slot == UiSlot::InspectorTabs && self.plugin_ui.closed_tabs.contains(&key) {
                return None;
            }
            let id = SharedString::from(format!(
                "plugin/{}/{}/{}",
                key.plugin,
                key.contribution,
                input.instance.unwrap_or_default()
            ));
            let value = metric.and_then(|metric| self.plugin_metric(metric));
            if metric.is_some() && value.is_none() && text.is_none() && action.is_none() {
                return None;
            }
            let clickable = action.is_some() || slot == UiSlot::InspectorTabs;
            let palette = self.palette;
            let title = title.clone();
            let label = match value {
                Some(value) => format!("{title} · {value}"),
                None => title,
            };
            let palette_line = palette.line;
            let compact = matches!(
                slot,
                UiSlot::SidebarEntries
                    | UiSlot::SidebarRailActions
                    | UiSlot::SidebarFooterActions
                    | UiSlot::ComposerActions
                    | UiSlot::ComposerFooterItems
                    | UiSlot::ConversationMessageActions
                    | UiSlot::InspectorTabs
                    | UiSlot::BrowserToolbar
                    | UiSlot::BrowserMenu
                    | UiSlot::SettingsMenuItems
                    | UiSlot::SessionRowMenu
                    | UiSlot::SessionTitleView
                    | UiSlot::InspectorMenu
                    | UiSlot::ComposerControls
                    | UiSlot::MarkdownCodeBlock
                    | UiSlot::MarkdownCodeAfter
            );
            let caption = text
                .as_ref()
                .map(|text| self.text(text.clone(), 12.0, palette.muted));
            let selected = slot == UiSlot::InspectorTabs
                && self
                    .plugin_ui
                    .inspector
                    .as_ref()
                    .is_some_and(|surface| surface.key == key && surface.binding == binding);
            let revision = (
                self.desktop_plugins.archives.revision,
                self.navigation_revision,
            );
            let row = input.instance.filter(|_| {
                matches!(
                    slot,
                    UiSlot::ConversationMessageActions | UiSlot::SessionRowMenu
                )
            });
            let message = row.map(|row| {
                let text = matches!(action, Some(UiAction::CopyMessage {}))
                    .then(|| input.message.unwrap_or_default().to_owned());
                MessageInput {
                    row: row.to_owned(),
                    text,
                }
            });
            let nested = if slot == UiSlot::InspectorTabs {
                Vec::new()
            } else {
                self.plugin_nested(
                    &key,
                    &binding,
                    input.instance,
                    NestedInput {
                        key: input.tool.or(input.instance),
                        session_row: (slot == UiSlot::SessionRowMenu)
                            .then_some(input.instance)
                            .flatten(),
                        tool_progress: None,
                    },
                    cx,
                )
            };
            let close = (slot == UiSlot::InspectorTabs)
                .then(|| self.plugin_tab_close_button(key.clone(), &label, cx));
            let children = if slot == UiSlot::SidebarEntries {
                self.sidebar_children(&key, &binding, action.as_ref(), cx)
            } else {
                Vec::new()
            };
            let element = if clickable {
                let button = if let Some(icon) = icon {
                    let icon_path = action_icon_path(*icon);
                    let target = match action {
                        Some(UiAction::OpenPanel { target }) => {
                            self.plugin_ui.inspector.as_ref().zip(Some(target))
                        }
                        Some(UiAction::OpenSettings { target }) => {
                            self.plugin_ui.settings.as_ref().zip(Some(target))
                        }
                        _ => None,
                    };
                    let active = target.is_some_and(|(surface, target)| {
                        surface.key.plugin == key.plugin && surface.key.contribution == *target
                    });
                    let (area, size) = if slot == UiSlot::BrowserToolbar {
                        ("browser", 26.0)
                    } else if slot == UiSlot::ComposerActions {
                        ("composer", 28.0)
                    } else {
                        ("rail", 34.0)
                    };
                    let button = self
                        .button_frame(id)
                        .debug_selector(|| format!("plugin-{area}/{icon_path}/{label}"))
                        .size(px(size))
                        .px_0()
                        .hover(move |button| button.bg(palette.hover))
                        .when(active, |button| button.bg(palette.hover))
                        .child(super::super::icon(icon_path, 16.0, palette.muted));
                    self.navigation_tooltip(
                        self.navigation_control(button, self.plugin_keyboard_enabled(slot)),
                        label,
                    )
                } else if matches!(slot, UiSlot::InspectorMenu | UiSlot::BrowserMenu) {
                    self.inspector_menu_item(id, "blocks", label)
                } else {
                    self.button_frame(id)
                        .justify_start()
                        .min_w_0()
                        .tab_index(0)
                        .tab_stop(self.plugin_keyboard_enabled(slot))
                        .focus(move |button| button.border_color(palette_line))
                        .when(slot == UiSlot::InspectorTabs, |button| {
                            self.navigation_tooltip(
                                button.hover(move |button| button.bg(palette.subtle)),
                                label.clone(),
                            )
                        })
                        .child(
                            self.text(label, if compact { 12.0 } else { 14.0 }, palette.text)
                                .when(slot == UiSlot::InspectorTabs, |text| {
                                    text.max_w(px(150.)).truncate()
                                }),
                        )
                };
                button
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        let surface = Surface {
                            key: key.clone(),
                            binding: binding.clone(),
                        };
                        shell.invoke_plugin(surface, slot, revision, message.as_ref(), window, cx);
                    }))
                    .into_any_element()
            } else {
                self.text(label, if compact { 12.0 } else { 14.0 }, palette.text)
                    .into_any_element()
            };
            Some(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap_1()
                    .when(slot == UiSlot::InspectorTabs, |tab| {
                        tab.flex_row()
                            .flex_none()
                            .items_center()
                            .gap_0()
                            .rounded(px(6.))
                            .when(selected, |tab| tab.bg(palette.hover))
                    })
                    .when(!compact, |card| {
                        card.w_full()
                            .px_3()
                            .py_2()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(palette.line)
                    })
                    .child(element)
                    .children(children)
                    .children(close)
                    .when(!compact, |card| card.children(caption))
                    .children(nested)
                    .into_any_element(),
            )
        }));
        self.render_host_slot(slot, input, elements, cx)
    }

    fn render_host_slot(
        &self,
        outlet: UiSlot,
        input: Input<'_>,
        elements: Vec<AnyElement>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.desktop_plugins.has_host_slots {
            return elements;
        }
        let Some((_, slot)) = HOST_OUTLETS.iter().find(|(slot, _)| *slot == outlet) else {
            return elements;
        };
        let binding = if outlet == UiSlot::SessionRowMenu {
            input
                .instance
                .and_then(|id| self.session_row_plugin_binding(UiScope::Session, id))
        } else {
            self.plugin_binding(UiScope::SessionMaybe)
                .or_else(|| self.plugin_binding(UiScope::Device))
        };
        let Some(binding) = binding else {
            return elements;
        };
        let context = NestedInput {
            key: input.tool.or(input.instance),
            session_row: (outlet == UiSlot::SessionRowMenu)
                .then_some(input.instance)
                .flatten(),
            tool_progress: None,
        };
        self.render_named_host_slot(slot, binding, input.instance, context, elements, cx)
    }

    pub(in crate::shell) fn plugin_tool_message_slot(
        &self,
        slot: &str,
        input: Input<'_>,
        progress: Option<Progress>,
        elements: Vec<AnyElement>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.desktop_plugins.has_host_slots {
            return elements;
        }
        let Some(binding) = self.plugin_binding(UiScope::Session) else {
            return elements;
        };
        let context = NestedInput {
            key: input.tool,
            tool_progress: progress,
            ..Default::default()
        };
        self.render_named_host_slot(slot, binding, input.instance, context, elements, cx)
    }

    fn render_named_host_slot(
        &self,
        slot: &str,
        binding: Binding,
        instance: Option<&str>,
        input: NestedInput<'_>,
        elements: Vec<AnyElement>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let root = Root {
            component: Key {
                plugin: HOST_SLOT_OWNER.into(),
                contribution: slot.into(),
            },
            binding,
            key: instance.map(str::to_owned),
        };
        let mut frame = self.desktop_plugins.nested.0.borrow_mut();
        let Some(mount) = NestedState::root(&mut frame, root) else {
            return elements;
        };
        self.render_nested_slot(mount, slot, input, &mut frame, elements, cx)
    }

    fn plugin_nested(
        &self,
        root: &Key,
        binding: &Binding,
        instance: Option<&str>,
        input: NestedInput<'_>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let catalog = &self.desktop_plugins;
        let component = SlotComponentId {
            plugin: root.plugin.clone(),
            component: root.contribution.clone(),
        };
        if catalog.nested_slots(&component).next().is_none() {
            return Vec::new();
        }
        let root = Root {
            component: root.clone(),
            binding: binding.clone(),
            key: instance.map(str::to_owned),
        };
        let mut frame = catalog.nested.0.borrow_mut();
        let Some(mount) = NestedState::root(&mut frame, root) else {
            return Vec::new();
        };
        self.render_nested_slots(&component, mount, input, &mut frame, cx)
    }

    fn render_nested_slots(
        &self,
        component: &SlotComponentId,
        mount: SlotMountId,
        input: NestedInput<'_>,
        frame: &mut NestedFrame,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        self.desktop_plugins
            .nested_slots(component)
            .flat_map(|slot| self.render_nested_slot(mount, slot, input, frame, Vec::new(), cx))
            .collect()
    }

    fn render_nested_slot(
        &self,
        mount: SlotMountId,
        slot: &str,
        input: NestedInput<'_>,
        frame: &mut NestedFrame,
        mut normal: Vec<AnyElement>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        use work_plugin_api::slots::SlotContent;
        let bind = |scope| match input.session_row {
            Some(row) => self.session_row_plugin_binding(scope, row),
            None => self.plugin_binding(scope),
        };
        let eligible = |plugin: &str, component: &str| {
            let key = Key {
                plugin: plugin.to_owned(),
                contribution: component.to_owned(),
            };
            self.desktop_plugins
                .entry(&key, UiSlot::NestedComponents)
                .is_some_and(|entry| {
                    matches!(entry.view, Contribution::Ui { scope, tool_progress_style, .. }
                        if bind(*scope).is_some()
                            && (tool_progress_style.is_none() || input.tool_progress.is_some()))
                })
        };
        let Ok(resolved) = frame
            .resolver
            .resolve_filtered(mount, slot, input.key, eligible)
        else {
            return normal;
        };
        let mut render = |placement: &work_plugin_api::slots::SlotPlacement| {
            let target = &placement.component;
            let component = Key {
                plugin: target.plugin.clone(),
                contribution: target.component.clone(),
            };
            let entry = self
                .desktop_plugins
                .entry(&component, UiSlot::NestedComponents)?;
            let Contribution::Ui {
                title,
                text,
                scope,
                metric,
                action,
                tool_progress_style,
                ..
            } = entry.view
            else {
                return None;
            };
            let binding = bind(*scope)?;
            let mut child = frame
                .resolver
                .mount_child_filtered(mount, slot, input.key, &placement.contribution, eligible)
                .ok()?;
            if frame.children.get(&child).is_some_and(|previous| {
                *previous != binding && !previous.extends_optional_binding(&binding)
            }) {
                frame.resolver.unmount(child);
                child = frame
                    .resolver
                    .mount_child_filtered(mount, slot, input.key, &placement.contribution, eligible)
                    .ok()?;
            }
            frame.children.insert(child, binding.clone());
            frame.visible_children.insert(child);
            if let Some(style) = tool_progress_style {
                return input
                    .tool_progress
                    .map(|progress| progress.render(self, *style));
            }
            let title = metric
                .and_then(|metric| self.plugin_metric(metric))
                .map_or_else(|| title.clone(), |value| format!("{title} · {value}"));
            let heading = if action.is_some() {
                let source = Surface {
                    key: component,
                    binding,
                };
                let revision = (
                    self.desktop_plugins.archives.revision,
                    self.navigation_revision,
                );
                let row = input.session_row.map(|row| MessageInput {
                    row: row.to_owned(),
                    text: None,
                });
                self.button(
                    SharedString::from(format!("nested-plugin/{child:?}")),
                    &title,
                )
                .tab_index(0)
                .tab_stop(self.plugin_keyboard_enabled(UiSlot::NestedComponents))
                .on_click(cx.listener(move |shell, _, window, cx| {
                    if shell.desktop_plugins.nested.is_mounted(child) {
                        shell.invoke_plugin(
                            source.clone(),
                            UiSlot::NestedComponents,
                            revision,
                            row.as_ref(),
                            window,
                            cx,
                        );
                    }
                }))
                .into_any_element()
            } else {
                self.text(title, 12.0, self.palette.text).into_any_element()
            };
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading)
                    .children(
                        text.as_ref()
                            .map(|text| self.text(text.clone(), 12.0, self.palette.muted)),
                    )
                    .children(self.render_nested_slots(target, child, input, frame, cx)),
            )
        };
        match resolved.content {
            SlotContent::Add(items) => normal.extend(
                items
                    .iter()
                    .filter_map(&mut render)
                    .map(IntoElement::into_any_element),
            ),
            SlotContent::Replace(item) => {
                if let Some(replacement) = render(&item) {
                    normal = vec![replacement.into_any_element()];
                }
            }
        }
        for wrapper in resolved.wrappers.iter().rev() {
            if let Some(wrapper) = render(wrapper) {
                normal = vec![
                    wrapper
                        .p_2()
                        .border_1()
                        .border_color(self.palette.line)
                        .children(normal)
                        .into_any_element(),
                ];
            }
        }
        normal
    }

    pub(in crate::shell) fn plugin_group(
        &self,
        id: &'static str,
        slot: UiSlot,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let items = self.plugin_items(slot, Input::default(), cx);
        if items.is_empty() {
            return None;
        }
        let group = div().id(id).flex().min_w_0().gap_1();
        let group = match slot {
            UiSlot::ComposerActions | UiSlot::ComposerFooterItems => {
                group.items_center().max_w(px(240.0)).overflow_x_scroll()
            }
            UiSlot::SidebarRailActions => group
                .flex_col()
                .items_center()
                .gap(px(5.0))
                .max_h(px(112.0))
                .overflow_y_scroll(),
            UiSlot::SidebarEntries => group.flex_col().max_h(px(174.)).overflow_y_scroll(),
            UiSlot::HomeCards => group
                .flex_col()
                .w_full()
                .max_w(px(540.0))
                .max_h(px(180.0))
                .overflow_y_scroll(),
            _ => group.flex_col().max_h(px(90.0)).overflow_y_scroll(),
        };
        Some(group.children(items).into_any_element())
    }

    fn plugin_keyboard_enabled(&self, slot: UiSlot) -> bool {
        match slot {
            UiSlot::SettingsMenuItems => self.settings_plugin_open(),
            UiSlot::SessionRowMenu => self.navigation.session_menu.is_some(),
            UiSlot::InspectorTabs
            | UiSlot::InspectorMenu
            | UiSlot::BrowserToolbar
            | UiSlot::BrowserMenu => self.project_keyboard_enabled(),
            UiSlot::SidebarEntries | UiSlot::SidebarRailActions | UiSlot::SidebarFooterActions => {
                self.navigation_keyboard_enabled()
                    && self.layout.overlay != Some(Overlay::Inspector)
            }
            _ => self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
        }
    }

    fn plugin_views_available(&self) -> bool {
        let slot = UiSlot::SessionTitleView;
        let has_direct = self.desktop_plugins.entries(slot).any(|entry| {
            matches!(entry.view, Contribution::Ui { scope, .. } if self.plugin_binding(*scope).is_some())
        });
        let has_nested = self.desktop_plugins.nested.0.borrow().registrations.iter().any(|(plugin, (_, manifest))| {
            manifest.contributions.iter().any(|placement| {
                work_plugin_api::canonical_plugin_id(&placement.target.owner) == HOST_SLOT_OWNER
                    && placement.target.slot == "session-view" && placement.key.is_none()
                    && self.desktop_plugins.entry(&Key { plugin: plugin.clone(), contribution: placement.component.clone() }, UiSlot::NestedComponents)
                        .is_some_and(|entry| matches!(entry.view, Contribution::Ui { scope, .. } if self.plugin_binding(*scope).is_some()))
            })
        });
        has_direct || has_nested
    }

    pub(in crate::shell) fn plugin_view_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.plugin_views_available()
            .then(|| self.plugin_header_menu(UiSlot::SessionTitleView, cx))
    }

    fn plugin_tab_close_button(&self, key: Key, title: &str, cx: &Context<Self>) -> AnyElement {
        let id = SharedString::from(format!(
            "close-plugin-tab/{}/{}",
            key.plugin, key.contribution
        ));
        let button = self
            .button(id.clone(), "")
            .debug_selector(|| id.to_string())
            .w(px(24.))
            .px_0()
            .child(crate::icons::icon("x", 14., self.palette.muted));
        self.navigation_tooltip(
            self.navigation_control(button, self.project_keyboard_enabled()),
            format!("{} · {title}", self.tr("关闭插件标签", "Close Plugin Tab")),
        )
        .on_click(cx.listener(move |shell, _, window, cx| {
            shell.close_plugin_tab(&key, window, cx);
        }))
        .into_any_element()
    }

    fn closed_plugin_tabs(&self) -> impl Iterator<Item = (&str, Surface)> {
        self.desktop_plugins
            .entries(UiSlot::InspectorTabs)
            .filter_map(|entry| {
                let Contribution::Ui { title, scope, .. } = entry.view else {
                    return None;
                };
                let key = entry.key();
                if !self.plugin_ui.closed_tabs.contains(&key) {
                    return None;
                }
                Some((
                    title.as_str(),
                    Surface {
                        key,
                        binding: self.plugin_binding(*scope)?,
                    },
                ))
            })
    }

    // Keep the original native page visible beside a panel opened from that page only.
    pub(in crate::shell) fn plugin_browser_tab(&self) -> Option<u64> {
        #[cfg(unix)]
        if self
            .plugin_ui
            .inspector_document
            .as_ref()
            .is_some_and(|d| d.chromium.is_some())
        {
            return None;
        }
        let target = self.plugin_ui.browser_target.as_ref()?;
        let doc = self.plugin_ui.inspector_document.as_ref()?;
        if !matches!(&doc.result, Some(Ok(Some(Document::Interactive(panel)))) if panel.uses_browser_tab())
        {
            return None;
        }
        (self.plugin_ui.inspector.as_ref()?.key == target.key
            && target.revision == self.desktop_plugins.archives.revision
            && target.navigation == self.navigation_revision
            && self.files.tab.browser_id() == Some(target.id))
        .then_some(target.id)
    }

    pub(in crate::shell) fn plugin_browser_bound(&self, id: u64) -> bool {
        self.plugin_browser_tab() == Some(id)
            && self
                .plugin_ui
                .browser_target
                .as_ref()
                .is_some_and(|target| {
                    target.epoch == self.browser.automation_epoch
                        && self.browser_origin(id).as_ref() == Some(&target.origin)
                })
    }

    pub(in crate::shell) fn plugin_inspector_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        (self.plugin_ui.inspector.is_some()
            || (self.selected_browser_tab().is_some()
                && self
                    .desktop_plugins
                    .entries(UiSlot::BrowserMenu)
                    .next()
                    .is_some())
            || (!self.plugin_ui.closed_tabs.is_empty()
                && self.closed_plugin_tabs().next().is_some()))
        .then(|| self.plugin_header_menu(UiSlot::InspectorMenu, cx))
    }

    fn inspector_menu_item(
        &self,
        id: impl Into<SharedString>,
        icon: &'static str,
        label: impl Into<SharedString>,
    ) -> gpui::Stateful<Div> {
        let id = id.into();
        let palette = self.palette;
        self.button(id.clone(), "")
            .debug_selector(|| id.to_string())
            .w_full()
            .justify_start()
            .gap_2()
            .tab_index(0)
            .tab_stop(self.project_keyboard_enabled())
            .focus(move |item| item.bg(palette.hover))
            .child(crate::icons::icon(icon, 14., palette.muted))
            .child(
                self.text(label, 13., palette.text)
                    .debug_selector(|| format!("{id}-label"))
                    .min_w_0()
                    .truncate(),
            )
    }

    fn plugin_header_menu(&self, slot: UiSlot, cx: &Context<Self>) -> AnyElement {
        let inspector = slot == UiSlot::InspectorMenu;
        let (id, menu_id, open, trigger) = if inspector {
            (
                "plugin-panel-menu",
                "plugin-panel-menu-content",
                self.plugin_ui.inspector_menu,
                &self.plugin_ui.inspector_trigger,
            )
        } else {
            (
                "plugin-title-view",
                "plugin-title-view-menu",
                self.plugin_ui.view_menu,
                &self.plugin_ui.view_trigger,
            )
        };
        let enabled = if inspector {
            self.project_keyboard_enabled()
        } else {
            self.plugin_keyboard_enabled(slot)
        };
        let trigger = trigger
            .get_or_init(|| cx.focus_handle())
            .clone()
            .tab_index(0)
            .tab_stop(enabled);
        let pinned = self.plugin_ui.pinned;
        let button = if inspector {
            let hover = self.palette.hover;
            self.icon_button(id, "ellipsis", 26.)
                .tab_index(0)
                .tab_stop(enabled)
                .focus(move |button| button.bg(hover))
                .when(open, |button| button.bg(hover))
                .when(!open, |button| {
                    self.navigation_tooltip(button, self.tr("插件标签菜单", "Plugin Tab Menu"))
                })
        } else {
            self.navigation_control(self.button(id, self.tr("视图", "View")), enabled)
        };
        div()
            .relative()
            .occlude()
            .child(
                button
                    .debug_selector(|| id.to_string())
                    .track_focus(&trigger)
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.plugin_ui.inspector_menu = inspector && !open;
                        shell.plugin_ui.view_menu = !inspector && !open;
                        cx.notify();
                    })),
            )
            .when(open, |control| {
                let bounds = Rc::new(Cell::new(None::<gpui::Bounds<gpui::Pixels>>));
                let trigger_bounds = bounds.clone();
                let popup = div()
                    .id(menu_id)
                    .absolute()
                    .top_full()
                    .right_0()
                    .when(inspector, |menu| {
                        menu.w(px(220.))
                            .mt_1()
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .p_1()
                            .rounded(px(10.))
                    })
                    .when(!inspector, |menu| menu.w(px(180.)).p_2().rounded_md())
                    .bg(self.palette.bg)
                    .shadow_lg()
                    .border_1()
                    .border_color(self.palette.line)
                    .occlude()
                    .when(inspector && self.plugin_ui.inspector.is_some(), |menu| {
                        menu.child(
                            self.inspector_menu_item(
                                "plugin-panel-pin",
                                "pin",
                                if pinned {
                                    self.tr("取消固定", "Unpin")
                                } else {
                                    self.tr("固定到侧边", "Pin to side")
                                },
                            )
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    shell.plugin_ui.pinned = !pinned;
                                    shell.plugin_ui.dismiss_header_menu(window);
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            self.inspector_menu_item(
                                "plugin-panel-close-tab",
                                "x",
                                self.tr("关闭当前标签", "Close Current Tab"),
                            )
                            .on_click(cx.listener(
                                |shell, _, window, cx| {
                                    if let Some(key) =
                                        shell.plugin_ui.inspector.as_ref().map(|s| s.key.clone())
                                    {
                                        shell.close_plugin_tab(&key, window, cx);
                                    }
                                },
                            )),
                        )
                    })
                    .when(inspector && self.selected_browser_tab().is_some(), |menu| {
                        menu.children(self.plugin_items(UiSlot::BrowserMenu, Input::default(), cx))
                    })
                    .when(!inspector || self.plugin_ui.inspector.is_some(), |menu| {
                        menu.children(self.plugin_items(slot, Input::default(), cx))
                    })
                    .when(inspector, |menu| {
                        let mut closed = self.closed_plugin_tabs().peekable();
                        menu.when(
                            self.plugin_ui.inspector.is_some() && closed.peek().is_some(),
                            |menu| menu.child(div().h(px(1.)).mx_2().my_1().bg(self.palette.line)),
                        )
                        .children(closed.map(|(title, surface)| {
                            let key = &surface.key;
                            let item = self.inspector_menu_item(
                                format!("reopen-plugin-tab/{}/{}", key.plugin, key.contribution),
                                "rotate-ccw",
                                format!("{} · {title}", self.tr("重新打开", "Reopen")),
                            );
                            self.navigation_tooltip(item, title.to_owned())
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    if shell
                                        .plugin_surface(&surface, UiSlot::InspectorTabs)
                                        .is_some()
                                    {
                                        shell.show_plugin_panel(surface.clone(), window, cx);
                                    }
                                }))
                        }))
                    })
                    .on_mouse_down_out(cx.listener(
                        move |shell, event: &gpui::MouseDownEvent, _, cx| {
                            if !bounds
                                .get()
                                .is_some_and(|bounds| bounds.contains(&event.position))
                            {
                                if inspector {
                                    shell.plugin_ui.inspector_menu = false;
                                } else {
                                    shell.plugin_ui.view_menu = false;
                                }
                                cx.notify();
                            }
                        },
                    ));
                control
                    .on_children_prepainted(move |children, _, _| {
                        trigger_bounds.set(children.first().copied())
                    })
                    .child(gpui::deferred(popup).with_priority(3))
            })
            .into_any_element()
    }

    pub(in crate::shell) fn plugin_message_menu(
        &self,
        id: &str,
        text: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let slot = UiSlot::ConversationMessageActions;
        if !self.desktop_plugins.entries(slot).any(|entry| {
            !matches!(
                entry.view,
                Contribution::Ui {
                    action: Some(UiAction::CopyMessage {}),
                    ..
                }
            ) || !text.trim().is_empty()
        }) {
            return None;
        }
        let binding = self.plugin_binding(UiScope::Session)?;
        let key = (binding, id.to_owned());
        let open = self.plugin_ui.menu.as_ref() == Some(&key);
        let controls = if open {
            self.plugin_items(
                slot,
                Input {
                    instance: Some(id),
                    message: Some(text),
                    tool: None,
                },
                cx,
            )
        } else {
            Vec::new()
        };
        if open && controls.is_empty() {
            return None;
        }
        let button = self
            .button(
                SharedString::from(format!("plugin-message-actions/{id}")),
                self.tr("插件操作", "Plugin Actions"),
            )
            .tab_index(0)
            .tab_stop(self.navigation_keyboard_enabled() && self.layout.overlay.is_none())
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.plugin_ui.menu =
                    (shell.plugin_ui.menu.as_ref() != Some(&key)).then(|| key.clone());
                cx.notify();
            }));
        Some(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .mt_1()
                .child(button)
                .when(open, |menu| {
                    menu.child(div().flex().flex_wrap().gap_1().children(controls))
                })
                .into_any_element(),
        )
    }

    fn session_row_plugin_binding(&self, scope: UiScope, id: &str) -> Option<Binding> {
        let session = self
            .snapshot
            .sessions
            .iter()
            .position(|session| session.id == id && session.visible())?;
        let project = self.snapshot.projects.iter().position(|project| {
            !project.removed && project.id == self.snapshot.sessions[session].project_id
        });
        self.plugin_binding_for(scope, project, Some(session))
    }

    fn invoke_plugin(
        &mut self,
        source: Surface,
        slot: UiSlot,
        revision: (u64, u64),
        message: Option<&MessageInput>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (
            self.desktop_plugins.archives.revision,
            self.navigation_revision,
        ) != revision
        {
            return;
        }
        let from_session_row = slot == UiSlot::SessionRowMenu
            || (slot == UiSlot::NestedComponents && message.is_some());
        let entry = if from_session_row {
            let Some(input) = message.filter(|input| {
                self.navigation
                    .session_menu
                    .as_ref()
                    .is_some_and(|menu| menu.session_id == input.row)
            }) else {
                return;
            };
            self.desktop_plugins.entry(&source.key, slot).filter(|entry| {
                matches!(entry.view, Contribution::Ui { scope, .. }
                    if self.session_row_plugin_binding(*scope, &input.row).as_ref() == Some(&source.binding))
            })
        } else {
            if slot == UiSlot::ConversationMessageActions
                && message.is_none_or(|message| {
                    !self.plugin_ui.menu.as_ref().is_some_and(|(binding, row)| {
                        *binding == source.binding && *row == message.row
                    })
                })
            {
                return;
            }
            self.plugin_surface(&source, slot)
        };
        let Some(entry) = entry else { return };
        let Contribution::Ui { action, .. } = entry.view else {
            return;
        };
        let action = action.clone();
        self.plugin_ui.menu = None;
        self.plugin_ui.dismiss_header_menu(window);
        if from_session_row {
            let Some(menu) = self.navigation.session_menu.as_ref() else {
                return;
            };
            let index = menu.index;
            if self
                .snapshot
                .sessions
                .get(index)
                .is_none_or(|session| session.id != menu.session_id || !session.visible())
            {
                self.dismiss_session_menu(window);
                return;
            }
            self.dismiss_session_menu(window);
            if matches!(
                &action,
                Some(
                    UiAction::OpenPanel { .. }
                        | UiAction::OpenSettings { .. }
                        | UiAction::InsertDraft { .. }
                )
            ) {
                self.select_session(index, cx);
            }
        }
        if slot == UiSlot::InspectorTabs {
            self.show_plugin_panel(source, window, cx);
            return;
        }
        match action {
            Some(UiAction::OpenPanel { target }) => {
                if let Some(surface) =
                    self.resolve_plugin_target(source.key.plugin, target, UiSlot::InspectorTabs)
                {
                    if self.settings_plugin_open() {
                        self.close_settings(window, cx);
                    }
                    let target = if matches!(slot, UiSlot::BrowserToolbar | UiSlot::BrowserMenu) {
                        let Some(id) = self.selected_browser_tab() else {
                            return;
                        };
                        self.browser_origin(id).map(|origin| BrowserTarget {
                            id,
                            origin,
                            key: surface.key.clone(),
                            navigation: self.navigation_revision,
                            revision: self.desktop_plugins.archives.revision,
                            epoch: self.browser.automation_epoch,
                        })
                    } else {
                        None
                    };
                    self.show_plugin_panel(surface, window, cx);
                    self.plugin_ui.browser_target = target;
                }
            }
            Some(UiAction::OpenSettings { target }) => {
                if let Some(surface) =
                    self.resolve_plugin_target(source.key.plugin, target, UiSlot::SettingsSections)
                {
                    self.open_plugin_settings(surface, window, cx);
                }
            }
            Some(UiAction::InsertDraft { text }) => {
                if !self.append_plugin_draft(&text, cx) {
                    return;
                }
                self.dismiss_drawer(window);
                self.focus_composer(window);
            }
            Some(UiAction::CopyText { text }) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            Some(UiAction::CopyMessage {}) => {
                if let Some(text) = message.and_then(|message| message.text.as_ref()) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }
            }
            None => {}
        }
        cx.notify();
    }

    pub(in crate::shell) fn append_plugin_draft(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.project.is_none() || self.composer_is_marked() {
            return false;
        }
        let key = self.draft_key();
        let input = &mut self.drafts.edit(key).input;
        let end = input.text.len();
        let prefix = if end == 0 || input.text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        input.replace_completion(end..end, &format!("{prefix}{text}"));
        self.persist_drafts(cx.background_executor());
        true
    }

    pub(in crate::shell) fn resolve_plugin_target(
        &self,
        plugin: String,
        contribution: String,
        slot: UiSlot,
    ) -> Option<Surface> {
        let key = Key {
            plugin,
            contribution,
        };
        let entry = self.desktop_plugins.entry(&key, slot)?;
        let Contribution::Ui { scope, .. } = entry.view else {
            return None;
        };
        let binding = self.plugin_binding(*scope)?;
        Some(Surface { key, binding })
    }

    fn close_plugin_tab(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.plugin_ui.closed_tabs.insert(key.clone());
        if self
            .plugin_ui
            .inspector
            .as_ref()
            .is_some_and(|active| active.key == *key)
        {
            self.plugin_ui.close_inspector();
            self.layout.inspector_focus.focus(window);
        }
        cx.notify();
    }

    pub(in crate::shell) fn project_destinations(&self, slot: UiSlot) -> Vec<ProjectDestination> {
        if !slot.is_project_action() {
            return Vec::new();
        }
        self.desktop_plugins
            .entries(slot)
            .filter_map(|entry| {
                let Contribution::Ui {
                    scope: UiScope::Project,
                    title,
                    action: Some(UiAction::OpenPanel { target }),
                    ..
                } = entry.view
                else {
                    return None;
                };
                let key = Key {
                    plugin: entry.plugin.to_owned(),
                    contribution: target.clone(),
                };
                self.desktop_plugins.entry(&key, UiSlot::InspectorTabs)?;
                Some(ProjectDestination {
                    slot,
                    source: entry.key(),
                    revision: self.desktop_plugins.archives.revision,
                    target: target.clone(),
                    title: title.clone(),
                })
            })
            .collect()
    }
    pub(in crate::shell) fn set_project_destination(
        &mut self,
        destination: ProjectDestination,
        window: &mut Window,
    ) {
        if !self
            .project_destinations(destination.slot)
            .contains(&destination)
        {
            return;
        }
        if let Some(surface) = self.resolve_plugin_target(
            destination.source.plugin,
            destination.target,
            UiSlot::InspectorTabs,
        ) {
            self.set_plugin_panel(surface, window);
            self.plugin_ui.project_action = Some(destination.source.contribution);
        }
    }
    pub(in crate::shell) fn desktop_plugin_panels(&self) -> Value {
        let panels = self.desktop_plugins.entries(UiSlot::InspectorTabs).filter_map(|entry| {
            let Contribution::Ui { id, title, scope, .. } = entry.view else { return None };
            let binding = self.plugin_binding(*scope)?;
            let key = entry.key();
            let selected = self.plugin_ui.inspector.as_ref()
                .is_some_and(|current| current.key == key && current.binding == binding);
            Some(serde_json::json!({"plugin":entry.plugin, "panel":id, "title":title,
                "scope":scope, "selected":selected, "closed":self.plugin_ui.closed_tabs.contains(&key)}))
        }).collect::<Vec<_>>();
        serde_json::json!({"panels":panels})
    }

    pub(in crate::shell) fn show_plugin_panel(
        &mut self,
        surface: Surface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_plugin_panel(surface, window);
        cx.notify();
    }
    fn set_plugin_panel(&mut self, surface: Surface, window: &mut Window) {
        self.plugin_ui.closed_tabs.remove(&surface.key);
        let pinned = self.plugin_ui.pinned && self.plugin_ui.inspector.as_ref() == Some(&surface);
        self.plugin_ui.close_inspector();
        self.plugin_ui.inspector = Some(surface);
        self.plugin_ui.pinned = pinned;
        self.reveal_inspector(window);
    }

    pub(in crate::shell) fn reconcile_plugin_surfaces(&mut self) {
        self.plugin_ui.usage.take();
        if self.plugin_ui.view_menu && !self.plugin_views_available() {
            self.plugin_ui.view_menu = false;
        }
        self.plugin_ui.closed_tabs.retain(|key| {
            self.desktop_plugins
                .entry(key, UiSlot::InspectorTabs)
                .is_some()
        });
        if self.plugin_ui.inspector_menu
            && self.plugin_ui.inspector.is_none()
            && self.closed_plugin_tabs().next().is_none()
        {
            self.plugin_ui.inspector_menu = false;
        }
        // An attachment preview can restore a panel after its tab was closed.
        if self
            .plugin_ui
            .inspector
            .as_ref()
            .is_some_and(|active| self.plugin_ui.closed_tabs.contains(&active.key))
        {
            self.plugin_ui.close_inspector();
        }
        if let Some(surface) = self.plugin_ui.inspector.as_ref() {
            let target = self.resolve_plugin_target(
                surface.key.plugin.clone(),
                surface.key.contribution.clone(),
                UiSlot::InspectorTabs,
            );
            match target {
                Some(target) if &target == surface => (),
                Some(target) if surface.binding.same_optional_workspace(&target.binding) => {
                    if surface.binding.extends_optional_binding(&target.binding) {
                        if let Some(document) = &mut self.plugin_ui.inspector_document {
                            document.surface = target.clone();
                        }
                    } else {
                        self.plugin_ui.inspector_document = None;
                    }
                    self.plugin_ui.inspector = Some(target);
                }
                _ => self.plugin_ui.close_inspector(),
            }
        }
        if self.plugin_ui.settings.as_ref().is_some_and(|surface| {
            self.plugin_surface(surface, UiSlot::SettingsSections)
                .is_none()
        }) {
            self.plugin_ui.settings = None;
        }
        if self.plugin_ui.menu.as_ref().is_some_and(|(binding, _)| {
            self.plugin_binding(UiScope::Session).as_ref() != Some(binding)
                || self
                    .desktop_plugins
                    .entries(UiSlot::ConversationMessageActions)
                    .next()
                    .is_none()
        }) {
            self.plugin_ui.menu = None;
        }
    }

    #[cfg(unix)]
    pub(in crate::shell) fn chromium_request(
        &self,
        op: &str,
        args: Value,
        session: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<impl Future<Output = desktop_tools_protocol::Reply> + use<>, String> {
        let doc = self
            .plugin_ui
            .inspector_document
            .as_ref()
            .ok_or("请先打开右栏 Chromium。")?;
        if !self.live_inspector(&doc.request, window)
            || doc.surface.binding.session.as_deref() != Some(session)
            || !self.node.as_ref().is_some_and(crate::data::Node::is_local)
        {
            return Err("Chromium 面板未绑定当前本机会话。".into());
        }
        let view = doc.chromium.as_ref().ok_or("当前面板不是 Chromium。")?;
        let valid = view
            .read(cx)
            .ticket(cx)
            .ok_or("请先在右栏选择一个已启动的 Chromium 账号。")?;
        let response = view.update(cx, |v, cx| v.agent(op, args, cx))?;
        Ok(async move {
            let reply = response
                .await
                .map_err(|_| "Chromium 已停止，操作结果未知。")?;
            if !valid() {
                return Err("已接管或切换目标，操作结果未知。".into());
            }
            reply
        })
    }

    pub(crate) fn suspend_plugin_inspector(&mut self) {
        self.plugin_ui.suspend_inspector();
    }

    pub(in crate::shell) fn sync_plugin_inspector(
        &mut self,
        visible: bool,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(document) = &mut self.plugin_ui.inspector_document {
            document.sync_mount(active);
            #[cfg(unix)]
            if !active && let Some(view) = &document.chromium {
                view.update(cx, |v, cx| v.suspend(cx));
            }
        }
        let target = self
            .plugin_ui
            .inspector
            .as_ref()
            .filter(|_| visible)
            .and_then(|surface| {
                self.plugin_surface(surface, UiSlot::InspectorTabs)?;
                let record = self
                    .desktop_plugins
                    .archives
                    .records()
                    .iter()
                    .find(|record| record.manifest.id == surface.key.plugin)?;
                Some((surface, record))
            });
        let Some((surface, record)) = target else {
            self.plugin_ui.inspector_document = None;
            return;
        };
        let revision = self.desktop_plugins.archives.revision;
        let navigation = self.navigation_revision;
        if self
            .plugin_ui
            .inspector_document
            .as_ref()
            .is_some_and(|document| {
                document.surface == *surface
                    && document.revision == revision
                    && (surface.binding.follows_session() || document.navigation == navigation)
            })
        {
            return;
        }
        let surface = surface.clone();
        let record = record.clone();
        let contribution = surface.key.contribution.clone();
        let request = Arc::new(());
        let response = Arc::clone(&request);
        let work = cx.background_executor().spawn(async move {
            let Some(bundle) = record.inspector_bundle()? else {
                return Ok(None);
            };
            let Some(html) = bundle.html(&contribution) else {
                return Ok(None);
            };
            if bundle
                .actions()
                .values()
                .any(|a| a.capability == "desktop.chromium")
            {
                // This capability is a native surface declaration. No HTML/JS bridge is mounted.
                if !record.inspector_grants.contains("desktop.chromium") {
                    return Err("Chromium inspector not authorized".to_string());
                }
                return Ok(Some(interactive::Loaded::Chromium(record.sha256)));
            }
            if !bundle.is_interactive(&contribution) {
                Ok(static_html::present_inspector(html).map(interactive::Loaded::Static))
            } else if cfg!(any(
                target_os = "macos",
                target_os = "linux",
                target_os = "windows"
            )) {
                Ok(Some(interactive::Loaded::Interactive {
                    html: html.to_owned(),
                    actions: bundle.actions().clone(),
                    sha256: record.sha256,
                }))
            } else {
                Ok(None)
            }
        });
        let load = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                if let Some(document) = &mut shell.plugin_ui.inspector_document
                    && Arc::ptr_eq(&document.request, &response)
                {
                    if let Ok(Some(interactive::Loaded::Chromium(digest))) = result {
                        #[cfg(unix)]
                        if let Some(session) = document.surface.binding.session.clone()
                            && document.surface.binding.scope == UiScope::Session
                            && shell.node.as_ref().is_some_and(crate::data::Node::is_local)
                        {
                            let plugin = document.surface.key.plugin.clone();
                            let palette = shell.palette;
                            document.chromium = Some(cx.new(|cx| {
                                chromium::View::new(palette, revision, plugin, digest, session, cx)
                            }));
                        }
                        #[cfg(not(unix))]
                        let _ = digest;
                        document.result = Some(Ok(None));
                    } else {
                        document.result = Some(result.map(|loaded| loaded.map(Document::from)));
                    }
                    cx.notify();
                }
            });
        });
        self.plugin_ui.inspector_document = Some(InspectorDocument {
            surface,
            revision,
            navigation,
            request,
            result: None,
            #[cfg(unix)]
            chromium: None,
            _load: load,
        });
    }

    pub(in crate::shell) fn plugin_inspector(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let surface = self.plugin_ui.inspector.as_ref()?;
        #[cfg(unix)]
        if let Some(view) = self
            .plugin_ui
            .inspector_document
            .as_ref()
            .and_then(|d| d.chromium.as_ref())
        {
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(view.clone())
                    .into_any_element(),
            );
        }
        if self.plugin_panel_visible(window)
            && let Some(document) = &self.plugin_ui.inspector_document
            && let Some(Ok(Some(Document::Interactive(panel)))) = &document.result
            && panel.error.is_none()
        {
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(self.interactive_plugin_panel(document, cx))
                    .children(self.plugin_nested(
                        &surface.key,
                        &surface.binding,
                        None,
                        NestedInput::default(),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        self.plugin_page_body(surface, UiSlot::InspectorTabs, cx)
            .map(|view| {
                div()
                    .id("plugin-inspector-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .child(view)
                    .into_any_element()
            })
    }

    fn plugin_inspector_document(
        &self,
        surface: &Surface,
    ) -> Option<&Result<Option<Document>, String>> {
        let document = self.plugin_ui.inspector_document.as_ref()?;
        (document.surface == *surface)
            .then_some(document.result.as_ref())
            .flatten()
    }

    pub(in crate::shell) fn plugin_settings_title(&self) -> Option<String> {
        let entry =
            self.plugin_surface(self.plugin_ui.settings.as_ref()?, UiSlot::SettingsSections)?;
        let Contribution::Ui { title, .. } = entry.view else {
            return None;
        };
        Some(title.clone())
    }

    pub(in crate::shell) fn plugin_settings_matches(
        &self,
        query: &str,
    ) -> impl Iterator<Item = (&str, Surface)> {
        let query = query.to_lowercase();
        self.desktop_plugins
            .entries(UiSlot::SettingsSections)
            .filter(|entry| !self.desktop_plugins.ui_hidden(entry.plugin))
            .filter_map(move |entry| {
                let Contribution::Ui {
                    title,
                    text,
                    fields,
                    scope,
                    ..
                } = entry.view
                else {
                    return None;
                };
                if !query.is_empty()
                    && !title.to_lowercase().contains(&query)
                    && !text
                        .as_ref()
                        .is_some_and(|text| text.to_lowercase().contains(&query))
                    && !fields.iter().any(|field| match field {
                        UiField::Toggle { label, .. } | UiField::Choice { label, .. } => {
                            label.to_lowercase().contains(&query)
                        }
                    })
                {
                    return None;
                }
                Some((
                    title.as_str(),
                    Surface {
                        key: entry.key(),
                        binding: self.plugin_binding(*scope)?,
                    },
                ))
            })
    }

    pub(in crate::shell) fn plugin_settings_links(
        &self,
        query: &str,
        focus: &[FocusHandle],
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = if query.is_empty() {
            self.plugin_items(UiSlot::SettingsMenuItems, Input::default(), cx)
        } else {
            Vec::new()
        };
        rows.extend(self.plugin_settings_matches(query).enumerate().map(
            |(index, (title, surface))| {
                let selected = self.plugin_ui.settings.as_ref().is_some_and(|active| {
                    active.key == surface.key && active.binding == surface.binding
                });
                let palette = self.palette;
                let id = SharedString::from(format!(
                    "plugin-settings/{}/{}",
                    surface.key.plugin, surface.key.contribution
                ));
                self.button_frame(id)
                    .justify_start()
                    .tab_index(0)
                    .when_some(focus.get(index), |button, focus| button.track_focus(focus))
                    .hover(move |button| button.bg(palette.hover))
                    .focus(move |button| button.bg(palette.hover))
                    .when(selected, |button| button.bg(palette.hover))
                    .child(self.text(title.to_owned(), 13.0, palette.text))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if shell
                            .plugin_surface(&surface, UiSlot::SettingsSections)
                            .is_some()
                        {
                            shell.open_plugin_settings(surface.clone(), window, cx);
                        }
                    }))
                    .into_any_element()
            },
        ));
        rows
    }

    pub(in crate::shell) fn plugin_settings_body(&self, cx: &Context<Self>) -> Option<Div> {
        self.plugin_page_body(
            self.plugin_ui.settings.as_ref()?,
            UiSlot::SettingsSections,
            cx,
        )
    }

    fn plugin_page_body(&self, surface: &Surface, slot: UiSlot, cx: &Context<Self>) -> Option<Div> {
        let entry = self.plugin_surface(surface, slot)?;
        let Contribution::Ui {
            title,
            text,
            metric,
            fields,
            ..
        } = entry.view
        else {
            return None;
        };
        let palette = self.palette;
        let document = if slot == UiSlot::InspectorTabs {
            self.plugin_inspector_document(surface)
        } else {
            None
        };
        let rich = match document {
            Some(Ok(Some(Document::Static(view)))) => Some(view),
            _ => None,
        };
        let mut page = div()
            .flex()
            .flex_col()
            .gap_3()
            .when(slot == UiSlot::InspectorTabs, |page| {
                page.child(self.text(title.clone(), 17.0, palette.text))
            })
            .when_some(rich, |page, view| {
                page.child(self.render_markdown(
                    "plugin-inspector-document",
                    view,
                    false,
                    self.project_keyboard_enabled(),
                ))
            })
            .when(rich.is_none(), |page| {
                page.children(
                    text.iter()
                        .map(|text| self.text(text.clone(), 13.0, palette.muted)),
                )
            })
            .when_some(
                document.and_then(|result| match result {
                    Ok(Some(Document::Interactive(panel))) => panel.error.as_deref(),
                    _ => None,
                }),
                |page, error| page.child(self.text(error.to_owned(), 12.0, palette.danger)),
            )
            .when(matches!(document, Some(Err(_))), |page| {
                page.child(self.text(
                    self.tr(
                        "无法读取富面板。请重新安装插件。",
                        "Could not read the rich panel. Reinstall the plugin.",
                    ),
                    12.0,
                    palette.danger,
                ))
            })
            .children(
                metric
                    .and_then(|metric| self.plugin_metric(metric))
                    .map(|value| self.text(value, 14.0, palette.text)),
            )
            .children(
                self.plugin_ui
                    .error
                    .as_ref()
                    .map(|error| self.text(error.clone(), 12.0, palette.danger)),
            );
        for field in fields {
            let key = surface.key.clone();
            let (id, label, choices, selected) = match field {
                UiField::Toggle { id, label, default } => {
                    let selected = self
                        .desktop_plugins
                        .preferences
                        .value(&key.plugin, &key.contribution, id)
                        .and_then(Value::as_bool)
                        .unwrap_or(*default);
                    (
                        id,
                        label,
                        vec![
                            (self.tr("开", "On").to_owned(), Value::Bool(true)),
                            (self.tr("关", "Off").to_owned(), Value::Bool(false)),
                        ],
                        Value::Bool(selected),
                    )
                }
                UiField::Choice {
                    id,
                    label,
                    options,
                    default,
                } => {
                    let selected = self
                        .desktop_plugins
                        .preferences
                        .value(&key.plugin, &key.contribution, id)
                        .and_then(Value::as_str)
                        .filter(|chosen| options.iter().any(|option| option == chosen))
                        .unwrap_or(default);
                    (
                        id,
                        label,
                        options
                            .iter()
                            .cloned()
                            .map(|choice| (choice.clone(), Value::String(choice)))
                            .collect(),
                        Value::String(selected.to_owned()),
                    )
                }
            };
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.text(label.clone(), 13.0, palette.text))
                    .child(
                        div().flex().flex_wrap().gap_2().children(
                            choices
                                .into_iter()
                                .enumerate()
                                .map(|(index, (label, value))| {
                                    let surface = surface.clone();
                                    let id = id.clone();
                                    let control = SharedString::from(format!(
                                        "plugin-field/{}/{}/{id}/{index}",
                                        key.plugin, key.contribution
                                    ));
                                    self.button(control, &label)
                                        .tab_index(0)
                                        .tab_stop(!self.plugin_ui.saving)
                                        .when(value == selected, |button| button.bg(palette.hover))
                                        .on_click(cx.listener(move |shell, _, _, cx| {
                                            if shell
                                                .plugin_surface(&surface, UiSlot::SettingsSections)
                                                .is_some()
                                            {
                                                let (key, id, value) = (
                                                    surface.key.clone(),
                                                    id.clone(),
                                                    value.clone(),
                                                );
                                                shell.save_plugin_preference(
                                                    move || {
                                                        Preferences::set_value(
                                                            &key.plugin,
                                                            &key.contribution,
                                                            &id,
                                                            value,
                                                        )
                                                    },
                                                    cx,
                                                );
                                            }
                                        }))
                                }),
                        ),
                    ),
            );
        }
        Some(page.children(self.plugin_nested(
            &surface.key,
            &surface.binding,
            None,
            NestedInput::default(),
            cx,
        )))
    }

    pub(in crate::shell) fn save_plugin_preference(
        &mut self,
        save: impl FnOnce() -> Result<Preferences, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.plugin_ui.saving {
            return;
        }
        self.plugin_ui.saving = true;
        self.plugin_ui.error = None;
        let worker = cx.background_executor().spawn(async move { save() });
        cx.spawn(async move |shell, cx| {
            let result = worker.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.plugin_ui.saving = false;
                match result {
                    Ok(prefs) => {
                        if cx
                            .try_global::<DevicePreferences>()
                            .is_none_or(|current| current.0.revision() <= prefs.revision())
                        {
                            shell.desktop_plugins.set_preferences(prefs.clone());
                            cx.set_global(DevicePreferences(prefs));
                        }
                    }
                    Err(error) => shell.plugin_ui.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::shell) fn plugin_preference_error(&self) -> Option<&str> {
        self.plugin_ui.error.as_deref()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
fn plugin_tabs_fixture(
    cx: &mut gpui::TestAppContext,
    composer: bool,
    project_card: bool,
) -> &mut gpui::VisualTestContext {
    use crate::shell::{desktop_plugins::Store, workbench::Workbench};
    use serde_json::json;

    let plugin = |id: &str, title: &str, scope: &str, icon: &str, target: &str| {
        json!({
            "manifest": {
                "schemaVersion": 2, "id": id, "name": title, "version": "1.0.0",
                "engines": {"work": "^0.1.39"},
                "contributions": [
                    {"type": "ui", "id": "entry", "slot": "sidebar.rail.actions",
                     "scope": scope, "title": title, "icon": icon,
                     "action": {"type": "openPanel", "target": target}},
                    {"type": "ui", "id": target, "slot": "inspector.tabs",
                     "scope": scope, "title": title, "text": title}
                ]
            },
            "enabled": true, "sha256": "a".repeat(64)
        })
    };
    let mut records = vec![
        plugin(
            "token-usage",
            "Token 用量",
            "device",
            "chartColumn",
            "usage",
        ),
        plugin(
            "job-scheduler",
            "定时任务",
            "project",
            "clock",
            "jobs-panel",
        ),
    ];
    if composer {
        let mut flow = plugin(
            "rpi-agent-flow",
            "rpi-agent-flow",
            "session",
            "workflow",
            "flow",
        );
        flow["manifest"]["contributions"][0]["slot"] = json!("composer.actions");
        records.push(flow);
    }
    if project_card {
        let mut review = plugin("review-kit", "Review", "project", "clock", "overview");
        let items = review["manifest"]["contributions"].as_array_mut().unwrap();
        items.remove(0);
        for (id, slot) in [
            ("create", "project.create.actions"),
            ("tree", "project.tree.actions"),
            ("menu", "project.row.menu"),
            ("members", "sidebar.entries"),
            ("home", "home.cards"),
        ] {
            items.push(json!({"type":"ui","id":id,"title":id,"scope":"project","slot":slot,"action":{"type":"openPanel","target":"overview"}}));
        }
        records.push(review);
    }
    let store = Store(serde_json::from_value(json!({"records": records})).unwrap());
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut shell = Shell::new(
                crate::data::Snapshot::fixture(),
                None,
                window.appearance(),
                cx,
            );
            shell.desktop_plugins.set_archives(store);
            shell
        });
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    cx.run_until_parked();
    cx
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn composer_workflow_icon_opens_panel(cx: &mut gpui::TestAppContext) {
    use crate::shell::workbench::Workbench;
    use gpui::AssetSource;
    let cx = plugin_tabs_fixture(cx, true, false);
    let name = action_icon_path(UiIcon::Workflow);
    assert!(crate::icons::Icons.load(name).unwrap().is_some());
    let selector = "plugin-composer/workflow/rpi-agent-flow";
    let bounds = cx.debug_bounds(selector).expect(selector);
    assert_eq!(bounds.size, gpui::size(px(28.), px(28.)));
    cx.simulate_click(bounds.center(), Default::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        let view = Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        let shell = view.read(cx);
        let key = &shell.plugin_ui.inspector.as_ref().unwrap().key;
        assert_eq!(key.plugin, "rpi-agent-flow");
        assert_eq!(key.contribution, "flow");
    });
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn rail_icons_open_their_own_panels(cx: &mut gpui::TestAppContext) {
    use crate::shell::{WORKBENCH_RAIL_WIDTH, workbench::Workbench};
    use gpui::AssetSource;
    let cx = plugin_tabs_fixture(cx, false, false);
    let asset = |icon| {
        crate::icons::Icons
            .load(action_icon_path(icon))
            .unwrap()
            .unwrap()
    };
    assert_ne!(asset(UiIcon::ChartColumn), asset(UiIcon::Clock));
    for (selector, plugin, target) in [
        (
            "plugin-rail/chart-column/Token 用量",
            "token-usage",
            "usage",
        ),
        ("plugin-rail/clock/定时任务", "job-scheduler", "jobs-panel"),
    ] {
        let bounds = cx.debug_bounds(selector).expect(selector);
        assert!(bounds.left() >= px(0.) && bounds.right() <= px(WORKBENCH_RAIL_WIDTH));
        assert_eq!(bounds.size, gpui::size(px(34.), px(34.)));
        cx.simulate_mouse_move(bounds.center(), None, Default::default());
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            let shell = view.read(cx);
            assert!(shell.desktop_inspector_open());
            let key = &shell.plugin_ui.inspector.as_ref().unwrap().key;
            assert_eq!(key.plugin, plugin);
            assert_eq!(key.contribution, target);
        });
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn inspector_tabs_close_independently_and_reopen(cx: &mut gpui::TestAppContext) {
    use crate::shell::workbench::Workbench;
    let cx = plugin_tabs_fixture(cx, false, false);
    let view = cx.update(|window, cx| {
        Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active()
    });
    let click = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
        let bounds = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
    };
    let tab_count = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                shell
                    .plugin_items(UiSlot::InspectorTabs, Input::default(), cx)
                    .len()
            })
        })
    };
    let usage = "close-plugin-tab/token-usage/usage";
    let jobs = "close-plugin-tab/job-scheduler/jobs-panel";
    let rail = "plugin-rail/chart-column/Token 用量";
    let previous = cx.update(|_, cx| view.read(cx).files.tab);
    click(cx, rail);
    cx.update(|_, cx| view.update(cx, |shell, _| shell.plugin_ui.pinned = true));
    assert_eq!(tab_count(cx), 2);
    click(cx, jobs);
    assert_eq!(tab_count(cx), 1);
    cx.update(|_, cx| {
        let state = &view.read(cx).plugin_ui;
        assert_eq!(state.inspector.as_ref().unwrap().key.contribution, "usage");
        assert!(state.pinned);
    });
    click(cx, "plugin-panel-menu");
    let pin = cx.debug_bounds("plugin-panel-pin").unwrap();
    let close = cx.debug_bounds("plugin-panel-close-tab").unwrap();
    let reopen = cx
        .debug_bounds("reopen-plugin-tab/job-scheduler/jobs-panel")
        .unwrap();
    let trigger = cx.debug_bounds("plugin-panel-menu").unwrap();
    assert_eq!(trigger.size.width, px(26.));
    assert!(pin.top() > trigger.bottom());
    assert_eq!(pin.size, close.size);
    assert_eq!(pin.size, reopen.size);
    assert!(reopen.top() > close.bottom());
    let label_left = cx.debug_bounds("plugin-panel-pin-label").unwrap().left();
    for selector in [
        "plugin-panel-close-tab-label",
        "reopen-plugin-tab/job-scheduler/jobs-panel-label",
    ] {
        assert_eq!(cx.debug_bounds(selector).unwrap().left(), label_left);
    }
    click(cx, "plugin-panel-pin");
    cx.update(|_, cx| assert!(!view.read(cx).plugin_ui.pinned));
    click(cx, usage);
    assert_eq!(tab_count(cx), 0);
    cx.update(|_, cx| {
        let shell = view.read(cx);
        assert!(shell.desktop_inspector_open());
        assert!(shell.files.tab == previous);
        assert!(shell.plugin_ui.inspector.is_none());
        assert!(shell.plugin_ui.inspector_document.is_none());
        assert!(!shell.plugin_ui.pinned);
    });
    click(cx, "plugin-panel-menu");
    click(cx, "reopen-plugin-tab/job-scheduler/jobs-panel");
    assert_eq!(tab_count(cx), 1);
    cx.update(|_, cx| {
        let state = &view.read(cx).plugin_ui;
        assert_eq!(
            state.inspector.as_ref().unwrap().key.contribution,
            "jobs-panel"
        );
    });
    click(cx, rail);
    assert_eq!(tab_count(cx), 2);
    cx.update(|_, cx| {
        let state = &view.read(cx).plugin_ui;
        assert_eq!(state.inspector.as_ref().unwrap().key.contribution, "usage");
        assert!(state.closed_tabs.is_empty());
    });
    // The active tab's close button may be outside the horizontal viewport.
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.layout.inspector_width = Some(320.);
            cx.notify();
        })
    });
    cx.run_until_parked();
    click(cx, "plugin-panel-menu");
    click(cx, "plugin-panel-close-tab");
    assert_eq!(tab_count(cx), 1);
    cx.update(|_, cx| {
        let shell = view.read(cx);
        assert!(shell.desktop_inspector_open());
        assert!(shell.plugin_ui.inspector.is_none());
        assert!(!shell.plugin_ui.inspector_menu);
    });
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn project_card_binds_without_a_session(cx: &mut gpui::TestAppContext) {
    use crate::shell::workbench::Workbench;
    let cx = plugin_tabs_fixture(cx, false, true);
    cx.update(|window, cx| {
        let view = Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        view.update(cx, |shell, cx| {
            shell.select_project(1, cx);
            assert!(shell.session.is_none());
            let destinations = shell.project_destinations(UiSlot::ProjectCreateActions);
            assert_eq!(destinations[0].title, "create");
            let tree = shell.project_destinations(UiSlot::ProjectTreeActions);
            assert_eq!(tree.len(), 1);
            assert_eq!(tree[0].title, "tree");
            let mut stale = tree[0].clone();
            stale.revision = stale.revision.wrapping_add(1);
            shell.set_project_destination(stale, window);
            assert!(shell.plugin_ui.inspector.is_none());
            assert_eq!(destinations.len(), 1);
            shell.set_project_destination(destinations[0].clone(), window);
            let surface = shell.plugin_ui.inspector.as_ref().unwrap();
            assert_eq!(surface.key.contribution, "overview");
            assert_eq!(surface.binding.project.as_deref(), Some("pi-rust"));
            assert!(surface.binding.session.is_none());
        });
    });
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn project_menu_opens_panel_for_right_clicked_project(cx: &mut gpui::TestAppContext) {
    use crate::shell::workbench::Workbench;
    let cx = plugin_tabs_fixture(cx, false, true);
    let row = cx
        .debug_bounds("project-controls-1")
        .expect("second project")
        .center();
    cx.simulate_mouse_down(row, gpui::MouseButton::Right, Default::default());
    cx.simulate_mouse_up(row, gpui::MouseButton::Right, Default::default());
    cx.run_until_parked();
    let item = cx
        .debug_bounds("project-menu-row-1")
        .expect("below New Conversation");
    cx.simulate_click(item.center(), Default::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        let view = Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        let shell = view.read(cx);
        assert_eq!(shell.project, Some(1));
        assert!(shell.session.is_none());
        let surface = shell.plugin_ui.inspector.as_ref().unwrap();
        assert_eq!(surface.binding.project.as_deref(), Some("pi-rust"));
        assert_eq!(surface.key.contribution, "overview");
        assert_eq!(shell.plugin_ui.project_action.as_deref(), Some("menu"));
    });
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn project_children_open_only_their_own_panel(cx: &mut gpui::TestAppContext) {
    use crate::shell::workbench::Workbench;
    let cx = plugin_tabs_fixture(cx, false, true);
    cx.update(|window, cx| {
        let view = Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        view.update(cx, |shell, cx| {
            let entry = shell.project_destinations(UiSlot::ProjectRowMenu).remove(0);
            shell.set_project_destination(entry, window);
            shell
                .update_project_entries(
                    serde_json::json!({"items":[{"id":"weekly","title":"Weekly review"}]}),
                    cx,
                )
                .unwrap();
            shell.plugin_ui.close_inspector();
        });
    });
    cx.run_until_parked();
    let selector = "project-child/review-kit/members/weekly";
    let row = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(row.center(), Default::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        let view = Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        view.update(cx, |shell, cx| {
            assert_eq!(
                shell.plugin_ui.inspector.as_ref().unwrap().key.contribution,
                "overview"
            );
            assert_eq!(shell.plugin_ui.project_entries.selection()["id"], "weekly");
            assert!(shell.plugin_ui.project_action.is_none());
            // GPUI's Frame::clear retains debug_bounds. Inspect the actual
            // children for both bindings instead of relying on stale geometry.
            let source = Key {
                plugin: "review-kit".into(),
                contribution: "members".into(),
            };
            let action = UiAction::OpenPanel {
                target: "overview".into(),
            };
            let old = shell.plugin_binding(UiScope::Project).unwrap();
            assert_eq!(
                shell
                    .sidebar_children(&source, &old, Some(&action), cx)
                    .len(),
                1
            );
            let other = shell
                .plugin_binding_for(UiScope::Project, Some(1), None)
                .unwrap();
            assert_ne!(old, other);
            assert!(
                shell
                    .sidebar_children(&source, &other, Some(&action), cx)
                    .is_empty()
            );
            let before = shell.plugin_ui.project_entries.selection();
            shell
                .update_project_entries(
                    serde_json::json!({"items":[{"id":"daily","title":"Daily"}]}),
                    cx,
                )
                .unwrap();
            let current = shell.plugin_ui.project_entries.selection();
            assert!(current["id"].is_null());
            assert_ne!(current["sequence"], before["sequence"]);
            shell.select_project(1, cx);
            assert!(shell.plugin_ui.project_entries.selection()["id"].is_null());
            assert!(
                shell
                    .sidebar_children(&source, &old, Some(&action), cx)
                    .is_empty()
            );
            assert!(
                shell
                    .sidebar_children(&source, &other, Some(&action), cx)
                    .is_empty()
            );
        });
    });
}
