//! Context actions for sidebar conversations.

use gpui::{
    ClipboardItem, Context, Entity, FocusHandle, Pixels, Point, Window, anchored, div, point,
    prelude::*, px,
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
    Status,
    Usage,
    Stop,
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
    const ITEMS: [Self; 17] = [
        Self::OpenInTab,
        Self::OpenInColumn,
        Self::PreviewBeside,
        Self::Rename,
        Self::Icon,
        Self::Pin,
        Self::Unread,
        Self::Fork,
        Self::CopyId,
        Self::CopyLink,
        Self::Status,
        Self::Usage,
        Self::Stop,
        Self::Approval,
        Self::Resources,
        Self::Archive,
        Self::Delete,
    ];

    fn appearance(
        self,
        pinned: bool,
        unread: bool,
        locale: Locale,
    ) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::OpenInTab => ("blocks", locale.text("在新标签打开", "Open in New Tab"), ""),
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
            Self::Stop => ("square", locale.text("停止运行", "Stop Run"), ""),
            Self::Approval => ("list-checks", locale.text("查看审批", "View Approval"), ""),
            Self::Status => (
                "info",
                locale.text("查看会话状态", "View Conversation Status"),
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
        let items: Vec<_> = Action::ITEMS
            .into_iter()
            .filter(|action| self.session_action_visible(index, *action))
            .map(|action| (action, cx.focus_handle().tab_stop(true)))
            .collect();
        if let Some((_, focus)) = items
            .iter()
            .find(|(action, _)| self.session_menu_enabled(index, *action))
        {
            focus.focus(window);
        }
        self.navigation.session_menu = Some(Menu {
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
            Action::OpenInTab | Action::Icon | Action::Unread | Action::CopyId | Action::Status => {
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
            Action::Fork | Action::Stop | Action::Usage | Action::Approval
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
            Action::CopyLink => self.copy_sidebar_session_link(session_id, cx),
            Action::CopyId => {
                cx.write_to_clipboard(ClipboardItem::new_string(session_id.to_owned()))
            }
            Action::Status => self.open_session_status(index, window, cx),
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
            move |mut menu, _, cx| {
                let target = view.read(cx);
                let Some(session) = target
                    .snapshot
                    .sessions
                    .get(index)
                    .filter(|session| session.id == id && session.visible())
                else {
                    return menu;
                };
                for action in Action::ITEMS
                    .into_iter()
                    .filter(|action| target.session_action_visible(index, *action))
                {
                    let label = action
                        .appearance(session.pinned, target.session_is_unread(session), locale)
                        .1;
                    let target_view = view.clone();
                    let source = source.clone();
                    let id = id.clone();
                    let item = if action == Action::Delete {
                        PopupMenuItem::element(move |_, _| div().text_color(danger).child(label))
                    } else {
                        PopupMenuItem::new(label)
                    };
                    menu = menu.item(
                        item.disabled(!target.session_menu_enabled(index, action))
                            .on_click(move |_, window, cx| {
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
                            }),
                    );
                }
                menu
            },
        )
    }

    pub(super) fn session_menu_overlay(&self, cx: &Context<Self>) -> Option<gpui::Anchored> {
        let menu = self.navigation.session_menu.as_ref()?;
        let session = self
            .snapshot
            .sessions
            .get(menu.index)
            .filter(|session| session.id == menu.session_id && session.visible())?;
        let palette = self.palette;
        let unread = self.session_is_unread(session);
        let popup = div()
            .id("session-context-menu")
            .track_focus(&menu.scope)
            .map(|popup| super::project_management::trap_dialog_focus(popup, &menu.scope))
            .flex()
            .flex_col()
            .w(px(if self.preferences.locale == Locale::EnUs {
                240.
            } else {
                216.
            }))
            .p_1()
            .bg(palette.bg)
            .border_1()
            .border_color(palette.line)
            .rounded(px(10.0))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|shell, _, window, cx| {
                if shell.dismiss_session_menu(window) {
                    cx.notify();
                }
            }))
            .on_key_down(
                cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    let modifiers = event.keystroke.modifiers;
                    if modifiers.platform || modifiers.control || modifiers.alt {
                        return;
                    }
                    match key {
                        "escape" => {
                            shell.dismiss_session_menu(window);
                            cx.notify();
                        }
                        "up" | "down" => {
                            if let Some(menu) = &shell.navigation.session_menu {
                                let enabled: Vec<_> = menu
                                    .items
                                    .iter()
                                    .filter(|(action, _)| {
                                        shell.session_menu_enabled(menu.index, *action)
                                    })
                                    .collect();
                                let backwards = key == "up";
                                let current = enabled
                                    .iter()
                                    .position(|(_, focus)| focus.is_focused(window));
                                let len = enabled.len();
                                let next = match (current, backwards) {
                                    (Some(i), true) => (i + len - 1) % len,
                                    (Some(i), false) => (i + 1) % len,
                                    (None, true) => len.saturating_sub(1),
                                    (None, false) => 0,
                                };
                                if let Some((_, focus)) = enabled.get(next) {
                                    focus.focus(window);
                                }
                            }
                        }
                        "r" => shell.run_session_menu_action(Action::Rename, window, cx),
                        "p" => shell.run_session_menu_action(Action::Pin, window, cx),
                        "u" => shell.run_session_menu_action(Action::Unread, window, cx),
                        "a" => shell.run_session_menu_action(Action::Archive, window, cx),
                        _ => return,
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
                        let action = *action;
                        let enabled = self.session_menu_enabled(menu.index, action);
                        let (shape, label, key) =
                            action.appearance(session.pinned, unread, self.preferences.locale);
                        let (glyph_color, text_color) = if action == Action::Delete {
                            (palette.danger, palette.danger)
                        } else {
                            (palette.muted, palette.text)
                        };
                        div()
                            .flex()
                            .flex_col()
                            .when(
                                matches!(action, Action::Fork | Action::CopyId | Action::Archive),
                                |row| row.child(div().h(px(1.0)).mx_2().my_1().bg(palette.line)),
                            )
                            .child(
                                self.button(("session-menu-action", position), "")
                                    .w_full()
                                    .h(px(28.0))
                                    .justify_start()
                                    .gap_2()
                                    .child(icon(shape, 14.0, glyph_color))
                                    .child(self.text(label, 13.0, text_color).flex_1())
                                    .when(!key.is_empty(), |item| {
                                        item.child(self.text(key, 12.0, palette.muted))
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
                    }),
            )
            .children(self.plugin_items(
                work_plugin_api::UiSlot::SessionRowMenu,
                super::desktop_plugins::Input {
                    instance: Some(&session.id),
                    ..Default::default()
                },
                cx,
            ));
        Some(
            anchored()
                .position(menu.anchor)
                .offset(point(px(2.0), px(2.0)))
                .snap_to_window_with_margin(px(8.0))
                .child(popup),
        )
    }
}
