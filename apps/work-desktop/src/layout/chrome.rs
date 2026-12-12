//! Workbench rail, title bar and welcome view.

use super::{COMPACT_NAVIGATION_WIDTH, Shell, WORKBENCH_RAIL_WIDTH, feature_entries, workbench};
use crate::icons::icon;
use gpui::{Context, Div, FontWeight, Window, WindowControlArea, div, prelude::*, px};
use work_core::{ConnectionState, RunPhase};
use work_plugin_api::UiSlot;

impl Shell {
    pub(super) fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let downloads = self.resource_download_count();
        let rail_button = |id, shape, label, active| {
            self.navigation_tooltip(
                self.navigation_control(self.icon_button(id, shape, 34.0), true)
                    .h(px(34.0))
                    .when(active, |button| button.bg(palette.hover)),
                label,
            )
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .flex_none()
            .w(px(WORKBENCH_RAIL_WIDTH))
            .py(px(8.0))
            .gap(px(5.0))
            .bg(palette.titlebar)
            .child(
                rail_button(
                    "rail-conversation",
                    "terminal",
                    self.tr("对话", "Chat"),
                    false,
                )
                .on_click(cx.listener(|shell, _, window, _| {
                    shell.focus_composer(window);
                })),
            )
            .child(
                rail_button(
                    "rail-resources",
                    "blocks",
                    self.resource_entry_label(),
                    false,
                )
                .relative()
                .when(downloads > 0, |button| {
                    button.child(
                        div()
                            .absolute()
                            .top(px(-4.0))
                            .right(px(-2.0))
                            .h(px(12.0))
                            .min_w(px(12.0))
                            .px(px(3.0))
                            .rounded_full()
                            .bg(palette.info)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                self.text(downloads.to_string(), 10.0, palette.bg)
                                    .line_height(px(12.0)),
                            ),
                    )
                })
                .when(
                    downloads == 0
                        && (self.has_new_resource_result()
                            || self.known_resource_update().is_some()),
                    |button| {
                        button.child(
                            div()
                                .absolute()
                                .top(px(3.0))
                                .right(px(3.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(palette.info),
                        )
                    },
                )
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.open_resource_downloads(window, cx);
                })),
            )
            .when(
                self.preferences.entries.shows(feature_entries::Entry::Goal),
                |rail| {
                    rail.child(
                        rail_button("rail-goal", "goal", self.tr("目标模式", "Goal Mode"), false)
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.open_feature_settings(window, cx)
                            })),
                    )
                },
            )
            .when(
                self.preferences
                    .entries
                    .shows(feature_entries::Entry::Collaboration),
                |rail| {
                    rail.child(
                        rail_button(
                            "rail-collaboration",
                            "laptop-phone",
                            self.tr("工作协同", "Collaboration"),
                            false,
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.open_collaboration_settings(window, cx)
                        })),
                    )
                },
            )
            .children(self.plugin_group("plugin-rail-actions", UiSlot::SidebarRailActions, cx))
            .child(div().flex_1())
            .child(
                rail_button("settings", "settings", self.tr("设置", "Settings"), false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
    }

    pub(super) fn header(
        &self,
        window: &Window,
        width: f32,
        inspector_visible: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let compact = width <= COMPACT_NAVIGATION_WIDTH;
        let left_inset = if cfg!(target_os = "macos") {
            75.0
        } else {
            12.0
        };
        let focused = self.layout.immersive || self.layout.inspector_fullscreen;
        let title_left = if focused {
            112.0
        } else {
            left_inset + if compact { 44.0 } else { 94.0 }
        };
        let title_left = (width * 0.22).max(title_left);
        let title_right = (width * 0.22).max(200.0);
        let multiple_nodes = workbench::Workbench::from_window(window, cx)
            .is_some_and(|view| view.read(cx).nodes().len() > 1);
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(38.0))
            .bg(palette.titlebar)
            .pr(px(if compact { 5.0 } else { 12.0 }))
            .pl(px(left_inset))
            .child(
                div()
                    .id("header-drag-area")
                    .absolute()
                    .left(px(left_inset))
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .window_control_area(WindowControlArea::Drag)
                    // Windows handles caption double-clicks in the non-client area.
                    .when(!cfg!(target_os = "windows"), |area| {
                        area.on_click(|event, window, _| {
                            if event.click_count() == 2 && !window.is_fullscreen() {
                                window.zoom_window();
                            }
                        })
                    }),
            )
            .child(
                div()
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .children(
                        [
                            (
                                false,
                                "session-back",
                                "history-back",
                                self.help.is_some() || self.history_target(false).is_some(),
                            ),
                            (
                                true,
                                "session-forward",
                                "history-forward",
                                self.history_target(true).is_some(),
                            ),
                        ]
                        .into_iter()
                        .filter(|_| !compact && !focused)
                        .map(|(forward, id, shape, enabled)| {
                            self.navigation_tooltip(
                                self.navigation_control(self.icon_button(id, shape, 26.0), enabled)
                                    .h(px(26.0))
                                    .when(!enabled, |button| button.opacity(0.35).cursor_default())
                                    .when(enabled, |button| {
                                        button.on_click(cx.listener(move |this, _, _, cx| {
                                            this.step_history(forward, cx)
                                        }))
                                    }),
                                if forward {
                                    self.tr("前进", "Forward")
                                } else {
                                    self.tr("后退", "Back")
                                },
                            )
                        }),
                    )
                    .when(!focused, |left| {
                        left.child(
                            self.navigation_tooltip(
                                self.navigation_control(
                                    self.icon_button("navigation", "panel-left", 28.0),
                                    true,
                                )
                                .track_focus(&self.navigation.toggle)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.toggle_navigation(compact, window, cx)
                                    },
                                )),
                                self.tr("切换侧栏", "Toggle Sidebar"),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(title_left))
                    .right(px(title_right))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_w(px(0.0))
                    .gap_1()
                    .when_some(
                        self.session
                            .and_then(|index| self.snapshot.sessions.get(index))
                            .map(|session| self.session_icon(session))
                            .or_else(|| {
                                self.project
                                    .and_then(|index| self.snapshot.projects.get(index))
                                    .map(|project| self.project_icon(project))
                            })
                            .filter(|shape| {
                                self.help.is_none()
                                    && !matches!(*shape, "folder" | "message-circle")
                            }),
                        |title, shape| title.child(icon(shape, 14.0, palette.muted)),
                    )
                    // Reserve room for the icon and conversation/plugin menus.
                    .child(
                        self.header_location(
                            width - title_left - title_right - 90.,
                            multiple_nodes,
                        ),
                    )
                    .when(self.node.is_some() && self.session.is_some(), |header| {
                        header.child(div().occlude().child(self.session_actions_button(cx)))
                    })
                    .children(self.plugin_view_menu(cx)),
            )
            .child({
                let immersive = self.layout.immersive;
                let show_history = self.transcript_search_visible();
                div()
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .when(self.node.is_some(), |actions| {
                        actions.child(
                            self.navigation_tooltip(
                                self.navigation_control(
                                    self.button("header-node", "")
                                        .w(px(28.0))
                                        .px_0()
                                        .child(self.navigation_node_icon(16.0)),
                                    true,
                                )
                                .on_click(cx.listener(
                                    |shell, _, window, cx| {
                                        shell.open_collaboration_settings(window, cx);
                                    },
                                )),
                                self.navigation_node_status_tooltip(&self.navigation_node_label()),
                            ),
                        )
                    })
                    .when(
                        self.session.is_some() && !self.layout.inspector_fullscreen,
                        |actions| {
                            actions.child(
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.icon_button(
                                            "header-immersive",
                                            if immersive { "minimize" } else { "maximize" },
                                            28.0,
                                        ),
                                        true,
                                    )
                                    .track_focus(
                                        &self
                                            .layout
                                            .immersive_toggle
                                            .clone()
                                            .tab_stop(self.navigation_keyboard_enabled()),
                                    )
                                    .when(immersive, |button| button.bg(palette.subtle))
                                    .on_click(cx.listener(
                                        |shell, _, window, cx| shell.toggle_immersive(window, cx),
                                    )),
                                    if immersive {
                                        self.tr("退出全屏查看", "Exit Full Screen")
                                    } else {
                                        self.tr("全屏查看", "Full Screen")
                                    },
                                ),
                            )
                        },
                    )
                    .when(self.session.is_some() && !focused, |actions| {
                        actions.child(self.message_width_menu(cx))
                    })
                    .when(show_history, |actions| {
                        actions.child(self.user_history_button(cx))
                    })
                    .when(!focused, |actions| {
                        actions.child(
                            self.navigation_tooltip(
                                self.navigation_control(
                                    self.icon_button("header-inspector", "panel-right", 28.0),
                                    true,
                                )
                                .when(inspector_visible, |button| button.bg(palette.subtle))
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        if inspector_visible {
                                            shell.close_inspector_panel(window);
                                        } else {
                                            shell.reveal_inspector(window);
                                        }
                                        cx.notify();
                                    },
                                )),
                                if inspector_visible {
                                    self.tr("关闭右侧边栏", "Close Right Sidebar")
                                } else {
                                    self.tr("打开右侧边栏", "Open Right Sidebar")
                                },
                            ),
                        )
                    })
            })
    }
}
impl Shell {
    pub(super) fn empty_workbench(&self) -> bool {
        self.node.is_some()
            && self.session.is_none()
            && self.snapshot.registered_projects().next().is_none()
    }

    pub(super) fn conversation_is_empty(&self) -> bool {
        if self.startup.is_some()
            || self.runtime.load_error.is_some()
            || self.local_node_unavailable()
            || self.transcript.search.open
            || self.transcript.user_history.browsing()
        {
            return false;
        }
        if self.session.is_none() {
            return self.project.is_some() && !self.empty_workbench();
        }
        self.session == self.transcript.session
            && self.transcript.rows.is_empty()
            && self.transcript.history.is_empty()
            && !self.creation.awaiting_bind()
            && self.runtime.frame.as_ref().is_some_and(|frame| {
                frame.projection.connection == ConnectionState::Online
                    && frame.projection.phase == RunPhase::Ready
                    && !frame.pending_resume
                    && frame.dialogs.is_empty()
                    && !frame.message_page.has_more
                    && frame.message_page.total == 0
            })
            && !self.session_controls().busy
    }

    pub(super) fn empty_workbench_view(&self, cx: &Context<Self>) -> Div {
        let available = !self.local_node_unavailable();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_2()
            .px_4()
            .child(
                self.text(
                    self.tr("添加你的第一个项目", "Add your first project"),
                    22.0,
                    self.palette.text,
                )
                .font_weight(FontWeight::SEMIBOLD),
            )
            .child(self.text(
                self.tr(
                    "选择一个已有文件夹，开始对话。",
                    "Choose an existing folder to start a conversation.",
                ),
                13.0,
                self.palette.muted,
            ))
            .child(
                self.dialog_button(
                    "empty-add-project",
                    self.tr("添加项目", "Add Project"),
                    available,
                    true,
                )
                .mt_2()
                .h(px(34.0))
                .tab_index(0)
                .tab_stop(available && self.navigation_keyboard_enabled())
                .when(available, |button| {
                    button.on_click(
                        cx.listener(|shell, _, window, cx| shell.open_add_project(window, cx)),
                    )
                }),
            )
            .children(self.local_node_recovery_status(
                self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
                cx,
            ))
    }
}
