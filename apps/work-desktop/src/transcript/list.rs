//! Mount and virtualize the conversation, preserving reading anchors.

use super::{
    CONVERSATION_AVATAR_GAP, CONVERSATION_AVATAR_SIZE, MESSAGE_ACTION_GROUP, Row, Shell,
    desktop_plugins::Input as PluginInput, settings, tool_activity::activity_sections, transcript,
    user_history,
};
use crate::icons::icon;
use gpui::{AnyElement, AnyView, Context, FontWeight, SharedString, Window, div, prelude::*, px};
use std::collections::HashSet;
use std::rc::Rc;
use work_client::NoticePhase;
use work_core::{RunPhase, SettlementOutcome};
use work_plugin_api::UiSlot;

impl Shell {
    pub(super) fn transcript_element(
        &mut self,
        inset: f32,
        reading_width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Transcript plugin outlets are mounted during the workbench's render pass.
        if self.session.is_none() || self.desktop_plugins.has_transcript_outlets() {
            return self
                .transcript(inset, reading_width, window, cx)
                .into_any_element();
        }
        let geometry = (inset, reading_width);
        if self.transcript.view.read(cx).geometry != geometry {
            self.transcript.view.update(cx, |view, cx| {
                view.geometry = geometry;
                cx.notify();
            });
        }
        let mut bounds = div().flex_1().min_h_0().min_w_0().w_full();
        AnyView::from(self.transcript.view.clone())
            .cached(std::mem::take(bounds.style()))
            .into_any_element()
    }

    pub(super) fn transcript(
        &mut self,
        inset: f32,
        reading_width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        if self.empty_workbench() {
            return self
                .empty_workbench_view(cx)
                .children(self.plugin_group("plugin-home-cards", UiSlot::HomeCards, cx))
                .into_any_element();
        }
        self.refresh_turn_timings(cx);
        let (history_rail, history_preview) = self
            .user_history_rail(window, cx)
            .map_or((None, None), |(rail, preview)| (Some(rail), preview));
        let left_inset = if history_rail.is_some() { 3.0 } else { inset };
        let rail_width = history_rail
            .as_ref()
            .map_or(0.0, |_| user_history::HISTORY_RAIL_WIDTH);
        let reading_width = (reading_width - (rail_width + left_inset - inset)).max(0.0);
        let browsing = self.transcript.user_history.browsing();
        let context = self.transcript.user_history.context.as_deref();
        let font_size = self.preferences.font_size();
        let classic = self.preferences.classic;
        let compact = self.preferences.compact;
        let prompt_width = (reading_width * 0.88).min((reading_width * 0.68).max(320.0));
        let show_live = self.session.is_some() && self.session == self.transcript.session;
        let rows = if let Some(page) = context {
            page.rows.as_slice()
        } else if show_live && !browsing {
            let show_current_stop =
                self.runtime.frame.as_ref().is_none_or(|frame| {
                    frame.projection.phase == RunPhase::Settled(SettlementOutcome::Interrupted)
                }) && !self.session.is_some_and(|index| self.queue.resuming(index));
            match self.transcript.rows.as_slice() {
                [rows @ .., Row::Stopped { .. }] if !show_current_stop => rows,
                rows => rows,
            }
        } else {
            &[]
        };
        let (reading, scroll, history, highlight) = context.map_or(
            (
                &self.transcript.reading,
                &self.transcript.scroll,
                &self.transcript.history,
                &self.transcript.user_history.live_highlight,
            ),
            |page| (&page.reading, &page.scroll, &page.messages, &page.highlight),
        );
        let fork_messages = self.can_fork() && self.supports_message_fork();
        let edit_messages = self.can_edit_sent_message();
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let empty_text = if browsing {
            self.tr("本页暂无可显示的消息", "No messages to show on this page")
        } else {
            match (self.runtime.waiting_for_frame(), self.session) {
                (true, _) => self.tr("正在读取会话…", "Loading conversation…"),
                (false, Some(_)) => {
                    self.tr("此会话暂无消息", "This conversation has no messages yet")
                }
                (false, None) => {
                    self.tr("从侧栏选择会话", "Select a conversation from the sidebar")
                }
            }
        };
        let run_finished = self.runtime.frame.as_ref().is_none_or(|frame| {
            matches!(
                frame.projection.phase,
                RunPhase::Ready | RunPhase::Settled(_)
            )
        }) && self.drafts.get(&self.draft_key()).is_none_or(|draft| {
            let pending = draft.pending();
            !pending.submitting && !pending.awaiting_reply
        });
        let tail_finished = context.map_or(
            run_finished,
            user_history::ContextPage::ends_at_latest_message,
        );
        let project_root = self
            .project
            .and_then(|i| self.snapshot.projects.get(i))
            .map(|project| project.path.as_str())
            .unwrap_or_default();
        let summaries = self.runtime.turn_changes.summaries(
            rows,
            history,
            project_root,
            tail_finished && run_finished,
        );
        let copies_below_summary: HashSet<_> = summaries
            .values()
            .filter_map(|summary| summary.copy_reply_index)
            .collect();
        let forks_below_summary: HashSet<_> = summaries
            .values()
            .filter_map(|summary| summary.fork_reply_index)
            .collect();
        let can_fork_replies = fork_messages && !browsing;
        let immediate = self
            .queue
            .immediate_rows()
            .filter(|_| show_live && !browsing && context.is_none());
        let row_keys: Vec<_> = rows
            .iter()
            .chain(immediate.clone())
            .map(|row| (row.key().to_owned(), row.has_durable_key()))
            .collect();
        let measurement = (rows.len() >= 32
            && show_live
            && !browsing
            && keyboard
            && !self.transcript.search.open
            && !self.transcript.focus.contains_focused(window, cx)
            && !self.desktop_plugins.has_transcript_outlets()
            && self
                .runtime
                .frame
                .as_ref()
                .is_some_and(|frame| frame.projection.phase == RunPhase::Text))
        .then(|| {
            let collapsed_activity =
                !self.preferences.expand_tool_activity && !reading.any_open_activity(self.session);
            let stable = rows
                .iter()
                .enumerate()
                .map(|(index, row)| match row {
                    _ if summaries.contains_key(&index) => None,
                    Row::User {
                        durable_key: true,
                        attachments,
                        ..
                    } if attachments.is_empty() => Some(transcript::StableRow::User),
                    Row::Assistant {
                        durable_key: true,
                        streaming: false,
                        view,
                        attachments,
                        reply,
                        ..
                    } if attachments.is_empty() => Some(transcript::StableRow::Assistant {
                        view: Rc::downgrade(view),
                        progress: row.is_progress_reply(&rows[index + 1..]),
                        actions: reply.as_ref().is_some_and(|reply| {
                            (can_fork_replies
                                && !forks_below_summary.contains(&index)
                                && reply.entry_id.is_some())
                                || (reply.can_copy() && !copies_below_summary.contains(&index))
                        }),
                    }),
                    // Each closed section is one fixed-height disclosure button.
                    Row::Activity { items, .. } if collapsed_activity => Some(
                        transcript::StableRow::CollapsedActivity(activity_sections(items).count()),
                    ),
                    _ => None,
                })
                .collect();
            Rc::new(transcript::RowMeasurement::new(
                history,
                transcript::RowStyle {
                    width: reading_width,
                    font_size,
                    code_size: self.preferences.code_size(),
                    activity_size: self.preferences.activity_size(),
                    line_height: self.preferences.line_height(),
                    classic,
                    compact,
                    code_numbers: self.preferences.code_numbers,
                    avatars: [
                        self.conversation_avatar_visible(settings::AvatarRole::User),
                        self.conversation_avatar_visible(settings::AvatarRole::Assistant),
                    ],
                    fork_messages,
                    edit_messages,
                },
                stable,
            ))
        });
        let heights = measurement.as_ref().map_or_else(Vec::new, |input| {
            reading.reusable_row_heights(scroll, input, &row_keys)
        });
        let last_placeholder = heights.iter().rposition(Option::is_some);
        let reading_layout = reading.layout(
            scroll.clone(),
            row_keys,
            measurement,
            last_placeholder,
            history_rail.is_some(),
            cx.weak_entity(),
        );
        let scrollbar = reading.scrollbar(scroll, cx);
        let reading_layout = self.transcript_search_layout(reading_layout, cx);
        let active_find_row = self.transcript.search.active_row();
        let has_messages = !rows.is_empty() || immediate.clone().next().is_some();
        let compacting = !browsing && self.session_is_compacting();
        let compaction_label = self.tr("正在压缩消息…", "Compacting messages…");
        let progress_label = if compacting {
            Some(compaction_label)
        } else {
            (!browsing).then(|| self.reply_progress()).flatten()
        };
        let inline_progress =
            progress_label.filter(|_| !compacting && !self.preferences.expand_tool_activity);
        let visible_rows = rows.iter().chain(immediate);
        let rendered_rows = visible_rows.enumerate().map(|(index, row)| {
            let previous = index.checked_sub(1).and_then(|index| rows.get(index));
            let outer = div()
                .id(SharedString::from(row.key().to_owned()))
                .flex_none()
                .min_w_0()
                .mt(px(row.spacing_before(previous, compact)));
            if let Some(height) = heights.get(index).copied().flatten() {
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
            let prompt_width = prompt_width.min(message_width);
            let content = match row {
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
                    .when(!classic, |row| row.items_end())
                    .when(!text.trim().is_empty(), |row| {
                        row.child(
                            div()
                                .min_w_0()
                                .text_size(px(font_size))
                                .text_color(palette.text)
                                .child(self.user_message_text(key, view, keyboard))
                                .line_height(px(self.preferences.line_height()))
                                .when(!classic, |text| {
                                    text.max_w(px(prompt_width))
                                        .px(px(16.0))
                                        .py(px(if compact { 8.0 } else { 11.0 }))
                                        .rounded(px(16.0))
                                        .bg(palette.subtle)
                                })
                                .when(classic, |text| text.font_weight(FontWeight::MEDIUM)),
                        )
                    })
                    .when(!attachments.is_empty(), |row| {
                        row.child(self.attachment_cards(history, attachments, prompt_width))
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
                    view,
                    attachments,
                    reply,
                    ..
                } => {
                    let progress = row.is_progress_reply(&rows[index + 1..]);
                    let body = div()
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
                        .when(!attachments.is_empty(), |row| {
                            row.child(self.attachment_cards(history, attachments, message_width))
                        });
                    let actions = reply.as_ref().and_then(|reply| {
                        let fork = reply
                            .entry_id
                            .as_deref()
                            .filter(|_| can_fork_replies && !forks_below_summary.contains(&index))
                            .map(|entry| (key.as_str(), entry));
                        let copy = (!copies_below_summary.contains(&index) && reply.can_copy())
                            .then_some((key.as_str(), reply));
                        self.reply_actions(fork, copy, progress, cx)
                    });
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
                        body.children(
                            actions.map(|row| row.mt(px(if compact { 4.0 } else { 6.0 }))),
                        )
                        .into_any_element()
                    }
                }
                Row::Failure { key, detail } => {
                    self.reply_failure(key, detail, cx).into_any_element()
                }
                Row::Stopped { .. } => div()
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
                    .into_any_element(),
                Row::Activity { key, items } => self.activity_group(
                    key,
                    items,
                    inline_progress,
                    index + 1 == rows.len(),
                    history,
                    cx,
                ),
            };
            // Give wrapped text its final width during height measurement as well as paint.
            let message = div().flex_none().w(px(message_width)).child(content);
            let content = match user_avatar {
                Some(avatar) => div()
                    .flex()
                    .items_start()
                    .gap(px(CONVERSATION_AVATAR_GAP))
                    .when(!classic, |row| row.flex_row_reverse())
                    .child(avatar.mt_1())
                    .child(message),
                None => message,
            };
            outer
                .when(
                    active_find_row == Some(index) || highlight.as_deref() == Some(row.key()),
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
                .when_some(summaries.get(&index), |outer, summary| {
                    let fork = summary
                        .fork_reply_index
                        .filter(|_| can_fork_replies)
                        .and_then(|index| rows[index].reply_target())
                        .and_then(|(key, reply)| {
                            reply.entry_id.as_deref().map(|entry| (key, entry))
                        });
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
        });
        let mut transcript = div()
            .id("transcript")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .border_1()
            .border_color(gpui::transparent_black())
            .when((has_messages || browsing) && keyboard, |region| {
                region
                    .track_focus(&self.transcript.focus)
                    .tab_index(0)
                    .when(self.transcript.reading_keyboard_focus, |region| {
                        region.focus(|style| style.border_color(palette.info))
                    })
                    .on_key_down(
                        cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                            if !shell.transcript.focus.is_focused(window) {
                                return;
                            }
                            let key = &event.keystroke;
                            let modifiers = key.modifiers;
                            if modifiers.control
                                || modifiers.alt
                                || modifiers.shift
                                || modifiers.platform
                            {
                                return;
                            }
                            let (reading, scroll) =
                                shell.transcript.user_history.context.as_deref().map_or(
                                    (&shell.transcript.reading, &shell.transcript.scroll),
                                    |page| (&page.reading, &page.scroll),
                                );
                            let current = scroll.offset().y;
                            let bottom = -scroll.max_offset().height;
                            let line = px(24.0);
                            let page = (scroll.bounds().size.height - line).max(line);
                            let next = match key.key.as_str() {
                                "up" => current + line,
                                "down" => current - line,
                                "pageup" => current + page,
                                "pagedown" => current - page,
                                "home" => px(0.0),
                                "end" => bottom,
                                _ => return,
                            };
                            let next = next.clamp(bottom, px(0.0));
                            reading.scroll_to(scroll, next);
                            if matches!(key.key.as_str(), "up" | "pageup" | "home") {
                                shell.load_earlier_near_top(next, cx);
                            }
                            shell.transcript.reading_keyboard_focus = true;
                            window.prevent_default();
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
            })
            .overflow_y_scroll()
            .track_scroll(scroll)
            .when(!browsing && has_messages, |region| {
                region.on_scroll_wheel(cx.listener(
                    move |shell, event: &gpui::ScrollWheelEvent, window, cx| {
                        if event.delta.pixel_delta(window.line_height()).y > px(0.0) {
                            if last_placeholder.is_some() {
                                cx.notify();
                            }
                            shell.load_earlier_near_top(shell.transcript.scroll.offset().y, cx);
                        }
                    },
                ))
            })
            .pl(px(left_inset))
            .pr(px(inset))
            .pt(px(if compact { 24.0 } else { 36.0 }))
            .pb(px(if compact { 18.0 } else { 28.0 }))
            .child(
                div()
                    .on_children_prepainted(reading_layout)
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(reading_width))
                    .mx_auto()
                    .children(rendered_rows)
                    .when(
                        !browsing
                            && self
                                .runtime
                                .load_error
                                .as_deref()
                                .is_some_and(|detail| self.load_error_dismissed(detail)),
                        |column| {
                            column.child(
                                div().flex().child(
                                    self.button(
                                        "retry",
                                        self.tr("重新读取会话", "Reload Conversation"),
                                    )
                                    .tab_stop(keyboard)
                                    .tab_index(0)
                                    .focus(|button| button.bg(palette.hover))
                                    .on_click(cx.listener(
                                        |shell, _, _, cx| {
                                            shell.change_session(shell.session, cx);
                                        },
                                    )),
                                ),
                            )
                        },
                    )
                    .when(compacting, |column| {
                        column.child(
                            div()
                                .id("conversation-loading")
                                .h(px(28.0))
                                .flex()
                                .items_center()
                                .gap_2()
                                .px(px(4.0))
                                .child(self.reply_wait_indicator(compaction_label, false))
                                .child(self.text(
                                    compaction_label,
                                    self.preferences.activity_size(),
                                    palette.muted,
                                )),
                        )
                    })
                    .when(
                        (context.is_some() || !browsing && self.runtime.load_error.is_none())
                            && !has_messages
                            && progress_label.is_none(),
                        |column| column.child(self.text(empty_text, 14.0, palette.muted)),
                    ),
            );
        // Horizontal gestures over Markdown code and tables belong to their own scrollers.
        transcript.style().restrict_scroll_to_axis = Some(true);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(browsing, |region| {
                region.child(self.history_context_bar(cx))
            })
            .when(self.transcript.search.open, |region| {
                region.child(self.transcript_search_bar(cx))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(history_rail)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(transcript)
                            .when(has_messages, |column| column.child(scrollbar))
                            .children(self.earlier_history_status(cx)),
                    ),
            )
            .children(history_preview)
            .when(
                !browsing && has_messages && self.transcript.reading.later_content(),
                |region| {
                    region.child(
                        div()
                            .absolute()
                            .bottom(px(8.0))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                self.button("transcript-latest", "")
                                    .h(px(32.0))
                                    .px_3()
                                    .gap(px(5.0))
                                    .rounded_full()
                                    .bg(palette.bg)
                                    .border_1()
                                    .border_color(palette.strong_line)
                                    .shadow_md()
                                    .tab_index(0)
                                    .tab_stop(keyboard)
                                    .focus(|button| {
                                        button.bg(palette.hover).border_color(palette.muted)
                                    })
                                    .child(icon("chevron-down", 14.0, palette.muted))
                                    .child(self.text(
                                        self.tr("回到最新消息", "Jump to Latest Message"),
                                        12.0,
                                        palette.text,
                                    ))
                                    .on_click(cx.listener(
                                        |shell, event: &gpui::ClickEvent, window, cx| {
                                            shell.show_latest_messages();
                                            shell.transcript.reading_keyboard_focus =
                                                event.mouse_position().is_none();
                                            shell.transcript.focus.focus(window);
                                            cx.notify();
                                        },
                                    )),
                            ),
                    )
                },
            )
            .into_any_element()
    }
}
