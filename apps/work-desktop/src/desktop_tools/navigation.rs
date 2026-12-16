//! A return shortcut belongs to the view actually opened by a desktop request.
use super::Shell;
use crate::shell::Overlay;
use gpui::{Context, Div, div, prelude::*, px};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Settings,
    Context,
    Search,
    Session,
    Project,
    Drawer(Overlay),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::shell) struct AgentNavigation {
    revision: u64,
    page: Page,
    opened_form: bool,
}

impl Shell {
    fn covering_page(&self) -> Option<Page> {
        if self.settings.open {
            Some(Page::Settings)
        } else if self.session_context.open {
            Some(Page::Context)
        } else if self.workbench_search.open {
            Some(Page::Search)
        } else if self.session_management.open() {
            Some(Page::Session)
        } else if self.project_form.open {
            Some(Page::Project)
        } else {
            self.layout.overlay.map(Page::Drawer)
        }
    }

    fn current_agent_navigation(&self) -> Option<AgentNavigation> {
        self.agent_navigation.filter(|nav| {
            nav.revision == self.navigation_revision
                && Some(nav.page) == self.covering_page()
                && (nav.page != Page::Settings
                    || nav.opened_form
                    || !self.settings_edit_in_progress())
        })
    }

    pub(super) fn with_agent_navigation<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let revision = self.navigation_revision;
        let from_chat = self.navigation_keyboard_enabled()
            && self.covering_page().is_none()
            && !self.layout.inspector_fullscreen;
        let continuing = self.current_agent_navigation().is_some();
        let result = run(self);
        // Catalog calls can open a page even if the subsequent lookup fails.
        self.agent_navigation = if (from_chat || continuing) && revision == self.navigation_revision
        {
            self.covering_page().map(|page| AgentNavigation {
                revision,
                page,
                opened_form: page == Page::Settings && self.settings_edit_in_progress(),
            })
        } else {
            None
        };
        result
    }

    pub(in crate::shell) fn check_agent_settings_navigation(&self) -> Result<(), String> {
        if self.settings_edit_in_progress() {
            return Err("Finish the current settings form first".into());
        }
        if self.settings.open {
            if self.current_agent_navigation().is_none() {
                return Err("Settings are under user control".into());
            }
        } else if !self.navigation_keyboard_enabled() {
            return Err("Finish the current dialog first".into());
        }
        Ok(())
    }

    pub(in crate::shell) fn agent_navigation_notice(&mut self, cx: &Context<Self>) -> Option<Div> {
        self.agent_navigation = self.current_agent_navigation();
        let nav = self.agent_navigation?;
        let label = match nav.page {
            Page::Settings if self.quick_resources_open() => {
                self.tr("会话资源", "Session resources")
            }
            Page::Settings => self.settings_page_label(),
            Page::Context => self.tr("会话上下文", "Conversation context"),
            Page::Search => self.tr("搜索与操作", "Search and actions"),
            Page::Session => self.tr("会话管理", "Conversation management"),
            Page::Project => self.tr("项目设置", "Project settings"),
            Page::Drawer(Overlay::Navigation) => self.tr("导航栏", "Navigation"),
            Page::Drawer(Overlay::Inspector) => self.tr("右侧面板", "Inspector"),
        };
        let message = format!("{}{}", self.tr("Agent 已打开 · ", "Agent opened · "), label);
        let palette = self.palette;
        Some(
            div()
                .absolute()
                .top(px(44.))
                .left(px(8.))
                .right(px(8.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .occlude()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap_2()
                        .p_2()
                        .pl_3()
                        .rounded(px(10.))
                        .shadow_md()
                        .border_1()
                        .border_color(palette.info)
                        .bg(palette.bg)
                        .child(self.text(message, 13., palette.text).min_w_0().truncate())
                        .child(
                            self.dialog_button(
                                "agent-return-chat",
                                self.tr("返回对话", "Back to chat"),
                                true,
                                true,
                            )
                            .debug_selector(|| "agent-return-chat".into())
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    if shell.current_agent_navigation() != Some(nav) {
                                        return;
                                    }
                                    match nav.page {
                                        Page::Settings => shell.close_settings(window, cx),
                                        Page::Context => shell.close_session_context(window, cx),
                                        Page::Search => shell.close_workbench_search(window, cx),
                                        Page::Session => {
                                            shell.dismiss_session_management(window, cx);
                                        }
                                        Page::Project => {
                                            shell.dismiss_project_form();
                                            shell.focus_composer(window);
                                        }
                                        Page::Drawer(_) => {
                                            shell.dismiss_drawer(window);
                                            shell.focus_composer(window);
                                        }
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        // Input on the page transfers control to the user before they edit.
                        .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                            shell.agent_navigation = None;
                            cx.notify();
                        })),
                ),
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use crate::Workbench;
    use crate::shell::desktop_tools::Action;
    use desktop_tools_protocol::{Reply, Request};
    use serde_json::{Value, json};

    fn fixture(
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::Entity<Shell>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                Shell::new(
                    crate::data::Snapshot::fixture(),
                    None,
                    window.appearance(),
                    cx,
                )
            });
            crate::prepare_node_view(&view, window, cx, false);
            Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1280.), px(820.)));
        cx.run_until_parked();
        let view = cx.update(|window, cx| {
            Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active()
        });
        (view, cx)
    }

    fn run(
        cx: &mut gpui::VisualTestContext,
        view: &gpui::Entity<Shell>,
        action: Action,
        args: Value,
    ) -> Reply {
        let result = cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                let session = shell.session.unwrap();
                let request = Request::new(&shell.snapshot.sessions[session].id, action.id(), args);
                shell.with_agent_navigation(|shell| {
                    shell.desktop_action(session, action, &request, None, window, cx)
                })
            })
        });
        cx.run_until_parked();
        result
    }

    #[gpui::test]
    fn return_button_preserves_chat_draft_and_dismisses_only_the_opened_view(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx) = fixture(cx);
        cx.update(|_, cx| {
            view.update(cx, |shell, _| {
                shell
                    .drafts
                    .edit(shell.draft_key())
                    .input
                    .replace(None, "draft");
            })
        });
        assert!(run(cx, &view, Action::Settings, json!({"section":"unknown"})).is_err());
        assert!(cx.debug_bounds("agent-return-chat").is_none());
        for (action, args) in [
            (Action::Settings, json!({"section":"settings-general"})),
            (Action::Commands, json!({"id":"workbench.settings.open"})),
            (Action::Commands, json!({"id":"workbench.context.open"})),
            (Action::Commands, json!({"id":"workbench.search"})),
        ] {
            run(cx, &view, action, args).unwrap();
            run(cx, &view, Action::State, json!({})).unwrap();
            let button = cx.debug_bounds("agent-return-chat").unwrap();
            cx.simulate_click(button.center(), Default::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                let shell = view.read(cx);
                assert!(shell.covering_page().is_none());
                assert!(shell.agent_navigation.is_none());
                assert!(shell.composer.inputs.focus.is_focused(window));
                assert_eq!(
                    shell.drafts.get(&shell.draft_key()).unwrap().input.text,
                    "draft"
                );
            });
        }
    }

    #[gpui::test]
    fn manual_settings_and_user_takeover_prevent_agent_navigation(cx: &mut gpui::TestAppContext) {
        let (view, cx) = fixture(cx);
        cx.update(|window, cx| view.update(cx, |shell, cx| shell.open_settings(window, cx)));
        assert!(
            run(
                cx,
                &view,
                Action::Settings,
                json!({"section":"settings-about"})
            )
            .is_err()
        );
        assert_eq!(
            run(cx, &view, Action::CloseSettings, json!({})).unwrap()["status"],
            "still_open"
        );
        assert!(cx.debug_bounds("agent-return-chat").is_none());
        cx.update(|window, cx| view.update(cx, |shell, cx| shell.close_settings(window, cx)));
        run(
            cx,
            &view,
            Action::Settings,
            json!({"section":"settings-general"}),
        )
        .unwrap();
        assert!(cx.debug_bounds("agent-return-chat").is_some());
        cx.simulate_click(gpui::point(px(1200.), px(700.)), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).agent_navigation.is_none()));
        assert!(
            run(
                cx,
                &view,
                Action::Commands,
                json!({"id":"workbench.collaboration.open"})
            )
            .is_err()
        );
        assert_eq!(
            run(cx, &view, Action::CloseSettings, json!({})).unwrap()["status"],
            "still_open"
        );
    }

    #[gpui::test]
    fn stale_navigation_and_docked_panels_do_not_offer_a_return(cx: &mut gpui::TestAppContext) {
        let (view, cx) = fixture(cx);
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell.with_agent_navigation(|shell| shell.reveal_inspector(window));
                assert!(shell.agent_navigation.is_none());
                shell.close_inspector_panel(window);
                cx.notify();
            })
        });
        cx.simulate_resize(gpui::size(px(600.), px(720.)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell.with_agent_navigation(|shell| shell.reveal_inspector(window));
                assert!(shell.current_agent_navigation().is_some());
                cx.notify();
            })
        });
        cx.run_until_parked();
        let button = cx.debug_bounds("agent-return-chat").unwrap();
        cx.simulate_click(button.center(), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).layout.overlay.is_none()));
        run(
            cx,
            &view,
            Action::Settings,
            json!({"section":"settings-general"}),
        )
        .unwrap();
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                assert!(shell.current_agent_navigation().is_some());
                shell.navigation_revision += 1;
                assert!(shell.current_agent_navigation().is_none());
                cx.notify();
            })
        });
        assert_eq!(
            run(cx, &view, Action::CloseSettings, json!({})).unwrap()["status"],
            "still_open"
        );
    }
}
