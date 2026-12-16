//! Project and session lists and their device-local display preferences.

use std::{
    cell::Cell,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context, Corner, Div, ElementId, Entity,
    FocusHandle, FontWeight, IntoElement, MouseButton, Pixels, Point, Render, ScrollHandle,
    SharedString, Size, Stateful, Task, Window, anchored, div, point, prelude::*, px, size,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    menu::{ContextMenu, ContextMenuExt, DropdownMenu, PopupMenu},
};
use serde_json::{Value, json};
use work_core::api::SessionActivity;
use work_viewmodel::connection::normalize_address;

use super::{Overlay, Shell, workbench::Workbench};
use crate::{
    data::SessionItem,
    icons::{icon, remote_node_icon},
    theme::Palette,
};

#[path = "navigation/display.rs"]
mod display;
#[path = "navigation/viewport.rs"]
mod viewport;
pub(super) use display::{Layout, SessionOrder};
#[path = "navigation/icons.rs"]
mod icons;
pub(super) use icons::IconTarget;

const TREE_INSET: f32 = 7.0;
const TREE_STEP: f32 = 16.0;
const PROJECT_SESSION_PREVIEW: usize = 5;
const PROJECT_PREVIEW_GAP: Pixels = px(8.0);
const PROJECT_PREVIEW_ROW_HEIGHT: Pixels = px(30.0);

// Session indices are local to one shell. Only visible, non-running project
// rows suppress their corresponding Recent shortcut.
#[derive(Default)]
struct ProjectRows {
    rows: Vec<(ElementId, viewport::Item)>,
    suppress_recent: HashSet<(Option<gpui::EntityId>, usize)>,
}

impl ProjectRows {
    fn section(
        &self,
        node: Option<gpui::EntityId>,
        index: usize,
        attention: bool,
        pinned: bool,
    ) -> Section {
        if attention {
            Section::Attention
        } else if pinned {
            Section::Pinned
        } else if self.suppress_recent.contains(&(node, index)) {
            Section::Projects
        } else {
            Section::Recent
        }
    }
}

fn preview_includes(position: usize, expanded: bool) -> bool {
    expanded || position < PROJECT_SESSION_PREVIEW
}

enum ProjectSessions<'a> {
    Current(Option<usize>),
    Inactive(&'a Entity<Shell>),
}

#[derive(Clone, Copy)]
pub(super) struct SessionRow<'a> {
    pub(super) index: usize,
    pub(super) session: &'a SessionItem,
    pub(super) inactive: Option<&'a Entity<Shell>>,
}

pub(super) fn tree_inset(depth: usize) -> Pixels {
    px(TREE_INSET + TREE_STEP * depth as f32)
}

pub(super) struct Panel {
    pub(super) toggle: FocusHandle,
    pub(super) scope: FocusHandle,
    pub(super) first: FocusHandle,
    pub(super) last: FocusHandle,
    add_trigger: FocusHandle,
    display_trigger: FocusHandle,
    display_menu: Option<display::Menu>,
    icon_menu: Option<icons::IconMenu>,
    pub(super) scroll: ScrollHandle,
    heights: viewport::Heights,
    last_focus: Option<FocusHandle>,
    mounted: Vec<(ElementId, FocusHandle)>,
    revealed: Rc<Cell<Option<(ElementId, usize, Pixels)>>>,
    open_projects: BTreeSet<String>,
    full_project_sessions: BTreeSet<String>,
    pub(super) selected_in_project: bool,
    pub(super) project_menu: Option<ProjectMenu>,
    pub(super) session_menu: Option<super::session_menu::Menu>,
    pub(super) session_shortcut: Option<(super::session_menu::Action, std::time::Instant)>,
    pub(super) hovered_session_row: Option<(usize, bool)>,
    project_preview: Option<ProjectPreview>,
    project_preview_target: Option<String>,
    project_preview_timer: Option<Task<()>>,
}

// The enclosing navigation row scopes the state to one project on one node.
#[derive(IntoElement)]
struct ProjectControls {
    row: Stateful<Div>,
    actions: Div,
    menu_open: bool,
}

#[derive(Clone, Copy)]
struct ActionFade {
    visible: bool,
    from: f32,
    started: Instant,
}

impl ActionFade {
    fn hidden(now: Instant) -> Self {
        Self {
            visible: false,
            from: 0.0,
            started: now,
        }
    }

    fn opacity(&mut self, visible: bool, now: Instant) -> f32 {
        let duration = if self.visible { 0.15 } else { 0.10 };
        let progress = (now.duration_since(self.started).as_secs_f32() / duration).min(1.0);
        let target = f32::from(self.visible);
        let opacity = target + (self.from - target) * (1.0 - progress).powi(3);
        // A quick change of direction continues from the current opacity.
        if visible != self.visible {
            *self = Self {
                visible,
                from: opacity,
                started: now,
            };
        }
        opacity
    }
}

impl gpui::RenderOnce for ProjectControls {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_state(cx, |_, cx| {
            (
                false,
                cx.focus_handle(),
                Cell::new(ActionFade::hidden(Instant::now())),
            )
        });
        let (hovered, focus, motion) = state.read(cx);
        let visible = *hovered || self.menu_open || focus.contains_focused(window, cx);
        let mut fade = motion.get();
        let opacity = fade.opacity(visible, Instant::now());
        motion.set(fade);
        if opacity != f32::from(visible) {
            window.request_animation_frame();
        }
        let actions = self
            .actions
            .track_focus(focus)
            .tab_stop(false)
            .opacity(opacity);
        self.row
            .on_hover(move |hovered, _, cx| {
                state.update(cx, |state, cx| {
                    state.0 = *hovered;
                    cx.notify();
                });
            })
            .child(actions)
    }
}

struct ProjectPreview {
    resources: Option<String>,
    _read: Option<Task<()>>,
    id: String,
    row: Bounds<Pixels>,
}

impl ProjectPreview {
    fn bounds(&self, viewport: Size<Pixels>, has_path: bool, can_rename: bool) -> Bounds<Pixels> {
        let margin = px(8.0);
        let beside = self.row.right() + PROJECT_PREVIEW_GAP;
        let available = viewport.width - beside - margin;
        let extra_rows = f32::from(u8::from(has_path) + u8::from(can_rename));
        let height = px(10.0)
            + PROJECT_PREVIEW_ROW_HEIGHT * if self.resources.is_some() { 3.0 } else { 2.0 }
            + (PROJECT_PREVIEW_ROW_HEIGHT + px(1.0)) * extra_rows;
        let (position, width) = if available >= px(186.0) {
            (point(beside, self.row.top()), px(286.0).min(available))
        } else {
            let y = if self.row.bottom() + height + margin <= viewport.height {
                self.row.bottom()
            } else {
                self.row.top() - height
            };
            (
                point(self.row.left(), y),
                px(286.0).min(viewport.width - margin * 2.0),
            )
        };
        Bounds {
            origin: point(
                position.x.min(viewport.width - width - margin).max(margin),
                position
                    .y
                    .min(viewport.height - height - margin)
                    .max(margin),
            ),
            size: size(width, height),
        }
    }
}

impl Panel {
    pub(super) fn new(cx: &mut Context<Shell>, initial_project: Option<&str>) -> Self {
        Self {
            toggle: cx.focus_handle(),
            scope: cx.focus_handle(),
            first: cx.focus_handle(),
            last: cx.focus_handle(),
            add_trigger: cx.focus_handle(),
            display_trigger: cx.focus_handle(),
            display_menu: None,
            icon_menu: None,
            scroll: ScrollHandle::new(),
            heights: Default::default(),
            last_focus: None,
            mounted: Vec::new(),
            revealed: Rc::default(),
            open_projects: initial_project.into_iter().map(str::to_owned).collect(),
            full_project_sessions: BTreeSet::new(),
            selected_in_project: false,
            project_menu: None,
            session_menu: None,
            session_shortcut: None,
            hovered_session_row: None,
            project_preview: None,
            project_preview_target: None,
            project_preview_timer: None,
        }
    }

    pub(super) fn reopen(&mut self) {
        self.revealed.set(None);
        self.last_focus = None;
        self.icon_menu = None;
        self.hovered_session_row = None;
        self.clear_project_preview();
    }

    pub(super) fn clear_project_preview(&mut self) -> bool {
        self.project_preview_timer = None;
        self.project_preview_target = None;
        self.project_preview.take().is_some()
    }

    pub(super) fn focused_row(&self, window: &Window, cx: &App) -> Option<&ElementId> {
        if !self.scope.contains_focused(window, cx) {
            return None;
        }
        self.mounted
            .iter()
            .find(|(_, handle)| handle.contains_focused(window, cx))
            .map(|(id, _)| id)
    }

    pub(super) fn tab(&self, backwards: bool, window: &mut Window, cx: &App) {
        let edge = if backwards { &self.first } else { &self.last };
        if edge.is_focused(window) || !self.scope.contains_focused(window, cx) {
            (if backwards { &self.last } else { &self.first }).focus(window);
        } else if backwards {
            window.focus_prev();
        } else {
            window.focus_next();
        }
    }
}

#[derive(Default)]
pub(super) struct Preferences {
    pub(super) layout: Layout,
    pub(super) order: SessionOrder,
    collapsed_sections: BTreeSet<String>,
    collapsed_nodes: BTreeSet<String>,
    pinned_projects: BTreeMap<String, BTreeSet<String>>,
    archived_projects: BTreeMap<String, BTreeSet<String>>,
    pub(super) node_names: BTreeMap<String, String>,
    icons: icons::IconPreferences,
}

impl Preferences {
    pub(super) fn load(value: &Value) -> Self {
        Self {
            layout: Layout::load(&value["layout"]),
            order: SessionOrder::load(&value["sessionOrder"]),
            collapsed_sections: serde_json::from_value(value["collapsedSections"].clone())
                .unwrap_or_default(),
            collapsed_nodes: serde_json::from_value(value["collapsedNodes"].clone())
                .unwrap_or_default(),
            pinned_projects: serde_json::from_value(value["pinnedProjects"].clone())
                .unwrap_or_default(),
            archived_projects: serde_json::from_value(value["archivedProjects"].clone())
                .unwrap_or_default(),
            node_names: serde_json::from_value(value["nodeNames"].clone()).unwrap_or_default(),
            icons: serde_json::from_value(value["icons"].clone()).unwrap_or_default(),
        }
    }

    pub(super) fn value(&self) -> Value {
        json!({
            "layout": self.layout.key(),
            "sessionOrder": self.order.key(),
            "collapsedSections": self.collapsed_sections,
            "collapsedNodes": self.collapsed_nodes,
            "pinnedProjects": self.pinned_projects,
            "archivedProjects": self.archived_projects,
            "nodeNames": self.node_names,
            "icons": self.icons,
        })
    }

    fn pinned(&self, node: &str, project: &str) -> bool {
        self.pinned_projects
            .get(node)
            .is_some_and(|ids| ids.contains(project))
    }

    pub(super) fn archived(&self, node: &str, project: &str) -> bool {
        self.archived_projects
            .get(node)
            .is_some_and(|ids| ids.contains(project))
    }
}

#[derive(Clone, PartialEq)]
enum ProjectAction {
    SwitchNode,
    Open,
    NewConversation,
    SavedConversations,
    Plugin(super::desktop_plugins::ProjectDestination),
    ResourceConfiguration,
    Rename,
    Icon,
    Pin,
    OpenFolder,
    CopyPath,
    NodeInfo,
    Archive,
    Remove,
}

impl ProjectAction {
    fn appearance(&self, pinned: bool, locale: super::settings::Locale) -> (&'static str, &str) {
        match self {
            Self::SwitchNode => (
                "arrow-right",
                locale.text("切换为当前节点", "Set as Current Node"),
            ),
            Self::Open => ("folder", locale.text("打开此项目", "Open This Project")),
            Self::Plugin(destination) => ("plus", &destination.title),
            Self::SavedConversations => (
                "message-circle",
                locale.text("打开 rpi 历史会话", "Open Saved rpi Conversations"),
            ),
            Self::NewConversation => ("compose", locale.text("新建对话", "New Conversation")),
            Self::ResourceConfiguration => (
                "blocks",
                locale.text("项目默认资源", "Project Default Resources"),
            ),
            Self::Rename => ("pencil", locale.text("重命名项目", "Rename Project")),
            Self::Icon => ("appearance", locale.text("更换图标", "Change Icon")),
            Self::Pin if pinned => ("pin", locale.text("取消置顶项目", "Unpin Project")),
            Self::Pin => ("pin", locale.text("置顶项目", "Pin Project")),
            Self::OpenFolder => (
                "folder",
                locale.text("打开项目文件夹", "Open Project Folder"),
            ),
            Self::CopyPath => ("copy", locale.text("复制项目路径", "Copy Project Path")),
            Self::NodeInfo => ("info", locale.text("节点信息", "Node Info")),
            Self::Archive => (
                "archive-box",
                locale.text("在本设备隐藏项目", "Hide on This Device"),
            ),
            Self::Remove => (
                "trash",
                locale.text("从节点移除项目", "Remove Project from Node"),
            ),
        }
    }
}

pub(super) struct ProjectMenu {
    view: gpui::WeakEntity<Shell>,
    project_id: String,
    index: usize,
    anchor: Point<Pixels>,
    trigger: FocusHandle,
    items: Vec<(ProjectAction, FocusHandle)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Projects,
    Attention,
    Pinned,
    Recent,
}

impl Section {
    fn key(self) -> &'static str {
        match self {
            Self::Projects => "projects",
            Self::Attention => "needs-attention",
            Self::Pinned => "pinned",
            Self::Recent => "recent",
        }
    }

    fn label(self, locale: super::settings::Locale) -> &'static str {
        match self {
            Self::Projects => locale.text("项目", "Projects"),
            Self::Attention => locale.text("需要处理", "Needs Attention"),
            Self::Pinned => locale.text("置顶", "Pinned"),
            Self::Recent => locale.text("最近", "Recent"),
        }
    }
}

fn toggle(values: &mut BTreeSet<String>, value: &str) {
    if !values.remove(value) {
        values.insert(value.to_owned());
    }
}

struct Tooltip {
    _read: Option<Task<()>>,
    label: SharedString,
    palette: Palette,
}

pub(super) fn tooltip(
    element: Stateful<Div>,
    label: impl Into<SharedString>,
    palette: Palette,
) -> Stateful<Div> {
    let label = label.into();
    element.tooltip(move |_, cx| tooltip_view(label.clone(), palette, cx))
}

pub(super) fn tooltip_view(label: SharedString, palette: Palette, cx: &mut App) -> gpui::AnyView {
    cx.new(|_| Tooltip {
        _read: None,
        label,
        palette,
    })
    .into()
}

fn short_resource_name(identity: &str) -> String {
    let mut parts = identity.rsplit(['/', '\\']).filter(|part| !part.is_empty());
    let file = parts.next().unwrap_or(identity);
    let name = if file.eq_ignore_ascii_case("SKILL.md") {
        parts.next().unwrap_or(file)
    } else {
        file
    };
    work_viewmodel::resources::catalog::display_name(name)
}

fn session_resource_summary(state: &work_core::api::NativeSessionResources, zh: bool) -> String {
    use work_core::api::{NativeReadiness, NativeReference};
    let Some(config) = &state.configuration else {
        return if zh {
            "沿用原会话资源"
        } else {
            "Original conversation resources"
        }
        .into();
    };
    let selected = &config.desired;
    let names = |items: &[NativeReference]| {
        let mut names: Vec<_> = items
            .iter()
            .take(4)
            .map(|item| short_resource_name(&item.identity))
            .collect();
        if items.len() > 4 {
            names.push(format!("+{}", items.len() - 4));
        }
        if names.is_empty() {
            "—".to_owned()
        } else {
            names.join(", ")
        }
    };
    let status = match state.readiness {
        NativeReadiness::Verified => ("已核对加载状态", "Load verified"),
        NativeReadiness::Blocked => ("应用受阻", "Blocked"),
        NativeReadiness::Applying => ("正在应用", "Applying"),
        NativeReadiness::Closed => ("会话宿主已关闭", "Host closed"),
        _ => ("加载待核对", "Load unverified"),
    };
    let package = selected
        .main_package
        .as_ref()
        .map_or_else(|| "—".to_string(), |p| short_resource_name(&p.identity));
    let skills = names(&selected.skills);
    let extensions = names(&selected.extensions);
    if zh {
        format!(
            "主包 · {package} · {}\n技能 · {skills}\n扩展 · {extensions}",
            status.0
        )
    } else {
        format!(
            "Package · {package} · {}\nSkills · {skills}\nExtensions · {extensions}",
            status.1
        )
    }
}

// Start a bounded read only when GPUI actually presents the tooltip. Dropping
// the tooltip also cancels the request, including for an inactive node.
pub(super) fn session_tooltip(
    button: Stateful<Div>,
    label: String,
    session: &SessionItem,
    owner: gpui::WeakEntity<Shell>,
    palette: Palette,
) -> Stateful<Div> {
    let id = session.id.clone();
    let package = session
        .package_appearance
        .as_ref()
        .map(|p| p.package.clone());
    button.tooltip(move |_, cx: &mut App| {
        cx.new(|cx: &mut Context<Tooltip>| {
            let mut fallback = label.clone();
            let read = owner.upgrade().and_then(|owner| {
                let shell = owner.read(cx);
                let zh = shell.tr("zh", "en") == "zh";
                if let Some(name) = &package {
                    fallback.push_str(&format!("\n{} · {name}", shell.tr("主包", "Package")));
                }
                let task = shell.node.as_ref()?.read_session_resources(id.clone());
                let abort = crate::data::AbortRead(task.abort_handle());
                let heading = label.clone();
                Some(cx.spawn(async move |this, cx| {
                    let _abort = abort;
                    if let Ok(Ok(state)) = task.await {
                        let summary = session_resource_summary(&state, zh);
                        let _ = this.update(cx, |tooltip, cx| {
                            tooltip.label = format!("{heading}\n{summary}").into();
                            cx.notify();
                        });
                    }
                }))
            });
            Tooltip {
                label: fallback.into(),
                palette,
                _read: read,
            }
        })
        .into()
    })
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(self.palette.bg)
            .border_1()
            .border_color(self.palette.line)
            .rounded(px(6.0))
            .shadow_md()
            .max_w(px(360.0))
            .px_2()
            .py_1()
            .text_size(px(12.0))
            .text_color(self.palette.text)
            .child(self.label.clone())
    }
}

impl Shell {
    pub(super) fn navigation_node_key(&self) -> String {
        if self.snapshot.node.is_empty() || self.snapshot.node == "rpi-work://local" {
            return "local".into();
        }
        if self.node.is_none() {
            return "fixture".into();
        }
        if let Some(id) = &self.snapshot.node_id {
            return format!("node:{id}");
        }
        if let Ok(address) = normalize_address(&self.snapshot.node, false) {
            return format!("address:{address}");
        }
        // Older nodes may omit identity and be served under a URL prefix.
        // Keep those pins separate without persisting the raw endpoint.
        let mut hash = DefaultHasher::new();
        self.snapshot.node.hash(&mut hash);
        format!("endpoint:{:016x}", hash.finish())
    }

    pub(super) fn navigation_node_label(&self) -> String {
        self.navigation_label_for(self)
    }

    pub(super) fn navigation_label_for(&self, target: &Self) -> String {
        if let Some(name) = self
            .preferences
            .navigation
            .node_names
            .get(&target.navigation_node_key())
        {
            name.clone()
        } else if target.snapshot.node.is_empty() || target.snapshot.node == "rpi-work://local" {
            self.tr("此电脑", "This Computer").into()
        } else if target.node.is_none() {
            target.snapshot.mode.clone()
        } else if let Some(name) = &target.snapshot.device_name {
            name.clone()
        } else {
            normalize_address(&target.snapshot.node, false)
                .unwrap_or_else(|_| self.tr("已连接节点", "Connected Node").into())
        }
    }

    pub(super) fn navigation_node_icon(&self, size: f32) -> Div {
        let frame = div().size(px(size)).flex_none();
        match &self.node {
            None if self.snapshot.node.is_empty() => {
                frame.child(icon("laptop", size, self.palette.muted))
            }
            None => frame.child(icon("workspace", size, self.palette.muted)),
            Some(node) if node.is_local() => frame.child(icon("laptop", size, self.palette.muted)),
            Some(_) => remote_node_icon(size, self.palette.muted, self.remote_online()),
        }
    }

    pub(super) fn navigation_node_status_tooltip(&self, label: &str) -> String {
        if self.node.as_ref().is_some_and(|node| !node.is_local()) {
            let status = self.remote_health_label(self.remote_online());
            self.collaboration_address()
                .filter(|address| address != label)
                .map_or_else(
                    || format!("{label} · {status}"),
                    |address| format!("{label} · {address} · {status}"),
                )
        } else {
            label.to_owned()
        }
    }

    pub(super) fn navigation_tooltip(
        &self,
        element: Stateful<Div>,
        label: impl Into<SharedString>,
    ) -> Stateful<Div> {
        tooltip(element, label, self.palette)
    }

    pub(super) fn sidebar_row_menu<E: ParentElement + Styled + IntoElement + 'static>(
        &self,
        row: E,
        id: impl Into<ElementId>,
        label: &'static str,
        build_menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu
        + Clone
        + 'static,
    ) -> ContextMenu<E> {
        let enabled = self.navigation_keyboard_enabled();
        row.child(
            Button::new(id)
                .label("⋯")
                .ghost()
                .xsmall()
                .compact()
                .tooltip(label)
                .tab_stop(enabled)
                .dropdown_menu_with_anchor(Corner::TopRight, build_menu.clone()),
        )
        .context_menu(move |menu, window, cx| {
            if enabled {
                build_menu(menu, window, cx)
            } else {
                menu
            }
        })
    }

    pub(super) fn navigation_keyboard_enabled(&self) -> bool {
        self.saved_conversations.is_none()
            && self.changelog.is_none()
            && !self.runtime_dialog_open()
            && !self.settings.open
            && !self.workbench_search.open
            && !self.session_context.open
            && !self.project_form.open
            && self.project_form.removal.is_none()
            && !self.node_connection_dialog_open()
            && !self.node_name_dialog_open()
            && !self.session_management.open()
            && self.question.is_none()
            && self.comment.is_none()
    }

    pub(super) fn reveal_project_navigation(&mut self, project: usize) {
        self.navigation
            .open_projects
            .insert(self.snapshot.projects[project].id.clone());
        let node = self.navigation_node_key();
        let navigation = &mut self.preferences.navigation;
        let section = navigation
            .collapsed_sections
            .remove(Section::Projects.key());
        let group = navigation.collapsed_nodes.remove(&node);
        if section || group {
            self.save_device_preferences();
        }
    }

    fn navigation_heading(&self, section: Section, count: usize, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let key = section.key();
        let open = !self.preferences.navigation.collapsed_sections.contains(key);
        let projects = matches!(section, Section::Projects);
        let merged = projects && self.preferences.navigation.layout == Layout::Merged;
        div()
            .flex()
            .items_center()
            .when(merged, |heading| {
                heading.child(
                    self.text(section.label(self.preferences.locale), 12.0, palette.muted)
                        .flex_1()
                        .pl(tree_inset(0)),
                )
            })
            .when(!merged, |heading| {
                heading.child(
                    self.navigation_control(self.button(key, ""), true)
                        .flex_1()
                        .justify_start()
                        .pl(tree_inset(0))
                        .gap_1()
                        .child(icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.0,
                            palette.muted,
                        ))
                        .child(self.text(
                            section.label(self.preferences.locale),
                            12.0,
                            palette.muted,
                        ))
                        .when(section == Section::Attention, |row| {
                            row.child(div().flex_1()).child(
                                self.text(count.to_string(), 12.0, palette.text)
                                    .font_weight(FontWeight::MEDIUM)
                                    .px_2(),
                            )
                        })
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            toggle(&mut shell.preferences.navigation.collapsed_sections, key);
                            shell.navigation.project_menu = None;
                            shell.close_session_filter_menu();
                            shell.save_device_preferences();
                            cx.notify();
                        })),
                )
            })
            .when(projects, |heading| {
                heading
                    .child(self.sidebar_display_button(display::MenuKind::Add, cx))
                    .child(self.sidebar_display_button(display::MenuKind::Display, cx))
            })
    }

    pub(super) fn navigation_lists(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let current_focus = window.focused(cx);
        let focus_changed = self.navigation.last_focus != current_focus;
        self.navigation.last_focus = current_focus.clone();
        let scroll = self.navigation.scroll.clone();
        let revealed = self.navigation.revealed.clone();
        let rows = self.navigation_rows(window, cx);
        // Keep reveal identity in logical coordinates. Moving a gap above the
        // project must not snap the scroll handle back to the selected row.
        let selected = self
            .project
            .filter(|_| self.session.is_none())
            .and_then(|project| {
                let id = ElementId::from(("project-row", project));
                rows.iter()
                    .position(|(key, _)| *key == id)
                    .map(|index| (id, index))
            });
        // Resolve focus against the previous frame before recycling its rows.
        let focused_row = self
            .navigation
            .focused_row(window, cx)
            .and_then(|id| rows.iter().position(|(key, _)| key == id));
        let (rows, measurements) = viewport::visible(self, rows, focused_row, window, cx);
        self.navigation.mounted.clear();
        let heights = self.navigation.heights.clone();
        let list = self.sidebar_cache.id();
        let selected_project = selected
            .as_ref()
            .and_then(|(id, _)| rows.iter().position(|(key, _)| key.as_ref() == Some(id)));
        let mut focus_index = None;
        let children: Vec<_> = window.with_id("navigation-row-focus", |window| {
            rows.into_iter()
                .enumerate()
                .map(|(index, (id, row))| {
                    let Some(id) = id else {
                        return row;
                    };
                    let focus = window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle());
                    let focus = focus.read(cx);
                    self.navigation.mounted.push((id.clone(), focus.clone()));
                    if focus_changed
                        && current_focus
                            .as_ref()
                            .is_some_and(|current| focus.contains(current, window))
                    {
                        focus_index = Some(index);
                    }
                    div()
                        .id(id)
                        .track_focus(focus)
                        .tab_index(0)
                        .tab_stop(false)
                        .flex_none()
                        .child(row)
                        .into_any_element()
                })
                .collect()
        });
        if let Some(index) = focus_index {
            scroll.scroll_to_item(index);
        }
        div()
            .on_children_prepainted({
                let scroll = scroll.clone();
                move |_, window, cx| {
                    if measurements.update(&scroll, &heights) {
                        window.defer(cx, move |_, cx| App::notify(cx, list));
                    }
                    let target = selected
                        .as_ref()
                        .map(|(id, index)| (id.clone(), *index, scroll.bounds().size.height));
                    let active_changed = revealed.take() != target;
                    revealed.set(target);
                    if let Some(index) = selected_project
                        .as_ref()
                        .filter(|_| active_changed && focus_index.is_none())
                    {
                        let viewport = scroll.bounds();
                        let offset = scroll.offset().y;
                        if scroll.bounds_for_item(*index).is_some_and(|row| {
                            row.top() + offset < viewport.top()
                                || row.bottom() + offset > viewport.bottom()
                        }) {
                            scroll.scroll_to_item(*index);
                            window.defer(cx, |window, _| window.refresh());
                        }
                    }
                }
            })
            .id("navigation-scroll")
            .on_scroll_wheel(cx.listener(|shell, _, window, cx| {
                let display = shell.dismiss_sidebar_display(window);
                let project_menu = shell.dismiss_project_menu(window);
                let session_menu = shell.dismiss_session_menu(window);
                let hovered = shell.navigation.hovered_session_row.take().is_some();
                if shell.navigation.clear_project_preview()
                    || display
                    || project_menu
                    || session_menu
                    || hovered
                {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|shell, _, _, cx| {
                    let filter = shell.close_session_filter_menu();
                    if shell.navigation.clear_project_preview() || filter {
                        cx.notify();
                    }
                }),
            )
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .pt(px(12.0))
            .pb_1()
            .children(children)
    }

    pub(super) fn sidebar_session_running(&self, index: usize, session: &SessionItem) -> bool {
        self.live_session_activity(index).or(session.activity) == Some(SessionActivity::Running)
    }

    fn sidebar_sessions<'a>(
        &'a self,
        target: &'a Self,
    ) -> impl Iterator<Item = (usize, &'a SessionItem)> {
        let node = target.navigation_node_key();
        let navigation = &self.preferences.navigation;
        let filter = self.session_filter.filter();
        target
            .snapshot
            .sessions
            .iter()
            .enumerate()
            .filter(move |(index, session)| {
                session.visible()
                    && !navigation.archived(&node, &session.project_id)
                    && filter.matches(target.live_session_activity(*index).or(session.activity))
            })
    }

    fn navigation_rows(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<(ElementId, viewport::Item)> {
        let workbench = Workbench::from_window(window, cx);
        let node_views = workbench
            .as_ref()
            .map_or(&[][..], |view| view.read(cx).nodes());
        let saved_nodes = self.saved_disconnected_nodes(window, cx);
        let multiple_nodes = node_views.len() + saved_nodes.len() > 1;
        let node = self.navigation_node_key();
        let navigation = &self.preferences.navigation;
        let collapsed = |section: Section| navigation.collapsed_sections.contains(section.key());
        let node_open = !navigation.collapsed_nodes.contains(&node);
        let show_projects = navigation.layout != Layout::Merged && !collapsed(Section::Projects);
        let tree_open = show_projects && (navigation.layout == Layout::Projects || node_open);
        let mut projects = Vec::new();
        if show_projects {
            projects.extend(
                self.snapshot
                    .registered_projects()
                    .filter(|(_, project)| !navigation.archived(&node, &project.id)),
            );
            if tree_open {
                projects.sort_by_key(|(_, project)| !navigation.pinned(&node, &project.id));
            }
        }
        let filter = self.session_filter.filter();
        let mut shortcuts = Vec::new();
        for view in node_views
            .iter()
            .map(Some)
            .chain(node_views.is_empty().then_some(None))
        {
            let inactive = view.filter(|view| view.entity_id() != cx.entity_id());
            let target = inactive.map_or(self, |view| view.read(cx));
            shortcuts.extend(
                self.sidebar_sessions(target)
                    .map(|(index, session)| SessionRow {
                        index,
                        session,
                        inactive,
                    }),
            );
        }
        shortcuts.sort_by_key(|row| Reverse(navigation.order.timestamp(row.session)));
        let mut by_project = BTreeMap::<&str, Vec<_>>::new();
        if tree_open {
            by_project.extend(
                projects
                    .iter()
                    .filter(|(_, project)| self.navigation.open_projects.contains(&project.id))
                    .map(|(_, project)| (project.id.as_str(), Vec::new())),
            );
        }
        if !by_project.is_empty() {
            for row in shortcuts.iter().filter(|row| row.inactive.is_none()) {
                if let Some(group) = by_project.get_mut(row.session.project_id.as_str()) {
                    group.push((row.index, row.session));
                }
            }
        }
        let has_matches = !shortcuts.is_empty();
        let palette = self.palette;
        let current_node_disconnected =
            self.node.as_ref().is_some_and(|node| !node.is_local()) && !self.remote_online();
        let current = self.session;
        let project_selection = current.filter(|&index| {
            let Some(session) = self.snapshot.sessions.get(index) else {
                return false;
            };
            let Some(sessions) = by_project.get(session.project_id.as_str()) else {
                return false;
            };
            let section = if self.session_attention(index).is_some() {
                Section::Attention
            } else if session.pinned {
                Section::Pinned
            } else {
                Section::Recent
            };
            self.navigation.selected_in_project
                || collapsed(section)
                || (section == Section::Recent
                    && !self.sidebar_session_running(index, session)
                    && sessions
                        .iter()
                        .position(|(i, _)| *i == index)
                        .is_some_and(|position| {
                            preview_includes(
                                position,
                                self.navigation
                                    .full_project_sessions
                                    .contains(&session.project_id),
                            )
                        }))
        });
        let shortcut_selection = current.filter(|_| project_selection.is_none());
        let mut tree = ProjectRows::default();
        tree.rows.push((
            "projects-heading".into(),
            self.navigation_heading(Section::Projects, 0, cx)
                .into_any_element()
                .into(),
        ));
        if show_projects {
            if navigation.layout == Layout::Nodes
                && (multiple_nodes || self.node.is_some() || !projects.is_empty())
            {
                let label = self.navigation_node_label();
                let button = self
                    .navigation_tooltip(
                        self.navigation_control(self.button("project-node", ""), true)
                            .flex_1()
                            .min_w_0()
                            .justify_start()
                            .gap_1()
                            .pl(tree_inset(1))
                            .child(
                                icon(
                                    if node_open {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    12.0,
                                    palette.muted,
                                )
                                .flex_none(),
                            )
                            .child(self.navigation_node_icon(13.0))
                            .child(
                                self.text(label.clone(), 12.0, palette.text)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(
                                self.text(projects.len().to_string(), 11.0, palette.muted)
                                    .flex_none(),
                            )
                            .when(multiple_nodes, |button| {
                                button.child(icon("check", 12.0, palette.muted).flex_none())
                            }),
                        self.navigation_node_status_tooltip(&label),
                    )
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let node = shell.navigation_node_key();
                        toggle(&mut shell.preferences.navigation.collapsed_nodes, &node);
                        shell.navigation.project_menu = None;
                        shell.close_session_filter_menu();
                        shell.save_device_preferences();
                        cx.notify();
                    }));
                let row =
                    div()
                        .flex()
                        .items_center()
                        .child(button)
                        .when(self.node.is_some(), |row| {
                            let available = !self.local_node_unavailable();
                            row.child(
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.icon_button("node-add-project", "plus", 28.0),
                                        available,
                                    )
                                    .flex_none(),
                                    self.tr("在此节点添加项目", "Add Project to This Node"),
                                )
                                .when(available, |button| {
                                    button.on_click(cx.listener(|shell, _, window, cx| {
                                        shell.open_project_form_on_current_node(window, cx);
                                    }))
                                })
                                .when(!available, |button| button.opacity(0.5).cursor_default()),
                            )
                        });
                let row = row.when(current_node_disconnected, |row| {
                    row.rounded(px(6.0))
                        .bg(palette.hover)
                        .child(self.sidebar_node_reconnect(cx.entity(), cx))
                });
                tree.rows.push((
                    "node-heading".into(),
                    self.sidebar_node_menu(row, cx.entity(), self, cx).into(),
                ));
            }
            if tree_open {
                let depth = if navigation.layout == Layout::Projects {
                    1
                } else {
                    2
                };
                for (index, project) in projects {
                    let sessions = by_project.get(project.id.as_str());
                    tree.rows.push((
                        ("project-row", index).into(),
                        self.project_navigation_row(index, &node, depth, sessions.is_some(), cx)
                            .into_any_element()
                            .into(),
                    ));
                    if let Some(sessions) = sessions {
                        self.project_session_rows(
                            &mut tree,
                            index,
                            sessions,
                            depth + 1,
                            ProjectSessions::Current(project_selection),
                            cx,
                        );
                    }
                }
            }
        }
        if navigation.layout != Layout::Nodes
            && (navigation.layout == Layout::Merged || show_projects)
            && self.node.is_some()
        {
            let row = div()
                .flex()
                .items_center()
                .gap_1()
                .pl(tree_inset(1))
                .child(self.navigation_node_icon(13.0))
                .child(
                    self.text(self.navigation_node_label(), 12.0, palette.text)
                        .flex_1()
                        .truncate(),
                )
                .when(current_node_disconnected, |row| {
                    row.rounded(px(6.0))
                        .bg(palette.hover)
                        .child(self.sidebar_node_reconnect(cx.entity(), cx))
                });
            tree.rows.insert(
                1,
                (
                    "current-node-actions".into(),
                    self.sidebar_node_menu(row, cx.entity(), self, cx).into(),
                ),
            );
        }
        if multiple_nodes && (navigation.layout == Layout::Merged || !collapsed(Section::Projects))
        {
            let current_rows = tree.rows.split_off(1);
            let mut current_rows = Some(current_rows);
            for view in node_views {
                if view.entity_id() == cx.entity_id() {
                    tree.rows.extend(current_rows.take().unwrap_or_default());
                } else {
                    self.inactive_node_rows(&mut tree, view, cx);
                }
            }
            tree.rows
                .extend(saved_nodes.into_iter().map(|(address, id)| {
                    let key = SharedString::from(format!("disconnected-node:{address}"));
                    (
                        key.into(),
                        self.saved_node_row(address, id, tree_inset(1), cx).into(),
                    )
                }));
        }
        let mut attention = Vec::new();
        let mut pinned = Vec::new();
        let mut recent = Vec::new();
        for row in shortcuts {
            let target = row.inactive.map_or(self, |view| view.read(cx));
            let node = row.inactive.map(|view| view.entity_id());
            match tree.section(
                node,
                row.index,
                target.session_attention(row.index).is_some(),
                row.session.pinned,
            ) {
                Section::Attention => attention.push(row),
                Section::Pinned => pinned.push(row),
                Section::Recent => recent.push(row),
                Section::Projects => {}
            }
        }
        let mut rows = tree.rows;
        for (section, sessions) in [
            (Section::Attention, &attention),
            (Section::Pinned, &pinned),
            (Section::Recent, &recent),
        ] {
            if sessions.is_empty() && (section != Section::Recent || has_matches) {
                continue;
            }
            rows.push((
                section.key().into(),
                self.navigation_heading(section, sessions.len(), cx)
                    .mt_2()
                    .into_any_element()
                    .into(),
            ));
            if section == Section::Recent
                && !collapsed(section)
                && !has_matches
                && filter == super::session_filter::Filter::All
            {
                rows.push((
                    "empty-recent".into(),
                    self.text(
                        self.tr("暂无最近会话", "No recent conversations"),
                        12.0,
                        palette.muted,
                    )
                    .pl(tree_inset(1))
                    .py_1()
                    .into_any_element()
                    .into(),
                ));
            }
            if !collapsed(section) {
                rows.extend(sessions.iter().map(|&row| {
                    let id = row.inactive.map_or_else(
                        || ("session-row", row.index).into(),
                        |view| {
                            SharedString::from(format!(
                                "session-row-{:?}-{}",
                                view.entity_id(),
                                row.index
                            ))
                            .into()
                        },
                    );
                    let selected = row.inactive.is_none() && shortcut_selection == Some(row.index);
                    (
                        id,
                        viewport::Item::Session {
                            index: row.index,
                            inactive: row.inactive.cloned(),
                            depth: 1,
                            nested: false,
                            selected,
                            attention: section == Section::Attention,
                        },
                    )
                }));
            }
        }
        if let Some(notice) = self.session_filter_notice(has_matches) {
            rows.push(("filter-notice".into(), notice.into_any_element().into()));
        }
        rows
    }

    fn inactive_node_rows(
        &self,
        tree: &mut ProjectRows,
        view: &gpui::Entity<Shell>,
        cx: &Context<Self>,
    ) {
        let target = view.read(cx);
        let node = target.navigation_node_key();
        let navigation = &self.preferences.navigation;
        let layout = navigation.layout;
        let palette = self.palette;
        let label = self.navigation_label_for(target);
        let status = target.navigation_node_status_tooltip(&label);
        let mut projects: Vec<_> = target
            .snapshot
            .registered_projects()
            .filter(|(_, project)| !navigation.archived(&node, &project.id))
            .collect();
        let grouped = layout == Layout::Nodes;
        let open = !navigation.collapsed_nodes.contains(&node);
        {
            let mut button = self
                .navigation_control(self.button("inactive-node", ""), true)
                .flex_1()
                .min_w_0()
                .justify_start()
                .gap_1()
                .pl(tree_inset(1));
            if grouped {
                button = button.child(
                    icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.0,
                        palette.muted,
                    )
                    .flex_none(),
                );
            }
            let button = self
                .navigation_tooltip(
                    button
                        .child(target.navigation_node_icon(13.0))
                        .child(
                            self.text(label, 12.0, palette.text)
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                        .when(grouped, |button| {
                            button.child(self.text(projects.len().to_string(), 11.0, palette.muted))
                        }),
                    status.clone(),
                )
                .on_click(cx.listener({
                    let view = view.clone();
                    let node = node.clone();
                    move |shell, _, window, cx| {
                        if grouped {
                            toggle(&mut shell.preferences.navigation.collapsed_nodes, &node);
                            shell.navigation.project_menu = None;
                            shell.close_session_filter_menu();
                            shell.save_device_preferences();
                            cx.notify();
                        } else {
                            Workbench::switch_to(view.clone(), window, cx, |_, _, _| {});
                        }
                    }
                }));
            let row = div().flex().items_center().child(button).when(
                target.node.is_some() && !target.local_node_unavailable(),
                |row| {
                    let view = view.clone();
                    row.child(
                        self.navigation_tooltip(
                            self.navigation_control(
                                self.icon_button("inactive-node-add-project", "plus", 28.0),
                                true,
                            ),
                            self.tr("在此节点添加项目", "Add Project to This Node"),
                        )
                        .on_click(cx.listener(move |_, _, window, cx| {
                            Workbench::switch_to(
                                view.clone(),
                                window,
                                cx,
                                Shell::open_project_form_on_current_node,
                            );
                        })),
                    )
                },
            );
            let row = row.when(
                target.node.as_ref().is_some_and(|node| !node.is_local())
                    && !target.remote_online(),
                |row| row.child(self.sidebar_node_reconnect(view.clone(), cx)),
            );
            tree.rows.push((
                ("inactive-node", view.entity_id()).into(),
                self.sidebar_node_menu(row, view.clone(), target, cx).into(),
            ));
        }
        if layout == Layout::Merged || (grouped && !open) {
            return;
        }
        projects.sort_by_key(|(_, project)| !navigation.pinned(&node, &project.id));
        let mut by_project = BTreeMap::<&str, Vec<_>>::new();
        for (index, session) in self.sidebar_sessions(target) {
            if target
                .navigation
                .open_projects
                .contains(&session.project_id)
            {
                by_project
                    .entry(&session.project_id)
                    .or_default()
                    .push((index, session));
            }
        }
        let depth = if grouped { 2 } else { 1 };
        for (index, project) in projects {
            let row_id =
                SharedString::from(format!("inactive-project-{:?}-{index}", view.entity_id()));
            let opened = target.navigation.open_projects.contains(&project.id);
            let button = self
                .navigation_control(self.button("inactive-project", ""), true)
                .flex_1()
                .min_w_0()
                .h(px(30.0))
                .justify_start()
                .gap_1()
                .pl(tree_inset(depth))
                .child(icon(
                    if opened {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.0,
                    palette.muted,
                ))
                .child(icon(target.project_icon(project), 14.0, palette.muted))
                .child(
                    self.text(project.name.clone(), 13.0, palette.text)
                        .font_weight(FontWeight::MEDIUM)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .when(navigation.pinned(&node, &project.id), |button| {
                    button.child(icon("pin", 12.0, palette.muted))
                })
                .when(!grouped, |button| {
                    button.child(target.navigation_node_icon(12.0))
                })
                .on_click(cx.listener({
                    let view = view.clone();
                    let id = project.id.clone();
                    move |shell, _, _, cx| {
                        view.update(cx, |target, cx| {
                            toggle(&mut target.navigation.open_projects, &id);
                            cx.notify();
                        });
                        shell.navigation.project_menu = None;
                        cx.notify();
                    }
                }));
            let row = div()
                .child(self.navigation_tooltip(button, format!("{} · {status}", project.name)));
            let row = self.project_menu_controls(row, view, index, &project.name, cx);
            tree.rows
                .push((row_id.into(), row.into_any_element().into()));
            if opened {
                let mut sessions = by_project.remove(project.id.as_str()).unwrap_or_default();
                sessions.sort_by_key(|(_, session)| Reverse(navigation.order.timestamp(session)));
                self.project_session_rows(
                    tree,
                    index,
                    &sessions,
                    depth + 1,
                    ProjectSessions::Inactive(view),
                    cx,
                );
            }
        }
    }

    fn project_session_rows(
        &self,
        tree: &mut ProjectRows,
        project: usize,
        sessions: &[(usize, &SessionItem)],
        depth: usize,
        source: ProjectSessions<'_>,
        cx: &Context<Self>,
    ) {
        let (target, view, selected) = match source {
            ProjectSessions::Current(selected) => (self, None, selected),
            ProjectSessions::Inactive(view) => (view.read(cx), Some(view), None),
        };
        let row_id = |kind: &'static str, index| -> ElementId {
            if let Some(view) = view {
                SharedString::from(format!("{kind}-{:?}-{index}", view.entity_id())).into()
            } else {
                (kind, index).into()
            }
        };
        if view.is_none()
            && self.project == Some(project)
            && self.node.as_ref().is_some_and(|n| n.is_local())
        {
            let id = self.snapshot.projects[project].id.clone();
            for (i, destination) in self
                .project_destinations(work_plugin_api::UiSlot::ProjectTreeActions)
                .into_iter()
                .enumerate()
            {
                let id = id.clone();
                let key = row_id("project-panel", i);
                let button = self
                    .navigation_control(self.button(key.clone(), &destination.title), true)
                    .w_full()
                    .justify_start()
                    .pl(tree_inset(depth))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if shell.project == Some(project)
                            && shell
                                .snapshot
                                .projects
                                .get(project)
                                .is_some_and(|p| !p.removed && p.id == id)
                        {
                            shell.set_project_destination(destination.clone(), window);
                            cx.notify();
                        }
                    }));
                tree.rows.push((key, button.into_any_element().into()));
            }
        }
        if sessions.is_empty() {
            let label = if self.session_filter.filter() == super::session_filter::Filter::All {
                self.tr("暂无会话", "No conversations yet")
            } else {
                self.tr(
                    "没有符合筛选条件的会话",
                    "No conversations match the filter",
                )
            };
            tree.rows.push((
                row_id("empty-project-sessions", project),
                self.text(label, 12.0, self.palette.muted)
                    .pl(tree_inset(depth + 1))
                    .py_1()
                    .into_any_element()
                    .into(),
            ));
            return;
        }

        let id = &target.snapshot.projects[project].id;
        let show_all = target.navigation.full_project_sessions.contains(id);
        let mut hidden = 0;
        for (position, &(index, session)) in sessions.iter().enumerate() {
            let visible = preview_includes(position, false) || selected == Some(index);
            hidden += usize::from(!visible);
            if visible || show_all {
                if !target.sidebar_session_running(index, session) {
                    tree.suppress_recent
                        .insert((view.map(|view| view.entity_id()), index));
                }
                let row = viewport::Item::Session {
                    index,
                    inactive: view.cloned(),
                    depth,
                    nested: true,
                    selected: selected == Some(index),
                    attention: false,
                };
                tree.rows.push((row_id("project-session-row", index), row));
            }
        }
        if hidden > 0 {
            let label = if show_all {
                self.tr("收起会话", "Show Fewer Conversations").into()
            } else {
                format!("显示更多（{hidden}）")
            };
            let target_view = view.cloned();
            tree.rows.push((
                row_id("project-sessions-more", project),
                self.navigation_control(self.button(("show-more-sessions", project), ""), true)
                    .w_full()
                    .justify_start()
                    .pl(tree_inset(depth))
                    .gap_1()
                    .child(icon(
                        if show_all {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.0,
                        self.palette.muted,
                    ))
                    .child(self.text(label, 12.0, self.palette.muted))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        let toggle_preview = |shell: &mut Shell, cx: &mut Context<Shell>| {
                            let id = &shell.snapshot.projects[project].id;
                            toggle(&mut shell.navigation.full_project_sessions, id);
                            cx.notify();
                        };
                        if let Some(view) = &target_view {
                            view.update(cx, toggle_preview);
                        } else {
                            toggle_preview(shell, cx);
                        }
                    }))
                    .into_any_element()
                    .into(),
            ));
        }
    }

    pub(super) fn navigation_control(&self, button: Stateful<Div>, enabled: bool) -> Stateful<Div> {
        let palette = self.palette;
        button
            .tab_index(0)
            .tab_stop(enabled && self.navigation_keyboard_enabled())
            .focus(|button| button.bg(palette.hover).border_color(palette.muted))
            .border_1()
            .border_color(gpui::transparent_black())
    }

    fn project_navigation_row(
        &self,
        index: usize,
        node: &str,
        depth: usize,
        opened: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let project = &self.snapshot.projects[index];
        let navigation = &self.preferences.navigation;
        let pinned = navigation.pinned(node, &project.id);
        let row_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let project_id = project.id.clone();
        let row = self
            .navigation_control(self.button(("project", index), ""), true)
            .flex_1()
            .min_w_0()
            .pl(tree_inset(depth))
            .justify_start()
            .gap_1()
            .h(px(30.0))
            .when(
                self.session.is_none() && self.project == Some(index),
                |row| row.bg(palette.subtle).border_color(palette.line),
            )
            .child(icon(
                if opened {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.0,
                palette.muted,
            ))
            .child(icon(self.project_icon(project), 14.0, palette.muted))
            .child(
                self.text(project.name.clone(), 13.0, palette.text)
                    .font_weight(FontWeight::MEDIUM)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .when(pinned, |row| row.child(icon("pin", 12.0, palette.muted)))
            .when(navigation.layout == Layout::Projects, |row| {
                row.child(self.navigation_node_icon(12.0))
            });
        let controls = div()
            .on_children_prepainted({
                let row_bounds = row_bounds.clone();
                move |children, _, _| {
                    if let Some((first, last)) = children.first().zip(children.last()) {
                        row_bounds.set(Some(first.union(last)));
                    }
                }
            })
            .child(
                row.on_hover(cx.listener(move |shell, hovered: &bool, _, cx| {
                    if *hovered {
                        if let Some(row) = row_bounds.get() {
                            shell.schedule_project_preview(project_id.clone(), row, cx);
                        }
                    } else if shell.navigation.project_preview_target.as_ref() == Some(&project_id)
                    {
                        shell.navigation.project_preview_timer = None;
                        shell.navigation.project_preview_target = None;
                    }
                }))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    let id = &shell.snapshot.projects[index].id;
                    toggle(&mut shell.navigation.open_projects, id);
                    shell.navigation.project_menu = None;
                    cx.notify();
                })),
            );
        self.project_menu_controls(controls, &cx.entity(), index, &project.name, cx)
    }

    fn project_menu_controls(
        &self,
        controls: Div,
        view: &Entity<Shell>,
        index: usize,
        name: &str,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let menu_open =
            self.navigation.project_menu.as_ref().is_some_and(|menu| {
                menu.view.entity_id() == view.entity_id() && menu.index == index
            });
        let target = view.downgrade();
        let click_target = target.clone();
        let palette = self.palette;
        let row = controls
            .id(("project-controls", index))
            .debug_selector(|| format!("project-controls-{index}"))
            .flex()
            .items_center()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |shell, event: &gpui::MouseDownEvent, window, cx| {
                    shell.open_project_menu(target.clone(), index, event.position, window, cx);
                    cx.stop_propagation();
                }),
            );
        let actions = div()
            .debug_selector(|| format!("project-actions-{index}"))
            .flex()
            .flex_none()
            .items_center()
            .when(view.entity_id() == cx.entity_id(), |actions| {
                actions.child(
                    self.navigation_tooltip(
                        self.navigation_control(self.button(("project-compose", index), ""), true)
                            .size(Self::COMPACT_ICON_SIZE)
                            .px_0()
                            .child(icon("compose", 15.0, palette.muted)),
                        format!(
                            "{} · {}",
                            self.tr("新建对话", "New Conversation"),
                            self.project_target_label(&self.snapshot.projects[index].id)
                        ),
                    )
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.create_project_session(index, super::SessionCreation::New, window, cx)
                    })),
                )
            })
            .child(
                self.navigation_tooltip(
                    self.navigation_control(self.button(("project-menu", index), ""), true)
                        .w(px(24.0))
                        .h(px(30.0))
                        .px_0()
                        // A mouse-opened menu should not leave the button focused on dismissal.
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .when(menu_open, |button| button.bg(palette.hover))
                        .child(icon("ellipsis", 14.0, palette.muted)),
                    format!("{name} · {}", self.tr("项目操作", "Project Actions")),
                )
                .on_click(cx.listener(
                    move |shell, event: &ClickEvent, window, cx| {
                        if menu_open {
                            shell.dismiss_project_menu(window);
                            cx.notify();
                        } else {
                            shell.open_project_menu(
                                click_target.clone(),
                                index,
                                event.position(),
                                window,
                                cx,
                            );
                        }
                    },
                )),
            );
        ProjectControls {
            row,
            actions,
            menu_open,
        }
    }

    fn schedule_project_preview(
        &mut self,
        id: String,
        row: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.navigation.project_menu.is_some() || !self.navigation_keyboard_enabled() {
            return;
        }
        self.navigation.project_preview_timer = None;
        self.navigation.project_preview_target = Some(id.clone());
        if self
            .navigation
            .project_preview
            .as_ref()
            .is_some_and(|preview| preview.id == id)
        {
            return;
        }
        if self.navigation.project_preview.take().is_some() {
            cx.notify();
        }
        let timer = cx.background_executor().timer(Duration::from_millis(350));
        self.navigation.project_preview_timer = Some(cx.spawn(async move |shell, cx| {
            timer.await;
            let _ = shell.update(cx, |shell, cx| {
                let resources = shell
                    .snapshot
                    .projects
                    .iter()
                    .find(|project| project.id == id)
                    .and_then(|project| project.package_appearance.as_ref())
                    .map(|appearance| {
                        format!(
                            "{} · {}",
                            shell.tr("新会话", "New chats"),
                            appearance.package
                        )
                    });
                let read = shell.node.as_ref().map(|node| {
                    let read = node.read_project_resources(id.clone());
                    let abort = crate::data::AbortRead(read.abort_handle());
                    let project = id.clone();
                    let heading = resources.clone();
                    cx.spawn(async move |this, cx| {
                        let _abort = abort;
                        let Ok(Ok(state)) = read.await else { return };
                        let _ = this.update(cx, |shell, cx| {
                            let label = match state.selection {
                                Some(selected) => format!(
                                    "{} · {} {} · {} {}",
                                    heading
                                        .as_deref()
                                        .unwrap_or(shell.tr("新会话", "New chats")),
                                    shell.tr("技能", "Skills"),
                                    selected.skills.len(),
                                    shell.tr("扩展", "Extensions"),
                                    selected.extensions.len()
                                ),
                                None => shell
                                    .tr("新会话使用节点默认资源", "New chats use node defaults")
                                    .to_owned(),
                            };
                            if let Some(preview) = shell
                                .navigation
                                .project_preview
                                .as_mut()
                                .filter(|p| p.id == project)
                            {
                                preview.resources = Some(label);
                                cx.notify();
                            }
                        });
                    })
                });
                shell.navigation.project_preview = Some(ProjectPreview {
                    id,
                    row,
                    resources,
                    _read: read,
                });
                cx.notify();
            });
        }));
    }

    pub(super) fn project_preview_overlay(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.navigation_keyboard_enabled() {
            return None;
        }
        let preview = self.navigation.project_preview.as_ref()?;
        let (index, project) = self
            .snapshot
            .registered_projects()
            .find(|(_, project)| project.id == preview.id)?;
        let palette = self.palette;
        let pinned = self
            .preferences
            .navigation
            .pinned(&self.navigation_node_key(), &project.id);
        let (pin_icon, pin_label) = ProjectAction::Pin.appearance(pinned, self.preferences.locale);
        let mut total = 0;
        let mut active = 0;
        for (index, session) in self.snapshot.sessions.iter().enumerate() {
            if session.project_id == project.id && session.visible() {
                total += 1;
                let activity = self.live_session_activity(index).or(session.activity);
                active += usize::from(matches!(
                    activity,
                    Some(SessionActivity::Running | SessionActivity::AwaitingApproval)
                ));
            }
        }
        let bounds = preview.bounds(
            window.viewport_size(),
            !project.path.is_empty(),
            self.node.is_some(),
        );
        let line = |shape, label: String| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(PROJECT_PREVIEW_ROW_HEIGHT)
                .px_2()
                .child(icon(shape, 14.0, palette.muted).flex_none())
                .child(
                    self.text(label, 13.0, palette.text)
                        .min_w_0()
                        .line_clamp(1)
                        .truncate(),
                )
        };
        let panel = div()
            .id("project-hover-preview")
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .flex()
            .flex_col()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .p(px(4.0))
            .bg(palette.bg)
            .border_1()
            .border_color(palette.line)
            .rounded(px(10.0))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                if shell.navigation.clear_project_preview() {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        line(self.project_icon(project), project.name.clone())
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        self.navigation_tooltip(
                            self.icon_button("preview-pin", pin_icon, 28.0)
                                .when(pinned, |button| button.bg(palette.subtle))
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.navigation.clear_project_preview();
                                    shell.run_project_action(
                                        index,
                                        ProjectAction::Pin,
                                        window.mouse_position(),
                                        window,
                                        cx,
                                    );
                                })),
                            pin_label,
                        ),
                    ),
            )
            .child(line(
                "message-circle",
                format!("{total} 个会话 · {active} 个活跃"),
            ))
            .when_some(preview.resources.as_ref(), |panel, label| {
                panel.child(line("blocks", label.clone()))
            })
            .when(!project.path.is_empty(), |panel| {
                panel.child(
                    div()
                        .border_t_1()
                        .border_color(palette.line)
                        .child(line("folder", project.path.clone())),
                )
            })
            .when(self.node.is_some(), |panel| {
                panel.child(
                    self.button("preview-rename", "")
                        .h(PROJECT_PREVIEW_ROW_HEIGHT + px(1.0))
                        .border_t_1()
                        .border_color(palette.line)
                        .justify_start()
                        .px_0()
                        .child(line(
                            "pencil",
                            self.tr("重命名项目", "Rename Project").into(),
                        ))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.navigation.clear_project_preview();
                            shell.run_project_action(
                                index,
                                ProjectAction::Rename,
                                window.mouse_position(),
                                window,
                                cx,
                            );
                        })),
                )
            });
        let mut row = preview.row;
        row.size.width += PROJECT_PREVIEW_GAP;
        Some(
            div()
                .id("project-preview-pointer-area")
                .absolute()
                .inset_0()
                .on_mouse_move(cx.listener(move |shell, _, window, cx| {
                    let position = window.mouse_position();
                    if !row.contains(&position)
                        && !bounds.contains(&position)
                        && shell.navigation.clear_project_preview()
                    {
                        cx.notify();
                    }
                }))
                .child(panel),
        )
    }

    fn open_project_menu(
        &mut self,
        view: gpui::WeakEntity<Self>,
        index: usize,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_session_menu(window);
        self.dismiss_navigation_icon_menu(window);
        self.navigation.clear_project_preview();
        let Some(entity) = view.upgrade() else { return };
        let inactive = entity.entity_id() != cx.entity_id();
        let target = if inactive { entity.read(cx) } else { &*self };
        let Some(project) = target.snapshot.projects.get(index).filter(|p| !p.removed) else {
            return;
        };
        let project_id = project.id.clone();
        let local = target.node.as_ref().is_some_and(|node| node.is_local());
        let path = std::path::Path::new(&project.path);
        let mut items: Vec<_> = [
            (ProjectAction::SwitchNode, inactive && target.node.is_some()),
            (ProjectAction::Open, inactive),
            (ProjectAction::NewConversation, true),
            (ProjectAction::SavedConversations, local),
            (ProjectAction::ResourceConfiguration, target.node.is_some()),
            (ProjectAction::Rename, target.node.is_some()),
            (ProjectAction::Icon, true),
            (ProjectAction::Pin, true),
            (ProjectAction::OpenFolder, local && path.is_absolute()),
            (ProjectAction::CopyPath, !project.path.is_empty()),
            (ProjectAction::NodeInfo, target.node.is_some()),
            (ProjectAction::Archive, target.node.is_some()),
            (
                ProjectAction::Remove,
                target.node.is_some() && !target.local_node_unavailable(),
            ),
        ]
        .into_iter()
        .filter(|&(_, enabled)| enabled)
        .map(|(action, _)| (action, cx.focus_handle()))
        .collect();
        let entries = target.project_destinations(work_plugin_api::UiSlot::ProjectRowMenu);
        if let Some(position) = items
            .iter()
            .position(|(action, _)| *action == ProjectAction::NewConversation)
        {
            items.splice(
                position + 1..position + 1,
                entries
                    .into_iter()
                    .map(|entry| (ProjectAction::Plugin(entry), cx.focus_handle())),
            );
        }
        self.close_session_filter_menu();
        let trigger = window
            .focused(cx)
            .filter(|focus| self.navigation.scope.contains(focus, window))
            .unwrap_or_else(|| self.navigation.first.clone());
        items[0].1.focus(window);
        self.navigation.project_menu = Some(ProjectMenu {
            view,
            project_id,
            index,
            anchor,
            trigger,
            items,
        });
        cx.notify();
    }

    pub(super) fn project_menu_overlay(&self, cx: &Context<Self>) -> Option<gpui::Anchored> {
        let menu = self.navigation.project_menu.as_ref()?;
        let entity = menu.view.upgrade()?;
        let target = if entity.entity_id() == cx.entity_id() {
            self
        } else {
            entity.read(cx)
        };
        let project = target
            .snapshot
            .projects
            .get(menu.index)
            .filter(|p| !p.removed && p.id == menu.project_id)?;
        let palette = self.palette;
        let pinned = self
            .preferences
            .navigation
            .pinned(&target.navigation_node_key(), &project.id);
        let popup = div()
            .id("project-context-menu")
            .flex()
            .flex_col()
            .w(px(236.0))
            .p_1()
            .bg(palette.bg)
            .border_1()
            .border_color(palette.line)
            .rounded(px(9.0))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|shell, _, window, cx| {
                if shell.dismiss_project_menu(window) {
                    cx.notify();
                }
            }))
            .on_key_down(
                cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                    let backwards = match event.keystroke.key.as_str() {
                        "up" => true,
                        "down" => false,
                        "tab" => event.keystroke.modifiers.shift,
                        "escape" => {
                            shell.dismiss_project_menu(window);
                            cx.notify();
                            cx.stop_propagation();
                            return;
                        }
                        _ => return,
                    };
                    if let Some(menu) = &shell.navigation.project_menu {
                        let current = menu
                            .items
                            .iter()
                            .position(|(_, focus)| focus.is_focused(window));
                        let len = menu.items.len();
                        let next = current.map_or(0, |i| {
                            if backwards {
                                (i + len - 1) % len
                            } else {
                                (i + 1) % len
                            }
                        });
                        menu.items[next].1.focus(window);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .children(
                menu.items
                    .iter()
                    .enumerate()
                    .map(|(position, (action, focus))| {
                        let action = action.clone();
                        let (shape, label) = action.appearance(pinned, self.preferences.locale);
                        let color = if action == ProjectAction::Remove {
                            palette.danger
                        } else {
                            palette.text
                        };
                        div()
                            .flex()
                            .flex_col()
                            .when(action == ProjectAction::Archive, |row| {
                                row.child(div().h(px(1.0)).mx_1().my_1().bg(palette.line))
                            })
                            .child(
                                self.navigation_control(
                                    self.button(("project-action", position), "")
                                        .debug_selector(move || {
                                            format!("project-menu-row-{position}")
                                        }),
                                    true,
                                )
                                .w_full()
                                .h(px(30.0))
                                .justify_start()
                                .gap_2()
                                .track_focus(focus)
                                .child(icon(
                                    shape,
                                    14.0,
                                    if action == ProjectAction::Remove {
                                        color
                                    } else {
                                        palette.muted
                                    },
                                ))
                                .child(self.text(label.to_owned(), 13.0, color).truncate())
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        shell.run_project_menu_action(action.clone(), window, cx);
                                    },
                                )),
                            )
                    }),
            );
        Some(
            anchored()
                .position(menu.anchor)
                .offset(point(px(2.0), px(2.0)))
                .snap_to_window_with_margin(px(8.0))
                .child(popup),
        )
    }

    fn run_project_menu_action(
        &mut self,
        action: ProjectAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.navigation.project_menu.take() else {
            return;
        };
        menu.trigger.focus(window);
        cx.notify();
        let Some(view) = menu.view.upgrade() else {
            return;
        };
        let inactive = view.entity_id() != cx.entity_id();
        let target = if inactive { view.read(cx) } else { &*self };
        let index = menu.index;
        let Some(_) = target
            .snapshot
            .projects
            .get(index)
            .filter(|p| !p.removed && p.id == menu.project_id)
        else {
            return;
        };
        if inactive
            && !matches!(
                action,
                ProjectAction::SwitchNode
                    | ProjectAction::Pin
                    | ProjectAction::Archive
                    | ProjectAction::CopyPath
                    | ProjectAction::OpenFolder
            )
        {
            self.dismiss_drawer(window);
            Workbench::switch_to(view, window, cx, move |shell, window, cx| {
                if shell
                    .snapshot
                    .projects
                    .get(index)
                    .is_some_and(|p| !p.removed && p.id == menu.project_id)
                {
                    shell.run_project_action(index, action, menu.anchor, window, cx);
                }
            });
            return;
        }
        self.run_target_project_action(&view, index, action, menu.anchor, window, cx);
    }

    fn run_project_action(
        &mut self,
        index: usize,
        action: ProjectAction,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_target_project_action(&cx.entity(), index, action, anchor, window, cx);
    }

    fn run_target_project_action(
        &mut self,
        view: &Entity<Self>,
        index: usize,
        action: ProjectAction,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = if view.entity_id() == cx.entity_id() {
            &*self
        } else {
            view.read(cx)
        };
        let Some(project) = target.snapshot.projects.get(index).filter(|p| !p.removed) else {
            return;
        };
        let id = project.id.clone();
        match action {
            ProjectAction::SwitchNode => self.switch_sidebar_node(view.clone(), window, cx),
            ProjectAction::Pin => {
                let node = target.navigation_node_key();
                toggle(
                    self.preferences
                        .navigation
                        .pinned_projects
                        .entry(node)
                        .or_default(),
                    &id,
                );
                self.save_device_preferences();
            }
            ProjectAction::Archive => {
                self.set_project_archived(target.navigation_node_key(), &id, true, cx);
                self.navigation.first.focus(window);
            }
            ProjectAction::OpenFolder => {
                let path = std::path::Path::new(&project.path);
                if target.node.as_ref().is_some_and(|node| node.is_local()) && path.is_absolute() {
                    cx.open_with_system(path);
                }
            }
            ProjectAction::CopyPath => {
                cx.write_to_clipboard(ClipboardItem::new_string(project.path.clone()))
            }
            ProjectAction::Open => {
                if self.project == Some(index) {
                    self.reveal_project_navigation(index);
                } else {
                    self.open_project_welcome(index, window, cx);
                }
            }
            ProjectAction::SavedConversations => self.open_saved_conversations(index, window, cx),
            ProjectAction::NewConversation => {
                self.create_project_session(index, super::SessionCreation::New, window, cx);
            }
            ProjectAction::Plugin(destination) => {
                if !self
                    .project_destinations(work_plugin_api::UiSlot::ProjectRowMenu)
                    .contains(&destination)
                {
                    return;
                }
                if self.project != Some(index) {
                    if let Some(column) = self.project_column(index, cx) {
                        Workbench::switch_to(column, window, cx, move |shell, window, cx| {
                            if shell
                                .project
                                .is_some_and(|i| shell.snapshot.projects[i].id == id)
                            {
                                shell.set_project_destination(destination, window);
                                cx.notify();
                            }
                        });
                        return;
                    }
                    self.open_project_welcome(index, window, cx);
                }
                if self.project == Some(index) {
                    self.set_project_destination(destination, window);
                }
            }
            ProjectAction::ResourceConfiguration => {
                self.open_project_resource_configuration(index, window, cx);
            }
            ProjectAction::Rename => self.open_project_rename(index, window, cx),
            ProjectAction::Icon => {
                self.open_navigation_icon_menu(IconTarget::Project, id, anchor, window, cx);
            }
            ProjectAction::NodeInfo => {
                if self.layout.overlay == Some(Overlay::Navigation) {
                    self.dismiss_drawer(window);
                }
                self.open_collaboration_settings(window, cx);
            }
            ProjectAction::Remove => self.confirm_project_removal(index, window, cx),
        }
        cx.notify();
    }

    pub(super) fn set_project_archived(
        &mut self,
        node: String,
        id: &str,
        archived: bool,
        cx: &mut Context<Self>,
    ) {
        let projects = self
            .preferences
            .navigation
            .archived_projects
            .entry(node)
            .or_default();
        if archived {
            projects.insert(id.to_owned());
        } else {
            projects.remove(id);
        }
        self.save_device_preferences();
        cx.notify();
    }

    pub(super) fn archived_project_rows(&self, cx: &Context<Self>) -> Option<Div> {
        let node = self.navigation_node_key();
        let palette = self.palette;
        let mut projects = self
            .snapshot
            .registered_projects()
            .filter(|(_, project)| self.preferences.navigation.archived(&node, &project.id))
            .peekable();
        projects.peek()?;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(self.text(
                    self.tr("本设备隐藏的项目", "Projects Hidden on This Device"),
                    13.0,
                    palette.muted,
                ))
                .children(projects.map(|(index, project)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .border_t_1()
                        .border_color(palette.line)
                        .child(icon(self.project_icon(project), 14.0, palette.muted))
                        .child(
                            self.text(project.name.clone(), 14.0, palette.text)
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                        .child(
                            self.button(
                                ("restore-project", index),
                                self.tr("在本设备重新显示", "Show on This Device"),
                            )
                            .tab_index(0)
                            .focus(|button| button.bg(palette.hover))
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    shell.focus_composer(window);
                                    shell.set_project_archived(
                                        shell.navigation_node_key(),
                                        &shell.snapshot.projects[index].id.clone(),
                                        false,
                                        cx,
                                    );
                                },
                            )),
                        )
                })),
        )
    }

    pub(super) fn conversation_welcome(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let draft_key = self.draft_key();
        let project = self
            .project
            .and_then(|index| self.snapshot.projects.get(index));
        let choose_project = self.session.is_none() && project.is_some();
        let suggestions = [
            (
                "folder",
                self.tr("梳理项目结构", "Explore Project Structure"),
                self.tr("梳理项目结构，列出主要入口和模块边界。", "Explore the project structure and list the main entry points and module boundaries."),
            ),
            (
                "git-branch",
                self.tr("审阅当前变更", "Review Current Changes"),
                self.tr("审阅当前工作区变更，指出可能的回归。", "Review the current workspace changes and identify possible regressions."),
            ),
            (
                "list-checks",
                self.tr("检查测试覆盖", "Check Test Coverage"),
                self.tr("找出当前功能缺少的测试覆盖。", "Identify gaps in test coverage for the current functionality."),
            ),
        ];
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap_3()
            .px_4()
            .pb_3()
            .child(
                self.text(
                    self.tr("开始一段新对话", "Start a conversation"),
                    22.0,
                    palette.text,
                )
                .text_center()
                .font_weight(FontWeight::SEMIBOLD),
            )
            .when_some(project, |welcome, project| {
                let name = self
                    .text(self.project_target_label(&project.id), 13.0, palette.muted)
                    .min_w_0()
                    .line_clamp(1)
                    .truncate();
                if choose_project {
                    welcome.child(
                        self.button("welcome-project-picker", "")
                            .max_w(px(360.0))
                            .min_w_0()
                            .gap_2()
                            .tab_index(0)
                            .tab_stop(keyboard)
                            .focus(|button| button.bg(palette.hover))
                            .child(
                                icon(self.project_icon(project), 14.0, palette.muted).flex_none(),
                            )
                            .child(name)
                            .child(icon("chevron-down", 13.0, palette.muted).flex_none())
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.composer.welcome_project_picker =
                                    !shell.composer.welcome_project_picker;
                                cx.notify();
                            })),
                    )
                } else {
                    welcome.child(
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .max_w_full()
                            .gap_2()
                            .child(
                                icon(self.project_icon(project), 14.0, palette.muted).flex_none(),
                            )
                            .child(name),
                    )
                }
            })
            .when(
                choose_project && self.composer.welcome_project_picker,
                |welcome| {
                    welcome.child(
                        div()
                            .id("welcome-projects")
                            .w(px(260.0))
                            .max_h(px(140.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .p_1()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(palette.line)
                            .children(self.snapshot.registered_projects().map(
                                |(candidate, project)| {
                                    self.button(("welcome-project", candidate), "")
                                        .justify_start()
                                        .gap_2()
                                        .tab_index(0)
                                        .tab_stop(keyboard)
                                        .when(Some(candidate) == self.project, |row| {
                                            row.bg(palette.hover)
                                        })
                                        .focus(|row| row.bg(palette.hover))
                                        .child(icon(
                                            self.project_icon(project),
                                            13.0,
                                            palette.muted,
                                        ))
                                        .child(
                                            self.text(project.name.clone(), 13.0, palette.text)
                                                .min_w(px(0.0))
                                                .truncate(),
                                        )
                                        .on_click(cx.listener(move |shell, _, window, cx| {
                                            shell.open_project_welcome(candidate, window, cx)
                                        }))
                                },
                            )),
                    )
                },
            )
            .when(project.is_some(), |welcome| {
                welcome.child(div().flex().flex_wrap().justify_center().gap_2().children(
                    suggestions.into_iter().map(|(shape, label, text)| {
                        self.button(label, "")
                            .h(px(32.0))
                            .gap_2()
                            .border_1()
                            .border_color(palette.line)
                            .tab_index(0)
                            .tab_stop(keyboard)
                            .focus(|button| button.bg(palette.hover))
                            .child(icon(shape, 14.0, palette.muted))
                            .child(self.text(label, 13.0, palette.text))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                if shell.draft_key() != draft_key
                                    || !shell.conversation_is_empty()
                                    || shell.composer_is_marked()
                                {
                                    return;
                                }
                                let input = &mut shell.drafts.edit(draft_key).input;
                                let end = input.text.len();
                                if end == 0 {
                                    input.replace_completion(end..end, text);
                                } else {
                                    input.replace_completion(end..end, &format!("\n\n{text}"));
                                }
                                shell.composer.welcome_project_picker = false;
                                shell.focus_composer(window);
                                cx.notify();
                            }))
                    }),
                ))
            })
    }

    pub(super) fn dismiss_project_menu(&mut self, window: &mut Window) -> bool {
        let Some(menu) = self.navigation.project_menu.take() else {
            return false;
        };
        menu.trigger.focus(window);
        true
    }

    pub(super) fn create_project_session(
        &mut self,
        index: usize,
        source: super::SessionCreation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.project_column(index, cx) {
            let id = self.snapshot.projects[index].id.clone();
            Workbench::switch_to(target, window, cx, move |shell, window, cx| {
                if let Some(project) = shell
                    .project
                    .filter(|&i| shell.snapshot.projects[i].id == id)
                {
                    shell.create_project_session(project, source, window, cx);
                }
            });
            return;
        }
        if self.creation.in_flight() {
            if self.project == Some(index) && self.session.is_none() {
                self.focus_composer(window);
            }
            return;
        }
        if self
            .creation
            .readback_project()
            .is_some_and(|project| project != index)
        {
            return;
        }
        self.close_resource_catalog();
        self.dismiss_drawer(window);
        self.open_project_welcome(index, window, cx);
        self.create_session(source, cx);
    }

    pub(super) fn open_project_welcome(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigation.project_menu = None;
        self.close_session_filter_menu();
        if let Some(target) = self.project_column(index, cx) {
            self.dismiss_drawer(window);
            Workbench::switch_to(target, window, cx, |shell, window, _| {
                shell.focus_composer(window)
            });
            return;
        }
        let id = self.snapshot.projects[index].id.clone();
        self.navigation.open_projects.insert(id);
        self.select_project(index, cx);
        if self.layout.overlay == Some(Overlay::Navigation) {
            self.layout.overlay = None;
        }
        self.focus_composer(window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_actions_fade_continuously_on_quick_hover_changes() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut fade = ActionFade::hidden(start);
        assert_eq!(fade.opacity(false, start), 0.0);
        assert_eq!(fade.opacity(true, start), 0.0);
        let halfway = fade.opacity(true, at(60));
        assert!(halfway > 0.0 && halfway < 1.0);
        assert_eq!(fade.opacity(false, at(60)), halfway);
        let fading = fade.opacity(false, at(90));
        assert!(fading > 0.0 && fading < halfway);
        assert_eq!(fade.opacity(true, at(90)), fading);
        assert_eq!(fade.opacity(true, at(240)), 1.0);
        assert_eq!(fade.opacity(false, at(300)), 1.0);
        assert_eq!(fade.opacity(false, at(400)), 0.0);
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn project_actions_keep_their_position_and_open_the_menu(cx: &mut gpui::TestAppContext) {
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
                shell.preferences.navigation = Preferences::default();
                shell
            });
            crate::prepare_node_view(&view, window, cx, false);
            Workbench::root(view, window, cx)
        });
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();
        let row = cx.debug_bounds("project-controls-0").unwrap();
        let actions = cx.debug_bounds("project-actions-0").unwrap();
        assert_eq!(actions.size.width, Shell::COMPACT_ICON_SIZE + px(24.0));
        let menu = point(actions.right() - px(12.0), actions.center().y);
        for position in [row.center(), actions.center(), menu] {
            cx.simulate_mouse_move(position, None, Default::default());
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("project-actions-0"), Some(actions));
        }
        cx.simulate_click(menu, Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let view = Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            assert_eq!(
                view.read(cx)
                    .navigation
                    .project_menu
                    .as_ref()
                    .unwrap()
                    .index,
                0
            );
        });
    }

    #[test]
    fn hover_summary_shows_selected_resources_without_local_paths() {
        let state = serde_json::from_value(json!({
            "configuration": {"revision": 3, "desired": {
                "mainPackage": {"reference": "pkg", "identity": "review"},
                "packageInstructions": [],
                "skills": [{"reference": "skill", "identity": "/private/check/SKILL.md"}],
                "extensions": [{"identity": "diff"}],
                "tools": {"mode": "default"}, "supplementaryInstructions": ""
            }},
            "operations": [], "readiness": "closed"
        }))
        .unwrap();
        let summary = session_resource_summary(&state, true);
        for name in ["review", "check", "diff", "已关闭"] {
            assert!(summary.contains(name), "{summary}");
        }
        assert!(!summary.contains("private"));
        assert_eq!(short_resource_name(r"C:\work\lint\SKILL.md"), "lint");
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn running_sessions_stay_in_recent_when_projects_expand(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut snapshot = crate::data::Snapshot::fixture();
                snapshot.sessions[3].activity = Some(SessionActivity::Running);
                let mut shell = Shell::new(snapshot, None, window.appearance(), cx);
                shell.preferences.navigation = Preferences::load(&Value::Null);
                shell.navigation.open_projects =
                    BTreeSet::from(["rpi-work".into(), "pi-rust".into()]);
                shell
            });
            crate::prepare_node_view(&view, window, cx, false);
            Workbench::root(view, window, cx)
        });
        cx.update(|window, cx| {
            let view = Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            view.update(cx, |shell, cx| {
                let ids = |shell: &Shell| {
                    shell
                        .navigation_rows(window, cx)
                        .into_iter()
                        .map(|(id, _)| id)
                        .collect::<Vec<_>>()
                };
                let rows = ids(shell);
                for index in [0_usize, 3] {
                    assert!(rows.contains(&ElementId::from(("project-session-row", index))));
                    assert!(rows.contains(&ElementId::from(("session-row", index))));
                }
                assert!(!rows.contains(&ElementId::from(("session-row", 1_usize))));
                shell.snapshot.sessions[0].activity = Some(SessionActivity::Inactive);
                assert!(!ids(shell).contains(&ElementId::from(("session-row", 0_usize))));
                shell.navigation.open_projects.clear();
                let rows = ids(shell);
                for index in [0_usize, 3] {
                    let id = ElementId::from(("session-row", index));
                    assert_eq!(rows.iter().filter(|row| **row == id).count(), 1);
                }
            });
        });
    }

    #[test]
    fn recent_keeps_hidden_rows_and_same_index_on_other_nodes() {
        let mut tree = ProjectRows::default();
        let node = Some(gpui::EntityId::from(1));
        let other = Some(gpui::EntityId::from(2));
        for index in 0..8 {
            if preview_includes(index, false) {
                tree.suppress_recent.insert((node, index));
            }
        }
        assert_eq!(tree.section(node, 4, false, false), Section::Projects);
        assert_eq!(tree.section(node, 5, false, false), Section::Recent);
        assert!(preview_includes(5, true));
        assert_eq!(tree.section(other, 4, false, false), Section::Recent);
        assert_eq!(tree.section(None, 4, false, false), Section::Recent);
        assert_eq!(tree.section(node, 4, false, true), Section::Pinned);
        assert_eq!(tree.section(node, 4, true, true), Section::Attention);
        tree.suppress_recent.clear();
        assert_eq!(tree.section(node, 4, false, false), Section::Recent);
    }

    #[test]
    fn navigation_preferences_round_trip_with_node_scoped_projects() {
        let previous = Preferences::load(&Value::Null);
        assert_eq!(previous.layout, Layout::Nodes);
        assert_eq!(previous.order, SessionOrder::Updated);
        assert!(previous.collapsed_sections.is_empty());
        assert!(!previous.archived("node:desktop", "work"));
        let stored = json!({
            "layout": "flat",
            "collapsedSections": ["needs-attention", "recent"],
            "collapsedNodes": ["node:desktop"],
            "pinnedProjects": {"node:desktop": ["work"]},
            "archivedProjects": {"node:remote": ["work"]},
            "nodeNames": {"node:remote": "Build server"},
        });
        let navigation = Preferences::load(&stored);
        assert_eq!(navigation.layout, Layout::Projects);
        assert!(navigation.pinned("node:desktop", "work"));
        assert!(!navigation.pinned("node:remote", "work"));
        assert!(!navigation.archived("node:desktop", "work"));
        assert!(navigation.archived("node:remote", "work"));
        assert_eq!(
            navigation.node_names.get("node:remote").map(String::as_str),
            Some("Build server")
        );
        assert_eq!(navigation.value()["sessionOrder"], "updated");
        let mut legacy = navigation.value();
        legacy.as_object_mut().unwrap().remove("sessionOrder");
        assert_eq!(
            legacy.as_object_mut().unwrap().remove("icons"),
            Some(json!({"projects": {}, "sessions": {}}))
        );
        assert_eq!(legacy, stored);

        let merged = Preferences::load(&json!({"layout": "merged", "sessionOrder": "created"}));
        assert_eq!(merged.layout, Layout::Merged);
        assert_eq!(merged.order, SessionOrder::Created);
        assert_eq!(merged.value()["layout"], "merged");
        assert_eq!(merged.value()["sessionOrder"], "created");
    }
}
