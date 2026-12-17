//! Docking, resizing, navigation and inspector layout.

use super::{
    Shell, desktop_plugins::Input as PluginInput, primary_modifier, project_files, workbench_search,
};
use gpui::{Context, CursorStyle, MouseButton, MouseMoveEvent, Window, div, prelude::*, px};
use work_plugin_api::UiSlot;

pub(super) const COMPACT_NAVIGATION_WIDTH: f32 = 700.0;
pub(super) const EXPANDED_NAVIGATION_WIDTH: f32 = 1200.0;
pub(super) const NAVIGATION_WIDTH: f32 = 275.0;
pub(super) const MIN_NAVIGATION_WIDTH: f32 = 220.0;
pub(super) const WORKBENCH_RAIL_WIDTH: f32 = 42.0;
pub(super) const MIN_DOCKED_CHAT_WIDTH: f32 = 600.0;
pub(super) const MIN_INSPECTOR_WIDTH: f32 = 320.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NavigationLayout {
    Drawer,
    Collapsed,
    Expanded,
}

impl NavigationLayout {
    pub(super) fn for_width(width: f32) -> Self {
        if width <= COMPACT_NAVIGATION_WIDTH {
            Self::Drawer
        } else if width < EXPANDED_NAVIGATION_WIDTH {
            Self::Collapsed
        } else {
            Self::Expanded
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Overlay {
    Navigation,
    Inspector,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sidebar {
    Navigation,
    Inspector,
    FileTree,
}

#[derive(Clone, Copy)]
pub(super) struct SidebarResize {
    pub(super) side: Sidebar,
    pub(super) pointer_x: f32,
    pub(super) width: f32,
}

impl SidebarResize {
    pub(super) fn width_at(self, pointer_x: f32) -> f32 {
        let delta = pointer_x - self.pointer_x;
        (self.width
            + match self.side {
                Sidebar::Navigation | Sidebar::FileTree => delta,
                Sidebar::Inspector => -delta,
            })
        .round()
    }
}

pub(super) fn navigation_width_limit(window_width: f32, keep_inspector: bool) -> f32 {
    let available = window_width - WORKBENCH_RAIL_WIDTH - MIN_DOCKED_CHAT_WIDTH;
    if keep_inspector && available >= MIN_NAVIGATION_WIDTH + MIN_INSPECTOR_WIDTH {
        available - MIN_INSPECTOR_WIDTH
    } else {
        available.max(NAVIGATION_WIDTH)
    }
}
pub(super) struct State {
    pub(super) navigation: NavigationLayout,
    pub(super) navigation_open: Option<bool>,
    pub(super) navigation_width: Option<f32>,
    pub(super) overview_open: bool,
    pub(super) auto_hide_empty_changes: bool,
    pub(super) immersive: bool,
    pub(super) immersive_overlay: Option<Overlay>,
    pub(super) immersive_toggle: gpui::FocusHandle,
    pub(super) inspector_focus: gpui::FocusHandle,
    pub(super) inspector_fullscreen: bool,
    pub(super) inspector_width: Option<f32>,
    pub(super) file_tree_width: Option<f32>,
    pub(super) resize: Option<SidebarResize>,
    pub(super) overlay: Option<Overlay>,
}

impl State {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            navigation: NavigationLayout::Expanded,
            navigation_open: None,
            navigation_width: None,
            overview_open: false,
            auto_hide_empty_changes: true,
            immersive: false,
            immersive_overlay: None,
            immersive_toggle: cx.focus_handle().tab_stop(true),
            inspector_focus: cx.focus_handle(),
            inspector_fullscreen: false,
            inspector_width: None,
            file_tree_width: None,
            resize: None,
            overlay: None,
        }
    }

    // A new selection leaves focus mode, but keeps the user's pane sizes.
    pub(super) fn leave_session(&mut self) {
        self.immersive = false;
        self.immersive_overlay = None;
        self.inspector_fullscreen = false;
    }
}

impl Shell {
    pub(super) fn desktop_navigation_open(&self) -> bool {
        self.layout
            .navigation_open
            .unwrap_or(self.layout.navigation == NavigationLayout::Expanded)
    }

    fn docked_navigation_visible(&self, width: f32) -> bool {
        let layout = NavigationLayout::for_width(width);
        layout != NavigationLayout::Drawer
            && !self.layout.immersive
            && self
                .layout
                .navigation_open
                .unwrap_or(layout == NavigationLayout::Expanded)
    }

    pub(super) fn docked_navigation_width(&self, width: f32) -> f32 {
        if self.docked_navigation_visible(width) {
            self.layout
                .navigation_width
                .unwrap_or(NAVIGATION_WIDTH)
                .clamp(MIN_NAVIGATION_WIDTH, navigation_width_limit(width, false))
        } else {
            0.0
        }
    }

    pub(super) fn inspector_uses_drawer(&self, width: f32) -> bool {
        let rail = if width <= COMPACT_NAVIGATION_WIDTH || self.layout.immersive {
            0.0
        } else {
            WORKBENCH_RAIL_WIDTH
        };
        width - rail - self.docked_navigation_width(width)
            < MIN_DOCKED_CHAT_WIDTH + MIN_INSPECTOR_WIDTH
    }

    pub(super) fn sync_inspector_layout(&mut self, drawer: bool) {
        if self.layout.immersive {
            return;
        }
        if drawer && self.layout.overlay.is_none() && self.desktop_inspector_open() {
            self.layout.overview_open = false;
            self.layout.overlay = Some(Overlay::Inspector);
        } else if !drawer && self.layout.overlay == Some(Overlay::Inspector) {
            self.layout.overview_open = true;
            self.layout.auto_hide_empty_changes = false;
            self.layout.overlay = None;
        }
    }

    pub(super) fn close_navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_sidebar_display();
        self.dismiss_session_menu(window);
        self.navigation.clear_project_preview();
        self.navigation.project_menu = None;
        self.close_session_filter_menu();
        if self.layout.overlay == Some(Overlay::Navigation) {
            self.layout.overlay = None;
        } else {
            self.layout.navigation_open = Some(false);
        }
        self.navigation.toggle.focus(window);
        cx.notify();
    }

    pub(super) fn toggle_navigation(
        &mut self,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exit_inspector_fullscreen(window);
        if narrow && self.layout.overlay == Some(Overlay::Navigation)
            || !narrow && self.desktop_navigation_open()
        {
            self.close_navigation(window, cx);
            return;
        }
        self.navigation.project_menu = None;
        self.close_session_filter_menu();
        self.navigation.reopen();
        if narrow {
            self.layout.overlay = Some(Overlay::Navigation);
            self.navigation.first.focus(window);
        } else {
            self.layout.navigation_open = Some(true);
        }
        cx.notify();
    }

    pub(super) fn transcript_find_available(&self, _window: &Window) -> bool {
        self.transcript_search_visible() && !self.transcript.user_history.browsing()
    }

    pub(super) fn handle_workbench_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let stroke = &event.keystroke;
        let modifiers = stroke.modifiers;
        let cycle = stroke.key == "tab" && modifiers.control && !modifiers.platform;
        if cycle || (primary_modifier(modifiers) && matches!(stroke.key.as_str(), "t" | "w")) {
            if self.layout.inspector_fullscreen
                || self.layout.overlay.is_some()
                || self.layout.inspector_focus.contains_focused(window, cx)
                || self.navigation.session_menu.is_some()
                || self.navigation.project_menu.is_some()
            {
                return false;
            }
            if cycle {
                if modifiers.alt
                    || modifiers.function
                    || !self.navigation_keyboard_enabled()
                    || self.focused_input_is_marked(window)
                {
                    return false;
                }
                return self.cycle_session_tab(modifiers.shift, window, cx);
            }
        }
        if !primary_modifier(stroke.modifiers) || stroke.modifiers.alt || stroke.modifiers.function
        {
            return false;
        }
        if stroke.key == "f" && !stroke.modifiers.shift && self.source_find_focused(window, cx) {
            return false;
        }
        let Some(command) = workbench_search::COMMANDS.iter().find(|command| {
            command.shortcut.is_some_and(|(key, shift)| {
                stroke.key.eq_ignore_ascii_case(key) && stroke.modifiers.shift == shift
            })
        }) else {
            return false;
        };
        if !self.navigation_keyboard_enabled()
            || self.focused_input_is_marked(window)
            || !command.available(self, window)
        {
            return false;
        }
        if !event.is_held {
            self.plugin_ui.dismiss_header_menu(window);
            (command.execute)(self, window, cx);
        }
        true
    }

    pub(super) fn open_new_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.exit_inspector_fullscreen(window);
        self.dismiss_drawer(window);
        if let Some(project) = self.project {
            self.open_project_welcome(project, window, cx);
        } else if self.node.as_ref().is_some_and(crate::data::Node::is_local) {
            self.choose_conversation_directory(super::SessionCreation::New, window, cx);
        } else {
            self.focus_composer(window);
            cx.notify();
        }
    }

    pub(super) fn dismiss_drawer(&mut self, window: &mut Window) -> bool {
        let width = window.viewport_size().width;
        let visible = match self.layout.overlay {
            Some(Overlay::Navigation) => width <= px(COMPACT_NAVIGATION_WIDTH),
            Some(Overlay::Inspector) => true,
            None => false,
        };
        if visible {
            let navigation = self.layout.overlay == Some(Overlay::Navigation);
            self.layout.overlay = None;
            self.navigation.project_menu = None;
            self.close_session_filter_menu();
            if navigation {
                self.close_sidebar_display();
                self.dismiss_navigation_icon_menu(window);
                self.navigation.clear_project_preview();
                self.navigation.toggle.focus(window);
                return true;
            }
            self.layout.inspector_fullscreen = false;
            self.layout.overview_open = false;
            self.plugin_ui.inspector_menu = false;
            self.plugin_ui.suspend_inspector();
            self.focus_composer(window);
        }
        visible
    }

    pub(super) fn toggle_immersive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layout.inspector_fullscreen = false;
        if !self.exit_immersive(window) {
            self.layout.immersive_overlay = self.layout.overlay;
            self.dismiss_drawer(window);
            self.dismiss_session_menu(window);
            self.dismiss_project_menu(window);
            self.dismiss_navigation_icon_menu(window);
            self.dismiss_session_filter_menu(window);
            self.close_sidebar_display();
            self.composer.config.close_menu();
            self.browser.restore_composer_focus();
            self.layout.immersive = true;
            self.layout.immersive_toggle.focus(window);
        }
        cx.notify();
    }

    pub(super) fn exit_immersive(&mut self, window: &mut Window) -> bool {
        if !std::mem::take(&mut self.layout.immersive) {
            return false;
        }
        let width = window.viewport_size().width;
        self.layout.overlay =
            self.layout
                .immersive_overlay
                .take()
                .filter(|overlay| match overlay {
                    Overlay::Navigation => width <= px(COMPACT_NAVIGATION_WIDTH),
                    Overlay::Inspector => true,
                });
        let drawer = self.inspector_uses_drawer(f32::from(width));
        self.sync_inspector_layout(drawer);
        match self.layout.overlay {
            Some(Overlay::Navigation) => self.navigation.first.focus(window),
            Some(Overlay::Inspector) => self.layout.inspector_focus.focus(window),
            None if self.layout.immersive_toggle.is_focused(window) => self.focus_composer(window),
            None => {}
        }
        true
    }

    pub(super) fn desktop_inspector_open(&self) -> bool {
        self.layout.overview_open
            && (self.plugin_ui.inspector.is_some()
                || !(self.layout.auto_hide_empty_changes
                    && self.session.is_none()
                    && self.files.tab == project_files::Tab::Changes
                    && (self.project.is_none() || self.files.changes_empty() == Some(true))))
    }

    pub(super) fn reveal_inspector(&mut self, window: &mut Window) {
        self.exit_immersive(window);
        let drawer = self.inspector_uses_drawer(f32::from(window.viewport_size().width));
        self.layout.overview_open = !drawer;
        self.layout.overlay = drawer.then_some(Overlay::Inspector);
        self.layout.auto_hide_empty_changes = false;
        self.layout.inspector_focus.focus(window);
    }

    fn toggle_inspector_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.exit_inspector_fullscreen(window) {
            self.close_transcript_search(window, cx);
            self.layout.auto_hide_empty_changes = false;
            self.layout.resize = None;
            self.layout.inspector_fullscreen = true;
            self.layout.inspector_focus.focus(window);
        }
        cx.notify();
    }

    pub(super) fn exit_inspector_fullscreen(&mut self, window: &mut Window) -> bool {
        let was_fullscreen = std::mem::take(&mut self.layout.inspector_fullscreen);
        if was_fullscreen {
            self.layout.inspector_focus.focus(window);
        }
        was_fullscreen
    }

    pub(super) fn close_inspector_panel(&mut self, window: &mut Window) {
        self.layout.inspector_fullscreen = false;
        self.plugin_ui.inspector_menu = false;
        if self.layout.overlay == Some(Overlay::Inspector) {
            self.dismiss_drawer(window);
        } else {
            self.layout.overview_open = false;
            self.plugin_ui.suspend_inspector();
            self.layout.auto_hide_empty_changes = false;
            self.focus_composer(window);
        }
    }
}
impl Shell {
    pub(super) fn sidebar_divider(
        &self,
        side: Sidebar,
        edge: f32,
        width: f32,
        limits: std::ops::RangeInclusive<f32>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = match side {
            Sidebar::Navigation => "navigation-divider",
            Sidebar::Inspector => "inspector-divider",
            Sidebar::FileTree => "file-tree-divider",
        };
        let line = self.palette.line.opacity(0.5);
        let (min_width, max_width) = (*limits.start(), *limits.end());
        let dragging = self.layout.resize.is_some_and(|drag| drag.side == side);
        let shell = cx.weak_entity();
        div()
            .id(id)
            .absolute()
            .left(px(edge - 4.0))
            .top_0()
            .bottom_0()
            .w(px(8.0))
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |style| style.bg(line))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |shell, event: &gpui::MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        *shell.sidebar_width_override(side) = None;
                        shell.layout.resize = None;
                    } else {
                        shell.layout.resize = Some(SidebarResize {
                            side,
                            width,
                            pointer_x: f32::from(event.position.x),
                        });
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .when(dragging, |divider| divider.bg(line))
            .child(gpui::canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    if dragging {
                        window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                    }
                    let on_move = shell.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase != gpui::DispatchPhase::Capture {
                            return;
                        }
                        let Some(entity) = on_move.upgrade() else {
                            return;
                        };
                        let Some(drag) = entity
                            .read(cx)
                            .layout
                            .resize
                            .filter(|drag| drag.side == side)
                        else {
                            return;
                        };
                        entity.update(cx, |shell, cx| {
                            shell.resize_sidebar(drag, event, width, min_width..=max_width, cx)
                        });
                    });
                    window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture
                            && event.button == MouseButton::Left
                            && let Some(entity) = shell.upgrade()
                            && entity
                                .read(cx)
                                .layout
                                .resize
                                .is_some_and(|drag| drag.side == side)
                        {
                            entity.update(cx, |shell, cx| {
                                shell.layout.resize = None;
                                cx.stop_propagation();
                                cx.notify();
                            });
                        }
                    });
                },
            ))
    }

    fn resize_sidebar(
        &mut self,
        drag: SidebarResize,
        event: &MouseMoveEvent,
        width: f32,
        limits: std::ops::RangeInclusive<f32>,
        cx: &mut Context<Self>,
    ) {
        let (min_width, max_width) = (*limits.start(), *limits.end());
        if !event.dragging() {
            self.layout.resize = None;
            cx.notify();
            return;
        }
        let proposed = drag
            .width_at(f32::from(event.position.x))
            .clamp(min_width, max_width);
        let preferred = self.sidebar_width_override(drag.side);
        if proposed != preferred.unwrap_or(width).clamp(min_width, max_width) {
            *preferred = Some(proposed);
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn sidebar_width_override(&mut self, side: Sidebar) -> &mut Option<f32> {
        match side {
            Sidebar::Navigation => &mut self.layout.navigation_width,
            Sidebar::Inspector => &mut self.layout.inspector_width,
            Sidebar::FileTree => &mut self.layout.file_tree_width,
        }
    }

    pub(super) fn inspector_panel(
        &self,
        width: f32,
        height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        div()
            .id("project-inspector")
            .tab_index(0)
            .tab_stop(false)
            .track_focus(&self.layout.inspector_focus)
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(palette.bg)
            .when(!self.layout.inspector_fullscreen, |panel| {
                panel.border_l_1().border_color(palette.line)
            })
            .child(self.inspector_header(cx))
            .child(if let Some(plugin) = self.plugin_inspector(window, cx) {
                if let Some(id) = self.plugin_browser_tab() {
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .child(self.browser_contents(id, cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .h(px((height * 0.32).min(260.)))
                                .border_t_1()
                                .border_color(palette.line)
                                .child(plugin),
                        )
                        .into_any_element()
                } else {
                    plugin
                }
            } else if self.files.tab == project_files::Tab::Attachment {
                self.attachment_panel_body(cx)
            } else if self.files.tab == project_files::Tab::ConversationPreview {
                self.conversation_preview_body(width, cx)
            } else if let Some(id) = self.files.tab.browser_id() {
                self.browser_contents(id, cx)
            } else {
                self.project_contents(width, height, cx)
            })
    }

    fn inspector_header(&self, cx: &mut Context<Self>) -> gpui::Div {
        let palette = self.palette;
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(46.0))
            .px(px(8.0))
            .border_b_1()
            .border_color(palette.line)
            .child(
                div()
                    .id("inspector-tab-scroll")
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_x_scroll()
                    .child(self.project_tabs(cx))
                    .children(self.attachment_panel_tab(cx))
                    .children(self.conversation_preview_tab(cx))
                    .child(self.browser_tabs(cx))
                    .children(self.plugin_items(UiSlot::InspectorTabs, PluginInput::default(), cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .children(self.plugin_inspector_menu(cx))
                    .when(self.selected_browser_tab().is_some(), |bar| {
                        bar.children(self.plugin_items(
                            UiSlot::BrowserToolbar,
                            PluginInput::default(),
                            cx,
                        ))
                    })
                    .children(self.browser_automation_control(cx))
                    .children(self.browser_manager_control(cx))
                    .children(self.browser_upload_control(cx))
                    .children(self.browser_copy_control(cx))
                    .children(self.browser_devtools_control(cx))
                    .child(
                        self.navigation_tooltip(
                            self.icon_button(
                                "inspector-fullscreen",
                                if self.layout.inspector_fullscreen {
                                    "minimize"
                                } else {
                                    "maximize"
                                },
                                26.0,
                            ),
                            match (
                                self.selected_browser_tab().is_some(),
                                self.layout.inspector_fullscreen,
                            ) {
                                (true, true) => self.tr("退出网页全屏", "Exit Webpage Full Screen"),
                                (true, false) => self.tr("网页全屏", "View Webpage Full Screen"),
                                (false, true) => {
                                    self.tr("退出右侧栏全屏查看", "Exit Full Screen Sidebar")
                                }
                                (false, false) => {
                                    self.tr("全屏查看右侧栏", "View Sidebar Full Screen")
                                }
                            },
                        )
                        .tab_index(0)
                        .tab_stop(self.project_keyboard_enabled())
                        .focus(|button| button.bg(palette.hover))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.toggle_inspector_fullscreen(window, cx);
                        })),
                    )
                    .child(
                        self.navigation_tooltip(
                            self.icon_button("close-inspector", "x", 26.0),
                            self.tr("关闭项目面板", "Close Project Panel"),
                        )
                        .tab_index(0)
                        .tab_stop(self.project_keyboard_enabled())
                        .focus(|button| button.bg(palette.hover))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.close_inspector_panel(window);
                                cx.notify();
                            },
                        )),
                    ),
            )
    }
}
#[cfg(test)]
mod sidebar_tests {
    use super::*;

    #[test]
    fn sidebars_resize_from_the_pointer_offset_in_opposite_directions() {
        let left = SidebarResize {
            side: Sidebar::Navigation,
            pointer_x: 319.0,
            width: 275.0,
        };
        let right = SidebarResize {
            side: Sidebar::Inspector,
            pointer_x: 1082.0,
            width: 320.0,
        };
        assert_eq!(left.width_at(319.0), 275.0);
        assert_eq!(right.width_at(1082.0), 320.0);
        let file_tree = SidebarResize {
            side: Sidebar::FileTree,
            pointer_x: 960.0,
            width: 152.0,
        };
        assert_eq!(left.width_at(359.0), 315.0);
        assert_eq!(right.width_at(1042.0), 360.0);
        assert_eq!(file_tree.width_at(1000.0), 192.0);
    }

    #[test]
    fn navigation_width_leaves_room_for_the_conversation_and_docked_inspector() {
        let width = 1400.0;
        let limit = navigation_width_limit(width, true);
        assert_eq!(
            width - WORKBENCH_RAIL_WIDTH - limit,
            MIN_DOCKED_CHAT_WIDTH + MIN_INSPECTOR_WIDTH
        );
        let dock_threshold = WORKBENCH_RAIL_WIDTH
            + MIN_NAVIGATION_WIDTH
            + MIN_DOCKED_CHAT_WIDTH
            + MIN_INSPECTOR_WIDTH;
        assert_eq!(
            navigation_width_limit(dock_threshold, true),
            MIN_NAVIGATION_WIDTH
        );
        assert_eq!(
            navigation_width_limit(width, false),
            limit + MIN_INSPECTOR_WIDTH
        );
        assert_eq!(
            navigation_width_limit(COMPACT_NAVIGATION_WIDTH + 1.0, false),
            NAVIGATION_WIDTH
        );
    }
}
