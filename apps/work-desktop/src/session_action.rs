//! Stop and approval requests for the currently observed native session.

use std::time::Duration;

use gpui::{Animation, AnimationExt, Context, IntoElement, Window, div, prelude::*, px};
use serde_json::Value;
use work_client::ClientError;
use work_core::api::{
    HostResponse, PendingDialog,
    realtime::{OperationOutcome, OperationRef, OperationStatus},
};
use work_core::{ConnectionState, RunPhase};
use work_viewmodel::session_controls::{PendingRequests, SessionControls};
use work_viewmodel::session_receipts::{command_admission, interpret_receipt};

use super::{
    Shell,
    question::{Question, option_value},
    rejected,
};
use crate::data::SessionFrame;

pub(super) fn rejection(error: &ClientError) -> Option<String> {
    // Realtime session writes return OperationOutcomeUnknown with a receipt
    // if the connection drops after dispatch. A bare socket error is earlier.
    match error {
        ClientError::WebSocket { .. } => Some("操作未发送到节点。重新连接后可重试。".into()),
        ClientError::RealtimeNotAdvertised => Some("节点未提供实时连接，操作未发送。".into()),
        _ => rejected(error).then(|| error.to_string()),
    }
}

#[derive(Clone)]
pub(crate) enum Action {
    Abort,
    // None cancels the pending dialog without supplying an answer.
    Reply {
        request_id: String,
        answer: Option<Answer>,
    },
}

#[derive(Clone)]
pub(crate) enum Answer {
    Selection(Vec<String>),
    Text(String),
}

impl Answer {
    pub(crate) fn payload(self) -> Value {
        match self {
            Self::Selection(values) => serde_json::json!({"kind": "selector", "values": values}),
            Self::Text(text) => {
                serde_json::json!({"kind": "input", "text": text, "value": text, "values": [text]})
            }
        }
    }
}

enum Stage {
    Sending,
    Accepted,
    Unknown(Option<OperationRef>),
    Rejected(String),
}

pub(super) struct Request {
    ticket: u64,
    action: Action,
    stage: Stage,
    checking: bool,
    settled: bool,
}

impl Request {
    pub(super) fn locked(&self) -> bool {
        !matches!(self.stage, Stage::Rejected(_))
    }

    pub(super) fn apply_pending(&self, pending: &mut PendingRequests) {
        pending.cancelling |= self.locked() && matches!(self.action, Action::Abort);
        pending.uncertain |= matches!(self.stage, Stage::Unknown(_));
    }

    pub(super) fn observed(&self, frame: &SessionFrame) -> bool {
        if frame.projection.connection != ConnectionState::Online {
            return false;
        }
        match &self.action {
            Action::Abort => {
                matches!(frame.projection.phase, RunPhase::Settled(_))
                    && matches!(
                        frame.event.as_str(),
                        "agent_settled" | "connection_online" | ""
                    )
            }
            Action::Reply { request_id, .. } => !frame
                .dialogs
                .iter()
                .any(|item| item.request_id == *request_id),
        }
    }

    pub(super) fn observe(&mut self, frame: &SessionFrame) -> bool {
        if !self.observed(frame) {
            return false;
        }
        if matches!(self.action, Action::Reply { .. }) {
            return true;
        }
        self.settled = true;
        match self.stage {
            Stage::Accepted => true,
            Stage::Unknown(None) => {
                self.stage = Stage::Rejected("运行已停止，队列返还结果未知。".into());
                false
            }
            _ => false,
        }
    }

    pub(super) fn status(&self) -> &str {
        if self.checking {
            return "正在核对操作回执…";
        }
        match (&self.action, &self.stage) {
            (_, Stage::Rejected(reason)) => reason,
            (_, Stage::Unknown(_)) => "操作结果未知，等待节点状态或回执",
            (Action::Abort, Stage::Sending) => "正在请求停止…",
            (Action::Abort, Stage::Accepted) => "节点已受理停止，等待运行结算…",
            (Action::Reply { answer: None, .. }, Stage::Sending) => "正在取消请求…",
            (Action::Reply { .. }, Stage::Sending) => "正在提交审批回复…",
            (Action::Reply { .. }, Stage::Accepted) => "节点已受理回复，等待审批关闭…",
        }
    }

    pub(super) fn can_check(&self) -> bool {
        !self.checking && matches!(self.stage, Stage::Unknown(Some(_)))
    }

    pub(super) fn stopping(&self) -> bool {
        !self.settled
            && matches!(self.action, Action::Abort)
            && matches!(self.stage, Stage::Sending | Stage::Accepted)
    }
}

pub(crate) fn dialog_admission(reply: &Value) -> Option<Result<(), String>> {
    reply
        .get("accepted")
        .or_else(|| reply.get("ok"))
        .and_then(Value::as_bool)
        .map(|accepted| {
            if accepted {
                Ok(())
            } else {
                Err("节点拒绝审批回复".into())
            }
        })
}

pub(crate) type ControlAdmission = Option<Result<Option<Value>, String>>;

pub(crate) fn abort_admission(reply: HostResponse<Value>) -> ControlAdmission {
    let data = reply.data.clone();
    command_admission(reply, Some("abort"), false).map(|result| {
        result.and_then(|()| {
            if data.as_ref().and_then(|data| data["aborted"].as_bool()) == Some(false) {
                Err("节点拒绝了停止操作。".into())
            } else {
                Ok(data)
            }
        })
    })
}

fn control_receipt(status: OperationStatus, abort: bool) -> ControlAdmission {
    match status {
        OperationStatus::KnownResult {
            outcome: OperationOutcome::Succeeded { value },
        } => {
            if abort {
                abort_admission(serde_json::from_value(value).ok()?)
            } else {
                dialog_admission(&value).map(|result| result.map(|()| None))
            }
        }
        _ => interpret_receipt(status, abort.then_some("abort"), !abort)
            .map(|result| result.map(|()| None)),
    }
}

fn options(dialog: &PendingDialog) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
    let ui = &dialog.ui;
    let single = !ui.allow_multiple
        && !ui.allow_freeform
        && ui.raw.get("questions").is_none()
        && matches!(ui.kind.as_deref(), None | Some("selector" | "confirm"));
    let explicit = ui.options.iter().filter_map(|option| {
        let value = option_value(option)?;
        Some((
            option.title.as_deref().unwrap_or(value),
            value,
            option.description.as_deref(),
        ))
    });
    // Like the native TUI, a plain confirm question can omit Yes/No.
    // Permission dialogs must always supply their own choices.
    let implicit_confirm = ui.kind.as_deref() == Some("confirm")
        && matches!(ui.purpose.as_deref(), None | Some("question"))
        && ui.raw.get("acpPermission").is_none()
        && ui.options.is_empty()
        && ui.raw.get("options").is_none_or(Value::is_array)
        && dialog_title(dialog).is_some();
    let defaults = [("Yes", "Yes", None), ("No", "No", None)];
    explicit
        .chain(defaults.into_iter().filter(move |_| implicit_confirm))
        .filter(move |_| single)
}

fn dialog_title(dialog: &PendingDialog) -> Option<&str> {
    let ui = &dialog.ui;
    ui.question
        .as_deref()
        .or_else(|| ui.raw.get("summary")?.as_str())
        .or(ui.message.as_deref())
        .filter(|s| !s.trim().is_empty())
}

fn permits_reply(dialog: &PendingDialog, answer: Option<&Answer>) -> bool {
    let Some(answer) = answer else {
        return Question::preview(dialog).is_none() && options(dialog).next().is_none();
    };
    Question::permits(dialog, answer)
        || match answer {
            Answer::Selection(values) if values.len() == 1 => {
                options(dialog).any(|(_, option, _)| option == values[0])
            }
            _ => false,
        }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StopPlacement {
    Composer,
    QueuePanel,
}

impl StopPlacement {
    pub(super) fn for_draft(busy: bool, has_content: bool) -> Option<Self> {
        busy.then_some(if has_content {
            Self::QueuePanel
        } else {
            Self::Composer
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunButtonAction {
    Send,
    Resume,
    Resuming,
    Stop,
}

impl RunButtonAction {
    fn for_draft(has_content: bool, busy: bool, can_resume: bool, resuming: bool) -> Self {
        if has_content {
            Self::Send
        } else if resuming {
            Self::Resuming
        } else if StopPlacement::for_draft(busy, has_content) == Some(StopPlacement::Composer) {
            Self::Stop
        } else if can_resume {
            Self::Resume
        } else {
            Self::Send
        }
    }
}

impl Shell {
    pub(super) fn action_available(&self) -> bool {
        self.session
            .and_then(|index| self.runtime.actions.get(&index))
            .is_none_or(|request| !request.locked())
    }

    pub(super) fn can_abort(&self, controls: &SessionControls) -> bool {
        controls.abort
            && self.action_available()
            && self.runtime.frame.as_ref().is_some_and(|frame| {
                !matches!(
                    frame.projection.phase,
                    RunPhase::Ready | RunPhase::Settled(_)
                )
            })
    }

    pub(super) fn stop_from_escape(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let conversation_focused = self.composer.inputs.focus.is_focused(window)
            || self.transcript.focus.contains_focused(window, cx);
        if !conversation_focused
            || !self.navigation_keyboard_enabled()
            || !self.can_abort(&self.session_controls())
        {
            return false;
        }
        self.start_control(self.session, Action::Abort, cx);
        true
    }

    pub(super) fn start_control(
        &mut self,
        expected_session: Option<usize>,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        if self.session != expected_session {
            return;
        }
        let (Some(node), Some(index), Some(frame)) =
            (&self.node, self.session, &self.runtime.frame)
        else {
            return;
        };
        let controls = self.session_controls();
        let permitted = match &action {
            Action::Abort => self.can_abort(&controls),
            Action::Reply { request_id, answer } => {
                controls.reply
                    && self.action_available()
                    && frame.dialogs.iter().any(|dialog| {
                        dialog.request_id == *request_id && permits_reply(dialog, answer.as_ref())
                    })
            }
        };
        if !permitted {
            return;
        }
        if matches!(action, Action::Abort) {
            self.queue.pause_deferred(index);
        }
        self.runtime.next_action = self.runtime.next_action.wrapping_add(1);
        let ticket = self.runtime.next_action;
        let task = node.control(frame.session_id.clone(), action.clone());
        self.runtime.actions.insert(
            index,
            Request {
                ticket,
                action,
                stage: Stage::Sending,
                checking: false,
                settled: false,
            },
        );
        cx.spawn(async move |this, cx| {
            let (stage, reclaimed) = match task.await {
                Ok(Ok(Some(Ok(data)))) => (Stage::Accepted, data),
                Ok(Ok(Some(Err(reason)))) => (Stage::Rejected(reason), None),
                Ok(Err(ClientError::OperationOutcomeUnknown { operation })) => {
                    (Stage::Unknown(Some(operation)), None)
                }
                Ok(Err(error)) => (
                    rejection(&error).map_or(Stage::Unknown(None), Stage::Rejected),
                    None,
                ),
                _ => (Stage::Unknown(None), None),
            };
            this.update(cx, |shell, cx| {
                if std::env::var_os("RPI_GPUI_TRACE").is_some() {
                    let status = match &stage {
                        Stage::Accepted => "accepted",
                        Stage::Rejected(_) => "rejected",
                        _ => "unknown",
                    };
                    eprintln!("session control acknowledgement: {status}");
                }
                shell.apply_control_result(index, ticket, stage, reclaimed, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn apply_control_result(
        &mut self,
        index: usize,
        ticket: u64,
        stage: Stage,
        reclaimed: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = self
            .runtime
            .actions
            .get_mut(&index)
            .filter(|request| request.ticket == ticket)
        else {
            return;
        };
        request.checking = false;
        if request.settled && matches!(stage, Stage::Accepted) {
            self.runtime.actions.remove(&index);
        } else {
            request.stage = if request.settled && matches!(stage, Stage::Unknown(None)) {
                Stage::Rejected("运行已停止，队列返还结果未知。".into())
            } else {
                stage
            };
        }
        if let Some(data) = reclaimed {
            let draft = self.drafts.edit(super::DraftKey::Session(index));
            if draft.restore_queued(&data) {
                draft.notice = Some("节点返还的后续消息已放回草稿。".into());
            } else if draft.attachment_notice.is_some() {
                draft.notice = None;
            }
        }
        cx.notify();
    }

    pub(super) fn check_control(&mut self, cx: &mut Context<Self>) {
        let (Some(node), Some(index)) = (&self.node, self.session) else {
            return;
        };
        if !self.session_controls().online {
            return;
        }
        let Some(request) = self
            .runtime
            .actions
            .get_mut(&index)
            .filter(|request| request.can_check())
        else {
            return;
        };
        let Stage::Unknown(Some(operation)) = &request.stage else {
            return;
        };
        let task = node.receipt(operation.clone());
        let abort = matches!(request.action, Action::Abort);
        let ticket = request.ticket;
        request.checking = true;
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|status| control_receipt(status, abort));
            this.update(cx, |shell, cx| match result {
                Some(Ok(reclaimed)) => {
                    shell.apply_control_result(index, ticket, Stage::Accepted, reclaimed, cx)
                }
                Some(Err(reason)) => {
                    shell.apply_control_result(index, ticket, Stage::Rejected(reason), None, cx)
                }
                None => {
                    if let Some(request) = shell
                        .runtime
                        .actions
                        .get_mut(&index)
                        .filter(|request| request.ticket == ticket)
                    {
                        request.checking = false;
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn run_button(
        &self,
        has_content: bool,
        can_send: bool,
        controls: &SessionControls,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let session = self.session;
        let resuming = controls.online
            && session.is_some_and(|index| self.queue.resuming(index))
            && self.runtime.frame.as_ref().is_some_and(|frame| {
                matches!(
                    frame.projection.phase,
                    RunPhase::Ready | RunPhase::Settled(_)
                )
            });
        let action = RunButtonAction::for_draft(
            has_content,
            controls.busy,
            self.can_resume_from_composer(controls),
            resuming,
        );
        let stop = action == RunButtonAction::Stop;
        let can_abort = stop && self.can_abort(controls);
        let enabled = match action {
            RunButtonAction::Send => can_send,
            RunButtonAction::Resume => true,
            RunButtonAction::Resuming => false,
            RunButtonAction::Stop => can_abort,
        };
        let stopping = stop
            && (self
                .runtime
                .frame
                .as_ref()
                .is_some_and(|frame| frame.projection.phase == RunPhase::Cancelling)
                || session
                    .and_then(|index| self.runtime.actions.get(&index))
                    .is_some_and(Request::stopping));
        let spinning = stopping || action == RunButtonAction::Resuming;
        let button = div()
            .id(if stop { "stop" } else { "send" })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.0))
            .rounded_full()
            .bg(if stop { palette.hover } else { palette.text })
            .when(spinning, |button| {
                let color = if stop { palette.muted } else { palette.bg };
                button.child(crate::icons::icon("spinner", 15.0, color).with_animation(
                    "run-button-spinner",
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |ring, progress| {
                        ring.with_transformation(gpui::Transformation::rotate(gpui::radians(
                            progress * std::f32::consts::TAU,
                        )))
                    },
                ))
            })
            .when(!spinning, |button| {
                let icon = match action {
                    RunButtonAction::Stop => "square",
                    RunButtonAction::Resume => "play",
                    _ => "arrow-up",
                };
                button.child(crate::icons::icon(
                    icon,
                    15.0,
                    if !stop {
                        palette.bg
                    } else if can_abort {
                        palette.text
                    } else {
                        palette.muted
                    },
                ))
            })
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .tab_index(0)
                    .focus(|button| button.border_1().border_color(palette.info))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if stop {
                            shell.start_control(session, Action::Abort, cx);
                        } else if shell.session == session {
                            shell.focus_composer(window);
                            if action == RunButtonAction::Resume {
                                shell.resume_from_composer(cx);
                            } else {
                                shell.send(window, cx);
                            }
                        }
                    }))
            });
        let label = match action {
            RunButtonAction::Stop if stopping => self.tr("正在停止…", "Stopping…"),
            RunButtonAction::Stop => self.tr("停止运行（Esc）", "Stop Run (Esc)"),
            RunButtonAction::Resume => self.tr("继续", "Resume"),
            RunButtonAction::Resuming => self.tr("正在恢复…", "Resuming…"),
            RunButtonAction::Send if self.pending_text_question().is_some() => {
                self.tr("回答问题", "Answer Question")
            }
            RunButtonAction::Send => self.tr("发送", "Send"),
        };
        self.navigation_tooltip(button, label)
    }

    pub(super) fn approvals(
        &self,
        controls: &SessionControls,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let reply = controls.reply && self.action_available();
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let session = self.session;
        div()
            .id("pending-approvals")
            .track_focus(&self.approvals_focus)
            .when(
                self.runtime
                    .frame
                    .as_ref()
                    .is_some_and(|frame| !frame.dialogs.is_empty()),
                |panel| panel.focus(|panel| panel.bg(palette.subtle)),
            )
            .max_h(px(158.0))
            .overflow_y_scroll()
            .w_full()
            .children(
                self.runtime
                    .frame
                    .iter()
                    .flat_map(|frame| &frame.dialogs)
                    .filter(|dialog| {
                        !self
                            .question
                            .as_ref()
                            .zip(session)
                            .is_some_and(|(question, session)| {
                                question.current(session, std::slice::from_ref(dialog))
                            })
                    })
                    .map(|dialog| {
                        if let Some(preview) = Question::preview(dialog) {
                            return self.pending_question_card(dialog, preview, reply, cx);
                        }
                        let ui = &dialog.ui;
                        let title = dialog_title(dialog)
                            .unwrap_or(self.tr("等待会话回复", "Waiting for a reply"));
                        let confirm =
                            ui.kind.as_deref() == Some("confirm") || ui.raw["id"] == "confirm";
                        let mut options = options(dialog).peekable();
                        div()
                            .id(gpui::SharedString::from(format!(
                                "approval-{}",
                                dialog.request_id
                            )))
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .rounded(px(12.0))
                            .border_1()
                            .border_color(palette.strong_line)
                            .p_3()
                            .mb_2()
                            .child(self.text(title.to_owned(), 14.0, palette.text))
                            .when_some(
                                ui.context.as_ref().or_else(|| {
                                    ui.message.as_ref().filter(|text| text.as_str() != title)
                                }),
                                |card, detail| {
                                    card.child(self.text(detail.clone(), 12.0, palette.muted))
                                },
                            )
                            .when(options.peek().is_none(), |card| {
                                let request_id = dialog.request_id.clone();
                                card.child(self.text(
                                    self.tr(
                                        "暂不支持此请求格式，可取消本次请求。",
                                        "Unsupported request format. You can cancel this request.",
                                    ),
                                    12.0,
                                    palette.muted,
                                ))
                                .child(
                                    self.dialog_button(
                                        "cancel-dialog",
                                        self.tr("取消请求", "Cancel Request"),
                                        reply,
                                        false,
                                    )
                                    .when(reply, |button| {
                                        button.tab_index(0).tab_stop(keyboard).on_click(
                                            cx.listener(move |shell, _, window, cx| {
                                                shell.start_control(
                                                    session,
                                                    Action::Reply {
                                                        request_id: request_id.clone(),
                                                        answer: None,
                                                    },
                                                    cx,
                                                );
                                                shell.focus_composer(window);
                                            }),
                                        )
                                    }),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(options.enumerate().map(
                                        |(index, (title, value, description))| {
                                            let action = Action::Reply {
                                                request_id: dialog.request_id.clone(),
                                                answer: Some(Answer::Selection(vec![value.into()])),
                                            };
                                            let title = match (confirm, title, value) {
                                                (true, "Yes", "Yes") => self.tr("是", "Yes"),
                                                (true, "No", "No") => self.tr("否", "No"),
                                                _ => title,
                                            };
                                            div()
                                                .id(("approval-option", index))
                                                .border_1()
                                                .border_color(gpui::transparent_black())
                                                .rounded(px(8.0))
                                                .bg(palette.hover)
                                                .px_2()
                                                .py_1()
                                                .child(self.text(
                                                    title.to_owned(),
                                                    12.0,
                                                    if reply {
                                                        palette.text
                                                    } else {
                                                        palette.muted
                                                    },
                                                ))
                                                .when_some(description, |button, detail| {
                                                    button.child(self.text(
                                                        detail.to_owned(),
                                                        11.0,
                                                        palette.muted,
                                                    ))
                                                })
                                                .when(reply, |button| {
                                                    button
                                                        .cursor_pointer()
                                                        .tab_index(0)
                                                        .tab_stop(keyboard)
                                                        .focus(|button| {
                                                            button.border_color(palette.info)
                                                        })
                                                        .on_click(cx.listener(
                                                            move |shell, _, window, cx| {
                                                                shell.start_control(
                                                                    session,
                                                                    action.clone(),
                                                                    cx,
                                                                );
                                                                shell.focus_composer(window);
                                                            },
                                                        ))
                                                })
                                        },
                                    )),
                            )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use work_core::{RunProjection, SettlementOutcome};

    #[tokio::test]
    async fn losing_the_connection_before_sending_leaves_the_prompt_retryable() {
        use tokio::io::{AsyncBufReadExt, BufReader};

        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            work_client::WorkClient::new(&format!("http://{}", server.local_addr().unwrap()))
                .unwrap();
        let disconnect = tokio::spawn(async move {
            let (socket, _) = server.accept().await.unwrap();
            let mut request = String::new();
            BufReader::new(socket)
                .read_line(&mut request)
                .await
                .unwrap();
            assert!(request.starts_with("GET /api/v1/auth "));
            // Drop the connection before the handshake, reservation or execute.
        });
        let error = client
            .prompt("session", "keep this message")
            .await
            .unwrap_err();
        disconnect.await.unwrap();
        assert!(matches!(error, ClientError::WebSocket { .. }));
        assert!(
            rejection(&error).is_some(),
            "pre-dispatch failure must release the draft"
        );
        let lost_ack = ClientError::OperationOutcomeUnknown {
            operation: OperationRef {
                owner_epoch: "owner".into(),
                operation_id: "sent".into(),
            },
        };
        assert!(rejection(&lost_ack).is_none());
    }

    #[test]
    fn drafting_text_or_attaching_a_file_keeps_a_separate_stop_control_during_a_run() {
        let mut draft = crate::prompt::Draft::default();
        assert_eq!(
            StopPlacement::for_draft(true, draft.has_content()),
            Some(StopPlacement::Composer)
        );
        draft.input.replace(None, "next question");
        assert_eq!(
            StopPlacement::for_draft(true, draft.has_content()),
            Some(StopPlacement::QueuePanel)
        );
        draft.input.clear_after_send();
        draft.add_attachments(vec![super::super::attachments::Attachment::inline(
            "notes.txt".into(),
            rpi_extcore::prompt::PromptBlock::Text {
                text: "notes".into(),
            },
        )]);
        assert_eq!(
            StopPlacement::for_draft(true, draft.has_content()),
            Some(StopPlacement::QueuePanel)
        );
        assert_eq!(StopPlacement::for_draft(false, draft.has_content()), None);
    }

    #[test]
    fn primary_button_resumes_only_with_an_empty_draft_and_a_pending_run() {
        let mut draft = crate::prompt::Draft::default();
        let action = |draft: &crate::prompt::Draft, busy, pending, resuming| {
            RunButtonAction::for_draft(draft.has_content(), busy, pending, resuming)
        };
        assert_eq!(action(&draft, false, true, false), RunButtonAction::Resume);
        assert_eq!(action(&draft, true, false, true), RunButtonAction::Resuming);

        draft.input.replace(None, "new message");
        assert_eq!(action(&draft, false, true, false), RunButtonAction::Send);
        assert_eq!(action(&draft, true, false, true), RunButtonAction::Send);

        draft.input.clear_after_send();
        assert_eq!(action(&draft, true, false, false), RunButtonAction::Stop);
        assert_eq!(action(&draft, false, false, false), RunButtonAction::Send);
    }

    #[test]
    fn abort_refusal_does_not_claim_recovery_or_wait_for_settlement() {
        let reply =
            |data| json!({"type": "response", "command": "abort", "success": true, "data": data});
        let payload = json!({"aborted": false, "followUp": [{"text":"still queued"}]});
        let direct = abort_admission(serde_json::from_value(reply(payload.clone())).unwrap());
        let checked = control_receipt(
            OperationStatus::KnownResult {
                outcome: OperationOutcome::Succeeded {
                    value: reply(payload),
                },
            },
            true,
        );
        assert_eq!(direct, checked);
        let reason = direct.unwrap().unwrap_err();
        let request = Request {
            ticket: 1,
            action: Action::Abort,
            stage: Stage::Rejected(reason),
            checking: false,
            settled: false,
        };
        assert!(!request.locked());
        let mut pending = PendingRequests::default();
        request.apply_pending(&mut pending);
        assert!(!pending.cancelling);

        let recovered = json!({"aborted": true, "followUp": [{"text":"returned"}]});
        assert_eq!(
            abort_admission(serde_json::from_value(reply(recovered.clone())).unwrap()),
            Some(Ok(Some(recovered)))
        );
        // Some hosts confirm the command without returning queue data.
        assert_eq!(
            abort_admission(serde_json::from_value(reply(Value::Null)).unwrap()),
            Some(Ok(None))
        );
    }

    #[test]
    fn native_confirmation_offers_both_titles_and_sends_the_selected_value() {
        let dialog: PendingDialog = serde_json::from_value(json!({
            "requestId":"ask-1", "ui":{
                "kind":"selector", "id":"confirm", "question":"Continue?",
                "options":[{"title":"Yes"},{"title":"No"}],
                "allowMultiple":false, "allowFreeform":false, "allowComment":false
            }
        }))
        .unwrap();
        assert!(Question::preview(&dialog).is_none());
        assert_eq!(
            options(&dialog).collect::<Vec<_>>(),
            [("Yes", "Yes", None), ("No", "No", None)]
        );
        for value in ["Yes", "No"] {
            let answer = Answer::Selection(vec![value.into()]);
            assert!(permits_reply(&dialog, Some(&answer)));
            assert_eq!(
                answer.payload(),
                json!({"kind":"selector", "values":[value]})
            );
        }
        assert!(!permits_reply(&dialog, Some(&Answer::Text("继续".into()))));
        assert!(!permits_reply(
            &dialog,
            Some(&Answer::Selection(vec!["是".into()]))
        ));
        assert!(!permits_reply(&dialog, None));
    }

    #[test]
    fn only_plain_confirmation_questions_get_default_choices() {
        let mut dialog: PendingDialog = serde_json::from_value(json!({
            "requestId":"ask-2", "ui":{"kind":"confirm", "summary":"Continue?"}
        }))
        .unwrap();
        assert_eq!(dialog_title(&dialog), Some("Continue?"));
        assert_eq!(options(&dialog).count(), 2);
        dialog.ui.purpose = Some("permission".into());
        assert_eq!(options(&dialog).count(), 0);
        assert!(permits_reply(&dialog, None));
        assert!(!permits_reply(
            &dialog,
            Some(&Answer::Selection(vec!["Yes".into()]))
        ));
    }

    #[test]
    fn approval_uses_exact_values_and_only_supported_single_options() {
        let mut dialog: PendingDialog = serde_json::from_value(json!({
            "requestId": "id",
            "ui": {"kind": "selector", "options": [
                {"title": "拒绝", "value": "deny-exact"},
                {"title": "invalid", "value": 3},
                "display only"
            ]}
        }))
        .unwrap();
        assert_eq!(
            options(&dialog).collect::<Vec<_>>(),
            vec![("拒绝", "deny-exact", None)]
        );
        dialog.ui.allow_multiple = true;
        assert_eq!(options(&dialog).count(), 0);
        assert_eq!(dialog_admission(&json!({"accepted": "true"})), None);
        assert_eq!(dialog_admission(&json!({"ok": true})), Some(Ok(())));
    }

    #[test]
    fn acceptance_does_not_clear_the_request_before_authoritative_state() {
        let mut frame = SessionFrame {
            session_id: "session".into(),
            history: Default::default(),
            message_page: Default::default(),
            settlement: None,
            projection: RunProjection::new("session"),
            access: None,
            dialogs: Vec::new(),
            pending_resume: false,
            event: "agent_end".into(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            observed_at: std::time::Instant::now(),
        };
        let mut request = Request {
            action: Action::Abort,
            ticket: 1,
            stage: Stage::Accepted,
            checking: false,
            settled: false,
        };
        frame.projection.phase = RunPhase::Settled(SettlementOutcome::Interrupted);
        assert!(!request.observed(&frame));
        frame.event = "agent_settled".into();
        assert!(request.observed(&frame));
        request.stage = Stage::Sending;
        assert!(!request.observe(&frame));
        assert!(request.settled);
        request.stage = Stage::Accepted;
        assert!(request.observe(&frame));
        frame
            .dialogs
            .push(serde_json::from_value(json!({"requestId": "pending", "ui": {}})).unwrap());
        request.action = Action::Reply {
            request_id: "pending".into(),
            answer: Some(Answer::Selection(vec!["deny".into()])),
        };
        assert!(!request.observed(&frame));
        frame.dialogs.clear();
        frame.projection.connection = ConnectionState::Reconnecting;
        assert!(!request.observed(&frame));
        frame.projection.connection = ConnectionState::Online;
        assert!(request.observed(&frame));
    }
}
