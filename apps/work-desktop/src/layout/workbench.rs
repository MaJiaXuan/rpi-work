//! A single geometry pass coordinates the navigation, chat, inspector and overlays.

use super::{
    MIN_DOCKED_CHAT_WIDTH, MIN_INSPECTOR_WIDTH, MIN_NAVIGATION_WIDTH, NAVIGATION_WIDTH,
    NavigationLayout, Overlay, READING_INSET, READING_WIDTH, Shell, Sidebar, WORKBENCH_RAIL_WIDTH,
    navigation_width_limit, project_files,
};
use crate::shell::{exit_guard, workbench::Workbench};
use gpui::{
    App, Context, Div, Entity, RenderOnce, Stateful, Window, div, prelude::*, px, relative,
};
use work_plugin_api::UiSlot;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inspector {
    Closed,
    Docked,
    Drawer,
    Fullscreen,
}

impl Inspector {
    fn mode(
        fullscreen: bool,
        open: bool,
        immersive: bool,
        drawer: bool,
        overlay: Option<Overlay>,
    ) -> Self {
        if fullscreen {
            Self::Fullscreen
        } else if drawer && overlay == Some(Overlay::Inspector) {
            Self::Drawer
        } else if open && !drawer && !immersive {
            Self::Docked
        } else {
            Self::Closed
        }
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    width: f32,
    height: f32,
    compact: bool,
    rail: f32,
    navigation: f32,
    navigation_limit: f32,
    inspector: Inspector,
    inspector_width: f32,
    inspector_limit: f32,
    inset: f32,
    composer_width: f32,
    reading_width: f32,
}

#[derive(IntoElement)]
struct SecondaryColumn {
    view: Entity<Shell>,
    geometry: Geometry,
}

impl RenderOnce for SecondaryColumn {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.view.update(cx, |shell, cx| {
            shell.composer.inputs.repaint.read(cx);
            shell.apply_appearance(window.appearance(), false);
            shell.desktop_plugins.begin_frame();
            let body = shell.column_body(self.geometry, false, window, cx);
            shell.desktop_plugins.end_frame();
            body
        })
    }
}

impl Shell {
    fn sync_navigation_mode(
        &mut self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let navigation_layout = NavigationLayout::for_width(width);
        if self.layout.navigation != navigation_layout {
            self.layout.navigation = navigation_layout;
            let sidebar_display = self.dismiss_sidebar_display(window);
            self.dismiss_session_menu(window);
            self.dismiss_project_menu(window);
            self.dismiss_session_filter_menu(window);
            self.navigation.reopen();
            if (sidebar_display || self.navigation.scope.contains_focused(window, cx))
                && (navigation_layout == NavigationLayout::Drawer
                    || !self.desktop_navigation_open())
            {
                self.navigation.toggle.focus(window);
            }
            if self.layout.overlay == Some(Overlay::Navigation) {
                self.layout.overlay = None;
            }
        }
        navigation_layout == NavigationLayout::Drawer
    }

    fn sync_panel_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_session_management_focus(window, cx);
        self.sync_question_dialog(window, cx);
        self.sync_file_references(window, cx);
        let transcript_visible = self.transcript_search_visible();
        self.sync_transcript_search(
            transcript_visible && !self.transcript.user_history.browsing(),
            window,
            cx,
        );
        if self.changelog.is_some()
            || self.search_input_open()
            || self.session_context.open
            || self.comment.is_some()
            || self.project_form.open
            || self.project_form.removal.is_some()
            || self.question.is_some()
            || self.saved_conversations.is_some()
            || self.session_management.open()
            || self.layout.overlay.is_some()
            || self.layout.inspector_fullscreen
        {
            self.composer.config.close_menu();
        }
    }

    fn workbench_geometry(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Geometry {
        let width = f32::from(window.viewport_size().width);
        let height = f32::from(window.viewport_size().height);
        let compact = self.sync_navigation_mode(width, window, cx);
        let drawer = self.inspector_uses_drawer(width);
        self.sync_inspector_layout(drawer);
        let inspector_open = self.desktop_inspector_open();
        self.layout.inspector_fullscreen &=
            inspector_open || self.layout.overlay == Some(Overlay::Inspector);
        let inspector_fullscreen = self.layout.inspector_fullscreen;
        let rail = if compact || self.layout.immersive || inspector_fullscreen {
            0.0
        } else {
            WORKBENCH_RAIL_WIDTH
        };
        let inspector = Inspector::mode(
            inspector_fullscreen,
            inspector_open,
            self.layout.immersive,
            drawer,
            self.layout.overlay,
        );
        let docked = inspector == Inspector::Docked;
        let navigation_limit = navigation_width_limit(width, docked);
        let navigation = if inspector_fullscreen {
            0.0
        } else {
            self.docked_navigation_width(width)
        };
        let remaining = width - rail - navigation;
        self.sync_panel_focus(window, cx);
        let default_inspector_width = (width * 0.38)
            .round()
            .max(project_files::SPLIT_VIEW_WIDTH + 30.0);
        let inspector_limit = (remaining - MIN_DOCKED_CHAT_WIDTH).max(MIN_INSPECTOR_WIDTH);
        let dock_width = self
            .layout
            .inspector_width
            .unwrap_or(default_inspector_width)
            .clamp(MIN_INSPECTOR_WIDTH, inspector_limit);
        let drawer_width = (width - 20.0).min(default_inspector_width);
        let inspector_width = if inspector_fullscreen {
            width
        } else if docked {
            dock_width
        } else {
            drawer_width
        };
        let inset = if compact { 14.0 } else { READING_INSET };
        let available = remaining - if docked { dock_width } else { 0.0 } - inset * 2.0;
        let composer_width = self.preferences.message_width(available);
        let reading_width = if self.layout.immersive {
            available.max(0.0)
        } else {
            composer_width
        };

        Geometry {
            width,
            height,
            compact,
            rail,
            navigation,
            navigation_limit,
            inspector,
            inspector_width,
            inspector_limit,
            inset,
            composer_width,
            reading_width,
        }
    }

    fn sync_inspector_surfaces(
        &mut self,
        geometry: &Geometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inspector_visible = geometry.inspector != Inspector::Closed;
        let docked = geometry.inspector == Inspector::Docked;
        let Geometry {
            navigation,
            inspector_width,
            ..
        } = *geometry;
        self.sync_plugin_inspector(inspector_visible, self.plugin_panel_visible(window), cx);
        self.sync_changes_watch(inspector_visible && self.plugin_ui.inspector.is_none(), cx);
        if self.layout.resize.is_some_and(|drag| match drag.side {
            Sidebar::Navigation => navigation == 0.0,
            Sidebar::Inspector => !docked,
            Sidebar::FileTree => {
                !inspector_visible
                    || inspector_width < project_files::SPLIT_VIEW_WIDTH
                    || self.files.tab != project_files::Tab::Files
                    || self.plugin_ui.inspector.is_some()
            }
        }) {
            self.layout.resize = None;
        }
        #[cfg(target_os = "macos")]
        if !inspector_visible
            || self.files.tab != project_files::Tab::Attachment
            || self.plugin_ui.inspector.is_some()
            || !self.browser_surface_available()
        {
            self.attachment_panel.hide_native();
        }
        self.browser.hide_inactive(
            self.selected_browser_tab()
                .filter(|_| inspector_visible && self.browser_surface_available()),
            window,
            cx,
        );
    }

    pub(super) fn workbench_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let geometry = self.workbench_geometry(window, cx);
        self.sync_inspector_surfaces(&geometry, window, cx);
        let Geometry {
            width, navigation, ..
        } = geometry;
        let inspector_visible = geometry.inspector != Inspector::Closed;
        let palette = self.palette;
        let welcome = self.conversation_is_empty();
        let workbench = div()
            .id("workbench")
            .when(self.transcript.search.open, |body| {
                body.track_focus(&self.transcript.search.workbench_scope)
            })
            .when(
                self.empty_workbench() && self.navigation_keyboard_enabled(),
                |body| body.track_focus(&self.composer.inputs.focus),
            )
            .relative()
            .capture_any_mouse_down(cx.listener(|shell, _, _, cx| {
                #[cfg(target_os = "linux")]
                shell.focus_workbench_from_plugin_panel();
                if std::mem::take(&mut shell.transcript.reading_keyboard_focus) {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::workbench_key_down))
            .flex()
            .flex_col()
            .size(relative(1.0))
            .bg(palette.bg)
            .child(self.header(window, width, inspector_visible, cx))
            .child(self.workbench_body(&geometry, welcome, window, cx))
            .when(
                navigation > 0.0 || self.layout.overlay == Some(Overlay::Navigation),
                |body| {
                    body.when_some(self.project_preview_overlay(window, cx), |body, panel| {
                        body.child(gpui::deferred(panel).with_priority(4))
                    })
                    .when_some(self.sidebar_display_overlay(cx), |body, menu| {
                        body.child(gpui::deferred(menu).with_priority(5))
                    })
                },
            )
            .when_some(self.project_menu_overlay(cx), |body, menu| {
                body.child(gpui::deferred(menu).with_priority(5))
            })
            .when_some(self.session_menu_overlay(window, cx), |body, menu| {
                body.child(gpui::deferred(menu).with_priority(5))
            })
            .when_some(self.navigation_icon_menu(cx), |body, menu| {
                body.child(gpui::deferred(menu).with_priority(5))
            });
        let workbench = self.workbench_dialogs(workbench, &geometry, window, cx);
        workbench.when_some(self.agent_navigation_notice(cx), |body, notice| {
            body.capture_key_down(cx.listener(|shell, _, _, cx| {
                shell.agent_navigation = None;
                cx.notify();
            }))
            .child(gpui::deferred(notice).with_priority(115))
        })
    }

    fn workbench_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.node_share.is_background() {
            return;
        }
        let key = &event.keystroke.key;
        let modifiers = event.keystroke.modifiers;
        if self.handle_workbench_shortcut(event, window, cx) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if key == "tab"
            && self.navigation_keyboard_enabled()
            && !modifiers.platform
            && !modifiers.alt
            && !modifiers.control
        {
            if self.layout.overlay == Some(Overlay::Navigation) {
                self.navigation.tab(modifiers.shift, window, cx);
            } else if modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            self.reveal_resource_focus(window);
            if !self.transcript.reading_keyboard_focus {
                self.transcript.reading_keyboard_focus = true;
                cx.notify();
            }
            cx.stop_propagation();
        }
        if key == "escape"
            && !event.is_held
            && !modifiers.modified()
            && !self.focused_input_is_marked(window)
            && (self.browser.dismiss_manager()
                || self.close_node_name(window, cx)
                || self.dismiss_node_connection_dialog(window, cx)
                || self.dismiss_project_removal(window)
                || self.close_project_node_list(window)
                || self.plugin_ui.dismiss_header_menu(window)
                || self.close_transcript_search(window, cx)
                || (self.plugin_ui.close_message_menu() && {
                    self.transcript.focus.focus(window);
                    true
                })
                || (self.layout.inspector_focus.contains_focused(window, cx)
                    && self.cancel_git_form(window, cx))
                || self.dismiss_project_form()
                || self.dismiss_session_management(window, cx)
                || self.dismiss_question(window, cx)
                || self.cancel_comment()
                || self.composer.config.close_menu()
                || self.dismiss_session_filter_menu(window)
                || self.dismiss_sidebar_display(window)
                || self.dismiss_navigation_icon_menu(window)
                || self.dismiss_project_menu(window)
                || self.dismiss_session_menu(window)
                || self.dismiss_focused_history(window, cx)
                || self.navigation.clear_project_preview()
                || std::mem::take(&mut self.composer.welcome_project_picker)
                || self.exit_inspector_fullscreen(window)
                || self.dismiss_focused_attachment_preview(window, cx)
                || self.dismiss_drawer(window)
                || self.exit_immersive(window)
                || self.stop_from_escape(window, cx))
        {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn workbench_body(
        &mut self,
        geometry: &Geometry,
        welcome: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Geometry {
            width,
            height,
            compact,
            rail,
            navigation,
            navigation_limit,
            inspector,
            inspector_width,
            inspector_limit,
            ..
        } = *geometry;
        let inspector_fullscreen = inspector == Inspector::Fullscreen;
        let inspector_drawer = inspector == Inspector::Drawer;
        let docked = inspector == Inspector::Docked;
        div()
            .id("workbench-body")
            .relative()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .when(rail > 0.0, |body| body.child(self.rail(cx)))
            .when(navigation > 0.0, |body| {
                body.child(self.sidebar(navigation, cx))
            })
            .when(!inspector_fullscreen, |body| {
                body.child(self.conversation_columns(geometry, welcome, window, cx))
            })
            .when(docked || inspector_fullscreen, |body| {
                body.child(
                    div()
                        .relative()
                        .flex_none()
                        .h_full()
                        .child(self.inspector_panel(inspector_width, height, window, cx)),
                )
            })
            .when(navigation > 0.0, |body| {
                body.child(self.sidebar_divider(
                    Sidebar::Navigation,
                    rail + navigation,
                    navigation,
                    MIN_NAVIGATION_WIDTH..=navigation_limit,
                    cx,
                ))
            })
            .when(docked, |body| {
                body.child(self.sidebar_divider(
                    Sidebar::Inspector,
                    width - inspector_width,
                    inspector_width,
                    MIN_INSPECTOR_WIDTH..=inspector_limit,
                    cx,
                ))
            })
            .when(
                (compact && self.layout.overlay == Some(Overlay::Navigation)) || inspector_drawer,
                |body| self.workbench_drawer(body, geometry, window, cx),
            )
    }
    fn workbench_drawer(
        &mut self,
        body: Stateful<Div>,
        geometry: &Geometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Geometry {
            height,
            inspector_width,
            ..
        } = *geometry;
        let inspector_drawer = geometry.inspector == Inspector::Drawer;
        body.child(
            div()
                .id("workbench-scrim")
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000028))
                .occlude()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_session_filter_menu();
                    this.dismiss_drawer(window);
                    cx.notify();
                })),
        )
        .when(self.layout.overlay == Some(Overlay::Navigation), |body| {
            body.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .occlude()
                    .child(self.sidebar(NAVIGATION_WIDTH, cx)),
            )
        })
        .when(inspector_drawer, |body| {
            body.child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .occlude()
                    .child(self.inspector_panel(inspector_width, height, window, cx)),
            )
        })
    }

    fn conversation_columns(
        &mut self,
        geometry: &Geometry,
        welcome: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dock = if geometry.inspector == Inspector::Docked {
            geometry.inspector_width
        } else {
            0.
        };
        let available = geometry.width - geometry.rail - geometry.navigation - dock;
        let Some(workbench) = Workbench::from_window(window, cx) else {
            return self
                .conversation_body(geometry, welcome, false, window, cx)
                .into_any_element();
        };
        let Some((columns, scroll)) = workbench.read(cx).column_layout(available) else {
            return self
                .conversation_body(geometry, welcome, false, window, cx)
                .into_any_element();
        };
        let mut strip = div()
            .id("conversation-columns")
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_x_scroll()
            .track_scroll(&scroll);
        for (index, (view, width)) in columns.into_iter().enumerate() {
            let active = view.entity_id() == cx.entity_id();
            let mut column = div()
                .id(("conversation-column", view.entity_id()))
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .h_full()
                .w(px(width))
                .overflow_hidden();
            let inset = if width < 540. { 12. } else { geometry.inset };
            let geometry = Geometry {
                width,
                inset,
                ..*geometry
            };
            column = if active {
                column.child(self.column_body(geometry, true, window, cx))
            } else {
                column.child(SecondaryColumn { view, geometry })
            };
            if index > 0 {
                column = column.child(workbench.read(cx).column_divider(
                    index - 1,
                    available,
                    self.palette.line,
                    cx,
                ));
            }
            strip = strip.child(column);
        }
        strip.into_any_element()
    }

    fn column_body(
        &mut self,
        mut geometry: Geometry,
        active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let available = geometry.width - geometry.inset * 2.;
        geometry.composer_width = self.preferences.message_width(available);
        geometry.reading_width = geometry.composer_width;
        let palette = self.palette;
        let selected = cx.entity();
        let close = cx.entity();
        let title = self
            .session
            .and_then(|index| self.snapshot.sessions.get(index))
            .map_or_else(
                || self.tr("新会话", "New Conversation"),
                |session| self.session_title(session),
            )
            .to_owned();
        let tabs = self.session_tab_strip(cx);
        let welcome = self.conversation_is_empty();
        div()
            .id("column-content")
            .track_focus(&self.column_focus)
            .tab_stop(false)
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .capture_any_mouse_down(move |_, window, cx| {
                if !active {
                    Workbench::activate(&selected, window, cx);
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .h(px(36.))
                    .border_b_1()
                    .border_color(if active {
                        palette.strong_line
                    } else {
                        palette.line
                    })
                    .when(active && tabs.is_none(), |bar| bar.bg(palette.subtle))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .when(tabs.is_none(), |row| {
                                row.child(
                                    self.text(
                                        title,
                                        13.,
                                        if active { palette.text } else { palette.muted },
                                    )
                                    .min_w_0()
                                    .truncate()
                                    .px_3(),
                                )
                            })
                            .children(tabs),
                    )
                    .child(
                        self.navigation_tooltip(
                            self.navigation_control(
                                self.icon_button("close-column", "x", 26.),
                                true,
                            ),
                            self.tr("关闭分栏", "Close Column"),
                        )
                        .flex_none()
                        .mr_1()
                        .on_click(move |_, window, cx| {
                            exit_guard::close_column(close.clone(), window, cx);
                        }),
                    ),
            )
            .child(self.conversation_body(&geometry, welcome, true, window, cx))
    }

    fn conversation_body(
        &mut self,
        geometry: &Geometry,
        welcome: bool,
        in_column: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Geometry {
            inset,
            reading_width,
            composer_width,
            navigation,
            ..
        } = *geometry;
        // Both the workbench and independently repainted columns render a composer here.
        self.sync_composer_commands(window);
        // Keep tabs outside the welcome page's scrolling and vertical padding.
        let tabs = (!in_column).then(|| self.session_tab_strip(cx)).flatten();
        let centered = welcome && !in_column && tabs.is_none();
        let content = div()
            .id("conversation-content")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(welcome, |area| {
                area.overflow_y_scroll()
                    .py_4()
                    .child(div().flex_1().min_h_0())
                    .child(self.conversation_welcome(cx))
                    .when_some(
                        self.plugin_group("plugin-home-cards", UiSlot::HomeCards, cx),
                        |area, cards| {
                            area.child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .justify_center()
                                    .px_4()
                                    .child(cards),
                            )
                        },
                    )
            })
            .when(!welcome, |area| {
                area.child(self.transcript_element(inset, reading_width, window, cx))
            })
            .when(
                navigation == 0.0
                    && self.layout.overlay != Some(Overlay::Navigation)
                    && self.startup.is_some(),
                |area| {
                    area.child(
                        div()
                            .w_full()
                            .max_w(px(READING_WIDTH))
                            .mx_auto()
                            .px_3()
                            .child(self.runtime_card(cx)),
                    )
                },
            )
            .when(centered, |area| {
                area.child(self.composer(inset, composer_width, cx))
            })
            .when(welcome, |area| area.child(div().flex_1().min_h_0()));
        div()
            .id("conversation-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(tabs)
            .child(content)
            .when(!centered && !self.empty_workbench(), |body| {
                body.child(self.composer(inset, composer_width, cx))
            })
    }

    fn workbench_dialogs(
        &mut self,
        workbench: Stateful<Div>,
        geometry: &Geometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Geometry { width, height, .. } = *geometry;
        let workbench = workbench
            .when(self.runtime_dialog_open(), |body| {
                body.child(gpui::deferred(self.runtime_dialog(width, cx)).with_priority(130))
            })
            .when_some(self.changelog_dialog(height, cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(140))
            })
            .when_some(self.saved_conversations_dialog(cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(100))
            })
            .when_some(self.session_management_dialog(cx), |body, dialog| {
                body.child(
                    gpui::deferred(dialog).with_priority(self.session_management.dialog_priority()),
                )
            })
            .when_some(self.comment.as_ref(), |body, comment| {
                body.child(gpui::deferred(self.comment_dialog(comment, cx)).with_priority(100))
            })
            .when(
                self.project_form.open && !self.node_connection_dialog_open(),
                |body| {
                    body.child(
                        gpui::deferred(self.render_project_form(window, cx)).with_priority(100),
                    )
                },
            )
            .when_some(self.project_removal_dialog(cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(100))
            })
            .when_some(self.node_name_dialog(cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(110))
            })
            .when_some(self.node_connection_dialog(cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(110))
            })
            .when_some(self.question.as_ref(), |body, question| {
                body.child(
                    gpui::deferred(self.question_dialog(question, window, height, cx))
                        .with_priority(100),
                )
            })
            .when(self.settings.open, |body| {
                body.child(
                    gpui::deferred(self.settings_dialog(width, height, window, cx))
                        .with_priority(110),
                )
            })
            .when(self.workbench_search.open, |body| {
                body.child(
                    gpui::deferred(self.workbench_search_dialog(window, cx)).with_priority(110),
                )
            })
            .when(self.session_context.open, |body| {
                body.child(
                    gpui::deferred(self.session_context_dialog(window, cx)).with_priority(110),
                )
            })
            .when_some(self.session_result_alert(cx), |body, alert| {
                body.child(gpui::deferred(alert).with_priority(120))
            })
            .when_some(self.finish_notice.as_ref(), |body, (message, _)| {
                body.child(
                    gpui::deferred(
                        div()
                            .absolute()
                            .bottom(px(25.0))
                            .left(px(14.0))
                            .right(px(14.0))
                            .flex()
                            .justify_center()
                            .child(
                                self.text(message.clone(), 13.0, self.palette.text)
                                    .border_1()
                                    .border_color(self.palette.strong_line)
                                    .bg(self.palette.bg)
                                    .rounded(px(8.0))
                                    .shadow_md()
                                    .px(px(14.0))
                                    .py(px(9.0)),
                            ),
                    )
                    .with_priority(120),
                )
            });
        workbench.when(self.node_share.is_background(), |body| {
            body.child(gpui::deferred(self.node_share_dialog(width, height, cx)).with_priority(150))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Inspector, Overlay};

    #[test]
    fn inspector_respects_drawer_overlay_and_immersive_mode() {
        use Inspector::*;
        let mode =
            |immersive, drawer, overlay| Inspector::mode(false, true, immersive, drawer, overlay);
        assert!(mode(false, false, None) == Docked);
        assert!(mode(true, false, None) == Closed);
        assert!(mode(false, true, None) == Closed);
        assert!(mode(false, true, Some(Overlay::Navigation)) == Closed);
        assert!(mode(true, true, Some(Overlay::Inspector)) == Drawer);
        assert!(Inspector::mode(true, false, true, true, Some(Overlay::Inspector)) == Fullscreen);
    }
}
