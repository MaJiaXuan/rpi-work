//! Per-node conversation tabs. Only the selected tab binds the live conversation view.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui::{AnyElement, Context, Pixels, ScrollHandle, SharedString, Window, div, prelude::*, px};
use gpui_component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};

use super::{Shell, session_creation::SessionCreation};

#[derive(Default)]
pub(super) struct Tabs {
    ids: Vec<String>,
    scroll: ScrollHandle,
    revealed: Rc<Cell<Option<(usize, Pixels)>>>,
}

#[derive(Clone, Copy)]
enum TabAction {
    New,
    Rename,
    Close(Close),
}

#[derive(Clone, Copy)]
enum Close {
    Current,
    Others,
    Right,
    All,
}

impl Tabs {
    pub(super) fn open(&mut self, id: &str) {
        if !self.ids.iter().any(|tab| tab == id) {
            self.ids.push(id.to_owned());
            self.revealed.set(None);
        }
    }

    pub(super) fn follow_selection(
        &mut self,
        current: Option<&str>,
        next: Option<&str>,
        new_tab: bool,
    ) {
        let Some(next) = next else { return };
        if new_tab
            && self.ids.is_empty()
            && let Some(id) = current
        {
            self.open(id);
        }
        if self.ids.iter().any(|tab| tab == next) {
            return;
        }
        if new_tab {
            self.open(next);
        } else if let Some(id) = self.ids.iter_mut().find(|id| Some(id.as_str()) == current) {
            *id = next.to_owned();
            self.revealed.set(None);
        } else if !self.ids.is_empty() {
            self.open(next);
        }
    }

    pub(super) fn remove(&mut self, id: &str) -> Option<usize> {
        let index = self.ids.iter().position(|tab| tab == id)?;
        self.ids.remove(index);
        self.revealed.set(None);
        Some(index)
    }

    fn close(&mut self, id: &str, action: Close) -> Option<usize> {
        let position = self.ids.iter().position(|tab| tab == id)?;
        match action {
            Close::Current => {
                self.remove(id)?;
            }
            Close::Others => self.ids.retain(|tab| tab == id),
            Close::Right => self.ids.truncate(position + 1),
            Close::All => self.ids.clear(),
        }
        self.revealed.set(None);
        Some(position.min(self.ids.len().saturating_sub(1)))
    }
}

impl Shell {
    pub(super) fn keep_current_session_tab(&mut self) {
        if let Some(current) = self
            .session
            .and_then(|i| self.snapshot.sessions.get(i))
            .filter(|s| s.visible())
        {
            self.session_tabs.open(&current.id);
        }
    }

    pub(super) fn new_conversation_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_create_session() || self.creation.readback_project().is_some() {
            return;
        }
        // Keep the current conversation mounted until creation succeeds.
        self.exit_inspector_fullscreen(window);
        self.dismiss_drawer(window);
        self.focus_composer(window);
        self.create_session(SessionCreation::NewTab, cx);
    }

    pub(super) fn open_session_in_tab(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .snapshot
            .sessions
            .get(index)
            .is_some_and(|s| s.visible())
            || self.focus_session_column(index, cx)
        {
            return;
        }
        self.keep_current_session_tab();
        self.session_tabs.open(&self.snapshot.sessions[index].id);
        self.select_session(index, cx);
        self.focus_composer(window);
    }

    pub(super) fn active_session_tab(&self) -> Option<usize> {
        let current = self.snapshot.sessions.get(self.session?)?;
        self.session_tabs
            .ids
            .iter()
            .position(|id| *id == current.id)
    }

    fn activate_session_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self
            .snapshot
            .sessions
            .iter()
            .position(|s| s.id == id && s.visible())
        {
            if self.session != Some(index) {
                self.select_session(index, cx);
            }
            self.focus_composer(window);
        }
    }

    pub(super) fn cycle_session_tab(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let count = self.session_tabs.ids.len();
        if count < 2 {
            return false;
        }
        let index = match (self.active_session_tab(), backwards) {
            (Some(i), true) => (i + count - 1) % count,
            (Some(i), false) => (i + 1) % count,
            (None, true) => count - 1,
            (None, false) => 0,
        };
        let id = self.session_tabs.ids[index].clone();
        self.activate_session_tab(&id, window, cx);
        true
    }

    pub(super) fn close_active_session_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.active_session_tab() {
            let id = self.session_tabs.ids[index].clone();
            self.close_session_tabs(&id, Close::Current, window, cx);
        }
    }

    fn close_session_tabs(
        &mut self,
        id: &str,
        action: Close,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.active_session_tab();
        let Some(next) = self.session_tabs.close(id, action) else {
            return;
        };
        if active.is_some() && self.active_session_tab().is_none() {
            if let Some(id) = self.session_tabs.ids.get(next).cloned() {
                self.activate_session_tab(&id, window, cx);
            } else {
                self.navigate_session(None, cx);
                self.focus_composer(window);
            }
        }
        cx.notify();
    }

    fn session_tab_menu(
        &self,
        mut menu: PopupMenu,
        id: &str,
        view: gpui::WeakEntity<Self>,
    ) -> PopupMenu {
        let ids = &self.session_tabs.ids;
        let Some(position) = ids.iter().position(|tab| tab == id) else {
            return menu;
        };
        let Some(index) = self
            .snapshot
            .sessions
            .iter()
            .position(|s| s.id == id && s.visible())
        else {
            return menu;
        };
        let current = self.active_session_tab() == Some(position);
        let actions = [
            (
                TabAction::New,
                self.tr("在当前项目新建标签", "New Tab in Current Project"),
                self.can_create_session() && self.creation.readback_project().is_none(),
                "T",
            ),
            (
                TabAction::Rename,
                self.tr("重命名会话", "Rename Conversation"),
                self.can_rename_from_menu(index),
                "",
            ),
            (
                TabAction::Close(Close::Current),
                self.tr("关闭当前", "Close Tab"),
                true,
                if current { "W" } else { "" },
            ),
            (
                TabAction::Close(Close::Others),
                self.tr("关闭其他", "Close Other Tabs"),
                ids.len() > 1,
                "",
            ),
            (
                TabAction::Close(Close::Right),
                self.tr("关闭右侧", "Close Tabs to the Right"),
                position + 1 < ids.len(),
                "",
            ),
            (
                TabAction::Close(Close::All),
                self.tr("关闭全部", "Close All Tabs"),
                true,
                "",
            ),
        ];
        for (action, label, enabled, shortcut) in actions {
            if matches!(action, TabAction::Close(Close::Current)) {
                menu = menu.separator();
            }
            let item = if shortcut.is_empty() {
                PopupMenuItem::new(label)
            } else {
                let muted = self.palette.muted;
                PopupMenuItem::element(move |_, _| {
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(label)
                        .child(
                            div()
                                .text_color(muted)
                                .text_size(px(11.))
                                .child(format!("{} {shortcut}", super::PRIMARY_MODIFIER_LABEL)),
                        )
                })
            };
            let view = view.clone();
            let id = id.to_owned();
            menu = menu.item(item.disabled(!enabled).on_click(move |_, window, cx| {
                if !enabled {
                    return;
                }
                let view = view.clone();
                let id = id.clone();
                window.defer(cx, move |window, cx| {
                    let _ = view.update(cx, |shell, cx| {
                        if !shell.session_tabs.ids.contains(&id) {
                            return;
                        }
                        match action {
                            TabAction::New => shell.new_conversation_tab(window, cx),
                            TabAction::Rename => {
                                if let Some(index) = shell
                                    .snapshot
                                    .sessions
                                    .iter()
                                    .position(|s| s.id == id && s.visible())
                                {
                                    shell.open_session_rename(index, window, cx);
                                }
                            }
                            TabAction::Close(close) => {
                                shell.close_session_tabs(&id, close, window, cx)
                            }
                        }
                    });
                });
            }));
        }
        menu
    }

    pub(super) fn session_tab_strip(&mut self, cx: &Context<Self>) -> Option<AnyElement> {
        let sessions = &self.snapshot.sessions;
        if self.session_tabs.ids.is_empty() {
            return None;
        }
        let visible: HashMap<_, _> = sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.visible())
            .map(|(i, s)| (s.id.as_str(), i))
            .collect();
        self.session_tabs
            .ids
            .retain(|id| visible.contains_key(id.as_str()));
        let count = self.session_tabs.ids.len();
        if count == 0 {
            return None;
        }
        let palette = self.palette;
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let active = self.active_session_tab();
        let scroll = self.session_tabs.scroll.clone();
        let revealed = self.session_tabs.revealed.clone();
        let mut titles = HashMap::new();
        let tabs = self
            .session_tabs
            .ids
            .iter()
            .enumerate()
            .map(|(position, id)| {
                let index = visible[id.as_str()];
                let session = &sessions[index];
                let title = self.session_title(session);
                let occurrence = titles.entry(title).or_insert(0);
                *occurrence += 1;
                let label = if *occurrence == 1 {
                    title.to_owned()
                } else {
                    format!("{title} · {occurrence}")
                };
                let tooltip = self
                    .snapshot
                    .projects
                    .iter()
                    .find(|p| p.id == session.project_id)
                    .map_or_else(|| label.clone(), |p| format!("{} / {label}", p.name));
                let selected = active == Some(position);
                let open = id.clone();
                let close = id.clone();
                let row = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(27.))
                    .rounded(px(6.))
                    .pr(px(3.))
                    .group("conversation-tab")
                    .when(selected, |row| row.bg(palette.hover))
                    .when(!selected, |row| row.hover(|style| style.bg(palette.subtle)))
                    .child(
                        self.navigation_tooltip(
                            self.button_frame("select-conversation-tab")
                                .debug_selector(|| format!("conversation-tab-{position}"))
                                .h(px(27.))
                                .max_w(px(180.))
                                .justify_start()
                                .pl(px(10.))
                                .pr(px(6.))
                                .tab_index(0)
                                .tab_stop(keyboard)
                                .focus(|style| style.bg(palette.hover))
                                .child(
                                    self.text(
                                        label,
                                        12.,
                                        if selected {
                                            palette.text
                                        } else {
                                            palette.muted
                                        },
                                    )
                                    .min_w_0()
                                    .truncate(),
                                )
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.activate_session_tab(&open, window, cx)
                                })),
                            tooltip,
                        ),
                    )
                    .child(
                        self.navigation_tooltip(
                            self.button("close-conversation-tab", "")
                                .size(px(20.))
                                .px_0()
                                .tab_index(0)
                                .tab_stop(keyboard)
                                .when(!selected, |button| {
                                    button
                                        .opacity(0.)
                                        .group_hover("conversation-tab", |style| style.opacity(1.))
                                })
                                .focus(|style| style.opacity(1.).bg(palette.hover))
                                .child(super::icon("x", 11., palette.muted))
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.close_session_tabs(&close, Close::Current, window, cx)
                                })),
                            self.tr("关闭会话标签", "Close Conversation Tab"),
                        ),
                    );
                let target = id.clone();
                let view = cx.weak_entity();
                let viewport = self.session_tabs.scroll.clone();
                let row = row.context_menu(move |menu, window, cx| {
                    if !keyboard || !viewport.bounds().contains(&window.mouse_position()) {
                        return menu;
                    }
                    let Some(owner) = view.upgrade() else {
                        return menu;
                    };
                    owner.read(cx).session_tab_menu(menu, &target, view.clone())
                });
                div()
                    .id(SharedString::from(format!("conversation-tab/{id}")))
                    .flex_none()
                    .child(row)
            });
        Some(
            div()
                .on_children_prepainted(move |_, window, cx| {
                    let target = active.map(|index| (index, scroll.bounds().size.width));
                    if revealed.replace(target) != target
                        && let Some((index, _)) = target
                    {
                        scroll.scroll_to_item(index);
                        window.defer(cx, |window, _| window.refresh());
                    }
                })
                .id("conversation-tabs")
                .debug_selector(|| "conversation-tabs".into())
                .flex()
                .items_center()
                .flex_none()
                .w_full()
                .min_w_0()
                .h(px(36.))
                .px(px(6.))
                .gap(px(4.))
                .overflow_x_scroll()
                .track_scroll(&self.session_tabs.scroll)
                .border_b_1()
                .border_color(palette.line)
                .children(tabs)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_opens_preserve_tabs_and_sidebar_navigation_reuses_the_active_tab() {
        let mut tabs = Tabs::default();
        tabs.follow_selection(None, Some("a"), false);
        assert!(tabs.ids.is_empty());
        tabs.open("a");
        tabs.open("b");
        tabs.open("a");
        tabs.follow_selection(Some("a"), Some("b"), false);
        assert_eq!(tabs.ids, ["a", "b"]);
        tabs.follow_selection(Some("b"), Some("c"), false);
        tabs.follow_selection(Some("c"), None, false);
        assert_eq!(tabs.ids, ["a", "c"]);
        assert_eq!(tabs.remove("a"), Some(0));
        assert_eq!(tabs.remove("a"), None);
        assert_eq!(tabs.ids, ["c"]);
    }

    #[test]
    fn new_tab_preference_keeps_existing_ids_and_close_actions_follow_the_target() {
        let mut tabs = Tabs::default();
        for (current, next) in [("a", "b"), ("b", "c"), ("c", "a")] {
            tabs.follow_selection(Some(current), Some(next), true);
        }
        assert_eq!(tabs.ids, ["a", "b", "c"]);
        tabs.follow_selection(Some("b"), Some("d"), false);
        assert_eq!(tabs.ids, ["a", "d", "c"]);
        assert_eq!(tabs.close("gone", Close::All), None);
        assert_eq!(tabs.close("d", Close::Right), Some(1));
        assert_eq!(tabs.ids, ["a", "d"]);
        assert_eq!(tabs.close("d", Close::Others), Some(0));
        assert_eq!(tabs.ids, ["d"]);
        tabs.open("e");
        tabs.close("d", Close::All);
        assert!(tabs.ids.is_empty());
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn session_tab_switch_keeps_geometry_and_shortcuts_target_the_active_tab(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            Workbench,
            data::{SessionFrame, Snapshot},
        };
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(Snapshot::fixture(), None, window.appearance(), cx);
                shell.preferences.open_sessions_in_new_tabs = true;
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
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell.select_session(1, cx);
                shell.focus_composer(window);
                assert_eq!(shell.session_tabs.ids, ["dark", "architecture"]);
            })
        });
        cx.run_until_parked();
        let strip = cx.debug_bounds("conversation-tabs").unwrap();
        let first = cx.debug_bounds("conversation-tab-0").unwrap();
        let editor = cx.update(|_, cx| view.read(cx).test_composer_bounds());
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                let id = shell.snapshot.sessions[1].id.clone();
                shell.apply_frame(
                    1,
                    SessionFrame {
                        projection: work_core::RunProjection::new(&id),
                        session_id: id,
                        history: Default::default(),
                        message_page: Default::default(),
                        settlement: None,
                        access: None,
                        dialogs: Vec::new(),
                        pending_resume: false,
                        event: "message_update".into(),
                        tool_call_id: None,
                        thinking_boundary: None,
                        compaction_active: None,
                        observed_at: std::time::Instant::now(),
                    },
                    cx,
                );
                assert!(shell.conversation_is_empty());
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("conversation-tabs"), Some(strip));
        assert_eq!(cx.debug_bounds("conversation-tab-0"), Some(first));
        assert_eq!(
            cx.update(|_, cx| view.read(cx).test_composer_bounds().top()),
            editor.top()
        );
        cx.simulate_click(first.center(), Default::default());
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| view.read(cx).session), Some(0));
        assert_eq!(cx.debug_bounds("conversation-tabs"), Some(strip));
        cx.simulate_keystrokes("ctrl-tab");
        assert_eq!(cx.update(|_, cx| view.read(cx).session), Some(1));
        cx.simulate_keystrokes("ctrl-shift-tab");
        assert_eq!(cx.update(|_, cx| view.read(cx).session), Some(0));
        cx.simulate_keystrokes("secondary-w");
        cx.update(|_, cx| {
            let shell = view.read(cx);
            assert_eq!(shell.session, Some(1));
            assert_eq!(shell.session_tabs.ids, ["architecture"]);
            assert!(shell.snapshot.sessions[0].visible());
        });
        // T from a sidebar context menu always opens a separate tab, even with the preference off.
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell.preferences.open_sessions_in_new_tabs = false;
                shell.open_session_menu(0, false, gpui::point(px(100.), px(100.)), window, cx);
            })
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("t");
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| view.read(cx).session_tabs.ids.clone()),
            ["architecture", "dark"]
        );
        let tab = cx.debug_bounds("conversation-tab-0").unwrap().center();
        cx.simulate_mouse_down(tab, gpui::MouseButton::Right, Default::default());
        cx.simulate_mouse_up(tab, gpui::MouseButton::Right, Default::default());
        cx.run_until_parked();
        cx.simulate_keystrokes("up enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let shell = view.read(cx);
            assert!(shell.session_tabs.ids.is_empty());
            assert_eq!(shell.session, None);
            assert!(shell.snapshot.sessions.iter().all(|s| s.visible()));
        });
    }
}
