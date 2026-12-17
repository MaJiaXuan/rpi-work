//! Local native history picker. Listing and previewing never open a writer.
use super::Shell;
use crate::data::AbortRead;
use gpui::{Context, Div, FocusHandle, Stateful, Task, Window, div, prelude::*, px};
use std::time::Duration;
use work_core::api::{SavedConversation, SessionActivity};

pub(super) struct Panel {
    project: String,
    scope: FocusHandle,
    rows: Vec<SavedConversation>,
    page: usize,
    read: Option<(Task<()>, AbortRead)>,
    opening: bool,
    error: Option<&'static str>,
}

const PAGE: usize = 40;

impl Shell {
    pub(super) fn can_close_agent(&self, index: usize) -> bool {
        let pending = self.pending_for(Some(index));
        !pending.submitting
            && !pending.awaiting_reply
            && !pending.uncertain
            && !pending.configuring
            && self.closing_agent.is_none()
            && self.session_retirement_available(index)
            && (if self.session == Some(index) {
                self.session_idle_for_history_change()
            } else {
                !matches!(
                    self.snapshot.sessions[index].activity,
                    Some(SessionActivity::Running | SessionActivity::AwaitingApproval)
                )
            })
            && !self.queue.has_deferred(index)
            && !self.queue.operation_pending(index)
            && !self
                .runtime
                .actions
                .get(&index)
                .is_some_and(|action| action.locked())
            && (self.session != Some(index) || self.queue.pending_count().unwrap_or_default() == 0)
    }

    pub(super) fn close_agent(&mut self, index: usize, id: &str, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|n| n.is_local()) else {
            return;
        };
        if !self.can_close_agent(index) {
            return;
        }
        let id = id.to_owned();
        self.closing_agent = Some(id.clone());
        let work = node.close_agent(id.clone());
        cx.spawn(async move |this, cx| {
            let closed = matches!(work.await, Ok(Ok(())));
            let _ = this.update(cx, |shell, cx| {
                if shell.closing_agent.as_ref() != Some(&id) {
                    return;
                }
                shell.closing_agent = None;
                cx.notify();
                if !shell
                    .snapshot
                    .sessions
                    .get(index)
                    .is_some_and(|s| s.id == id && s.visible())
                {
                    return;
                }
                let message = if closed {
                    shell.session_tabs.remove(&id);
                    if shell.session == Some(index) {
                        shell.navigate_session(None, cx);
                    }
                    shell.tr(
                        "Agent 已关闭。会话已保留，可在终端继续。",
                        "Agent closed. You can continue the saved conversation in the terminal.",
                    )
                } else {
                    shell.tr(
                        "无法关闭 Agent。请确认会话空闲且没有待处理的请求。",
                        "Could not close the agent. Check for active work or pending requests.",
                    )
                };
                shell.show_workbench_notice(message, Duration::from_secs(5), cx);
            });
        })
        .detach();
    }

    pub(super) fn open_saved_conversations(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .snapshot
            .projects
            .get(index)
            .filter(|p| !p.removed)
            .map(|p| p.id.clone())
        else {
            return;
        };
        let Some(node) = self.node.as_ref().filter(|n| n.is_local()) else {
            return;
        };
        let work = node.saved_conversations(project.clone());
        let abort = AbortRead(work.abort_handle());
        let scope = cx.focus_handle();
        scope.focus(window);
        let task = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                let error = shell.tr(
                    "无法读取此项目的 rpi 历史会话。",
                    "Cannot read saved rpi conversations for this project.",
                );
                let Some(panel) = shell.saved_conversations.as_mut() else {
                    return;
                };
                panel.read = None;
                match result {
                    Ok(Ok(rows)) => panel.rows = rows,
                    _ => panel.error = Some(error),
                }
                cx.notify();
            });
        });
        self.saved_conversations = Some(Panel {
            project,
            scope,
            rows: vec![],
            page: 0,
            read: Some((task, abort)),
            opening: false,
            error: None,
        });
        cx.notify();
    }

    fn dismiss_saved_conversations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saved_conversations.take().is_some() {
            self.focus_composer(window);
            cx.notify();
        }
    }

    fn choose_saved_conversation(
        &mut self,
        index: usize,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.saved_conversations.as_mut().filter(|p| !p.opening) else {
            return;
        };
        let Some(row) = panel.rows.get(index) else {
            return;
        };
        let project = panel.project.clone();
        let id = row.id.clone();
        let title = if row.title.is_empty() {
            id.clone()
        } else {
            row.title.clone()
        };
        let Some(node) = self.node.as_ref().filter(|n| n.is_local()) else {
            return;
        };
        if preview {
            self.dismiss_saved_conversations(window, cx);
            self.preview_saved_text(project, id, title, window, cx);
            return;
        }
        let work = node.continue_saved_conversation(project.clone(), id.clone());
        panel.opening = true;
        panel.error = None;
        let scope = panel.scope.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await.ok().and_then(Result::ok);
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |shell, cx| {
                    let error = shell.tr(
                        "无法继续会话。如果终端正在使用它，请先退出终端会话，或选择只读预览。",
                        "Cannot continue. If the terminal is using this conversation, close it there or choose read-only preview.",
                    );
                    let Some(panel) = shell.saved_conversations.as_mut().filter(|p| p.scope == scope) else { return };
                    panel.opening = false;
                    cx.notify();
                    let Some(mut item) = result.filter(|s| s.id == id && s.project_id == project && s.visible()) else {
                        panel.error = Some(error);
                        return;
                    };
                    let Some((project_index, _)) = shell.snapshot.registered_projects().find(|(_, p)| p.id == project) else {
                        panel.error = Some(error);
                        return;
                    };
                    if item.title.is_empty() {
                        item.title = title;
                    }
                    let sessions = &mut shell.snapshot.sessions;
                    let dest = if let Some(i) = sessions.iter().position(|s| s.id == id) {
                        if sessions[i].project_id != project || !sessions[i].visible() {
                            panel.error = Some(error);
                            return;
                        }
                        i
                    } else {
                        sessions.push(item);
                        sessions.len() - 1
                    };
                    shell.session_catalog_revision += 1;
                    shell.dismiss_saved_conversations(window, cx);
                    shell.reveal_project_navigation(project_index);
                    shell.select_session(dest, cx);
                });
            });
        }).detach();
    }

    pub(super) fn saved_conversations_dialog(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let panel = self.saved_conversations.as_ref()?;
        let project = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == panel.project)?;
        let palette = self.palette;
        let status = if panel.read.is_some() {
            Some(self.tr("正在查找历史会话…", "Looking for conversations…"))
        } else if panel.opening {
            Some(self.tr("正在打开会话…", "Opening conversation…"))
        } else if panel.error.is_some() {
            panel.error
        } else if panel.rows.is_empty() {
            Some(self.tr(
                "此项目暂无已保存的 rpi 会话。",
                "No saved rpi conversations in this project.",
            ))
        } else {
            None
        };
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                self.text(
                    format!(
                        "{} · {}",
                        self.tr("rpi 历史会话", "Saved rpi Conversations"),
                        project.name
                    ),
                    16.,
                    palette.text,
                )
                .flex_1()
                .truncate(),
            )
            .child(
                self.icon_button("close-saved-conversations", "x", 26.)
                    .tab_index(0)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.dismiss_saved_conversations(window, cx)
                    })),
            );
        let list = div()
            .id(("saved-rows", panel.page))
            .min_h_0()
            .overflow_y_scroll()
            .children(
                panel
                    .rows
                    .iter()
                    .enumerate()
                    .skip(panel.page * PAGE)
                    .take(PAGE)
                    .map(|(i, row)| {
                        let time = chrono::DateTime::from_timestamp_millis(row.modified)
                            .map(|t| {
                                t.with_timezone(&chrono::Local)
                                    .format("%Y-%m-%d %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default();
                        let title = if row.title.is_empty() {
                            &row.id
                        } else {
                            &row.title
                        };
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .py_2()
                            .border_t_1()
                            .border_color(palette.line)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.text(title.clone(), 14., palette.text).truncate())
                                    .child(
                                        self.text(
                                            format!("{time} · {}", row.id),
                                            12.,
                                            palette.muted,
                                        )
                                        .truncate(),
                                    ),
                            )
                            .children(
                                [
                                    (true, "saved-preview", self.tr("只读预览", "Preview")),
                                    (false, "saved-open", self.tr("继续对话", "Continue")),
                                ]
                                .map(|(preview, id, label)| {
                                    self.button((id, i), label)
                                        .debug_selector(move || format!("{id}-{i}"))
                                        .flex_none()
                                        .when(panel.opening, |b| b.opacity(0.45))
                                        .when(!panel.opening, |b| {
                                            b.tab_index(0).on_click(cx.listener(
                                                move |shell, _, window, cx| {
                                                    shell.choose_saved_conversation(
                                                        i, preview, window, cx,
                                                    )
                                                },
                                            ))
                                        })
                                }),
                            )
                    }),
            );
        let content = div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .max_w(px(680.))
            .max_h_full()
            .p_4()
            .rounded_xl()
            .bg(palette.bg)
            .shadow_lg()
            .child(header)
            .children(status.map(|s| {
                self.text(
                    s,
                    13.,
                    if panel.error.is_some() {
                        palette.danger
                    } else {
                        palette.muted
                    },
                )
            }))
            .child(list)
            .when(panel.rows.len() > PAGE, |body| {
                body.child(
                    div().flex().justify_between().items_center().children(
                        [
                            (-1, "saved-prev", self.tr("上一页", "Previous")),
                            (1, "saved-next", self.tr("下一页", "Next")),
                        ]
                        .into_iter()
                        .filter_map(|(delta, id, label)| {
                            let next = panel.page.checked_add_signed(delta)?;
                            (next * PAGE < panel.rows.len()).then(|| {
                                self.button(id, label)
                                    .debug_selector(move || id.into())
                                    .tab_index(0)
                                    .on_click(cx.listener(move |shell, _, window, cx| {
                                        if let Some(panel) = shell.saved_conversations.as_mut() {
                                            panel.scope.focus(window);
                                            panel.page = next;
                                            cx.notify();
                                        }
                                    }))
                            })
                        }),
                    ),
                )
            });
        Some(
            super::project_management::trap_dialog_focus(
                div().id("saved-conversations").track_focus(&panel.scope),
                &panel.scope,
            )
            .capture_key_down(
                cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        shell.dismiss_saved_conversations(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }),
            )
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(0x00000039))
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .child(content),
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn saved_picker_pages_and_returns_to_the_untouched_chat(cx: &mut gpui::TestAppContext) {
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
        crate::Workbench::root(view, window, cx)
    });
    cx.simulate_resize(gpui::size(px(920.), px(600.)));
    let view = cx.update(|window, cx| {
        let view = crate::Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        view.update(cx, |shell, cx| {
            shell
                .drafts
                .edit(shell.draft_key())
                .input
                .replace(None, "draft");
            let scope = cx.focus_handle();
            scope.focus(window);
            shell.saved_conversations = Some(Panel {
                project: shell.snapshot.projects[0].id.clone(),
                scope,
                rows: (0..=PAGE)
                    .map(|i| SavedConversation {
                        id: i.to_string(),
                        title: format!("Saved conversation {i}"),
                        modified: 0,
                    })
                    .collect(),
                page: 0,
                read: None,
                opening: false,
                error: None,
            });
            assert!(!shell.navigation_keyboard_enabled());
            cx.notify();
        });
        view
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("saved-preview-0").is_some());
    let next = cx.debug_bounds("saved-next").unwrap();
    cx.simulate_click(next.center(), Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("saved-open-40").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let shell = view.read(cx);
        assert!(shell.saved_conversations.is_none());
        assert_eq!(
            shell.drafts.get(&shell.draft_key()).unwrap().input.text,
            "draft"
        );
    });
}
