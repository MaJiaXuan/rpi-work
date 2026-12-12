//! Native editing for node questions with multiple choices or a text answer.

use std::{cell::Cell, collections::HashSet};

use gpui::{
    ClipboardItem, Context, Div, FocusHandle, FontWeight, ScrollHandle, Window, div, prelude::*, px,
};
use work_core::api::{PendingDialog, UiDialogOption, UiDialogPayload};
use work_viewmodel::conversation::{
    markdown::{self, MarkdownView},
    tool_display,
};

use super::{
    Shell,
    editor::Buffer,
    session_action::{Action, Answer},
};

pub(super) struct Question {
    dialog: PendingDialog,
    session: usize,
    scope: FocusHandle,
    reading: FocusHandle,
    choice_focus: Vec<FocusHandle>,
    last_focused_choice: Cell<Option<usize>>,
    scroll: ScrollHandle,
    spec: Spec,
    prompt: MarkdownView,
    context: Option<MarkdownView>,
    pub(super) answer: AnswerDraft,
}

#[derive(Default)]
pub(super) struct AnswerDraft {
    selected: HashSet<String>,
    pub(super) input: Buffer,
}

impl AnswerDraft {
    fn toggle_choice(&mut self, value: &str, multiple: bool) {
        if self.selected.remove(value) {
            return;
        }
        if !multiple {
            self.selected.clear();
        }
        self.input.clear_after_send();
        self.selected.insert(value.to_owned());
    }

    pub(super) fn text_edited(&mut self) {
        if self.input.can_send() {
            self.selected.clear();
        }
    }
}

#[derive(Default)]
pub(super) struct QuestionDrafts(Vec<SavedAnswer>);

struct SavedAnswer {
    session: usize,
    dialog: PendingDialog,
    answer: AnswerDraft,
}

impl QuestionDrafts {
    fn save(&mut self, session: usize, dialog: PendingDialog, answer: AnswerDraft) {
        self.0.retain(|draft| {
            draft.session != session || draft.dialog.request_id != dialog.request_id
        });
        self.0.push(SavedAnswer {
            session,
            dialog,
            answer,
        });
    }

    fn position(&self, session: usize, dialog: &PendingDialog) -> Option<usize> {
        self.0
            .iter()
            .position(|saved| saved.session == session && &saved.dialog == dialog)
    }

    fn take(&mut self, session: usize, dialog: &PendingDialog) -> Option<AnswerDraft> {
        let index = self.position(session, dialog)?;
        Some(self.0.swap_remove(index).answer)
    }

    pub(super) fn reconcile(&mut self, session: usize, dialogs: &[PendingDialog]) {
        self.0
            .retain(|saved| saved.session != session || dialogs.contains(&saved.dialog));
    }
}

// Native ask_user sends the title as the answer. An explicit value, even
// an invalid one, must never be replaced with a display label.
pub(super) fn option_value(option: &UiDialogOption) -> Option<&str> {
    let value = match &option.value {
        Some(value) => value.as_str()?,
        None => option.raw.get("title")?.as_str()?,
    };
    (!value.trim().is_empty()).then_some(value)
}

struct Choice {
    title: String,
    value: String,
    description: Option<String>,
}

struct Spec {
    title: String,
    context: Option<String>,
    options: Vec<Choice>,
    multiple: bool,
    text: bool,
}

impl Spec {
    fn from_dialog(dialog: &PendingDialog) -> Option<Self> {
        let ui = &dialog.ui;
        if !matches!(ui.purpose.as_deref(), None | Some("question")) {
            return None;
        }
        let nested = ui.raw.get("questions").map(|questions| {
            let items = questions.as_array()?;
            let [item] = items.as_slice() else {
                return None;
            };
            serde_json::from_value::<UiDialogPayload>(item.clone()).ok()
        });
        let inner = match nested.as_ref() {
            Some(value) => value.as_ref()?,
            None => ui,
        };
        if !matches!(inner.purpose.as_deref(), None | Some("question")) {
            return None;
        }
        let kind = inner
            .kind
            .as_deref()
            .or(ui.kind.as_deref())
            .unwrap_or("selector");
        if !matches!(kind, "selector" | "input") {
            return None;
        }
        let flag = |keys: &[&str], inner_value, outer_value| {
            if keys.iter().any(|key| inner.raw.get(key).is_some()) {
                inner_value
            } else {
                outer_value
            }
        };
        let multiple = kind == "selector"
            && flag(
                &["allowMultiple", "allow_multiple", "multiple"],
                inner.allow_multiple,
                ui.allow_multiple,
            );
        let text = kind == "input"
            || flag(
                &["allowFreeform", "allow_freeform", "allow_custom"],
                inner.allow_freeform,
                ui.allow_freeform,
            );
        if !multiple && !text && nested.is_none() && ui.purpose.as_deref() != Some("question") {
            return None;
        }
        let option_source = if inner.raw.get("options").is_some() {
            inner
        } else {
            ui
        };
        if option_source
            .raw
            .get("options")
            .is_some_and(|value| !value.is_array())
        {
            return None;
        }
        let mut seen = HashSet::new();
        let options: Vec<_> = option_source
            .options
            .iter()
            .filter_map(|option| {
                let value = option_value(option)?.to_owned();
                seen.insert(value.clone()).then(|| Choice {
                    title: option.title.clone().unwrap_or_else(|| value.clone()),
                    value,
                    description: option.description.clone(),
                })
            })
            .collect();
        let title = inner
            .question
            .as_ref()
            .or(inner.message.as_ref())
            .or(ui.question.as_ref())
            .or(ui.message.as_ref())?
            .clone();
        if (kind == "selector" && options.is_empty() && !text) || title.trim().is_empty() {
            return None;
        }
        let context = inner
            .context
            .as_ref()
            .or(ui.context.as_ref())
            .filter(|context| !context.trim().is_empty() && context.trim() != title.trim())
            .cloned();
        Some(Self {
            title,
            context,
            options: if kind == "input" { Vec::new() } else { options },
            multiple,
            text,
        })
    }

    fn text_only(&self) -> bool {
        self.text && self.options.is_empty()
    }

    fn permits(&self, answer: &Answer) -> bool {
        match answer {
            Answer::Selection(values) => {
                !values.is_empty()
                    && (self.multiple || values.len() == 1)
                    && values.iter().collect::<HashSet<_>>().len() == values.len()
                    && values
                        .iter()
                        .all(|value| self.options.iter().any(|option| value == &option.value))
            }
            Answer::Text(text) => self.text && !text.trim().is_empty(),
        }
    }

    fn answer(&self, answer: &AnswerDraft) -> Option<Answer> {
        let draft = &answer.input;
        if !draft.is_committed() {
            return None;
        }
        let answer = if self.text && draft.can_send() {
            Answer::Text(draft.text.trim().to_owned())
        } else {
            Answer::Selection(
                self.options
                    .iter()
                    .filter(|option| answer.selected.contains(&option.value))
                    .map(|option| option.value.clone())
                    .collect(),
            )
        };
        self.permits(&answer).then_some(answer)
    }
}

impl Question {
    pub(super) fn preview(dialog: &PendingDialog) -> Option<String> {
        let spec = Spec::from_dialog(dialog)?;
        Some(
            spec.title
                .lines()
                .find(|line| !line.trim().is_empty())?
                .trim()
                .to_owned(),
        )
    }

    pub(super) fn permits(dialog: &PendingDialog, answer: &Answer) -> bool {
        Spec::from_dialog(dialog).is_some_and(|spec| spec.permits(answer))
    }

    fn text_only(dialog: &PendingDialog) -> bool {
        Spec::from_dialog(dialog).is_some_and(|spec| spec.text_only())
    }

    pub(super) fn current(&self, session: usize, dialogs: &[PendingDialog]) -> bool {
        self.session == session && dialogs.contains(&self.dialog)
    }
}

pub(super) fn is_answer_result(block: &super::ToolView) -> bool {
    (block.status == "completed" || block.status == "unknown" && block.result_message.is_some())
        && tool_display::icon(&block.name) == "ask"
}

// Read the node's result, never the selection draft. A question may have
// been answered on another device, cancelled or timed out.
fn recorded_answers(details: &serde_json::Value, separator: &str) -> Option<Vec<(String, String)>> {
    let answers = details.get("answers")?.as_array()?;
    if answers.is_empty() || details["cancelled"] == true {
        return None;
    }
    answers
        .iter()
        .map(|item| {
            let question = item["question"].as_str()?.trim();
            let mut parts: Vec<_> = item["values"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|value| value.as_str())
                .filter(|value| !value.trim().is_empty())
                .collect();
            if let Some(text) = item["text"].as_str().filter(|text| !text.trim().is_empty())
                && !parts.contains(&text)
            {
                parts.push(text);
            }
            // "confirmed" only reflects whether the first value was Yes.
            (!question.is_empty() && !parts.is_empty())
                .then(|| (question.to_owned(), parts.join(separator)))
        })
        .collect()
}

impl Shell {
    pub(super) fn recorded_question(
        &self,
        key: &str,
        block: &super::ToolView,
        history: &[serde_json::Value],
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if !is_answer_result(block) {
            return None;
        }
        let sep = self.tr("、", ", ");
        let details = block
            .result_message
            .and_then(|i| history.get(i))
            .and_then(|m| m.get("details"));
        let answers =
            if let Some(details) = details.filter(|details| details.get("answers").is_some()) {
                recorded_answers(details, sep)?
            } else if let Ok(value) = serde_json::from_str::<serde_json::Value>(&block.output) {
                recorded_answers(value.get("details").unwrap_or(&value), sep)?
            } else {
                if block.status != "completed" {
                    return None;
                }
                let summary = block.output.trim();
                if summary.is_empty() || summary.contains("(no answer)") {
                    return None;
                }
                vec![(
                    self.tr("提问与回答", "Question and answer").to_owned(),
                    summary.to_owned(),
                )]
            };
        let palette = self.palette;
        let key = format!("question/{key}");
        let open = self.transcript.reading.is_open(
            self.session,
            &key,
            self.preferences.expand_tool_activity,
        );
        let mut card = div()
            .id(gpui::SharedString::from(key.clone()))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(palette.line)
            .bg(palette.bg);
        for (index, (title, answer)) in answers.into_iter().enumerate() {
            let copy = answer.clone();
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(index > 0, |row| {
                        row.pt_2().border_t_1().border_color(palette.line)
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(super::icon("circle-help", 15., palette.muted))
                            .child(self.text(title, 13., palette.muted).flex_1().min_w_0())
                            .child(
                                self.navigation_tooltip(
                                    self.button_frame(("copy-answer", index))
                                        .tab_index(0)
                                        .tab_stop(
                                            self.navigation_keyboard_enabled()
                                                && self.layout.overlay.is_none(),
                                        )
                                        .hover(|b| b.bg(palette.hover))
                                        .focus(|b| b.bg(palette.hover))
                                        .child(super::icon("copy", 14., palette.muted))
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy.clone(),
                                            ))
                                        }),
                                    self.tr("复制回答", "Copy answer"),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_start()
                            .child(super::icon("check", 15., palette.info).mt_1())
                            .child(
                                self.text(answer, 14., palette.text)
                                    .flex_1()
                                    .min_w_0()
                                    .font_weight(FontWeight::MEDIUM),
                            ),
                    ),
            );
        }
        Some(
            card.child(
                self.activity_disclosure("question-details", &key, open, cx)
                    .child(self.text(self.tr("调用详情", "Tool details"), 12., palette.muted))
                    .child(super::icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        11.,
                        palette.muted,
                    )),
            )
            .when(open, |c| {
                c.child(self.tool_card(None, &format!("{key}/tool"), block, cx))
            }),
        )
    }
}

impl Shell {
    pub(super) fn pending_text_question(&self) -> Option<&PendingDialog> {
        self.runtime
            .frame
            .as_ref()?
            .dialogs
            .iter()
            .find(|dialog| Question::text_only(dialog))
    }

    pub(super) fn sync_question_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The online update has no Window. Its dialog still owns the focus tree
        // from the previous frame, so restore focus before replacing that tree.
        if let Some((session, scope)) = self.settled_question_focus.take()
            && self.session == Some(session)
            && self.navigation_keyboard_enabled()
            && self.layout.overlay.is_none()
            && scope.contains_focused(window, cx)
        {
            self.focus_composer(window);
        }
        if !self.navigation_keyboard_enabled()
            || self.layout.overlay.is_some()
            || self.composer_is_marked()
            || self
                .runtime
                .frame
                .as_ref()
                .is_none_or(|frame| frame.dialogs.len() != 1)
        {
            return;
        }
        if let Some((session, dialog)) = self.session.zip(self.pending_text_question())
            && self.question_drafts.position(session, dialog).is_none()
        {
            self.open_question(dialog.clone(), window, cx);
        }
    }

    pub(super) fn open_question(
        &mut self,
        dialog: PendingDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session else { return };
        let Some(spec) = Spec::from_dialog(&dialog) else {
            return;
        };
        if !(self.session_controls().reply
            && self.action_available()
            && self
                .runtime
                .frame
                .as_ref()
                .is_some_and(|frame| frame.dialogs.contains(&dialog)))
        {
            return;
        }
        self.drafts.finish_composition(self.draft_key());
        let answer = self
            .question_drafts
            .take(session, &dialog)
            .unwrap_or_default();
        let question = Question {
            dialog,
            session,
            answer,
            scope: cx.focus_handle(),
            reading: cx.focus_handle().tab_stop(true),
            choice_focus: spec
                .options
                .iter()
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
            last_focused_choice: Cell::new(None),
            scroll: ScrollHandle::new(),
            prompt: markdown::present(&spec.title),
            context: spec.context.as_deref().map(markdown::present),
            spec,
        };
        if question.spec.text {
            self.focus_composer(window);
        } else {
            question.reading.focus(window);
        }
        self.question = Some(question);
        self.composer.inputs.reset_layout();
        cx.notify();
    }

    fn take_question(&mut self) -> Option<Question> {
        let question = self.question.take()?;
        self.composer.inputs.reset_layout();
        Some(question)
    }

    pub(super) fn reconcile_questions(&mut self, session: usize, dialogs: &[PendingDialog]) {
        if self
            .question
            .as_ref()
            .is_some_and(|question| !question.current(session, dialogs))
            && let Some(question) = self.take_question()
        {
            self.settled_question_focus = Some((question.session, question.scope));
        }
        self.question_drafts.reconcile(session, dialogs);
    }

    pub(super) fn suspend_question(&mut self) -> bool {
        let Some(mut question) = self.take_question() else {
            return false;
        };
        question.answer.input.finish_composition();
        question.answer.text_edited();
        self.question_drafts
            .save(question.session, question.dialog, question.answer);
        true
    }

    pub(super) fn dismiss_question(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.suspend_question() {
            return false;
        }
        self.focus_composer(window);
        cx.notify();
        true
    }

    fn submit_question(&mut self, cx: &mut Context<Self>) {
        let Some(question) = self.question.as_ref() else {
            return;
        };
        if !self
            .runtime
            .frame
            .as_ref()
            .zip(self.session)
            .is_some_and(|(frame, session)| question.current(session, &frame.dialogs))
        {
            return;
        }
        let Some(answer) = question.spec.answer(&question.answer) else {
            return;
        };
        let session = Some(question.session);
        let action = Action::Reply {
            request_id: question.dialog.request_id.clone(),
            answer: Some(answer),
        };
        self.start_control(session, action, cx);
    }

    fn select_inline_answer(
        &mut self,
        session: usize,
        dialog: &PendingDialog,
        value: &str,
        cx: &mut Context<Self>,
    ) {
        if self.session != Some(session)
            || !self.session_controls().reply
            || !self.action_available()
            || self.question.is_some()
            || !self
                .runtime
                .frame
                .as_ref()
                .is_some_and(|frame| frame.dialogs.contains(dialog))
        {
            return;
        }
        let Some(spec) = Spec::from_dialog(dialog) else {
            return;
        };
        if !spec.options.iter().any(|choice| choice.value == value) {
            return;
        }
        let mut draft = self
            .question_drafts
            .take(session, dialog)
            .unwrap_or_default();
        draft.toggle_choice(value, spec.multiple);
        self.question_drafts.save(session, dialog.clone(), draft);
        cx.notify();
    }

    pub(super) fn pending_question_card(
        &self,
        dialog: &PendingDialog,
        reply: bool,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let session = self.session?;
        let spec = Spec::from_dialog(dialog)?;
        let palette = self.palette;
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let draft = self
            .question_drafts
            .position(session, dialog)
            .map(|i| &self.question_drafts.0[i].answer);
        let answer = draft.and_then(|draft| spec.answer(draft));
        let freeform = draft.filter(|d| d.input.can_send());
        let label = if freeform.is_some() {
            self.tr("编辑回答", "Edit answer")
        } else if spec.text_only() {
            self.tr("填写回答", "Write answer")
        } else if spec.text {
            self.tr("其他回答", "Other answer")
        } else {
            self.tr("详情", "Details")
        };
        let open = dialog.clone();
        let details = self
            .button("answer-question", label)
            .text_size(px(12.))
            .text_color(palette.muted)
            .when(!reply, |b| b.opacity(0.5).cursor_default())
            .when(reply, |b| {
                b.tab_index(0)
                    .tab_stop(keyboard)
                    .focus(|b| b.bg(palette.hover))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if shell.session == Some(session) {
                            shell.open_question(open.clone(), window, cx);
                        }
                    }))
            });
        let can_submit = reply && answer.is_some();
        let requested = dialog.clone();
        let submit = self
            .dialog_button(
                "submit-inline-answer",
                self.tr("提交回答", "Submit"),
                can_submit,
                true,
            )
            .when(can_submit, |button| {
                button.tab_index(0).tab_stop(keyboard).on_click(cx.listener(
                    move |shell, _, _, cx| {
                        if shell.question.is_none()
                            && shell
                                .runtime
                                .frame
                                .as_ref()
                                .is_some_and(|frame| frame.dialogs.contains(&requested))
                        {
                            shell.start_control(
                                Some(session),
                                Action::Reply {
                                    request_id: requested.request_id.clone(),
                                    answer: answer.clone(),
                                },
                                cx,
                            );
                        }
                    },
                ))
            });
        let mut card = div()
            .id(gpui::SharedString::from(format!(
                "approval-{}",
                dialog.request_id
            )))
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .mb_2()
            .p_3()
            .rounded(px(12.))
            .border_1()
            .border_color(palette.strong_line)
            .bg(palette.bg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(super::icon("circle-help", 16., palette.info).flex_none())
                    .child(
                        self.text(spec.title.clone(), 14., palette.text)
                            .font_weight(FontWeight::MEDIUM)
                            .flex_1()
                            .min_w_0()
                            .line_clamp(2),
                    )
                    .child(details),
            );
        if let Some(draft) = freeform {
            card = card.child(
                self.text(draft.input.text.clone(), 13., palette.info)
                    .line_clamp(2),
            );
        }
        if !spec.options.is_empty() || freeform.is_some() {
            let multiple = spec.multiple;
            let mut choices = div().flex().flex_1().min_w_0().flex_wrap().gap_1();
            for (index, choice) in spec.options.into_iter().enumerate() {
                let selected = draft.is_some_and(|d| d.selected.contains(&choice.value));
                let dialog = dialog.clone();
                let value = choice.value;
                let color = if selected {
                    palette.info
                } else {
                    palette.muted
                };
                let hint = choice.description.map_or_else(
                    || choice.title.clone(),
                    |detail| format!("{}\n{detail}", choice.title),
                );
                let option = div()
                    .id(("inline-answer", index))
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .max_w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if selected { palette.info } else { palette.line })
                    .when(selected, |b| b.bg(palette.info.opacity(0.08)))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(13.))
                            .border_1()
                            .border_color(color)
                            .rounded(px(if multiple { 3. } else { 7. }))
                            .when(selected, |mark| {
                                mark.bg(color).child(super::icon("check", 10., palette.bg))
                            }),
                    )
                    .child(
                        self.text(
                            choice.title,
                            13.,
                            if selected { color } else { palette.text },
                        )
                        .min_w_0()
                        .truncate(),
                    )
                    .when(reply, |button| {
                        button
                            .cursor_pointer()
                            .tab_index(0)
                            .tab_stop(keyboard)
                            .hover(|b| b.bg(palette.hover))
                            .focus(|b| b.border_color(palette.info))
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.select_inline_answer(session, &dialog, &value, cx)
                            }))
                    });
                choices = choices.child(self.navigation_tooltip(option, hint));
            }
            card = card.child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .child(choices)
                    .child(submit),
            );
        }
        Some(card)
    }

    pub(super) fn question_dialog(
        &self,
        question: &Question,
        window: &Window,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let spec = &question.spec;
        let focused = question
            .choice_focus
            .iter()
            .position(|choice| choice.is_focused(window));
        if question.last_focused_choice.replace(focused) != focused
            && let Some(index) = focused
        {
            question
                .scroll
                .scroll_to_item(1 + usize::from(question.context.is_some()) + index);
        }
        let palette = self.palette;
        let editable = self.session_controls().reply && self.action_available();
        let request = self.runtime.actions.get(&question.session);
        let can_submit = editable && spec.answer(&question.answer).is_some();
        let copy = match &spec.context {
            Some(context) => format!("{}\n\n{context}", spec.title),
            None => spec.title.clone(),
        };
        let shortcut = if spec.text_only() {
            "Enter"
        } else if cfg!(target_os = "macos") {
            "⌘↵"
        } else {
            "Ctrl+Enter"
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(0x00000039))
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .child(
                div()
                    .id("question-dialog")
                    .track_focus(&question.scope)
                    .tab_group()
                    .map(|dialog| {
                        let scope = if self.composer_is_marked() {
                            &self.composer.inputs.focus
                        } else {
                            &question.scope
                        };
                        super::project_management::trap_dialog_focus(dialog, scope)
                    })
                    .capture_key_down(cx.listener(Self::question_key))
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_h_0()
                    .max_w(px(620.0))
                    .max_h(px((height - 32.0).max(0.0)))
                    .overflow_hidden()
                    .bg(palette.bg)
                    .border_1()
                    .border_color(palette.line)
                    .rounded(px(16.0))
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(palette.line)
                            .child(super::icon("circle-help", 17.0, palette.info).flex_none())
                            .child(
                                self.text(
                                    self.tr("需要你的回答", "Your answer is needed"),
                                    15.0,
                                    palette.text,
                                )
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.icon_button("copy-question", "copy", 28.0),
                                        false,
                                    )
                                    .tab_stop(true)
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy.clone(),
                                            ))
                                        },
                                    ),
                                    self.tr("复制问题及说明", "Copy question and details"),
                                ),
                            )
                            .child(
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.icon_button("close-question", "x", 28.0),
                                        false,
                                    )
                                    .tab_stop(true)
                                    .on_click(cx.listener(
                                        |shell, _, window, cx| {
                                            shell.dismiss_question(window, cx);
                                        },
                                    )),
                                    self.tr("稍后回答", "Answer later"),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .id("question-content")
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&question.scroll)
                            .track_focus(&question.reading)
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .focus(|body| body.border_color(palette.strong_line))
                            .on_key_down(super::rich_text::reading_scroll_keys(
                                question.scroll.clone(),
                            ))
                            .gap_3()
                            .p_4()
                            .child(div().flex_none().child(self.render_markdown(
                                "question-prompt",
                                &question.prompt,
                                false,
                                true,
                            )))
                            .when_some(question.context.as_ref(), |body, context| {
                                body.child(
                                    div()
                                        .flex_none()
                                        .border_t_1()
                                        .border_color(palette.line)
                                        .pt_3()
                                        .child(self.render_markdown(
                                            "question-context",
                                            context,
                                            true,
                                            true,
                                        )),
                                )
                            })
                            .children(spec.options.iter().enumerate().map(|(index, option)| {
                                let selected = question.answer.selected.contains(&option.value);
                                let value = option.value.clone();
                                let multiple = spec.multiple;
                                div()
                                    .id(("question-choice", index))
                                    .flex_none()
                                    .flex()
                                    .items_start()
                                    .min_w_0()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(8.0))
                                    .border_1()
                                    .border_color(if selected {
                                        palette.info
                                    } else {
                                        palette.line
                                    })
                                    .when(selected, |row| row.bg(palette.subtle))
                                    .child(
                                        self.text(
                                            if selected { "✓" } else { "○" },
                                            13.0,
                                            palette.info,
                                        )
                                        .flex_none(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(self.text(
                                                option.title.clone(),
                                                13.0,
                                                palette.text,
                                            ))
                                            .when_some(option.description.as_ref(), |row, text| {
                                                row.child(self.text(
                                                    text.clone(),
                                                    12.0,
                                                    palette.muted,
                                                ))
                                            }),
                                    )
                                    .when(editable, |row| {
                                        row.cursor_pointer()
                                            .track_focus(&question.choice_focus[index])
                                            .hover(|row| row.bg(palette.hover))
                                            .focus(|row| row.border_color(palette.info))
                                            .on_click(cx.listener(move |shell, _, _, cx| {
                                                if let Some(question) = shell.question.as_mut() {
                                                    question.answer.toggle_choice(&value, multiple);
                                                    cx.notify();
                                                }
                                            }))
                                    })
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .gap_2()
                            .px_4()
                            .py_3()
                            .border_t_1()
                            .border_color(palette.line)
                            .when(spec.text, |footer| {
                                footer.child(
                                    div()
                                        .border_1()
                                        .border_color(palette.strong_line)
                                        .rounded(px(8.0))
                                        .px_2()
                                        .py_1()
                                        .when(editable, |input| input.child(self.input_element(cx)))
                                        .when(!editable, |input| {
                                            input.track_focus(&self.composer.inputs.focus)
                                        })
                                        .when(
                                            !editable && !question.answer.input.text.is_empty(),
                                            |input| {
                                                input.child(
                                                    self.text(
                                                        question.answer.input.text.clone(),
                                                        13.0,
                                                        palette.muted,
                                                    )
                                                    .line_clamp(2),
                                                )
                                            },
                                        ),
                                )
                            })
                            .when_some(request, |footer, request| {
                                footer.child(
                                    self.text(request.status().to_owned(), 12.0, palette.muted)
                                        .line_clamp(2),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_end()
                                    .gap_2()
                                    .when(
                                        request.is_some_and(|request| request.can_check()),
                                        |bar| {
                                            bar.child(
                                                self.button(
                                                    "check-question",
                                                    self.tr("核对回执", "Verify Receipt"),
                                                )
                                                .tab_index(0)
                                                .tab_stop(true)
                                                .focus(|button| button.bg(palette.hover))
                                                .on_click(cx.listener(|shell, _, _, cx| {
                                                    shell.check_control(cx)
                                                })),
                                            )
                                        },
                                    )
                                    .child(
                                        self.navigation_tooltip(
                                            self.dialog_button(
                                                "submit-question",
                                                self.tr("提交回答", "Submit Answer"),
                                                can_submit,
                                                true,
                                            )
                                            .when(
                                                can_submit,
                                                |button| {
                                                    button
                                                        .tab_index(0)
                                                        .tab_stop(true)
                                                        .focus(|button| {
                                                            button.border_color(palette.info)
                                                        })
                                                        .on_click(cx.listener(|shell, _, _, cx| {
                                                            shell.submit_question(cx)
                                                        }))
                                                },
                                            ),
                                            format!(
                                                "{} · {shortcut}",
                                                self.tr("提交回答", "Submit Answer")
                                            ),
                                        ),
                                    ),
                            ),
                    ),
            )
    }

    fn question_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        let direct_reply = !modifiers.modified()
            && self.composer.inputs.focus.is_focused(window)
            && self
                .question
                .as_ref()
                .is_some_and(|question| question.spec.text_only());
        match event.keystroke.key.as_str() {
            "escape" if !modifiers.modified() && !self.composer_is_marked() => {
                self.dismiss_question(window, cx);
            }
            "enter"
                if (direct_reply
                    || super::primary_modifier(modifiers)
                        && !modifiers.shift
                        && !modifiers.alt)
                    && !self.composer_is_marked() =>
            {
                if !event.is_held {
                    self.submit_question(cx);
                }
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_preserves_question_pairs_and_only_shows_recorded_values() {
        let result = json!({"answers":[
            {"id":"q1","question":"进度","values":["已登录","已验证"],"confirmed":false},
            {"id":"q2","question":"备注","values":["完成"],"text":"完成"}
        ]});
        assert_eq!(
            recorded_answers(&result, "、").unwrap(),
            vec![
                ("进度".into(), "已登录、已验证".into()),
                ("备注".into(), "完成".into())
            ]
        );
        for missing in [
            json!({"cancelled":true,"answers":[{"question":"Q","values":["A"]}]}),
            json!({"answers":[{"question":"Q","confirmed":false}]}),
            json!({"answers":[{"question":"Q","values":[],"text":null}]}),
            json!({"answers":[]}),
        ] {
            assert!(recorded_answers(&missing, "、").is_none());
        }
    }

    #[test]
    fn ask_preview_preserves_nested_context_and_option_details() {
        let dialog: PendingDialog = serde_json::from_value(json!({
            "requestId":"q", "ui":{"kind":"selector", "purpose":"question", "context":"Outer context", "questions":[{
                "question":"First line\nSecond line", "context":"Inner context",
                "options":[{"title":"Option", "value":"exact", "description":"Explanation"}]
            }]}
        })).unwrap();
        assert_eq!(Question::preview(&dialog).as_deref(), Some("First line"));
        let spec = Spec::from_dialog(&dialog).unwrap();
        assert_eq!(spec.context.as_deref(), Some("Inner context"));
        assert_eq!(spec.options[0].description.as_deref(), Some("Explanation"));
    }

    #[test]
    fn native_multiple_choice_uses_titles_without_overriding_explicit_values() {
        let dialog: PendingDialog = serde_json::from_value(json!({
            "requestId":"q", "ui":{"kind":"selector", "question":"Choose", "allowMultiple":true,
                "allowFreeform":true, "options":[{"title":"A"}, {"title":"B", "value":"b"},
                    {"title":"C", "value":null}, {"title":"D", "value":" "}]}
        }))
        .unwrap();
        let spec = Spec::from_dialog(&dialog).unwrap();
        assert!(!spec.text_only());
        assert_eq!(spec.options.len(), 2);
        assert!(spec.permits(&Answer::Selection(vec!["A".into(), "b".into()])));
        assert!(!spec.permits(&Answer::Selection(vec!["B".into()])));
    }

    #[test]
    fn open_ended_questions_use_the_text_reply_path() {
        let make_dialog = |ui| {
            serde_json::from_value::<PendingDialog>(json!({"requestId":"q", "ui":ui})).unwrap()
        };
        assert!(Question::text_only(&make_dialog(json!({
            "kind":"input", "question":"What should we do?", "options":[]
        }))));
        assert!(Question::text_only(&make_dialog(json!({
            "kind":"selector", "question":"What should we do?", "allowFreeform":true
        }))));
        assert!(!Question::text_only(&make_dialog(json!({
            "kind":"selector", "question":"Choose", "allowFreeform":true,
            "options":[{"title":"A", "value":"a"}]
        }))));
    }

    #[test]
    fn deferred_answers_survive_navigation_and_expire_only_with_their_original_request() {
        let dialog = |id, text| {
            serde_json::from_value::<PendingDialog>(json!({
                "requestId":id, "ui":{"kind":"input","question":text}
            }))
            .unwrap()
        };
        let first = dialog("same-id", "First");
        let next = dialog("other-id", "Next");
        let other = dialog("same-id", "Other session");
        let mut drafts = QuestionDrafts::default();
        for (session, question, text) in [
            (0, &first, "first draft"),
            (0, &next, "second draft"),
            (1, &other, "other draft"),
        ] {
            let mut answer = AnswerDraft::default();
            answer.input.replace(None, text);
            drafts.save(session, question.clone(), answer);
        }
        drafts.reconcile(1, std::slice::from_ref(&other));
        assert!(drafts.take(1, &first).is_none());
        assert_eq!(drafts.take(1, &other).unwrap().input.text, "other draft");
        drafts.reconcile(
            0,
            &[first.clone(), dialog("other-id", "Replacement question")],
        );
        assert_eq!(drafts.take(0, &first).unwrap().input.text, "first draft");
        assert!(drafts.take(0, &next).is_none());
    }

    #[test]
    fn switching_between_freeform_and_choices_submits_the_visible_answer() {
        let dialog = serde_json::from_value(json!({"requestId":"q", "ui":{
            "kind":"selector", "question":"Choose", "allowFreeform":true, "allowMultiple":true,
            "options":[{"title":"A","value":"a"}, {"title":"B","value":"b"}]
        }}))
        .unwrap();
        let spec = Spec::from_dialog(&dialog).unwrap();
        let mut draft = AnswerDraft::default();
        draft.input.replace(None, "Custom");
        draft.text_edited();
        draft.toggle_choice("b", spec.multiple);
        draft.toggle_choice("a", spec.multiple);
        assert!(draft.input.text.is_empty());
        assert_eq!(
            spec.answer(&draft).unwrap().payload(),
            json!({"kind":"selector", "values":["a","b"]})
        );

        draft.input.replace(None, "Different answer");
        draft.text_edited();
        assert!(draft.selected.is_empty());
        assert_eq!(
            spec.answer(&draft).unwrap().payload()["text"],
            "Different answer"
        );
        draft.input.clear_after_send();
        assert!(spec.answer(&draft).is_none());
    }

    #[test]
    fn question_answers_validate_exact_values_and_text_permissions() {
        let mut dialog: PendingDialog = serde_json::from_value(json!({
            "requestId":"q", "ui":{"kind":"selector", "purpose":"question", "questions":[{
                "question":"Choose", "allowMultiple":true,
                "options":[{"title":"Label A","value":"a "},{"title":"Label B","value":"b"}]
            }]}
        }))
        .unwrap();
        let allowed = Answer::Selection(vec!["a ".into(), "b".into()]);
        assert!(Question::permits(&dialog, &allowed));
        assert_eq!(
            allowed.payload(),
            json!({"kind":"selector","values":["a ","b"]})
        );
        assert!(!Question::permits(
            &dialog,
            &Answer::Selection(vec!["Label A".into()])
        ));
        assert!(!Question::permits(
            &dialog,
            &Answer::Selection(vec!["b".into(), "b".into()])
        ));
        assert!(!Question::permits(&dialog, &Answer::Text("else".into())));
        dialog.ui.purpose = Some("permission".into());
        assert!(Question::preview(&dialog).is_none());
        let dialog: PendingDialog = serde_json::from_value(json!({
            "requestId":"q", "ui":{"kind":"input", "question":"Write"}
        }))
        .unwrap();
        let text = Answer::Text("回答 🌊".into());
        assert!(Question::permits(&dialog, &text));
        assert_eq!(
            text.payload(),
            json!({"kind":"input","values":["回答 🌊"],"value":"回答 🌊","text":"回答 🌊"})
        );
    }
}
