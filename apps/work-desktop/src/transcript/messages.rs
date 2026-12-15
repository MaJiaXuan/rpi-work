//! Conversation message actions, notices and failure recovery.

use super::{MESSAGE_ACTION_GROUP, ReplyActions, Shell};
use crate::icons::icon;
use gpui::{ClipboardItem, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use std::rc::Rc;
use work_client::NoticePhase;
use work_viewmodel::conversation::markdown;

impl Shell {
    pub(super) fn message_action(
        &self,
        id: impl Into<gpui::ElementId>,
        reveal_on_interaction: bool,
    ) -> gpui::Stateful<Div> {
        self.button(id, "")
            .w(px(24.0))
            .h(px(25.0))
            .px_0()
            .tab_index(0)
            .tab_stop(self.navigation_keyboard_enabled() && self.layout.overlay.is_none())
            .when(reveal_on_interaction, |button| {
                button
                    .opacity(0.0)
                    .group_hover(MESSAGE_ACTION_GROUP, |style| style.opacity(1.0))
            })
            .focus(|button| button.bg(self.palette.hover).opacity(1.0))
    }

    pub(super) fn reply_actions(
        &self,
        fork: Option<(&str, &str)>,
        copy: Option<(&str, &ReplyActions)>,
        progress: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        (fork.is_some() || copy.is_some()).then(|| {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .items_center()
                .gap(px(5.0))
                .when_some(fork, |actions, (key, entry)| {
                    actions.child(self.fork_message_button(key, entry, progress, cx))
                })
                .when_some(copy, |actions, (key, reply)| {
                    actions.child(self.copy_reply_button(key, reply.parts.clone(), progress))
                })
        })
    }

    fn copy_reply_button(
        &self,
        key: &str,
        parts: Vec<Rc<super::transcript_rows::MessageMarkdown>>,
        progress: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.navigation_tooltip(
            self.message_action(SharedString::from(format!("copy-reply/{key}")), progress)
                .child(icon("copy", 15.0, palette.muted))
                .on_click(move |_, _, cx| {
                    let text = parts
                        .iter()
                        .map(|part| part.copy_text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }),
            self.tr("复制回复", "Copy Reply"),
        )
    }
}
impl Shell {
    pub(super) fn transcript_notice(
        &self,
        key: &str,
        source: &str,
        phase: NoticePhase,
        view: &markdown::MarkdownView,
        keyboard: bool,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let status = match phase {
            NoticePhase::Started => self.tr("开始执行", "Started"),
            NoticePhase::Resumed => self.tr("继续执行", "Continuing"),
            NoticePhase::Continued => self.tr("自动继续", "Auto-continued"),
            NoticePhase::Status => self.tr("状态更新", "Status update"),
        };
        let label = format!("{source} · {status}");
        let open = self
            .transcript
            .reading
            .is_open(self.session, key, !phase.starts_turn());
        let has_details = !view.nodes.is_empty();
        let title = self
            .text(label, 12.0, palette.info)
            .font_weight(FontWeight::MEDIUM);
        let flag = icon("goal", 14.0, palette.info).flex_none();
        div()
            .min_w_0()
            .border_t_1()
            .border_color(palette.line)
            .pt_1()
            .child(if has_details {
                self.activity_disclosure("notice-details", key, open, cx)
                    .px_0()
                    .child(flag)
                    .child(title)
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        10.0,
                        palette.muted,
                    ))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(flag)
                    .child(title)
                    .into_any_element()
            })
            .when(has_details && open, |row| {
                row.child(
                    div()
                        .min_w_0()
                        .pl_5()
                        .pt_1()
                        .child(self.render_markdown(key, view, false, keyboard)),
                )
            })
    }

    pub(super) fn reply_failure(&self, key: &str, detail: &str, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let muted = palette.muted;
        let label = || {
            self.text(self.tr("回复生成失败", "Reply failed"), 13.0, palette.text)
                .font_weight(FontWeight::MEDIUM)
        };
        let badge = || icon("circle-alert", 15.0, palette.danger).flex_none();
        let open = self.transcript.reading.is_open(self.session, key, false);
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.danger.opacity(0.32))
            .bg(palette.danger.opacity(0.08))
            .px_3()
            .py_2()
            .child(if detail.trim().is_empty() {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(badge())
                    .child(label())
                    .into_any_element()
            } else {
                self.activity_disclosure("reply-failure", key, open, cx)
                    .h(px(22.0))
                    .px_0()
                    .gap_2()
                    .child(badge())
                    .child(label())
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        10.0,
                        muted,
                    ))
                    .into_any_element()
            })
            .when(open && !detail.trim().is_empty(), |row| {
                row.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(muted)
                        .child(self.selectable_message(detail)),
                )
            })
    }
}
