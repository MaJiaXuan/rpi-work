//! Context actions for sidebar conversations.

use gpui::{
    ClipboardItem, Context, Entity, FocusHandle, Pixels, Point, ScrollHandle, Window, anchored,
    div, point, prelude::*, px,
};

use gpui_component::menu::{ContextMenu, PopupMenuItem};
use work_core::api::SessionActivity;

use super::{Shell, settings::Locale, workbench::Workbench};
use crate::icons::icon;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    OpenInTab,
    OpenInColumn,
    PreviewBeside,
    Rename,
    Icon,
    Pin,
    Unread,
    Fork,
    CopyId,
    CopyLink,
    Manage,
    Usage,
    Stop,
    CloseAgent,
    Approval,
    Resources,
    Archive,
    Delete,
}

impl Locale {
    pub(super) fn archive_session_label(self) -> &'static str {
        self.text("归档会话（所有设备）", "Archive on All Devices")
    }

    pub(super) fn delete_session_label(self) -> &'static str {
        self.text("永久删除会话", "Delete Session Permanently")
    }
}

impl Action {
    const ITEMS: [Self; 12] = [
        Self::OpenInTab,
        Self::OpenInColumn,
        Self::PreviewBeside,
        Self::Rename,
        Self::Icon,
        Self::Pin,
        Self::Unread,
        Self::Fork,
        Self::Resources,
        Self::Manage,
        Self::Archive,
        Self::Delete,
    ];

    const MANAGEMENT: [Self; 6] = [
        Self::CopyId,
        Self::CopyLink,
        Self::Usage,
        Self::Stop,
        Self::CloseAgent,
        Self::Approval,
    ];

    fn appearance(
        self,
        pinned: bool,
        unread: bool,
        locale: Locale,
    ) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::OpenInTab => (
                "blocks",
                locale.text("在新标签打开", "Open in New Tab"),
                "T",
            ),
            Self::OpenInColumn => (
                "columns",
                locale.text("在新分栏打开", "Open in New Column"),
                "",
            ),
            Self::PreviewBeside => (
                "panel-right",
                locale.text("在右侧预览", "Preview on the Right"),
                "",
            ),
            Self::Rename => ("pencil", locale.text("重命名", "Rename"), "R"),
            Self::Icon => ("appearance", locale.text("更换图标", "Change Icon"), ""),
            Self::Pin => (
                "pin",
                if pinned {
                    locale.text("取消置顶", "Unpin")
                } else {
                    locale.text("置顶", "Pin")
                },
                "P",
            ),
            Self::Unread => (
                "eye",
                if unread {
                    locale.text("标记为已读", "Mark as Read")
                } else {
                    locale.text("标记为未读", "Mark as Unread")
                },
                "U",
            ),
            Self::Fork => (
                "git-branch",
                locale.text("创建会话分支", "Fork Conversation"),
                "",
            ),
            Self::CopyId => (
                "copy",
                locale.text("复制会话 ID", "Copy Conversation ID"),
                "",
            ),
            Self::CopyLink => (
                "arrow-up-right",
                locale.text("复制会话链接", "Copy Conversation Link"),
                "",
            ),
            Self::Usage => ("gauge", locale.text("查看用量", "View Usage"), ""),
            Self::CloseAgent => ("x", locale.text("关闭 Agent", "Close Agent"), ""),
            Self::Stop => ("square", locale.text("停止运行", "Stop Run"), ""),
            Self::Approval => ("list-checks", locale.text("查看审批", "View Approval"), ""),
            Self::Manage => (
                "ellipsis",
                locale.text("会话管理", "Manage Conversation"),
                "",
            ),
            Self::Resources => (
                "settings",
                locale.text("当前会话能力", "Conversation Capabilities"),
                "",
            ),
            Self::Archive => ("archive-box", locale.archive_session_label(), "A"),
            Self::Delete => ("trash", locale.delete_session_label(), ""),
        }
    }
}

pub(super) struct Menu {
    pub(super) index: usize,
    pub(super) session_id: String,
    nested: bool,
    anchor: Point<Pixels>,
    trigger: FocusHandle,
    scope: FocusHandle,
    items: Vec<(Action, FocusHandle)>,
    management: Vec<(Action, FocusHandle)>,
    expanded: bool,
    scroll: ScrollHandle,
    sub_scroll: ScrollHandle,
}

impl Menu {
    pub(super) fn matches_row(&self, index: usize, nested: bool) -> bool {
        self.index == index && self.nested == nested
    }
}

pub(super) const INACTIVE_SESSION_GROUP: &str = "inactive-session-row";

impl Shell {
    pub(super) fn open_session_menu(
        &mut self,
        index: usize,
        nested: bool,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.navigation_keyboard_enabled() {
            return;
        }
        self.dismiss_project_menu(window);
        self.dismiss_navigation_icon_menu(window);
        self.close_session_filter_menu();
        self.navigation.clear_project_preview();
        self.dismiss_session_menu(window);
        self.read_session_management_capabilities(cx);
        let trigger = window
            .focused(cx)
            .unwrap_or_else(|| self.navigation.first.clone());
        let controls = |actions: &[Action]| {
            actions
                .iter()
                .copied()
                .filter(|action| self.session_action_visible(index, *action))
                .map(|action| (action, cx.focus_handle().tab_stop(true)))
                .collect::<Vec<_>>()
        };
        let items = controls(&Action::ITEMS);
        let management = controls(&Action::MANAGEMENT);
        if let Some((_, focus)) = items
            .iter()
            .find(|(action, _)| self.session_menu_enabled(index, *action))
        {
            focus.focus(window);
        }
        self.navigation.session_menu = Some(Menu {
            management,
            expanded: false,
            scroll: ScrollHandle::new(),
            sub_scroll: ScrollHandle::new(),
            index,
            session_id: self.snapshot.sessions[index].id.clone(),
            nested,
            anchor,
            trigger,
            scope: cx.focus_handle(),
            items,
        });
        cx.notify();
    }

    pub(super) fn dismiss_session_menu(&mut self, window: &mut Window) -> bool {
        let Some(menu) = self.navigation.session_menu.take() else {
            return false;
        };
        menu.trigger.focus(window);
        true
    }

    fn session_action_visible(&self, index: usize, action: Action) -> bool {
        let activity = self
            .snapshot
            .sessions
            .get(index)
            .and_then(|session| self.live_session_activity(index).or(session.activity));
        match action {
            Action::CloseAgent => {
                self.node.as_ref().is_some_and(|n| n.is_local())
                    && self
                        .snapshot
                        .sessions
                        .get(index)
                        .is_some_and(|item| uuid::Uuid::parse_str(&item.id).is_ok())
            }
            Action::Stop => matches!(
                activity,
                Some(SessionActivity::Running | SessionActivity::AwaitingApproval)
            ),
            Action::Approval => activity == Some(SessionActivity::AwaitingApproval),
            _ => true,
        }
    }

    fn session_menu_enabled(&self, index: usize, action: Action) -> bool {
        match action {
            Action::CloseAgent => self.can_close_agent(index),
            Action::Rename => self.can_rename_from_menu(index),
            Action::Pin => self.quick_session_edit_available(index, false),
            Action::Archive => self.quick_session_edit_available(index, true),
            Action::Delete => self.can_delete_session(index),
            Action::Fork => {
                if self.session == Some(index) {
                    self.can_fork()
                } else {
                    self.node.is_some() && !self.session_action_visible(index, Action::Stop)
                }
            }
            Action::OpenInColumn
            | Action::PreviewBeside
            | Action::CopyLink
            | Action::Usage
            | Action::Approval => self.node.is_some(),
            Action::Stop => {
                self.node.is_some()
                    && (self.session != Some(index) || self.can_abort(&self.session_controls()))
            }
            Action::Resources => self.node.is_some(),
            Action::OpenInTab | Action::Icon | Action::Unread | Action::CopyId | Action::Manage => {
                true
            }
        }
    }

    fn run_session_menu_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &self.navigation.session_menu else {
            return;
        };
        let index = menu.index;
        let Some(session) = self
            .snapshot
            .sessions
            .get(index)
            .filter(|session| session.id == menu.session_id && session.visible())
        else {
            self.dismiss_session_menu(window);
            cx.notify();
            return;
        };
        if !self.session_menu_enabled(index, action) {
            return;
        }
        if action == Action::Manage {
            self.set_session_management_open(true, window, cx);
            return;
        }
        let session_id = session.id.clone();
        let anchor = menu.anchor;
        self.dismiss_session_menu(window);
        self.run_sidebar_session_action(index, &session_id, action, anchor, window, cx);
    }

    fn run_sidebar_session_action(
        &mut self,
        index: usize,
        session_id: &str,
        action: Action,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .snapshot
            .sessions
            .get(index)
            .is_none_or(|session| session.id != session_id || !session.visible())
            || !self.session_action_visible(index, action)
            || !self.session_menu_enabled(index, action)
        {
            return;
        }
        if matches!(
            action,
            Action::Fork | Action::Stop | Action::CloseAgent | Action::Usage | Action::Approval
        ) && let Some(owner) = self.session_column(session_id, cx)
        {
            let id = session_id.to_owned();
            Workbench::switch_to(owner, window, cx, move |shell, window, cx| {
                if let Some(index) = shell
                    .snapshot
                    .sessions
                    .iter()
                    .position(|item| item.id == id)
                {
                    shell.run_sidebar_session_action(index, &id, action, anchor, window, cx);
                }
            });
            return;
        }
        match action {
            Action::OpenInTab => self.open_session_in_tab(index, window, cx),
            Action::OpenInColumn => {
                Workbench::split(cx.entity(), session_id.to_owned(), window, cx);
            }
            Action::PreviewBeside => {
                self.open_conversation_preview(cx.entity(), session_id, window, cx);
            }
            Action::Rename => self.open_session_rename(index, window, cx),
            Action::Icon => self.open_navigation_icon_menu(
                super::navigation::IconTarget::Session,
                session_id.to_owned(),
                anchor,
                window,
                cx,
            ),
            Action::Pin => self.quick_session_edit(index, false, cx),
            Action::Unread => self.toggle_session_unread(index),
            Action::Fork | Action::Stop => {
                if self.session != Some(index) {
                    self.select_session(index, cx);
                    self.navigation.session_shortcut = Some((action, std::time::Instant::now()));
                    self.focus_composer(window);
                } else {
                    self.run_bound_session_shortcut(action, cx);
                }
            }
            Action::Usage | Action::Approval => {
                if self.session != Some(index) {
                    self.select_session(index, cx);
                }
                if action == Action::Usage {
                    self.open_session_context(window, cx);
                } else {
                    self.approvals_focus.focus(window);
                }
            }
            Action::CloseAgent => self.close_agent(index, session_id, cx),
            Action::CopyLink => self.copy_sidebar_session_link(session_id, cx),
            Action::CopyId => {
                cx.write_to_clipboard(ClipboardItem::new_string(session_id.to_owned()))
            }
            Action::Manage => return,
            Action::Resources => self.open_session_capabilities(session_id, window, cx),
            Action::Archive => self.quick_session_edit(index, true, cx),
            Action::Delete => self.confirm_session_deletion(index, window, cx),
        }
        cx.notify();
    }

    fn copy_sidebar_session_link(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let Some(node) = &self.node else { return };
        if node.is_local() {
            let id = session_id.to_owned();
            let read = node.local_sharing(None);
            cx.spawn(async move |this, cx| {
                let address = read.await.ok().and_then(|(sharing, error)| {
                    (error.is_none() && sharing.web.enabled)
                        .then(|| {
                            work_viewmodel::connection::normalize_address(&sharing.web.url, false)
                                .ok()
                        })
                        .flatten()
                });
                let _ = this.update(cx, |shell, cx| {
                    shell.finish_copy_session_link(address, &id, cx)
                });
            })
            .detach();
        } else {
            self.finish_copy_session_link(self.collaboration_address(), session_id, cx);
        }
    }

    fn finish_copy_session_link(
        &mut self,
        address: Option<String>,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        let message =
            if let Some(mut url) = address.and_then(|address| reqwest::Url::parse(&address).ok()) {
                url.query_pairs_mut().append_pair("session", session_id);
                cx.write_to_clipboard(ClipboardItem::new_string(url.into()));
                self.tr("已复制会话链接。", "Conversation link copied.")
            } else {
                self.tr(
                    "请先在工作协同中开启 Web 访问。",
                    "Enable Web Access in Collaboration first.",
                )
            };
        self.show_workbench_notice(message, std::time::Duration::from_secs(4), cx);
    }

    pub(super) fn complete_session_shortcut(&mut self, cx: &mut Context<Self>) {
        if self
            .runtime
            .frame
            .as_ref()
            .is_none_or(|frame| frame.access.is_none())
            || (self
                .navigation
                .session_shortcut
                .is_some_and(|(action, _)| action == Action::Fork)
                && self.session_capabilities_pending())
        {
            return;
        }
        if let Some((action, started)) = self.navigation.session_shortcut.take()
            && started.elapsed() < std::time::Duration::from_secs(10)
        {
            self.run_bound_session_shortcut(action, cx);
        }
    }

    fn run_bound_session_shortcut(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::Stop if self.can_abort(&self.session_controls()) => {
                self.start_control(self.session, super::session_action::Action::Abort, cx)
            }
            Action::Fork if self.can_fork() => self.start_fork(None, cx),
            _ => self.show_workbench_notice(
                self.tr(
                    "会话状态已变化，当前无法执行此操作。",
                    "The conversation state changed and this action is unavailable.",
                ),
                std::time::Duration::from_secs(4),
                cx,
            ),
        }
    }

    pub(super) fn inactive_session_actions<E: ParentElement + Styled + IntoElement + 'static>(
        &self,
        row: E,
        view: Entity<Self>,
        index: usize,
        cx: &Context<Self>,
    ) -> ContextMenu<E> {
        let source = cx.weak_entity();
        let target = view.read(cx);
        let session = &target.snapshot.sessions[index];
        let id = session.id.clone();
        let locale = self.preferences.locale;
        let danger = self.palette.danger;
        let pinned = session.pinned;
        let tooltip = self.tr("会话操作", "Conversation Actions");
        let pin_label = Action::Pin.appearance(pinned, false, locale).1;
        let can_pin = target.quick_session_edit_available(index, false);
        let pin_view = view.clone();
        let pin_id = id.clone();
        let row =
            row.child(
                self.navigation_tooltip(
                    self.navigation_control(
                        self.icon_button("inactive-session-pin", "pin", 24.0),
                        can_pin,
                    )
                    .when(can_pin, |button| {
                        button.on_click(cx.listener(move |_, _, _, cx| {
                            pin_view.update(cx, |target, cx| {
                                if target.snapshot.sessions.get(index).is_some_and(|session| {
                                    session.id == pin_id && session.visible()
                                }) {
                                    target.quick_session_edit(index, false, cx);
                                }
                            });
                        }))
                    })
                    .when(!pinned, |button| {
                        button
                            .opacity(0.0)
                            .group_hover(INACTIVE_SESSION_GROUP, |style| {
                                style.opacity(if can_pin { 1.0 } else { 0.45 })
                            })
                    })
                    .focus(|style| style.opacity(1.0)),
                    pin_label,
                ),
            );
        self.sidebar_row_menu(
            row,
            ("inactive-session-actions", index),
            tooltip,
            move |mut menu, window, cx| {
                let target = view.read(cx);
                let Some(session) = target
                    .snapshot
                    .sessions
                    .get(index)
                    .filter(|session| session.id == id && session.visible())
                else {
                    return menu;
                };
                let unread = target.session_is_unread(session);
                let describe = |action: Action| {
                    let label = action.appearance(session.pinned, unread, locale).1;
                    (action, label, target.session_menu_enabled(index, action))
                };
                let primary = Action::ITEMS.map(describe);
                let management: Vec<_> = Action::MANAGEMENT
                    .into_iter()
                    .filter(|action| target.session_action_visible(index, *action))
                    .map(describe)
                    .collect();
                let item = {
                    let view = view.clone();
                    let source = source.clone();
                    let id = id.clone();
                    move |action: Action, label: &'static str, enabled: bool| {
                        let target_view = view.clone();
                        let source = source.clone();
                        let id = id.clone();
                        let item = if action == Action::Delete {
                            PopupMenuItem::element(move |_, _| {
                                div().text_color(danger).child(label)
                            })
                        } else {
                            PopupMenuItem::new(label)
                        };
                        item.disabled(!enabled).on_click(move |_, window, cx| {
                            let anchor = window.mouse_position();
                            if action == Action::OpenInColumn {
                                Workbench::split(target_view.clone(), id.clone(), window, cx);
                            } else if action == Action::PreviewBeside {
                                let _ = source.update(cx, |shell, cx| {
                                    shell.open_conversation_preview(
                                        target_view.clone(),
                                        &id,
                                        window,
                                        cx,
                                    );
                                });
                            } else if matches!(
                                action,
                                Action::Pin | Action::Unread | Action::CopyId
                            ) {
                                target_view.update(cx, |shell, cx| {
                                    shell.run_sidebar_session_action(
                                        index, &id, action, anchor, window, cx,
                                    )
                                });
                            } else {
                                if let Some(source) = source.upgrade() {
                                    source.update(cx, |shell, _| shell.dismiss_drawer(window));
                                }
                                let id = id.clone();
                                Workbench::switch_to(
                                    target_view.clone(),
                                    window,
                                    cx,
                                    move |shell, window, cx| {
                                        shell.run_sidebar_session_action(
                                            index, &id, action, anchor, window, cx,
                                        );
                                    },
                                );
                            }
                        })
                    }
                };
                for (action, label, enabled) in primary {
                    if action == Action::Manage {
                        let entries = management.clone();
                        let item = item.clone();
                        menu = menu.submenu(label, window, cx, move |submenu, _, _| {
                            entries
                                .iter()
                                .fold(submenu, |submenu, &(action, label, enabled)| {
                                    submenu.item(item(action, label, enabled))
                                })
                        });
                    } else {
                        menu = menu.item(item(action, label, enabled));
                    }
                }
                menu
            },
        )
    }

    fn set_session_management_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &mut self.navigation.session_menu else {
            return;
        };
        if menu.expanded == open {
            return;
        }
        menu.expanded = open;
        let target = if open {
            // Copy ID is available even when the node is offline.
            menu.management.first()
        } else {
            menu.items
                .iter()
                .find(|(action, _)| *action == Action::Manage)
        };
        if let Some((_, focus)) = target {
            focus.focus(window);
        }
        cx.notify();
    }

    fn session_menu_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &self.navigation.session_menu else {
            return;
        };
        let modifiers = event.keystroke.modifiers;
        if modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        let (items, scroll) = if menu.expanded {
            (&menu.management, &menu.sub_scroll)
        } else {
            (&menu.items, &menu.scroll)
        };
        let current = items
            .iter()
            .find(|(_, focus)| focus.is_focused(window))
            .map(|(action, _)| *action);
        let key = event.keystroke.key.as_str();
        match key {
            "escape" | "left" if menu.expanded => {
                self.set_session_management_open(false, window, cx)
            }
            "escape" => {
                self.dismiss_session_menu(window);
                cx.notify();
            }
            "right" if current == Some(Action::Manage) => {
                self.set_session_management_open(true, window, cx)
            }
            "enter" => {
                let Some(action) = current else { return };
                self.run_session_menu_action(action, window, cx)
            }
            "up" | "down" => {
                let enabled: Vec<_> = items
                    .iter()
                    .enumerate()
                    .filter(|(_, (action, _))| self.session_menu_enabled(menu.index, *action))
                    .collect();
                let len = enabled.len();
                if len == 0 {
                    return;
                }
                let next = match (
                    enabled
                        .iter()
                        .position(|(_, (action, _))| Some(*action) == current),
                    key,
                ) {
                    (Some(i), "up") => (i + len - 1) % len,
                    (Some(i), _) => (i + 1) % len,
                    (None, "up") => len - 1,
                    _ => 0,
                };
                let (index, (_, focus)) = enabled[next];
                scroll.scroll_to_item(index);
                focus.focus(window);
            }
            "t" => self.run_session_menu_action(Action::OpenInTab, window, cx),
            "r" => self.run_session_menu_action(Action::Rename, window, cx),
            "p" => self.run_session_menu_action(Action::Pin, window, cx),
            "u" => self.run_session_menu_action(Action::Unread, window, cx),
            "a" => self.run_session_menu_action(Action::Archive, window, cx),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn session_menu_overlay(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<gpui::Anchored> {
        let menu = self.navigation.session_menu.as_ref()?;
        let session = self
            .snapshot
            .sessions
            .get(menu.index)
            .filter(|session| session.id == menu.session_id && session.visible())?;
        let palette = self.palette;
        let unread = self.session_is_unread(session);
        let viewport = window.viewport_size();
        let width = px(if self.preferences.locale == Locale::EnUs {
            240.
        } else {
            216.
        });
        let margin = px(8.);
        // When neither side fits, show one level at a time at the original anchor.
        let x = (menu.anchor.x + px(2.))
            .min(viewport.width - width - margin)
            .max(margin);
        let right = x + width * 2. <= viewport.width - margin;
        let inline = !right && x < width + margin;
        let panel = |id, scroll: &ScrollHandle| {
            div()
                .id(id)
                .flex()
                .flex_col()
                .w(width)
                .max_h(viewport.height - margin * 2.)
                .overflow_y_scroll()
                .track_scroll(scroll)
                .p_1()
                .bg(palette.bg)
                .border_1()
                .border_color(palette.line)
                .rounded(px(10.))
                .shadow_lg()
                .occlude()
        };
        let row = |(action, focus): &(Action, FocusHandle)| {
            let action = *action;
            let parent = action == Action::Manage;
            let enabled = self.session_menu_enabled(menu.index, action);
            let (shape, label, key) =
                action.appearance(session.pinned, unread, self.preferences.locale);
            let danger = action == Action::Delete;
            div()
                .flex_none()
                .when(
                    matches!(action, Action::Fork | Action::Resources | Action::Archive),
                    |row| row.child(div().h(px(1.)).mx_2().my_1().bg(palette.line)),
                )
                .child(
                    self.button(("session-menu-action", action as usize), "")
                        .debug_selector(|| format!("session-menu-{label}"))
                        .w_full()
                        .h(px(28.))
                        .justify_start()
                        .gap_2()
                        .child(icon(
                            shape,
                            14.,
                            if danger {
                                palette.danger
                            } else {
                                palette.muted
                            },
                        ))
                        .child(
                            self.text(
                                label,
                                13.,
                                if danger { palette.danger } else { palette.text },
                            )
                            .flex_1(),
                        )
                        .when(!key.is_empty(), |item| {
                            item.child(self.text(key, 12., palette.muted))
                        })
                        .when(parent, |item| {
                            item.child(icon(
                                if right || inline {
                                    "chevron-right"
                                } else {
                                    "chevron-left"
                                },
                                14.,
                                palette.muted,
                            ))
                        })
                        .when(parent && menu.expanded, |item| item.bg(palette.hover))
                        .when(!inline && !Action::MANAGEMENT.contains(&action), |item| {
                            item.on_mouse_move(cx.listener(move |shell, _, window, cx| {
                                shell.set_session_management_open(parent, window, cx);
                            }))
                        })
                        .when(!enabled, |item| item.opacity(0.45).cursor_default())
                        .when(enabled, |item| {
                            item.track_focus(focus)
                                .focus(|item| item.bg(palette.hover))
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.run_session_menu_action(action, window, cx);
                                }))
                        }),
                )
        };
        let submenu = || {
            panel("session-management-menu", &menu.sub_scroll)
                .when(inline, |panel| {
                    panel.child(
                        self.button("session-menu-back", "")
                            .debug_selector(|| "session-menu-back".into())
                            .w_full()
                            .justify_start()
                            .gap_2()
                            .child(icon("chevron-left", 14., palette.muted))
                            .child(self.text(self.tr("返回", "Back"), 13., palette.text))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.set_session_management_open(false, window, cx)
                            })),
                    )
                })
                .children(menu.management.iter().map(row))
        };
        let sub_scroll = menu.sub_scroll.clone();
        let expanded = menu.expanded;
        let popup = div()
            .id("session-context-menu")
            .track_focus(&menu.scope)
            .map(|popup| super::project_management::trap_dialog_focus(popup, &menu.scope))
            .on_mouse_down_out(cx.listener(
                move |shell, event: &gpui::MouseDownEvent, window, cx| {
                    if expanded && sub_scroll.bounds().contains(&event.position) {
                        return;
                    }
                    if shell.dismiss_session_menu(window) {
                        cx.notify();
                    }
                },
            ))
            .on_key_down(cx.listener(Self::session_menu_key_down));
        let popup = if inline && expanded {
            popup.child(submenu())
        } else {
            let main = panel("session-menu-main", &menu.scroll)
                .children(menu.items.iter().map(row))
                .children(self.plugin_items(
                    work_plugin_api::UiSlot::SessionRowMenu,
                    super::desktop_plugins::Input {
                        instance: Some(&session.id),
                        ..Default::default()
                    },
                    cx,
                ));
            popup.child(main).when(expanded, |popup| {
                let y = menu
                    .items
                    .iter()
                    .position(|(a, _)| *a == Action::Manage)
                    .and_then(|index| menu.scroll.bounds_for_item(index))
                    .map_or(menu.anchor.y, |bounds| {
                        bounds.top() + menu.scroll.offset().y
                    });
                let position = point(if right { x + width } else { x - width }, y);
                popup.child(
                    anchored()
                        .position(position)
                        .snap_to_window_with_margin(margin)
                        .child(submenu()),
                )
            })
        };
        Some(
            anchored()
                .position(menu.anchor)
                .offset(point(px(2.), px(2.)))
                .snap_to_window_with_margin(margin)
                .child(popup),
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn right_click_across_a_session_row_can_open_offline_history_deletion(
    cx: &mut gpui::TestAppContext,
) {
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
            shell.preferences.locale = Locale::ZhCn;
            shell.node = Some(crate::data::Node::column_test_node());
            shell.session = Some(1);
            shell.runtime.frame = None;
            shell.snapshot.sessions[1].activity = Some(SessionActivity::Running);
            shell
        });
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1200.), px(800.)));
    cx.run_until_parked();
    let view = cx.update(|window, cx| {
        Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active()
    });
    let row = cx.debug_bounds("sidebar-session-false-1").unwrap();
    for x in [row.left() + px(3.), row.center().x, row.right() - px(16.)] {
        let position = point(x, row.center().y);
        cx.simulate_mouse_move(position, None, Default::default());
        cx.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Right,
            position,
            click_count: 1,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: gpui::MouseButton::Right,
            position,
            click_count: 1,
            ..Default::default()
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let shell = view.read(cx);
            let menu = shell.navigation.session_menu.as_ref().unwrap();
            assert_eq!(menu.session_id, "architecture");
            assert!(shell.session_menu_enabled(menu.index, Action::Delete));
        });
        let delete = cx.debug_bounds("session-menu-永久删除会话").unwrap();
        cx.simulate_click(delete.center(), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).session_management.open()));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn session_management_submenu_targets_the_clicked_conversation(cx: &mut gpui::TestAppContext) {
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
            shell.preferences.locale = Locale::ZhCn;
            shell
        });
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    let view = cx.update(|window, cx| {
        Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active()
    });
    let open = |cx: &mut gpui::VisualTestContext, width, x| {
        cx.simulate_resize(gpui::size(px(width), px(600.)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell.open_session_menu(1, false, point(px(x), px(520.)), window, cx);
            })
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("session-menu-当前会话能力").is_some());
        cx.debug_bounds("session-menu-会话管理").unwrap()
    };
    let expanded = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx)
                .navigation
                .session_menu
                .as_ref()
                .map(|m| m.expanded)
        })
    };
    for (activity, stop, approval) in [
        (SessionActivity::Inactive, false, false),
        (SessionActivity::Running, true, false),
        (SessionActivity::AwaitingApproval, true, true),
    ] {
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell.snapshot.sessions[1].activity = Some(activity);
                shell.open_session_menu(1, false, point(px(110.), px(100.)), window, cx);
                let menu = shell.navigation.session_menu.as_ref().unwrap();
                let contains = |target| menu.management.iter().any(|(a, _)| *a == target);
                assert_eq!(contains(Action::Stop), stop);
                assert_eq!(contains(Action::Approval), approval);
                assert!(
                    contains(Action::CopyId)
                        && contains(Action::CopyLink)
                        && contains(Action::Usage)
                );
                assert!(!contains(Action::Resources));
                shell.dismiss_session_menu(window);
            })
        });
    }
    let parent = open(cx, 1100., 110.);
    assert_eq!(expanded(cx), Some(false));
    cx.simulate_mouse_move(parent.center(), None, Default::default());
    cx.run_until_parked();
    assert_eq!(expanded(cx), Some(true));
    let child = cx.debug_bounds("session-menu-复制会话 ID").unwrap();
    assert!(
        child.left() >= parent.right() && child.bottom() <= px(600.),
        "{parent:?} {child:?}"
    );
    cx.simulate_click(child.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(expanded(cx), None);
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("architecture")
    );
    let parent = open(cx, 1100., 1030.);
    cx.simulate_click(parent.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(expanded(cx), Some(true));
    assert!(cx.debug_bounds("session-menu-复制会话 ID").unwrap().right() <= parent.left());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(expanded(cx), Some(false));
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(expanded(cx), Some(true));
    cx.simulate_keystrokes("left escape");
    cx.run_until_parked();
    assert_eq!(expanded(cx), None);
    let parent = open(cx, 380., 70.);
    cx.simulate_click(parent.center(), Default::default());
    cx.run_until_parked();
    let back = cx.debug_bounds("session-menu-back").unwrap();
    cx.simulate_click(back.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(expanded(cx), Some(false));
    cx.simulate_keystrokes("right enter");
    cx.run_until_parked();
    assert_eq!(expanded(cx), None);
}
