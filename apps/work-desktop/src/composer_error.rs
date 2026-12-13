//! Recovery actions for the current conversation. A failed turn, a rejected
//! request and an unconfirmed delivery require different handling.
use gpui::{ClipboardItem, Context, Div, FontWeight, Window, div, prelude::*, px};
use work_core::{ConnectionState, RunPhase, SettlementOutcome, api::realtime::SessionConflict};
use work_viewmodel::config_requests::ConfigField;

use super::{DraftKey, Row, Shell, icon};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ErrorKind {
    Load,
    Reply,
    Rejected,
    Offline,
    Delivery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    Credentials,
    Model,
    Compact,
    Reconnect,
    Resources,
    Reload,
    Verify,
}

// A matching detail is part of the identity, so expanding or dismissing one
// error cannot reveal or suppress a different error in the same session.
#[derive(Clone, PartialEq, Eq)]
struct ErrorId {
    kind: ErrorKind,
    detail: String,
}

pub(super) struct ErrorView {
    id: ErrorId,
    dismissed: bool,
}

// A direct remote rejection includes the HTTP status. Local rejections and
// recovered receipts carry the same diagnostic without the HTTP wrapper.
fn session_conflict(kind: ErrorKind, detail: &str) -> Option<SessionConflict> {
    if !matches!(kind, ErrorKind::Rejected | ErrorKind::Load) {
        return None;
    }
    if let Some(message) = detail.strip_prefix("API returned HTTP 409 Conflict: ") {
        return Some(SessionConflict::from_message(message));
    }
    let reason = SessionConflict::from_message(detail);
    (detail == reason.message()).then_some(reason)
}

fn classify(kind: ErrorKind, detail: &str) -> Recovery {
    if let Some(reason) = session_conflict(kind, detail) {
        return match reason {
            SessionConflict::SkillFile
            | SessionConflict::SkillFormat
            | SessionConflict::SkillSize
            | SessionConflict::SkillName
            | SessionConflict::ResourcesPending => Recovery::Resources,
            SessionConflict::SavedModel | SessionConflict::SavedSelection => Recovery::Model,
            SessionConflict::SkillState
            | SessionConflict::Busy
            | SessionConflict::Changed
            | SessionConflict::Other => Recovery::Reload,
        };
    }
    match kind {
        ErrorKind::Delivery => return Recovery::Verify,
        ErrorKind::Offline => return Recovery::Reconnect,
        _ => {}
    }
    // Failures from different model hosts are plain text. Do not interpret an
    // arbitrary HTTP 401/404 or generic rate limit as a model configuration error.
    let text = detail.to_ascii_lowercase().replace(['_', '-'], " ");
    let has = |terms: &[&str]| terms.iter().any(|term| text.contains(term));
    if has(&[
        "invalid api key",
        "incorrect api key",
        "api key not valid",
        "api key invalid",
        "invalid x api key",
        "api key is missing",
        "api key not found",
        "api key is not valid",
        "api key is invalid",
        "api key expired",
        "missing api key",
        "no api key",
        "api key 无效",
        "api key无效",
        "api key 不正确",
        "无效的 api key",
        "未配置 api key",
        "密钥无效",
    ]) {
        Recovery::Credentials
    } else if has(&[
        "context length exceeded",
        "context limit exceeded",
        "exceeds the maximum context",
        "exceeds context window",
        "context window limit",
        "上下文长度超限",
        "上下文窗口已满",
        "maximum context length",
        "context window exceeded",
        "context overflow",
        "context too long",
        "prompt is too long",
        "prompt too long",
        "too many input tokens",
        "exceeds the context",
        "上下文超限",
        "上下文长度超过",
        "上下文过长",
        "超过上下文",
        "超出上下文",
    ]) {
        Recovery::Compact
    } else if has(&[
        "model not found",
        "unknown model",
        "unsupported model",
        "model unavailable",
        "model is not available",
        "model does not exist",
        "model is not supported",
        "模型暂不可用",
        "model is unavailable",
        "model not available",
        "no model selected",
        "no models available",
        "模型不可用",
        "模型不存在",
        "未找到模型",
        "找不到模型",
        "不支持的模型",
        "未配置模型",
    ]) || text.split_once("model ").is_some_and(|(_, rest)| {
        let suffix = rest.split_once(' ').map_or("", |(_, suffix)| suffix);
        suffix.starts_with("does not exist")
            || suffix.starts_with("is not available")
            || suffix.starts_with("is not supported")
            || suffix.starts_with("not found")
    }) {
        Recovery::Model
    } else if has(&[
        "resource load failed",
        "resource loading failed",
        "session resources failed",
        "failed to load native resource",
        "resources could not be loaded",
        "加载资源失败",
        "failed to load resource",
        "failed to load session resource",
        "failed to load package",
        "failed to load extension",
        "failed to load skill",
        "resource not found",
        "package not found",
        "extension not found",
        "skill not found",
        "资源加载失败",
        "无法加载资源",
        "加载会话资源失败",
        "主包加载失败",
        "扩展加载失败",
        "技能加载失败",
    ]) {
        Recovery::Resources
    } else if has(&[
        "node offline",
        "node is offline",
        "node disconnected",
        "node connection lost",
        "节点离线",
        "节点已离线",
        "节点连接断开",
        "节点连接已断开",
        "操作未发送到节点",
    ]) || (kind == ErrorKind::Load
        && has(&[
            "connection refused",
            "connection reset",
            "http request failed",
            "websocket transport handshake failed",
            "api returned http 401",
            "remembered session is invalid",
        ]))
    {
        Recovery::Reconnect
    } else {
        Recovery::Reload
    }
}

impl Shell {
    fn conversation_error(&self) -> Option<(ErrorKind, &str)> {
        let index = self.session?;
        if self.transcript.user_history.browsing() {
            return None;
        }
        if let Some(detail) = self.runtime.load_error.as_deref() {
            return Some((ErrorKind::Load, detail));
        }
        let frame = self.runtime.frame.as_ref()?;
        if self.transcript.session != self.session {
            return None;
        }
        if frame.projection.connection == ConnectionState::Offline && !self.local_node_unavailable()
        {
            return Some((ErrorKind::Offline, ""));
        }
        if let Some(draft) = self.drafts.get(&DraftKey::Session(index)) {
            if draft.pending().uncertain {
                return Some((
                    ErrorKind::Delivery,
                    draft.notice.as_deref().unwrap_or_default(),
                ));
            }
            if let Some(reason) = draft.rejection.as_deref() {
                return Some((ErrorKind::Rejected, reason));
            }
        }
        if frame.projection.phase != RunPhase::Settled(SettlementOutcome::Failed)
            || self.session_is_compacting()
        {
            return None;
        }
        let detail = self
            .transcript
            .rows
            .iter()
            .rev()
            .take_while(|row| !row.starts_turn())
            .find_map(|row| match row {
                Row::Failure { detail, .. } if !detail.trim().is_empty() => Some(detail.as_str()),
                _ => None,
            })
            .or(frame.projection.settlement_error.as_deref())
            .unwrap_or_default();
        Some((ErrorKind::Reply, detail))
    }

    fn error_view(&self, kind: ErrorKind, detail: &str) -> Option<&ErrorView> {
        self.runtime
            .error_view
            .as_ref()
            .filter(|view| view.id.kind == kind && view.id.detail == detail)
    }

    pub(super) fn clear_offline_error(&mut self) {
        if self.error_view(ErrorKind::Offline, "").is_some() {
            self.runtime.error_view = None;
        }
    }

    pub(super) fn load_error_dismissed(&self, detail: &str) -> bool {
        self.error_view(ErrorKind::Load, detail)
            .is_some_and(|view| view.dismissed)
    }

    pub(super) fn delivery_banner_visible(&self) -> bool {
        self.session
            .and_then(|index| self.drafts.get(&DraftKey::Session(index)))
            .is_some_and(|draft| draft.pending().uncertain)
            && self.conversation_error().is_some_and(|(kind, detail)| {
                kind == ErrorKind::Delivery
                    && !self
                        .error_view(kind, detail)
                        .is_some_and(|view| view.dismissed)
            })
    }

    fn recovery(&self, kind: ErrorKind, detail: &str) -> Recovery {
        if kind == ErrorKind::Load
            && self.node.as_ref().is_some_and(|node| !node.is_local())
            && self.remote_health_revision() > 0
            && !self.remote_online()
        {
            return Recovery::Reconnect;
        }
        classify(kind, detail)
    }

    fn recover_conversation(
        &mut self,
        action: Recovery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.session else { return };
        match action {
            Recovery::Credentials => self.recover_provider_credentials(window, cx),
            Recovery::Model if self.can_choose_config(ConfigField::Model) => {
                self.composer.config.close_menu();
                self.toggle_config(window, cx);
            }
            Recovery::Model => self.open_provider_settings(window, cx),
            Recovery::Compact => self.compact_for_recovery(cx),
            Recovery::Resources => {
                let id = self.snapshot.sessions[index].id.clone();
                self.open_quick_session_resources(&id, window, cx);
            }
            Recovery::Reconnect
                if self.node.as_ref().is_some_and(|node| !node.is_local())
                    && self.collaboration_address().is_some() =>
            {
                self.open_node_reconnect(cx.entity(), window, cx)
            }
            Recovery::Verify => {
                // A history reload can help a human compare messages, but never
                // establishes an acknowledgement or authorizes a second send.
                if self
                    .drafts
                    .get(&DraftKey::Session(index))
                    .and_then(|d| d.receipt())
                    .is_some()
                {
                    self.check_receipt(cx);
                } else {
                    self.rebind_session(cx);
                }
            }
            Recovery::Reconnect | Recovery::Reload => {
                if let Some(draft) = self.drafts.get_mut(&DraftKey::Session(index)) {
                    draft.rejection = None;
                }
                self.rebind_session(cx);
            }
        }
    }

    fn conflict_labels(&self, reason: SessionConflict) -> (&'static str, &'static str) {
        match reason {
            SessionConflict::SkillState => (
                self.tr("暂时无法确认已加载的技能", "Could not check loaded skills"),
                self.tr("等会话就绪后重新读取，再用 /skills 查看可用技能。", "Reload once the session is ready, then check /skills."),
            ),
            SessionConflict::SkillFile => (
                self.tr("无法读取技能文件", "Could not read the skill file"),
                self.tr("请检查技能目录和 SKILL.md 是否可读，且未使用符号链接。", "Check that the skill directory and SKILL.md are readable and do not use symlinks."),
            ),
            SessionConflict::SkillFormat => (
                self.tr("技能文件格式有误", "Invalid skill file"),
                self.tr("请检查 SKILL.md 开头的 YAML 格式和分隔符。", "Check the YAML front matter and delimiters in SKILL.md."),
            ),
            SessionConflict::SkillName => (
                self.tr("技能名称不匹配", "Skill name mismatch"),
                self.tr("请核对 SKILL.md 中的 name 和命令中的技能名称。", "Check the name in SKILL.md against the requested skill."),
            ),
            SessionConflict::SkillSize => (
                self.tr("技能文件过大", "Skill file too large"),
                self.tr("请将 SKILL.md 精简到 64 KiB 以内。", "Reduce SKILL.md to 64 KiB or less."),
            ),
            SessionConflict::SavedModel => (
                self.tr("会话原有的模型不可用", "Saved model unavailable"),
                self.tr("请检查服务商配置，或为当前会话选择其他模型。", "Check the provider settings or choose another model for this conversation."),
            ),
            SessionConflict::SavedSelection => (
                self.tr("无法恢复会话配置", "Could not restore conversation settings"),
                self.tr("请重新选择当前会话的模型和思考等级。", "Select the model and thinking level again."),
            ),
            SessionConflict::ResourcesPending => (
                self.tr("资源变更尚未完成", "Resource changes are pending"),
                self.tr("请检查会话资源，确认变更已完成后再试。", "Check the conversation resources and wait for changes to finish."),
            ),
            SessionConflict::Busy => (
                self.tr("会话正在使用中", "Conversation in use"),
                self.tr("请等待当前操作结束，再重新读取会话。", "Wait for the current operation to finish, then reload the conversation."),
            ),
            SessionConflict::Changed => (
                self.tr("会话连接已切换", "Session host changed"),
                self.tr("请重新读取会话以获取最新消息。", "Reload the conversation to see the latest messages."),
            ),
            SessionConflict::Other => (
                self.tr("会话状态冲突", "Conversation state conflict"),
                self.tr("节点未提供具体原因。请重新读取会话，核对消息后再决定是否重发。", "The node gave no specific reason. Reload and check the history before resending."),
            ),
        }
    }

    fn recovery_labels(
        &self,
        kind: ErrorKind,
        action: Recovery,
    ) -> (&'static str, &'static str, &'static str) {
        match action {
            Recovery::Credentials => (
                self.tr("模型凭据无效或缺失", "Invalid or missing model credentials"),
                self.tr(
                    "请检查当前模型服务商的 API Key。",
                    "Check the API key for the current provider.",
                ),
                self.tr("修改凭据", "Edit Credentials"),
            ),
            Recovery::Model => (
                self.tr("当前模型不可用", "Model unavailable"),
                self.tr(
                    "请选择其他可用模型后重试。",
                    "Choose an available model and try again.",
                ),
                self.tr("切换模型", "Switch Model"),
            ),
            Recovery::Compact => (
                self.tr("会话上下文超限", "Context limit reached"),
                if self.can_compact_for_recovery() {
                    self.tr(
                        "压缩历史消息后再试，当前草稿会保留。",
                        "Compact the history and try again. Your draft will be kept.",
                    )
                } else {
                    self.tr("当前无法手动压缩，可切换到上下文更长的模型。", "Manual compaction is unavailable. Try a model with a larger context window.")
                },
                self.tr("压缩上下文", "Compact Context"),
            ),
            Recovery::Resources => (
                self.tr("会话资源加载失败", "Could not load conversation resources"),
                self.tr(
                    "请检查会话使用的主包、技能和扩展。",
                    "Check the package, skills and extensions for this conversation.",
                ),
                self.tr("检查资源配置", "Check Resources"),
            ),
            Recovery::Reconnect => (
                self.tr("与节点的连接中断", "Node connection lost"),
                self.tr(
                    "重新连接后再检查会话状态。",
                    "Reconnect to check the conversation status.",
                ),
                self.tr("重新连接", "Reconnect"),
            ),
            Recovery::Verify => (
                self.tr("发送结果未知", "Delivery unconfirmed"),
                if let Some(draft) = self
                    .drafts
                    .get(&self.draft_key())
                    .filter(|d| d.receipt().is_some())
                {
                    if draft.notice.as_deref() == Some(super::prompt_delivery::NO_DELIVERY_RECEIPT)
                    {
                        self.tr(
                            "节点暂未确认结果，草稿已保留。请稍后再核对。",
                            "No confirmed result yet. Your draft is kept. Check again later.",
                        )
                    } else {
                        self.tr(
                            "核对只查询发送回执，不会重复发送。",
                            "Verification checks the receipt without sending again.",
                        )
                    }
                } else {
                    self.tr("没有可查询的回执。请重新读取会话并对照记录，避免重复发送。", "No receipt is available. Reload and review the history before sending again.")
                },
                self.tr("核对发送结果", "Verify Delivery"),
            ),
            Recovery::Reload => (
                match kind {
                    ErrorKind::Load => self.tr("读取会话失败", "Could not load the conversation"),
                    ErrorKind::Rejected => self.tr("发送失败", "Send failed"),
                    _ => self.tr("回复生成失败", "Reply failed"),
                },
                "",
                self.tr("重新读取会话", "Reload Conversation"),
            ),
        }
    }

    pub(super) fn composer_error_banner(&self, cx: &Context<Self>) -> Option<Div> {
        let (kind, detail) = self.conversation_error()?;
        let expanded = match self.error_view(kind, detail) {
            Some(view) if view.dismissed => return None,
            Some(_) => true,
            None => false,
        };
        let problem = self.recovery(kind, detail);
        let (title, hint, label) = self.recovery_labels(kind, problem);
        let (title, hint) = session_conflict(kind, detail)
            .map_or((title, hint), |reason| self.conflict_labels(reason));
        let (action, label) = if problem == Recovery::Compact && !self.can_compact_for_recovery() {
            (Recovery::Model, self.tr("切换模型", "Switch Model"))
        } else {
            (problem, label)
        };
        let color = self.palette.danger;
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let session = self.session?;
        let revision = self.navigation_revision;
        let id = ErrorId {
            kind,
            detail: detail.to_owned(),
        };
        let current = move |shell: &Shell, id: &ErrorId| {
            shell.session == Some(session)
                && shell.navigation_revision == revision
                && shell.conversation_error().is_some_and(|(kind, detail)| {
                    kind == id.kind
                        && detail == id.detail
                        && shell.recovery(kind, detail) == problem
                })
        };
        let enabled = keyboard
            && match action {
                Recovery::Compact => self.can_compact_for_recovery(),
                Recovery::Verify => {
                    !self.delivery.checking(session) && self.session_controls().online
                }
                _ => self.node.is_some(),
            };
        let copy_text = if detail.trim().is_empty() {
            title
        } else {
            detail
        }
        .to_owned();
        let dismiss = id.clone();
        let recover = id.clone();
        let palette = self.palette;
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("circle-alert", 15., color).flex_none())
            .child(
                self.text(title, 13., palette.text)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                self.navigation_tooltip(
                    self.navigation_control(
                        self.icon_button("copy-conversation-error", "copy", 24.),
                        keyboard,
                    )
                    .h(px(24.))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()))
                    }),
                    self.tr("复制错误详情", "Copy Error Details"),
                ),
            )
            .child(
                self.navigation_tooltip(
                    self.navigation_control(
                        self.icon_button("dismiss-conversation-error", "x", 24.),
                        keyboard,
                    )
                    .h(px(24.))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if current(shell, &dismiss) {
                            shell.runtime.error_view = Some(ErrorView {
                                id: dismiss.clone(),
                                dismissed: true,
                            });
                            shell.focus_composer(window);
                            cx.notify();
                        }
                    })),
                    self.tr("关闭错误提示", "Dismiss Error"),
                ),
            );
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .ml(px(23.))
            .child(
                self.navigation_control(self.button("recover-conversation-error", label), enabled)
                    .h(px(25.))
                    .bg(palette.subtle)
                    .when(!enabled, |button| button.opacity(0.5).cursor_default())
                    .when(enabled, |button| {
                        button.on_click(cx.listener(move |shell, _, window, cx| {
                            if current(shell, &recover)
                                && shell.navigation_keyboard_enabled()
                                && shell.layout.overlay.is_none()
                            {
                                shell.recover_conversation(action, window, cx);
                            }
                        }))
                    }),
            )
            .when(!detail.trim().is_empty(), |row| {
                row.child(
                    self.navigation_control(
                        self.button(
                            "toggle-conversation-error",
                            if expanded {
                                self.tr("收起错误详情", "Hide Details")
                            } else {
                                self.tr("查看错误详情", "Show Details")
                            },
                        ),
                        keyboard,
                    )
                    .h(px(25.))
                    .gap_1()
                    .child(icon(
                        if expanded {
                            "chevron-up"
                        } else {
                            "chevron-down"
                        },
                        12.,
                        palette.muted,
                    ))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if current(shell, &id) {
                            shell.runtime.error_view = (!expanded).then(|| ErrorView {
                                id: id.clone(),
                                dismissed: false,
                            });
                            cx.notify();
                        }
                    })),
                )
            });
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .min_w_0()
                .gap_1()
                .mb_2()
                .px_3()
                .py_2()
                .rounded(px(10.))
                .border_1()
                .border_color(color.opacity(0.3))
                .bg(color.opacity(0.08))
                .child(header)
                .when(!hint.is_empty(), |row| {
                    row.child(self.text(hint, 12., palette.muted).ml(px(23.)))
                })
                .child(controls)
                .when(expanded, |row| {
                    row.child(
                        div()
                            .id("conversation-error-detail")
                            .ml(px(23.))
                            .min_w_0()
                            .max_h(px(90.))
                            .overflow_y_scroll()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(palette.muted)
                            .child(self.selectable_message(detail)),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicts_use_specific_actions_but_never_override_uncertain_delivery() {
        for (reason, recovery) in [
            (SessionConflict::SkillFile, Recovery::Resources),
            (SessionConflict::SkillFormat, Recovery::Resources),
            (SessionConflict::SkillName, Recovery::Resources),
            (SessionConflict::SkillSize, Recovery::Resources),
            (SessionConflict::SavedModel, Recovery::Model),
            (SessionConflict::SavedSelection, Recovery::Model),
            (SessionConflict::Busy, Recovery::Reload),
            (SessionConflict::SkillState, Recovery::Reload),
        ] {
            let message = reason.message();
            let remote = format!("API returned HTTP 409 Conflict: {message}");
            for detail in [message, remote.as_str()] {
                assert_eq!(session_conflict(ErrorKind::Rejected, detail), Some(reason));
                assert_eq!(classify(ErrorKind::Rejected, detail), recovery);
                assert_eq!(classify(ErrorKind::Delivery, detail), Recovery::Verify);
            }
        }
        let old = "API returned HTTP 409 Conflict: remote realtime operation failed";
        assert_eq!(
            session_conflict(ErrorKind::Rejected, old),
            Some(SessionConflict::Other)
        );
        assert_eq!(session_conflict(ErrorKind::Reply, old), None);
    }

    #[test]
    fn delivery_and_connection_state_take_precedence_over_error_text() {
        assert_eq!(
            classify(ErrorKind::Delivery, "model unavailable"),
            Recovery::Verify
        );
        assert_eq!(
            classify(ErrorKind::Offline, "invalid API key"),
            Recovery::Reconnect
        );
        assert_eq!(
            classify(ErrorKind::Load, "API returned HTTP 401: expired"),
            Recovery::Reconnect
        );
        assert_eq!(
            classify(ErrorKind::Load, "could not read transcript"),
            Recovery::Reload
        );
    }

    #[test]
    fn model_and_resource_errors_have_specific_actions() {
        for (detail, action) in [
            (
                r#"{"error":{"code":"invalid_api_key"}}"#,
                Recovery::Credentials,
            ),
            ("No API key found for provider", Recovery::Credentials),
            ("API Key 无效", Recovery::Credentials),
            (
                "The saved provider or model is unavailable. Choose a model to continue.",
                Recovery::Model,
            ),
            (
                "The model 'test' does not exist or you do not have access to it.",
                Recovery::Model,
            ),
            ("MODEL_NOT_FOUND", Recovery::Model),
            ("当前模型不可用", Recovery::Model),
            ("context_length_exceeded", Recovery::Compact),
            ("上下文长度超限", Recovery::Compact),
            ("Maximum context length is 8192 tokens", Recovery::Compact),
            ("Failed to load session resources", Recovery::Resources),
            ("会话资源加载失败", Recovery::Resources),
            ("操作未发送到节点。重新连接后可重试。", Recovery::Reconnect),
        ] {
            for kind in [ErrorKind::Reply, ErrorKind::Rejected] {
                assert_eq!(classify(kind, detail), action, "{detail}");
            }
        }
    }

    #[test]
    fn unrelated_http_and_file_errors_keep_the_reload_fallback() {
        for detail in [
            "",
            "HTTP 401",
            "HTTP 404",
            "rate_limit_exceeded",
            "model response: file does not exist",
            "model does not support images",
            "工具输入过长",
            "connection refused by upstream",
        ] {
            assert_eq!(
                classify(ErrorKind::Reply, detail),
                Recovery::Reload,
                "{detail}"
            );
        }
    }
}
