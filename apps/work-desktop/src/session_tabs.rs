//! Per-node conversation tabs. Only the selected tab binds the live conversation view.

use std::{cell::Cell, rc::Rc};

use gpui::{AnyElement, Context, Pixels, ScrollHandle, SharedString, Window, div, prelude::*, px};

use super::Shell;

#[derive(Default)]
pub(super) struct Tabs {
    ids: Vec<String>,
    scroll: ScrollHandle,
    revealed: Rc<Cell<Option<(usize, Pixels)>>>,
}

impl Tabs {
    fn open(&mut self, id: &str) {
        if !self.ids.iter().any(|tab| tab == id) {
            self.ids.push(id.to_owned());
            self.revealed.set(None);
        }
    }

    pub(super) fn follow_selection(&mut self, current: Option<&str>, next: Option<&str>) {
        let Some(next) = next else { return };
        if self.ids.is_empty() || self.ids.iter().any(|tab| tab == next) {
            return;
        }
        if let Some(id) = self.ids.iter_mut().find(|id| Some(id.as_str()) == current) {
            *id = next.to_owned();
            self.revealed.set(None);
        } else {
            self.open(next);
        }
    }

    pub(super) fn remove(&mut self, id: &str) -> Option<usize> {
        let index = self.ids.iter().position(|tab| tab == id)?;
        self.ids.remove(index);
        self.revealed.set(None);
        Some(index)
    }
}

impl Shell {
    pub(super) fn open_session_in_tab(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.snapshot.sessions.get(index).is_some() && self.focus_session_column(index, cx) {
            return;
        }
        let Some(session) = self
            .snapshot
            .sessions
            .get(index)
            .filter(|session| session.visible())
        else {
            return;
        };
        if let Some(current) = self
            .session
            .and_then(|index| self.snapshot.sessions.get(index))
            && current.visible()
        {
            self.session_tabs.open(&current.id);
        }
        self.session_tabs.open(&session.id);
        self.select_session(index, cx);
        self.focus_composer(window);
    }

    fn close_session_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(position) = self.session_tabs.remove(id) else {
            return;
        };
        let sessions = &self.snapshot.sessions;
        if self
            .session
            .and_then(|index| sessions.get(index))
            .is_some_and(|session| session.id == id)
        {
            let ids = &self.session_tabs.ids;
            let neighbor = ids[position..]
                .iter()
                .chain(ids[..position].iter().rev())
                .find_map(|id| {
                    sessions
                        .iter()
                        .position(|session| session.id == *id && session.visible())
                });
            if let Some(index) = neighbor {
                self.select_session(index, cx);
            } else {
                self.navigate_session(None, cx);
            }
        }
        self.focus_composer(window);
        cx.notify();
    }

    pub(super) fn session_tab_strip(&mut self, cx: &Context<Self>) -> Option<AnyElement> {
        let sessions = &self.snapshot.sessions;
        self.session_tabs.ids.retain(|id| {
            sessions
                .iter()
                .any(|session| session.id == *id && session.visible())
        });
        if self.session_tabs.ids.is_empty() {
            return None;
        }

        let palette = self.palette;
        let keyboard = self.navigation_keyboard_enabled();
        let active = self
            .session
            .and_then(|index| sessions.get(index))
            .and_then(|session| {
                self.session_tabs
                    .ids
                    .iter()
                    .position(|id| *id == session.id)
            });
        let scroll = self.session_tabs.scroll.clone();
        let revealed = self.session_tabs.revealed.clone();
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
                .flex()
                .flex_none()
                .min_w_0()
                .overflow_x_scroll()
                .track_scroll(&self.session_tabs.scroll)
                .border_b_1()
                .border_color(palette.line)
                .children(
                    self.session_tabs
                        .ids
                        .iter()
                        .enumerate()
                        .filter_map(|(position, id)| {
                            let session = sessions.iter().find(|session| session.id == *id)?;
                            let label = self.session_title(session).to_owned();
                            let selected = active == Some(position);
                            let open = id.clone();
                            let close = id.clone();
                            let tab = self.navigation_tooltip(
                                self.button(
                                    SharedString::from(format!("open-conversation-tab/{id}")),
                                    "",
                                )
                                .h(px(28.0))
                                .max_w(px(180.0))
                                .justify_start()
                                .px_2()
                                .tab_index(0)
                                .tab_stop(keyboard)
                                .focus(|button| button.bg(palette.hover))
                                .child(
                                    self.text(
                                        label.clone(),
                                        12.0,
                                        if selected {
                                            palette.text
                                        } else {
                                            palette.muted
                                        },
                                    )
                                    .min_w_0()
                                    .truncate(),
                                )
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        if let Some(index) =
                                            shell.snapshot.sessions.iter().position(|session| {
                                                session.id == open && session.visible()
                                            })
                                        {
                                            shell.select_session(index, cx);
                                            shell.focus_composer(window);
                                        }
                                    },
                                )),
                                label,
                            );
                            let close = self.navigation_tooltip(
                                self.button(
                                    SharedString::from(format!("close-conversation-tab/{id}")),
                                    "",
                                )
                                .size(px(24.0))
                                .px_0()
                                .tab_index(0)
                                .tab_stop(keyboard)
                                .focus(|button| button.bg(palette.hover))
                                .child(super::icon("x", 11.0, palette.muted))
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        shell.close_session_tab(&close, window, cx);
                                    },
                                )),
                                self.tr("关闭会话标签", "Close Conversation Tab"),
                            );
                            Some(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .h(px(33.0))
                                    .pr_1()
                                    .border_b_2()
                                    .border_color(if selected {
                                        palette.text
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .when(selected, |row| row.bg(palette.subtle))
                                    .child(tab)
                                    .child(close),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Tabs;

    #[test]
    fn explicit_opens_preserve_tabs_and_sidebar_navigation_reuses_the_active_tab() {
        let mut tabs = Tabs::default();
        tabs.follow_selection(None, Some("a"));
        assert!(tabs.ids.is_empty());
        tabs.open("a");
        tabs.open("b");
        tabs.open("a");
        tabs.follow_selection(Some("a"), Some("b"));
        assert_eq!(tabs.ids, ["a", "b"]);
        tabs.follow_selection(Some("b"), Some("c"));
        tabs.follow_selection(Some("c"), None);
        assert_eq!(tabs.ids, ["a", "c"]);
        assert_eq!(tabs.remove("a"), Some(0));
        assert_eq!(tabs.remove("a"), None);
        assert_eq!(tabs.ids, ["c"]);
    }
}
