//! Compose the message editor, draft recovery notices and footer.

use super::{
    Shell, composer_commands, session_action, session_context, session_creation::CreationError,
    session_creation::SessionCreation,
};
use crate::icons::icon;
use crate::prompt::Draft;
use gpui::{Context, Div, Entity, Task, WeakEntity, Window, div, prelude::*, px};
use work_core::RunPhase;
use work_plugin_api::UiSlot;
use work_viewmodel::observability::metrics::{grouped, percent, tokens};
use work_viewmodel::session_controls::{SessionControls, UNSETTLED_REASON};

struct Toolbar {
    welcome: bool,
    can_check: bool,
    check_action: bool,
    has_content: bool,
    can_send: bool,
}

// A tick invalidates only this metric. Schedule the next tick from render so
// hidden windows and unmounted footers do not keep a clock running.
struct TurnClock {
    shell: WeakEntity<Shell>,
    tick: Option<(Option<usize>, Task<()>)>,
}

impl Render for TurnClock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.shell.upgrade() else {
            return div().into_any_element();
        };
        let shell = owner.read(cx);
        let running = shell.running_turn_duration();
        let (elapsed, detail) = shell.turn_duration_metric().unwrap_or_else(|| {
            (
                "—".into(),
                shell.tr("暂无本轮计时记录", "No timing for this turn"),
            )
        });
        let tooltip = format!("{detail} · {elapsed}");
        let metric = shell
            .composer_metric("footer-turn-time", "timer", elapsed, tooltip)
            .into_any_element();
        if let Some(running) = running.filter(|_| crate::background::can_animate(window)) {
            if self
                .tick
                .as_ref()
                .is_some_and(|(session, _)| *session == shell.session)
            {
                return metric;
            }
            let timer = cx
                .background_executor()
                .timer(if window.is_window_active() {
                    session_context::next_turn_tick(running)
                } else {
                    std::time::Duration::from_millis(1000 - u64::from(running.subsec_millis()))
                });
            self.tick = Some((
                shell.session,
                cx.spawn(async move |clock, cx| {
                    timer.await;
                    let _ = clock.update(cx, |clock, cx| {
                        clock.tick = None;
                        cx.notify();
                    });
                }),
            ));
        } else {
            self.tick = None;
        }
        metric
    }
}

pub(super) struct State {
    turn_clock: Entity<TurnClock>,
    pub(super) config: super::composer_config::Panel,
    pub(super) commands: super::composer_commands::Menu,
    pub(super) slash_catalog: super::composer_commands::SessionCatalog,
    pub(super) btw: super::btw::Panel,
    pub(super) goal: super::goal::Panel,
    pub(super) file_references: super::file_reference::Panel,
    pub(super) welcome_project_picker: bool,
    pub(super) inputs: super::editor::Inputs,
}

impl State {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        let shell = cx.weak_entity();
        Self {
            turn_clock: cx.new(|_| TurnClock { shell, tick: None }),
            config: Default::default(),
            commands: Default::default(),
            slash_catalog: Default::default(),
            btw: Default::default(),
            goal: super::goal::Panel::new(cx),
            file_references: Default::default(),
            welcome_project_picker: false,
            inputs: super::editor::Inputs::new(cx),
        }
    }

    pub(super) fn reset_session(&mut self) {
        self.slash_catalog = Default::default();
        self.btw = Default::default();
        self.goal.reset();
        self.config.reset_session();
    }
}

impl Shell {
    fn composer_footer(
        &self,
        width: f32,
        status: Option<(&str, &str)>,
        draft_save_failed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let save_error = self.tr("无法保存本机草稿。", "Could not save the local draft.");
        let status = status.or_else(|| draft_save_failed.then_some((save_error, save_error)));
        div()
            .flex()
            .flex_none()
            .w_full()
            .min_h(px(24.0))
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .px(px(4.0))
            .map(|row| self.footer_usage(row, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .children(self.plugin_group(
                        "plugin-composer-footer",
                        UiSlot::ComposerFooterItems,
                        cx,
                    )),
            )
            .when_some(status, |row, (label, detail)| {
                let tooltip = if draft_save_failed && detail != save_error {
                    format!("{detail}\n{save_error}")
                } else {
                    detail.to_owned()
                };
                row.child(
                    self.navigation_tooltip(
                        div()
                            .id("composer-operation-status")
                            .max_w(px((width * 0.50).max(0.0)))
                            .min_w_0()
                            .child(
                                self.text(label.to_owned(), 11.0, palette.muted)
                                    .line_clamp(1)
                                    .truncate(),
                            ),
                        tooltip,
                    ),
                )
            })
    }

    fn footer_usage(&self, row: Div, cx: &Context<Self>) -> Div {
        let (context, metrics, source) = self.composer_usage();
        let scope = match source {
            session_context::UsageSource::Runtime
            | session_context::UsageSource::SessionMessages => self.tr("会话累计", "Session total"),
            session_context::UsageSource::LoadedMessages => self.tr(
                "已加载消息的部分统计",
                "Partial totals from loaded messages",
            ),
            session_context::UsageSource::LastRequest => {
                self.tr("最近一次有用量的请求", "Last request reporting usage")
            }
        };
        let input = self.tr("输入", "Input");
        let output = self.tr("输出", "Output");
        let hit = self.tr("缓存命中", "Cache hit");
        row.when(self.session.is_some(), |row| {
            row.children(
                [
                    ("footer-input", "arrow-up", input, metrics.input),
                    ("footer-output", "arrow-down", output, metrics.output),
                ]
                .into_iter()
                .map(|(id, glyph, label, value)| {
                    self.composer_metric(
                        id,
                        glyph,
                        tokens(value),
                        format!("{scope} · {label} {} Token", grouped(value)),
                    )
                }),
            )
            .child({
                let value = percent(metrics.cache_percent);
                let tooltip = format!(
                    "{scope} · {hit} {value}\n{} / {}",
                    self.tr("缓存读取", "Cache reads"),
                    self.tr("含缓存的总输入", "Total input including cache")
                );
                self.composer_metric("footer-cache-hit", "cache-read", value, tooltip)
            })
        })
        .map(|row| self.footer_context(row, context, cx))
        .when(self.session.is_some(), |row| {
            row.child(self.composer.turn_clock.clone())
        })
    }

    fn footer_context(
        &self,
        row: Div,
        context: work_viewmodel::observability::metrics::Context,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        row.when(
            self.session.is_some() && self.preferences.show_context,
            |row| {
                let usage = context
                    .percent
                    .map_or_else(|| "—".into(), |value| format!("{value:.1}%"));
                let estimate = if context.estimated && context.tokens.is_some() {
                    "≈"
                } else {
                    ""
                };
                let sizes = format!(
                    "{estimate}{} / {} ({usage})",
                    tokens(context.tokens),
                    tokens(context.window)
                );
                let tooltip = format!(
                    "{} {} / {} Token ({usage})",
                    self.current_context_label(&context),
                    grouped(context.tokens),
                    grouped(context.window)
                );
                row.child(
                    self.navigation_tooltip(
                        self.button("open-session-context", "")
                            .h(px(24.0))
                            .flex_none()
                            .px(px(4.0))
                            .tab_index(0)
                            .focus(|button| button.bg(palette.hover))
                            .gap_1()
                            .child(icon("gauge", 13.0, palette.muted))
                            .child(self.text(sizes, 11.0, palette.muted))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.open_session_context(window, cx)
                            })),
                        tooltip,
                    ),
                )
            },
        )
        .when(
            !self.preferences.show_context
                && self.session.is_some()
                && self.has_compaction_details(),
            |row| {
                row.child(
                    self.navigation_tooltip(
                        self.button("open-compact-session-context", "")
                            .h(px(24.0))
                            .flex_none()
                            .px(px(4.0))
                            .tab_index(0)
                            .tab_stop(
                                self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
                            )
                            .focus(|button| button.bg(palette.hover))
                            .child(icon("gauge", 13.0, palette.muted))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.open_session_context(window, cx)
                            })),
                        self.tr("查看会话上下文", "View Session Context"),
                    ),
                )
            },
        )
    }

    fn composer_metric(
        &self,
        id: &'static str,
        glyph: &'static str,
        value: String,
        tooltip: String,
    ) -> gpui::Stateful<Div> {
        self.navigation_tooltip(
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .h(px(24.0))
                .gap_1()
                .child(icon(glyph, 13.0, self.palette.muted))
                .child(self.text(value, 11.0, self.palette.muted)),
            tooltip,
        )
    }

    fn restored_draft_notice(&self, missing: bool, cx: &mut Context<Self>) -> Div {
        let (message, action) = if missing {
            (
                self.tr("草稿附件缓存缺失或损坏。请先移除失效记录，再按需重新添加附件。", "Draft attachments are unavailable. Remove their records, then reattach the files if needed."),
                self.tr("移除失效附件", "Remove unavailable attachments"),
            )
        } else {
            (
                self.tr("上次发送结果未确认。请先检查会话和后续消息。", "The previous send is unconfirmed. Check the conversation for new messages first."),
                self.tr("允许再次发送", "Allow Resending"),
            )
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px(px(4.0))
            .child(self.text(message, 12.0, self.palette.muted))
            .child(
                self.navigation_control(
                    self.button("confirm-restored-draft", action),
                    self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    let key = shell.draft_key();
                    if let Some(draft) = shell.drafts.get_mut(&key) {
                        if missing {
                            draft.missing_attachments = false;
                        } else {
                            draft.confirm_restored_delivery = false;
                        }
                        shell.focus_composer(window);
                        cx.notify();
                    }
                })),
            )
    }

    fn localize_session_reason<'a>(&self, reason: &'a str) -> &'a str {
        let (chinese, english) = match reason {
            "会话尚未同步，请重新核对" => (
                "会话尚未同步，请重新核对",
                "The conversation has not synced yet. Check again.",
            ),
            "会话连接恢复中，当前操作已锁定" => (
                "会话连接恢复中，当前操作已锁定",
                "Reconnecting to the conversation…",
            ),
            "未取得当前会话能力，请重新核对" => (
                "未取得当前会话能力，请重新核对",
                "Could not read the conversation’s capabilities. Check again.",
            ),
            "上次请求结果未知，不能自动重试" => (
                "上次请求结果未知，不能自动重试",
                "The previous request could not be confirmed. Automatic retry is unavailable.",
            ),
            "正在提交并核对会话配置" => (
                "正在提交并核对会话配置",
                "Submitting and verifying conversation settings…",
            ),
            "正在等待节点受理" => (
                "正在等待节点受理",
                "Waiting for the node to accept the request…",
            ),
            "请先回答当前会话的待处理请求" => (
                "请先回答当前会话的待处理请求",
                "Answer the pending requests in this conversation first.",
            ),
            "当前会话未声明发送能力" => (
                "当前会话未声明发送能力",
                "Sending messages is unavailable for this conversation.",
            ),
            _ => return reason,
        };
        self.tr(chinese, english)
    }

    fn can_send_draft(&self, draft: Option<&Draft>, controls: &SessionControls) -> bool {
        let btw_draft =
            draft.is_some_and(|draft| composer_commands::btw_args(&draft.input.text).is_some());
        let skills_list = draft.is_some_and(|draft| {
            draft.input.is_committed() && composer_commands::is_skills_list(&draft.input.text)
        });
        let pending_text_question = self.pending_text_question().is_some();
        if pending_text_question {
            controls.reply && self.action_available()
        } else if skills_list {
            self.session.is_some() || self.can_create_session()
        } else if btw_draft {
            !self.btw_command_pending() && draft.is_some_and(|draft| draft.input.is_committed())
        } else {
            self.welcome_can_send()
                || self.draft_action(controls)
                    != work_viewmodel::session_controls::DraftAction::Blocked
        }
    }

    fn composer_status<'a>(
        &'a self,
        draft: Option<&'a Draft>,
        controls: &'a SessionControls,
        action: Option<&'a session_action::Request>,
        checking: bool,
        welcome: bool,
        delivery_banner: bool,
    ) -> Option<(&'a str, &'a str)> {
        let notice = action
            .map(session_action::Request::status)
            .or_else(|| {
                draft
                    .filter(|_| !delivery_banner)
                    .and_then(|draft| draft.notice.as_deref())
            })
            .or_else(|| {
                draft.filter(|draft| draft.message_over_limit()).map(|_| {
                    self.tr(
                        "消息、项目文件引用和反馈合计超过长度上限",
                        "The message, file references, and feedback exceed the length limit",
                    )
                })
            })
            .or_else(|| {
                self.drafts
                    .loading_attachments(self.draft_key())
                    .then_some(self.tr("正在读取附件…", "Loading attachments…"))
            })
            .or_else(|| draft.and_then(|draft| draft.attachment_notice.as_deref()))
            .or_else(|| match welcome {
                true if self.creation.in_flight() => Some(self.tr(
                    "正在创建并核对新会话…",
                    "Creating and verifying the new conversation…",
                )),
                true => self
                    .creation
                    .error()
                    .filter(|e| !matches!(e, CreationError::Agent { .. }))
                    .map(CreationError::message),
                false => self.config_notice(),
            });
        let status = if checking {
            Some(self.tr("正在核对发送回执…", "Verifying delivery…"))
        } else {
            notice.or_else(|| {
                if self.startup.is_some() {
                    None
                } else if self.node.is_none() {
                    Some(self.tr(
                        "示例 · 草稿保存在当前窗口",
                        "Demo · Drafts stay in this window",
                    ))
                } else if self.session.is_none()
                    || self.local_node_unavailable()
                    || controls.online
                        && self
                            .runtime
                            .frame
                            .as_ref()
                            .is_some_and(|frame| !frame.dialogs.is_empty())
                {
                    None
                } else {
                    let queue_status_visible = controls.online
                        && self
                            .session
                            .is_some_and(|index| self.queue.operation_pending(index));
                    (!queue_status_visible
                        && !controls.reason.is_empty()
                        && controls.reason != UNSETTLED_REASON)
                        .then(|| self.localize_session_reason(&controls.reason))
                }
            })
        };
        let stopping = action.is_some_and(session_action::Request::stopping)
            || (status.is_none()
                && self
                    .runtime
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.projection.phase == RunPhase::Cancelling));
        if stopping {
            let label = self.tr("正在停止…", "Stopping…");
            Some((label, status.unwrap_or(label)))
        } else {
            status.map(|detail| (detail.lines().next().unwrap_or(detail), detail))
        }
    }

    pub(super) fn composer(
        &self,
        inset: f32,
        reading_width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let key = self.draft_key();
        let draft = self.drafts.get(&key);
        let controls = self.session_controls();
        let welcome = self.node.is_some() && self.project.is_some() && self.session.is_none();
        let draft_save_failed = self.drafts.save_failed(key);
        let has_content = draft.is_some_and(Draft::has_content);
        let checking = self
            .session
            .is_some_and(|index| self.delivery.checking(index));
        let delivery_banner = self.delivery_banner_visible();
        let can_check = !delivery_banner
            && controls.online
            && !checking
            && draft.and_then(Draft::receipt).is_some();
        let action = self
            .session
            .and_then(|index| self.runtime.actions.get(&index));
        let toolbar = Toolbar {
            welcome,
            can_check,
            has_content,
            can_send: self.can_send_draft(draft, &controls),
            check_action: action.is_some_and(session_action::Request::can_check) && controls.online,
        };
        let status =
            self.composer_status(draft, &controls, action, checking, welcome, delivery_banner);
        div()
            .flex_none()
            .bg(palette.bg)
            .px(px(inset))
            .pt(px(4.0))
            .pb(px(14.0))
            .child(
                div()
                    .id(key.composer_id())
                    .flex()
                    .flex_col()
                    // Give percentage-width children the final width during layout.
                    .w(px(reading_width))
                    .mx_auto()
                    .children(self.fork_status(cx))
                    .children(self.btw_panel(cx))
                    .child(self.approvals(&controls, cx))
                    .children(self.composer_wait_indicator(cx))
                    .children(self.composer_activity(&controls, reading_width, cx))
                    .children(self.file_reference_menu(cx))
                    .children(self.composer_command_menu(cx))
                    .children(self.composer_error_banner(cx))
                    .child(self.composer_editor(draft, &controls, toolbar, cx))
                    .child(self.composer_footer(reading_width, status, draft_save_failed, cx)),
            )
    }

    fn composer_editor(
        &self,
        draft: Option<&Draft>,
        controls: &SessionControls,
        toolbar: Toolbar,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let input_visible = self.comment.is_none()
            && !self.project_form.open
            && self.project_form.removal.is_none()
            && self.question.is_none()
            && !self.session_management.open()
            && self.startup.is_none();
        div()
            .id("composer")
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .bg(palette.bg)
            .rounded(px(22.0))
            .border_1()
            .border_color(palette.strong_line)
            .when(self.supports_attachments(), |composer| {
                composer.drag_over::<gpui::ExternalPaths>(move |style, _, _, _| {
                    style.border_color(palette.info)
                })
            })
            .on_drop(cx.listener(Self::drop_attachments))
            .px(px(10.0))
            .pt(px(12.0))
            .pb(px(9.0))
            .when_some(draft, |composer, draft| {
                composer
                    .child(self.attachment_chips(&draft.attachments, cx))
                    .children(self.file_reference_chips(&draft.references, cx))
                    .child(self.feedback_chips(&draft.feedback, cx))
            })
            .when(input_visible, |composer| {
                composer.child(self.input_element(cx))
            })
            .when(!input_visible, |composer| composer.child(div().h(px(47.0))))
            .when(
                draft.is_some_and(|draft| {
                    draft.confirm_restored_delivery || draft.missing_attachments
                }),
                |composer| {
                    composer.child(self.restored_draft_notice(
                        draft.is_some_and(|draft| draft.missing_attachments),
                        cx,
                    ))
                },
            )
            .when(
                toolbar.welcome
                    && matches!(self.creation.error(), Some(CreationError::HostUnavailable)),
                |composer| {
                    composer.child(
                        div().flex().child(
                            self.button(
                                "open-provider-after-create-failure",
                                self.tr("打开供应商配置", "Open Provider Configuration"),
                            )
                            .on_click(cx.listener(
                                |shell, _, window, cx| {
                                    shell.open_provider_settings(window, cx);
                                },
                            )),
                        ),
                    )
                },
            )
            .when(toolbar.welcome, |composer| {
                let Some(CreationError::Agent {
                    backend,
                    message,
                    login,
                }) = self.creation.error()
                else {
                    return composer;
                };
                let label = if *login {
                    self.tr("登录或配置模型", "Sign in or configure models")
                } else {
                    self.tr("配置 Agent", "Configure Agent")
                };
                let backend = backend.clone();
                composer.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .child(self.text(message.clone(), 12., self.palette.danger))
                        .child(
                            self.button("configure-failed-agent", label)
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.open_backend_settings(&backend, window, cx)
                                })),
                        ),
                )
            })
            .child(self.composer_toolbar(controls, toolbar, cx))
            .children(
                self.local_node_recovery_status(
                    self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
                    cx,
                )
                .map(|row| row.px(px(4.0))),
            )
    }

    fn composer_toolbar(
        &self,
        controls: &SessionControls,
        toolbar: Toolbar,
        cx: &mut Context<Self>,
    ) -> Div {
        let Toolbar {
            welcome,
            can_check,
            check_action,
            has_content,
            can_send,
        } = toolbar;
        div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .min_h(px(28.0))
            .pl(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(2.0))
                    .child(self.composer_add_button(cx))
                    .child(self.config_toolbar(controls, cx))
                    .children(self.plugin_group(
                        "plugin-composer-controls",
                        UiSlot::ComposerControls,
                        cx,
                    ))
                    .children(self.plugin_group(
                        "plugin-composer-actions",
                        UiSlot::ComposerActions,
                        cx,
                    )),
            )
            .when(
                welcome && self.creation.readback_project().is_some() && self.can_create_session(),
                |toolbar| {
                    toolbar.child(
                        self.button(
                            "welcome-check-session",
                            self.tr("核对新会话", "Verify New Conversation"),
                        )
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.create_session(SessionCreation::New, cx)
                        })),
                    )
                },
            )
            .when(can_check, |toolbar| {
                toolbar.child(
                    self.button("check-receipt", self.tr("核对回执", "Verify Delivery"))
                        .on_click(cx.listener(|this, _, _, cx| this.check_receipt(cx))),
                )
            })
            .when(check_action, |bar| {
                bar.child(
                    self.button("check-control", self.tr("核对操作回执", "Verify Action"))
                        .on_click(cx.listener(|this, _, _, cx| this.check_control(cx))),
                )
            })
            .child(
                div()
                    .ml_auto()
                    .child(self.run_button(has_content, can_send, controls, cx)),
            )
    }
}
