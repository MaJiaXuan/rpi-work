//! Native editing for node questions with multiple choices or a text answer.

use std::{cell::Cell, collections::HashSet};

use gpui::{
    ClipboardItem, Context, Div, FocusHandle, FontWeight, ScrollHandle, Window, div, prelude::*, px,
};
use work_core::api::{PendingDialog, UiDialogOption, UiDialogPayload};
use work_viewmodel::conversation::markdown::{self, MarkdownView};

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

    pub(super) fn pending_question_card(
        &self,
        dialog: &PendingDialog,
        preview: String,
        reply: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let dialog = dialog.clone();
        let continuing = self
            .session
            .is_some_and(|session| self.question_drafts.position(session, &dialog).is_some());
        let label = if continuing {
            self.tr("继续回答", "Continue Answering")
        } else {
            self.tr("回答", "Answer")
        };
        div()
            .id(gpui::SharedString::from(format!(
                "approval-{}",
                dialog.request_id
            )))
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .mb_2()
            .px_3()
            .py_1()
            .rounded(px(10.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.subtle)
            .child(super::icon("circle-help", 16.0, palette.info).flex_none())
            .child(
                self.text(preview, 13.0, palette.text)
                    .flex_1()
                    .min_w_0()
                    .line_clamp(1)
                    .truncate(),
            )
            .child(
                self.dialog_button("answer-question", label, reply, false)
                    .when(reply, |button| {
                        button
                            .tab_index(0)
                            .tab_stop(
                                self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
                            )
                            .focus(|button| button.border_color(palette.info))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.open_question(dialog.clone(), window, cx)
                            }))
                    }),
            )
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
