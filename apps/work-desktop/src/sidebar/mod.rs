//! Project navigation and session controls.

use super::{
    Overlay, Shell, feature_entries, navigation, session_creation::SessionCreation, session_filter,
    session_menu, workbench,
};
use crate::icons::icon;
use gpui::{AnyElement, Context, Div, FontWeight, Window, div, img, prelude::*, px, relative};
use work_plugin_api::UiSlot;

pub(super) mod list;

pub(super) fn session_extent(location: bool) -> gpui::Pixels {
    px(if location { 48. } else { 34. })
}

struct SessionEntry<'a> {
    row: navigation::SessionRow<'a>,
    nested: bool,
    icon_inset: gpui::Pixels,
    unread: bool,
    running: bool,
    status: Option<(&'static str, gpui::Hsla)>,
    project_name: Option<&'a str>,
    target: &'a Shell,
    location: Option<gpui::SharedString>,
}

fn attention_label(title: Div, location: Div) -> Div {
    let title_height = px(18.0);
    let location_height = px(15.0);
    // GPUI caches the first nowrap measurement. Keep the text out of the
    // zero-width flex sizing pass and lay it out once the column has a width.
    div()
        .relative()
        .min_w_0()
        .flex_1()
        .h(title_height + location_height)
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .child(title.line_height(title_height))
                .child(location.line_height(location_height)),
        )
}

impl Shell {
    fn sidebar_conversation_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let checking = self.creation.readback_project().is_some();
        let local = self.node.as_ref().is_some_and(crate::data::Node::is_local);
        let enabled = !self.directory_pending
            && !self.creation.in_flight()
            && (!checking || self.can_create_session());
        let label = if self.creation.in_flight() {
            self.tr("正在读取…", "Loading…")
        } else if checking {
            self.tr("核对新会话", "Verify New Conversation")
        } else {
            self.tr("新对话", "New Conversation")
        };
        div()
            .flex()
            .justify_end()
            .gap(px(4.0))
            .flex_none()
            .when(
                self.node.is_some() && (local || self.project.is_some()),
                |row| {
                    let project = self
                        .creation
                        .readback_project()
                        .or(self.project.filter(|_| !local));
                    let hint = project
                        .and_then(|i| self.snapshot.projects.get(i))
                        .map_or_else(
                            || label.to_owned(),
                            |p| format!("{label} · {}", self.project_target_label(&p.id)),
                        );
                    row.child(
                        self.navigation_tooltip(
                            self.navigation_control(self.button("new-session", ""), enabled)
                                .flex_1()
                                .min_w(px(0.0))
                                .justify_start()
                                .gap(px(8.0))
                                .h(px(30.0))
                                .child(icon("compose", 15.0, palette.text))
                                .child(
                                    self.text(label, 12.0, palette.text)
                                        .font_weight(FontWeight::MEDIUM),
                                )
                                .when(enabled, |button| {
                                    button.on_click(cx.listener(Self::create_sidebar_conversation))
                                })
                                .when(!enabled, |button| button.opacity(0.6).cursor_default()),
                            hint,
                        ),
                    )
                },
            )
            .when(self.node.is_some(), |row| {
                row.child(self.sidebar_help_button(cx))
            })
    }

    fn create_sidebar_conversation(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.creation.readback_project().is_some() {
            self.close_resource_catalog();
            self.dismiss_drawer(window);
            self.focus_composer(window);
        } else if self.node.as_ref().is_some_and(crate::data::Node::is_local) {
            self.choose_conversation_directory(SessionCreation::New, window, cx);
            return;
        } else {
            self.open_new_conversation(window, cx);
        }
        self.create_session(SessionCreation::New, cx);
    }

    pub(super) fn sidebar(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let lists = self.cached_navigation();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .id("navigation-sidebar")
            .track_focus(&self.navigation.scope)
            .tab_group()
            .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                if shell.close_session_filter_menu() {
                    cx.notify();
                }
            }))
            .w(px(width))
            .h_full()
            .min_h(px(0.0))
            .px(px(9.0))
            .bg(palette.side)
            .border_r_1()
            .border_color(palette.line)
            .child(self.sidebar_header(cx))
            .children(self.plugin_group("plugin-sidebar-entries", UiSlot::SidebarEntries, cx))
            .child(self.sidebar_conversation_actions(cx))
            .child(lists)
            .children(self.quick_session_feedback(cx))
            .when(self.startup.is_some(), |sidebar| {
                sidebar.child(self.runtime_card(cx))
            })
            .when(self.node.is_some(), |sidebar| {
                sidebar.child(self.archives_button(cx))
            })
            .children(self.plugin_group("plugin-sidebar-footer", UiSlot::SidebarFooterActions, cx))
            .when(
                self.layout.overlay == Some(Overlay::Navigation),
                |sidebar| self.mobile_navigation_actions(sidebar, cx),
            )
            .when(self.node.is_none() && self.startup.is_none(), |sidebar| {
                sidebar.child(
                    self.text(self.snapshot.mode.clone(), 11.0, palette.muted)
                        .px(px(10.0))
                        .py(px(12.0)),
                )
            })
    }

    fn sidebar_header(&self, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(46.0))
            .pl(px(7.0))
            .flex_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(img("branding/rpi-256.png").size(px(24.0)).flex_none())
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(
                                self.text(crate::PRODUCT_NAME, 16.0, palette.text)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .children(self.sidebar_update_button(cx).map(|button| {
                                button.absolute().left(relative(1.0)).bottom(px(-5.0))
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .child(
                        self.navigation_tooltip(
                            self.navigation_control(
                                self.icon_button("workbench-search-button", "search", 25.0),
                                true,
                            )
                            .track_focus(&self.navigation.first)
                            .h(px(28.0))
                            .on_click(cx.listener(
                                |shell, _, window, cx| shell.open_workbench_search(window, cx),
                            )),
                            self.tr("搜索项目和会话", "Search projects and sessions"),
                        ),
                    )
                    .when(self.node.is_some(), |tools| {
                        tools.child(self.session_filter_button(cx))
                    })
                    .child(
                        self.navigation_tooltip(
                            self.navigation_control(
                                self.icon_button("fold-navigation", "panel-left", 25.0),
                                true,
                            )
                            .h(px(28.0))
                            .on_click(cx.listener(
                                |shell, _, window, cx| shell.close_navigation(window, cx),
                            )),
                            self.tr("收起侧栏", "Hide Sidebar"),
                        ),
                    )
                    .children(
                        self.session_filter_controls(cx)
                            .map(|menu| gpui::deferred(menu).with_priority(1)),
                    ),
            )
    }

    fn mobile_navigation_actions(
        &self,
        sidebar: gpui::Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        sidebar
            .child(
                self.navigation_control(self.button("mobile-resources", ""), true)
                    .h(px(36.0))
                    .gap_2()
                    .justify_start()
                    .child(icon("blocks", 16.0, palette.muted))
                    .child(self.text(self.resource_entry_label(), 13.0, palette.text))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.open_resource_downloads(window, cx);
                    })),
            )
            .when(
                self.preferences.entries.shows(feature_entries::Entry::Goal),
                |sidebar| {
                    sidebar.child(
                        self.navigation_control(self.button("mobile-goal", ""), true)
                            .h(px(36.0))
                            .gap_2()
                            .justify_start()
                            .child(icon("goal", 16.0, palette.muted))
                            .child(self.text(self.tr("目标模式", "Goal Mode"), 13.0, palette.text))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.open_feature_settings(window, cx);
                            })),
                    )
                },
            )
            .when(
                self.preferences
                    .entries
                    .shows(feature_entries::Entry::Collaboration),
                |sidebar| {
                    sidebar.child(
                        self.navigation_control(self.button("mobile-collaboration", ""), true)
                            .h(px(36.0))
                            .gap_2()
                            .justify_start()
                            .child(icon("laptop-phone", 16.0, palette.muted))
                            .child(self.text(
                                self.tr("工作协同", "Collaboration"),
                                13.0,
                                palette.text,
                            ))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.dismiss_drawer(window);
                                shell.open_collaboration_settings(window, cx);
                            })),
                    )
                },
            )
            .child(
                self.navigation_control(self.button("mobile-settings", ""), true)
                    .track_focus(&self.navigation.last)
                    .h(px(36.0))
                    .gap_2()
                    .justify_start()
                    .child(icon("settings", 16.0, palette.muted))
                    .child(self.text(self.tr("设置", "Settings"), 13.0, palette.text))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.layout.overlay = None;
                        shell.open_settings(window, cx);
                    })),
            )
    }

    pub(super) fn session_title<'a>(&self, session: &'a crate::data::SessionItem) -> &'a str {
        if session.title.is_empty() {
            self.tr("未命名会话", "Untitled conversation")
        } else {
            &session.title
        }
    }

    fn session_entry<'a>(
        &'a self,
        row: navigation::SessionRow<'a>,
        depth: usize,
        nested: bool,
        cx: &'a Context<Self>,
    ) -> (SessionEntry<'a>, String) {
        let navigation::SessionRow {
            index,
            session,
            inactive,
        } = row;
        let target = inactive.map_or(self, |view| view.read(cx));
        let palette = self.palette;
        let title = self.session_title(session);
        let unread = target.session_shows_unread_dot(session);
        let running = target.sidebar_session_running(index, session);
        use session_filter::Attention;
        let attention = target.session_attention(index);
        let show_location = !nested && attention.is_some();
        let status = match attention {
            Some(Attention::Input) => {
                Some((self.tr("待审批或回复", "Input needed"), palette.warning))
            }
            Some(Attention::Approval) => {
                Some((self.tr("待审批", "Approval Required"), palette.danger))
            }
            Some(Attention::Reply) => Some((self.tr("待回复", "Reply needed"), palette.warning)),
            Some(Attention::Failed) => Some((self.tr("执行失败", "Failed"), palette.danger)),
            None if running => None,
            None => target.session_result_label(session),
        };
        let project_name = target
            .snapshot
            .projects
            .iter()
            .find(|project| project.id == session.project_id)
            .map(|project| project.name.as_str());
        let location = show_location.then(|| {
            let node = self.navigation_label_for(target);
            project_name.map_or_else(|| node.clone(), |project| format!("{node} / {project}"))
        });
        let mut tooltip = location.as_deref().or(project_name).map_or_else(
            || title.to_owned(),
            |project| format!("{project} · {title}"),
        );
        if let Some((label, _)) = status
            && show_location
        {
            tooltip.push_str(&format!(" · {label}"));
        }
        if running {
            tooltip.push_str(self.tr(" · 执行中", " · Running"));
        }
        if unread {
            tooltip.push_str(self.tr(" · 未读", " · Unread"));
        }
        let icon_inset = navigation::tree_inset(depth + usize::from(nested));
        (
            SessionEntry {
                row,
                nested,
                icon_inset,
                unread,
                running,
                status,
                project_name,
                target,
                location: location.map(Into::into),
            },
            tooltip,
        )
    }

    fn session_label(&self, entry: &SessionEntry<'_>) -> Div {
        let title = self.session_title(entry.row.session);
        let location = entry.location.as_ref();
        let unread = entry.unread;
        let palette = self.palette;
        let title = self
            .text(title.to_owned(), 13.0, palette.text)
            .font_weight(if unread {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .min_w_0()
            .line_clamp(1)
            .truncate();
        if let Some(location) = location {
            attention_label(
                title,
                self.text(location.clone(), 11.0, palette.muted)
                    .min_w_0()
                    .line_clamp(1)
                    .truncate(),
            )
        } else {
            title
        }
    }

    fn session_button(&self, entry: &SessionEntry<'_>, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let SessionEntry {
            nested,
            icon_inset,
            project_name,
            ..
        } = *entry;
        let location = entry.location.as_ref();
        let show_location = location.is_some();
        let navigation::SessionRow {
            index,
            session,
            inactive,
        } = entry.row;
        let target = entry.target;
        let palette = self.palette;
        self.navigation_control(
            self.button_frame((if nested { "project-session" } else { "session" }, index)),
            true,
        )
        .focus(|button| button.border_color(palette.muted))
        .flex_1()
        .min_w_0()
        .h_full()
        .pl(icon_inset)
        .pr(px(4.0))
        .gap_1()
        .justify_start()
        .child(icon(target.session_icon(session), 13.0, palette.muted))
        .child(self.session_label(entry))
        .when_some(
            project_name.filter(|_| {
                !show_location && self.preferences.navigation.layout == navigation::Layout::Merged
            }),
            |row, project| {
                row.child(
                    self.text(project.to_owned(), 11.0, palette.muted)
                        .flex_none()
                        .max_w(px(74.0))
                        .truncate(),
                )
            },
        )
        .on_click(cx.listener({
            let inactive = inactive.map(|view| (view.clone(), session.id.clone()));
            move |shell, event: &gpui::ClickEvent, window, cx| {
                let new_tab = super::primary_modifier(event.modifiers());
                if let Some((view, id)) = &inactive {
                    let id = id.clone();
                    workbench::Workbench::switch_to(
                        view.clone(),
                        window,
                        cx,
                        move |shell, window, cx| {
                            if shell
                                .snapshot
                                .sessions
                                .get(index)
                                .is_some_and(|session| session.id == id && session.visible())
                            {
                                if new_tab {
                                    shell.open_session_in_tab(index, window, cx);
                                } else {
                                    shell.select_session(index, cx);
                                    shell.focus_composer(window);
                                }
                                shell.navigation.selected_in_project = nested;
                            }
                        },
                    );
                } else {
                    let drawer = shell.layout.overlay == Some(Overlay::Navigation);
                    if new_tab {
                        shell.open_session_in_tab(index, window, cx);
                    } else {
                        shell.select_session(index, cx);
                        if drawer || event.mouse_position().is_some() {
                            shell.focus_composer(window);
                        }
                    }
                    shell.navigation.selected_in_project = nested;
                }
            }
        }))
    }

    pub(super) fn session_row(
        &self,
        row: navigation::SessionRow<'_>,
        depth: usize,
        nested: bool,
        selected: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (entry, tooltip) = self.session_entry(row, depth, nested, cx);
        let SessionEntry {
            icon_inset, unread, ..
        } = entry;
        let show_location = entry.location.is_some();
        let navigation::SessionRow {
            index,
            session,
            inactive,
        } = entry.row;
        let palette = self.palette;
        let hovered =
            inactive.is_none() && self.navigation.hovered_session_row == Some((index, nested));
        let menu_open = inactive.is_none()
            && self
                .navigation
                .session_menu
                .as_ref()
                .is_some_and(|menu| menu.matches_row(index, nested));
        let show_actions = hovered
            && self.navigation.session_menu.is_none()
            && self.node.is_some()
            && self.navigation_keyboard_enabled();
        let button = self.session_button(&entry, cx);
        let row = div()
            .id((
                if nested {
                    "project-session-controls"
                } else {
                    "session-controls"
                },
                index,
            ))
            .debug_selector(|| format!("sidebar-session-{nested}-{index}"))
            .flex()
            .items_center()
            .min_w_0()
            .w_full()
            .h(session_extent(show_location) - px(4.0))
            .mb(px(4.0))
            .pr(px(4.0))
            .relative()
            .rounded(px(6.0))
            .border_1()
            .border_color(gpui::transparent_black())
            // Keep the entire row clickable, but align the highlight with its tree level.
            .when(selected || hovered || menu_open, |row| {
                row.child(
                    div()
                        .absolute()
                        .inset_0()
                        .left((icon_inset - px(8.0)).max(px(0.0)))
                        .rounded(px(6.0))
                        .bg(if selected {
                            palette.hover
                        } else {
                            palette.subtle
                        }),
                )
            })
            .when(selected, |row| row.font_weight(FontWeight::MEDIUM))
            .when(inactive.is_none(), |row| {
                self.session_row_events(row, index, nested, cx)
            })
            .child(if self.navigation.session_menu.is_none() {
                navigation::session_tooltip(
                    button,
                    tooltip,
                    session,
                    inactive.map_or_else(|| cx.weak_entity(), |view| view.downgrade()),
                    palette,
                )
            } else {
                button
            });
        let row = self.session_indicators(row, &entry, show_actions, cx);
        if let Some(view) = inactive {
            self.inactive_session_actions(
                row.group(session_menu::INACTIVE_SESSION_GROUP),
                view.clone(),
                index,
                cx,
            )
            .when(unread, |row| row.child(self.session_unread_dot()))
            .into_any_element()
        } else {
            row.when(unread, |row| row.child(self.session_unread_dot()))
                .into_any_element()
        }
    }

    fn session_row_events(
        &self,
        row: gpui::Stateful<Div>,
        index: usize,
        nested: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let row_key = (index, nested);
        row.on_hover(cx.listener(move |shell, hovered: &bool, _, cx| {
            let current = &mut shell.navigation.hovered_session_row;
            if *hovered && *current != Some(row_key) {
                *current = Some(row_key);
                gpui::App::notify(cx, shell.sidebar_cache.id());
            } else if !*hovered && *current == Some(row_key) {
                *current = None;
                gpui::App::notify(cx, shell.sidebar_cache.id());
            }
        }))
        .capture_any_mouse_down(cx.listener(
            move |shell, event: &gpui::MouseDownEvent, window, cx| {
                if event.button == gpui::MouseButton::Right && shell.navigation_keyboard_enabled() {
                    shell.open_session_menu(index, nested, event.position, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            },
        ))
    }

    fn session_indicators(
        &self,
        row: gpui::Stateful<Div>,
        entry: &SessionEntry<'_>,
        show_actions: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let SessionEntry {
            nested,
            unread,
            running,
            status,
            ..
        } = *entry;
        let show_location = entry.location.is_some();
        let navigation::SessionRow {
            index,
            session,
            inactive,
        } = entry.row;
        let target = entry.target;
        let palette = self.palette;
        row.when(
            !nested && !show_location && target.node.as_ref().is_some_and(|node| !node.is_local()),
            |row| {
                let label = self.navigation_label_for(target);
                row.child(
                    self.navigation_tooltip(
                        div()
                            .id("session-node")
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(22.0))
                            .h_full()
                            .child(target.navigation_node_icon(13.0)),
                        target.navigation_node_status_tooltip(&label),
                    ),
                )
            },
        )
        .when(show_actions, |row| {
            row.child(self.session_row_action(index, false, session.pinned, cx))
                .child(self.session_row_action(index, true, session.pinned, cx))
        })
        .when(!show_actions, |row| {
            row.when_some(status, |row, (label, color)| {
                row.child(self.text(label, 11.0, color).flex_none())
            })
            .when(
                (!unread && !show_location) || running || (session.pinned && inactive.is_none()),
                |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(24.0))
                            .flex_none()
                            .when(running, |slot| {
                                slot.child(self.sidebar_cache.spinner_slot(palette.muted))
                            })
                            .when(!running && session.pinned && inactive.is_none(), |slot| {
                                slot.child(icon("pin", 12.0, palette.muted))
                            }),
                    )
                },
            )
        })
    }

    fn session_row_action(
        &self,
        index: usize,
        archive: bool,
        pinned: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let enabled = self.quick_session_edit_available(index, archive);
        let (id, shape, label) = match (archive, pinned) {
            (true, _) => (
                "row-archive",
                "archive-box",
                self.preferences.locale.archive_session_label(),
            ),
            (false, true) => ("row-pin", "pin", self.tr("取消置顶", "Unpin")),
            (false, false) => ("row-pin", "pin", self.tr("置顶会话", "Pin Conversation")),
        };
        self.navigation_tooltip(
            self.navigation_control(self.button(id, ""), enabled)
                .w(px(24.0))
                .h(px(26.0))
                .px_0()
                .child(icon(
                    shape,
                    13.0,
                    if pinned && !archive {
                        palette.text
                    } else {
                        palette.muted
                    },
                ))
                .when(!enabled, |button| button.opacity(0.4).cursor_default())
                .when(enabled, |button| {
                    button.on_click(cx.listener(move |shell, _, _, cx| {
                        shell.quick_session_edit(index, archive, cx);
                    }))
                }),
            label,
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn attention_labels_use_the_final_sidebar_width(cx: &mut gpui::TestAppContext) {
    let cx = cx.add_empty_window();
    let mut render = |width: f32, name: &'static str| {
        let title = gpui::StyledText::new(name);
        let location = gpui::StyledText::new("本机 / rpi-work");
        let first = title.layout().clone();
        let second = location.layout().clone();
        let size = gpui::size(px(width), px(44.));
        cx.draw(gpui::Point::default(), size, |_, _| {
            let line = |text, size| {
                div()
                    .text_size(px(size))
                    .min_w_0()
                    .line_clamp(1)
                    .truncate()
                    .child(text)
            };
            div()
                .flex()
                .w(size.width)
                .h(size.height)
                .items_center()
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .child(div().flex_none().w(px(42.)))
                        .child(attention_label(line(title, 13.), line(location, 11.))),
                )
                .child(div().flex_none().w(px(80.)))
        });
        (first.text(), second.text())
    };
    let (title, location) = render(275., "项目进度");
    assert_eq!(title, "项目进度");
    assert_eq!(location, "本机 / rpi-work");
    let long = "WorkrPi 待处理会话的名称需要保留足够的显示空间";
    let (narrow, _) = render(220., long);
    assert!(
        narrow.starts_with("WorkrPi") && narrow.ends_with('…'),
        "{narrow}"
    );
    assert_eq!(render(550., long).0, long);
}
