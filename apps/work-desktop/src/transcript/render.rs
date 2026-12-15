//! Render one message and its actions from the same page used for measurement.

use super::{Messages, Page, TurnActions};
use crate::icons::icon;
use crate::shell::{
    CONVERSATION_AVATAR_GAP, CONVERSATION_AVATAR_SIZE, MESSAGE_ACTION_GROUP, Row, Shell,
    desktop_plugins::Input as PluginInput, settings,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, Pixels, SharedString, Stateful, div, prelude::*, px,
};
use work_client::NoticePhase;
use work_plugin_api::UiSlot;
use work_viewmodel::conversation::markdown::MarkdownView;

impl Shell {
    pub(super) fn message_row(
        &self,
        messages: &Messages<'_>,
        index: usize,
        row: &Row,
        heights: &[Option<Pixels>],
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let Messages {
            ref page,
            reading_width,
            ..
        } = *messages;
        let rows = page.rows;
        let compact = self.preferences.compact;
        let palette = self.palette;
        let active_find_row = self.transcript.search.active_row();
        let previous = index.checked_sub(1).and_then(|index| rows.get(index));
        let outer = div()
            .id(SharedString::from(row.key().to_owned()))
            .when(matches!(row, Row::User { .. }), |row| {
                row.debug_selector(|| "user-row".into())
            })
            .flex_none()
            .min_w_0()
            .mt(px(row.spacing_before(previous, compact)));
        if let Some(height) = heights.get(index).copied().flatten() {
            row.release_markdown();
            return outer.h(height);
        }
        let user_avatar = matches!(row, Row::User { .. })
            .then(|| self.conversation_avatar(settings::AvatarRole::User))
            .flatten();
        let message_width = if user_avatar.is_some() {
            (reading_width - CONVERSATION_AVATAR_SIZE - CONVERSATION_AVATAR_GAP).max(0.0)
        } else {
            reading_width
        };

        let content = self.message_content(messages, index, row, message_width, cx);
        // Give wrapped text its final width during height measurement as well as paint.
        let message = div().flex_none().w(px(message_width)).child(content);
        let content = match user_avatar {
            Some(avatar) => div()
                .flex()
                .items_start()
                .gap(px(CONVERSATION_AVATAR_GAP))
                .flex_row_reverse()
                .child(avatar.mt_1())
                .child(message),
            None => message,
        };
        outer
            .when(
                active_find_row == Some(index) || page.highlight == Some(row.key()),
                |row| {
                    row.relative()
                        .rounded(px(6.0))
                        .bg(palette.info.opacity(0.12))
                        .child(
                            div()
                                .absolute()
                                .left(px(-6.0))
                                .top_0()
                                .bottom_0()
                                .w(px(3.0))
                                .rounded_full()
                                .bg(palette.info),
                        )
                },
            )
            .when_some(
                self.transcript.search.tool_preview(index),
                |row, preview| {
                    row.child(
                        self.text(preview.to_owned(), 12.0, palette.text)
                            .px_2()
                            .py_1()
                            .line_clamp(2),
                    )
                },
            )
            .child(content)
            .map(|outer| self.message_actions_and_plugins(outer, messages, index, row, cx))
    }

    fn message_content(
        &self,
        messages: &Messages<'_>,
        index: usize,
        row: &Row,
        message_width: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Messages {
            ref page,
            prompt_width,
            keyboard,
            fork_messages,
            edit_messages,
            ..
        } = *messages;
        let inline_progress = messages
            .progress_label
            .filter(|_| !messages.compacting && !self.preferences.expand_tool_activity);
        let Page { rows, history, .. } = *page;
        let palette = self.palette;
        let prompt_width = prompt_width.min(message_width);
        match row {
            Row::User {
                key,
                entry_id,
                sent_time,
                text,
                view,
                attachments,
                ..
            } => div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .group(MESSAGE_ACTION_GROUP)
                .items_end()
                .when(!text.trim().is_empty(), |row| {
                    row.child(self.user_bubble(key, &view.body(text), keyboard, prompt_width))
                })
                .when(!attachments.is_empty(), |row| {
                    row.child(self.user_attachment_cards(
                        history,
                        attachments,
                        prompt_width,
                        self.local_image_project(),
                    ))
                })
                .map(|row| {
                    if index >= rows.len() {
                        row.child(self.text(
                            self.tr("已发送 · 等待处理", "Sent · Awaiting processing"),
                            11.0,
                            palette.muted,
                        ))
                    } else {
                        row.children(self.user_message_actions(
                            key,
                            entry_id.as_deref().filter(|_| fork_messages),
                            text,
                            edit_messages,
                            sent_time.as_ref(),
                            cx,
                        ))
                    }
                })
                .into_any_element(),
            Row::TurnBoundary { .. } => div().h(px(0.)).into_any_element(),
            Row::Notice {
                key,
                source,
                phase,
                view,
                ..
            } => self
                .transcript_notice(key, source, *phase, view, keyboard, cx)
                .into_any_element(),
            Row::Assistant {
                key,
                source,
                view,
                attachments,
                ..
            } => {
                let body = self
                    .assistant_body(key, &view.body(source), cx)
                    .when(!attachments.is_empty(), |row| {
                        row.child(self.attachment_cards(history, attachments, message_width))
                    });
                self.reply_with_actions(body, messages, index, row, cx)
            }
            Row::Failure { key, detail } => self.reply_failure(key, detail, cx).into_any_element(),
            Row::Stopped { .. } => self.stopped_row().into_any_element(),
            Row::Activity { key, items } => self.activity_group(
                key,
                items,
                inline_progress,
                index + 1 == rows.len(),
                history,
                cx,
            ),
        }
    }

    fn user_bubble(
        &self,
        key: &str,
        view: &MarkdownView,
        keyboard: bool,
        prompt_width: f32,
    ) -> Div {
        let palette = self.palette;
        let font_size = self.preferences.font_size();
        let classic = self.preferences.classic;
        let compact = self.preferences.compact;
        div()
            .min_w_0()
            .text_size(px(font_size))
            .text_color(palette.text)
            .debug_selector(|| "user-bubble".into())
            .child(self.user_message_text(key, view, keyboard))
            .line_height(px(self.preferences.line_height()))
            .when(!classic, |text| {
                text.max_w(px(prompt_width))
                    .px(px(16.0))
                    .py(px(if compact { 8.0 } else { 11.0 }))
                    .rounded(px(16.0))
                    .bg(palette.subtle)
            })
            .when(classic, |text| text.font_weight(FontWeight::MEDIUM))
    }

    fn stopped_row(&self) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.warning.opacity(0.32))
            .bg(palette.warning.opacity(0.1))
            .px_3()
            .py_2()
            .child(icon("square", 16.0, palette.warning).flex_none())
            .child(
                self.text(self.tr("运行已停止", "Run stopped"), 13.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD),
            )
    }

    fn assistant_body(&self, key: &str, view: &MarkdownView, cx: &Context<Self>) -> Div {
        let compact = self.preferences.compact;
        let palette = self.palette;
        div()
            .when_some(
                self.conversation_avatar(settings::AvatarRole::Assistant),
                |row, avatar| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(CONVERSATION_AVATAR_GAP))
                            .mb(px(if compact { 7.0 } else { 10.0 }))
                            .child(avatar)
                            .child(
                                self.text("rpi", 13.0, palette.text)
                                    .font_weight(FontWeight::SEMIBOLD),
                            ),
                    )
                },
            )
            .when(!view.nodes.is_empty(), |row| {
                row.child(self.rich_answer(key, view, cx))
            })
    }

    fn reply_with_actions(
        &self,
        body: Div,
        messages: &Messages<'_>,
        index: usize,
        row: &Row,
        cx: &Context<Self>,
    ) -> AnyElement {
        let rows = messages.page.rows;
        let progress = row.is_progress_reply(&rows[index + 1..]);
        let actions = row.reply_target().and_then(|(key, reply)| {
            let fork = reply
                .entry_id
                .as_deref()
                .filter(|_| messages.actions.can_fork(index))
                .map(|entry| (key, entry));
            let copy =
                (messages.actions.can_copy(index) && reply.can_copy()).then_some((key, reply));
            self.reply_actions(fork, copy, progress, cx)
        });
        let compact = self.preferences.compact;
        if progress {
            div()
                .group(MESSAGE_ACTION_GROUP)
                .flex()
                .items_end()
                .gap_2()
                .child(body.flex_1().min_w_0())
                .children(actions)
                .into_any_element()
        } else {
            body.children(actions.map(|row| row.mt(px(if compact { 4.0 } else { 6.0 }))))
                .into_any_element()
        }
    }

    fn message_actions_and_plugins(
        &self,
        outer: Stateful<Div>,
        messages: &Messages<'_>,
        index: usize,
        row: &Row,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let Page {
            rows,
            tail_finished,
            ..
        } = messages.page;
        let TurnActions {
            ref summaries,
            can_fork_replies,
            ..
        } = messages.actions;
        let compact = self.preferences.compact;
        outer
            .when_some(summaries.get(&index), |outer, summary| {
                let fork = summary
                    .fork_reply_index
                    .filter(|_| can_fork_replies)
                    .and_then(|index| rows[index].reply_target())
                    .and_then(|(key, reply)| reply.entry_id.as_deref().map(|entry| (key, entry)));
                let copy = summary
                    .copy_reply_index
                    .and_then(|index| rows[index].reply_target());
                outer.child(self.turn_changes_panel(summary, cx)).children(
                    self.reply_actions(fork, copy, false, cx)
                        .map(|actions| actions.mt(px(if compact { 4.0 } else { 6.0 }))),
                )
            })
            .when_some(
                match row {
                    Row::User { text, .. } if index < rows.len() => {
                        self.plugin_message_menu(row.key(), text, cx)
                    }
                    Row::Assistant { source, .. } => {
                        self.plugin_message_menu(row.key(), source, cx)
                    }
                    _ => None,
                },
                |row, actions| row.child(actions),
            )
            .when(
                matches!(row, Row::Assistant { reply: Some(_), .. })
                    && match rows[index + 1..].iter().find(|row| {
                        !matches!(
                            row,
                            Row::Stopped { .. }
                                | Row::Notice {
                                    phase: NoticePhase::Status,
                                    ..
                                }
                        )
                    }) {
                        Some(row) => row.starts_turn(),
                        None => tail_finished,
                    },
                |outer| {
                    outer.children(self.plugin_items(
                        UiSlot::ConversationTurnAfter,
                        PluginInput {
                            instance: Some(row.key()),
                            ..PluginInput::default()
                        },
                        cx,
                    ))
                },
            )
    }
}
