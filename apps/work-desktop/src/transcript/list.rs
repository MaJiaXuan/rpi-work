//! Select a page and virtualize the conversation while preserving reading anchors.

#[path = "render.rs"]
mod render;

use super::{Row, Shell, question, settings, transcript, user_history};
use crate::icons::icon;
use gpui::{AnyElement, AnyView, Context, Window, div, prelude::*, px};
use std::collections::HashSet;
use std::rc::Rc;
use work_core::{RunPhase, SettlementOutcome};
use work_plugin_api::UiSlot;
use work_viewmodel::conversation::transcript_view::ActivityItem;

use super::turn_changes::Summary;
use gpui::{Bounds, Div, Pixels, ScrollHandle, Stateful};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

/// Consecutive measured rows share one layout element. Keep the exact offset
/// of each message inside it, including the original inter-message spacing.
#[derive(Default)]
struct Gap {
    child: usize,
    height: Pixels,
    rows: Vec<(Pixels, Pixels)>,
}

impl Gap {
    fn push(&mut self, spacing: Pixels, height: Pixels) {
        self.height += spacing;
        self.rows.push((self.height, height));
        self.height += height;
    }

    // Reading anchors, search and the next measurement all use logical rows.
    fn expand(gaps: &[Self], bounds: Vec<Bounds<Pixels>>) -> Vec<Bounds<Pixels>> {
        if gaps.is_empty() {
            return bounds;
        }
        let extra: usize = gaps.iter().map(|gap| gap.rows.len() - 1).sum();
        let mut rows = Vec::with_capacity(bounds.len() + extra);
        let mut gaps = gaps.iter().peekable();
        for (index, child) in bounds.into_iter().enumerate() {
            if let Some(gap) = gaps.next_if(|gap| gap.child == index) {
                for &(top, height) in &gap.rows {
                    let mut row = child;
                    row.origin.y += top;
                    row.size.height = height;
                    rows.push(row);
                }
            } else {
                rows.push(child);
            }
        }
        rows
    }
}

/// One source of truth for the rows and scroll position on the current page.
/// Queued messages are appended only to live pages, outside the durable rows.
struct Page<'a> {
    rows: &'a [Row],
    history: &'a Arc<Vec<Value>>,
    scroll: &'a ScrollHandle,
    reading: &'a transcript::Reading,
    highlight: Option<&'a str>,
    browsing: bool,
    show_live: bool,
    tail_finished: bool,
}

impl transcript::State {
    fn visible_page(
        &self,
        show_live: bool,
        show_current_stop: bool,
        run_finished: bool,
    ) -> Page<'_> {
        let browsing = self.user_history.browsing();
        let context = self.user_history.context.as_deref();
        let rows = if let Some(page) = context {
            page.rows.as_slice()
        } else if show_live && !browsing {
            match self.rows.as_slice() {
                [rows @ .., Row::Stopped { .. }] if !show_current_stop => rows,
                rows => rows,
            }
        } else {
            &[]
        };
        let (reading, scroll, history, highlight) = context.map_or(
            (
                &self.reading,
                &self.scroll,
                &self.history,
                &self.user_history.live_highlight,
            ),
            |page| (&page.reading, &page.scroll, &page.messages, &page.highlight),
        );
        let tail_finished = context.map_or(
            run_finished,
            user_history::ContextPage::ends_at_latest_message,
        );

        Page {
            rows,
            history,
            scroll,
            reading,
            highlight: highlight.as_deref(),
            browsing,
            show_live: show_live && !browsing && context.is_none(),
            tail_finished,
        }
    }
}

struct TurnActions {
    summaries: HashMap<usize, Summary>,
    copies_below_summary: HashSet<usize>,
    forks_below_summary: HashSet<usize>,
    can_fork_replies: bool,
}

impl TurnActions {
    fn new(summaries: HashMap<usize, Summary>, can_fork_replies: bool) -> Self {
        let copies_below_summary: HashSet<_> = summaries
            .values()
            .filter_map(|summary| summary.copy_reply_index)
            .collect();
        let forks_below_summary: HashSet<_> = summaries
            .values()
            .filter_map(|summary| summary.fork_reply_index)
            .collect();

        Self {
            summaries,
            copies_below_summary,
            forks_below_summary,
            can_fork_replies,
        }
    }

    fn can_fork(&self, index: usize) -> bool {
        self.can_fork_replies && !self.forks_below_summary.contains(&index)
    }

    fn can_copy(&self, index: usize) -> bool {
        !self.copies_below_summary.contains(&index)
    }
}

struct Messages<'a> {
    page: Page<'a>,
    actions: TurnActions,
    reading_width: f32,
    prompt_width: f32,
    keyboard: bool,
    fork_messages: bool,
    edit_messages: bool,
    progress_label: Option<&'static str>,
    compacting: bool,
}

impl Shell {
    // Plugin outlets are mounted during the workbench render pass.
    pub(super) fn uses_transcript_cache(&self) -> bool {
        self.session.is_some() && !self.desktop_plugins.has_transcript_outlets()
    }

    pub(super) fn transcript_element(
        &mut self,
        inset: f32,
        reading_width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.uses_transcript_cache() {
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
        let mut bounds = div().size_full();
        let messages =
            AnyView::from(self.transcript.view.clone()).cached(std::mem::take(bounds.style()));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .child(messages)
            .child(self.transcript.indicators.overlay(&self.status_clock))
            .into_any_element()
    }

    pub(super) fn transcript(
        &mut self,
        inset: f32,
        reading_width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
        let prompt_width = (reading_width * 0.88).min((reading_width * 0.68).max(320.0));
        let show_live = self.session.is_some() && self.session == self.transcript.session;
        let show_current_stop = self.runtime.frame.as_ref().is_none_or(|frame| {
            frame.projection.phase == RunPhase::Settled(SettlementOutcome::Interrupted)
        }) && !self.session.is_some_and(|index| self.queue.resuming(index));
        let run_finished = self.runtime.frame.as_ref().is_none_or(|frame| {
            matches!(
                frame.projection.phase,
                RunPhase::Ready | RunPhase::Settled(_)
            )
        }) && self.drafts.get(&self.draft_key()).is_none_or(|draft| {
            let pending = draft.pending();
            !pending.submitting && !pending.awaiting_reply
        });

        let page = self
            .transcript
            .visible_page(show_live, show_current_stop, run_finished);
        let Page {
            rows,
            history,
            browsing,
            tail_finished,
            ..
        } = page;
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
        let fork_messages = self.can_fork() && self.supports_message_fork();
        let edit_messages = self.can_edit_sent_message();
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let compacting = !browsing && self.session_is_compacting();
        let compaction_label = self.tr("正在压缩消息…", "Compacting messages…");
        let progress_label = if show_live
            && !browsing
            && !rows.is_empty()
            && self.runtime.waiting_for_frame()
            && self.runtime.load_error.is_none()
        {
            Some(self.tr("正在连接会话…", "Connecting to session…"))
        } else if compacting {
            Some(compaction_label)
        } else {
            (!browsing).then(|| self.reply_progress()).flatten()
        };
        let messages = Messages {
            page,
            actions: TurnActions::new(summaries, fork_messages && !browsing),
            reading_width,
            prompt_width,
            keyboard,
            fork_messages,
            edit_messages,
            progress_label,
            compacting,
        };
        let (transcript, has_messages) = self.transcript_viewport(
            &messages,
            (left_inset, inset),
            history_rail.is_some(),
            window,
            cx,
        );
        self.transcript_frame(
            transcript,
            history_rail,
            history_preview,
            &messages,
            has_messages,
            cx,
        )
    }

    fn transcript_viewport(
        &self,
        messages: &Messages<'_>,
        (left_inset, inset): (f32, f32),
        rail_visible: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> (Stateful<Div>, bool) {
        let Messages {
            ref page,
            reading_width,
            ..
        } = *messages;
        let Page {
            rows,
            scroll,
            reading,
            show_live,
            ..
        } = *page;
        let immediate = self.queue.immediate_rows().filter(|_| show_live);
        let has_messages = !rows.is_empty() || immediate.clone().next().is_some();
        let row_keys: Vec<_> = rows
            .iter()
            .chain(immediate.clone())
            .map(|row| (row.key().to_owned(), row.has_durable_key()))
            .collect();

        let measurement = self.measure_rows(messages, window, cx);
        let first = measurement.as_ref().map_or(0, |input| input.first);
        if first > 0 {
            window.request_animation_frame();
        }
        let heights = measurement.as_ref().map_or_else(Vec::new, |input| {
            reading.reusable_row_heights(scroll, input, &row_keys)
        });
        let placeholders = heights
            .iter()
            .enumerate()
            .skip(first)
            .filter_map(|(index, height)| height.map(|_| index - first))
            .collect::<Vec<_>>();
        let virtualized = first > 0 || !placeholders.is_empty();
        let reading_layout = reading.layout(
            scroll.clone(),
            row_keys,
            measurement,
            placeholders,
            rail_visible,
            cx.weak_entity(),
        );
        let reading_layout = self.transcript_search_layout(reading_layout, cx);
        let mut gaps = Vec::new();
        let mut rendered_rows = Vec::new();
        let mut gap = Gap::default();
        for (index, row) in rows.iter().chain(immediate).enumerate().skip(first) {
            let previous = index.checked_sub(1).and_then(|index| rows.get(index));
            let spacing = px(row.spacing_before(previous, self.preferences.compact));
            if let Some(&Some(height)) = heights.get(index) {
                row.release_markdown();
                gap.push(spacing, height);
                if !matches!(heights.get(index + 1), Some(Some(_))) {
                    gap.child = rendered_rows.len();
                    rendered_rows.push(div().flex_none().h(gap.height).into_any_element());
                    gaps.push(std::mem::take(&mut gap));
                }
            } else {
                rendered_rows.push(
                    self.message_row(messages, index, row, spacing, cx)
                        .into_any_element(),
                );
            }
        }
        let column = div()
            .on_children_prepainted(move |bounds, window, cx| {
                reading_layout(Gap::expand(&gaps, bounds), window, cx)
            })
            .flex()
            .flex_col()
            .flex_none()
            .w(px(reading_width))
            .mx_auto()
            .children(rendered_rows);
        let column = self.transcript_status(column, messages, has_messages, cx);
        // A streaming Markdown block can shrink (e.g. a link closes). GPUI
        // clamps the offset before prepaint, which would look like the user
        // scrolled back to the live edge. Keep just enough height for the
        // current view and one pixel of separation until the reply grows.
        let distance = scroll.max_offset().height + scroll.offset().y;
        let column = if show_live
            && !page.tail_finished
            && has_messages
            && distance > px(0.)
            && scroll.offset().y < px(0.)
            && let Some(previous) = scroll.bounds_for_item(0)
        {
            column.min_h(previous.size.height - (distance - px(1.)).max(px(0.)))
        } else {
            column
        };
        let mut transcript = self
            .scroll_region(messages, has_messages, virtualized, cx)
            .pl(px(left_inset))
            .pr(px(inset))
            .pt(px(if self.preferences.compact { 24.0 } else { 36.0 }))
            .pb(px(if self.preferences.compact { 18.0 } else { 28.0 }))
            .child(column);
        // Horizontal gestures over Markdown code and tables belong to their own scrollers.
        transcript.style().restrict_scroll_to_axis = Some(true);

        (transcript, has_messages)
    }

    fn measure_rows(
        &self,
        messages: &Messages<'_>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Rc<transcript::RowMeasurement>> {
        let Messages {
            ref page,
            ref actions,
            reading_width,
            keyboard,
            fork_messages,
            edit_messages,
            ..
        } = *messages;
        let Page {
            rows,
            show_live,
            reading,
            history,
            ..
        } = *page;
        let phase = &self.runtime.frame.as_ref()?.projection.phase;
        let font_size = self.preferences.font_size();
        let classic = self.preferences.classic;
        let compact = self.preferences.compact;
        (rows.len() >= 32
            && show_live
            && keyboard
            // The transcript itself owns arrow and page scrolling. Keep a
            // focused child mounted for keyboard interaction with its controls.
            && (!self.transcript.focus.contains_focused(window, cx)
                || self.transcript.focus.is_focused(window))
            && !self.desktop_plugins.has_transcript_outlets()
            && matches!(
                phase,
                RunPhase::Text | RunPhase::Tool | RunPhase::Ready | RunPhase::Settled(_)
            ))
        .then(|| {
            let stable = rows
                .iter()
                .enumerate()
                .map(|(index, row)| match row {
                    // Search previews add height and only exist on the active hit.
                    _ if self.transcript.search.active_row() == Some(index) => None,
                    Row::User {
                        durable_key: true,
                        attachments,
                        text,
                        view,
                        ..
                    } if attachments.is_empty() && !text.trim().is_empty() => {
                        Some(transcript::StableRow::User(Rc::downgrade(view)))
                    }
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
                            (actions.can_fork(index) && reply.entry_id.is_some())
                                || (reply.can_copy() && actions.can_copy(index))
                        }),
                    }),
                    // Reuse the measured group, including expanded read previews.
                    // In-flight tools, images and special cards can change independently.
                    Row::Activity { items, .. }
                        if items.iter().all(|item| match item {
                            ActivityItem::Note { key, .. } => {
                                !self.runtime.tool_timings.is_thinking(key)
                            }
                            ActivityItem::Tool { block, .. } => {
                                block.result_message.is_some()
                                    && matches!(block.status, "completed" | "failed")
                                    && block.attachments.is_empty()
                                    && block.skill_name.is_none()
                                    && !question::is_answer_result(block)
                            }
                        }) =>
                    {
                        Some(reading.activity_measurement(self.preferences.expand_tool_activity))
                    }
                    _ => None,
                })
                .collect();
            let mut input = transcript::RowMeasurement::new(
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
            );
            input.summaries = actions
                .summaries
                .iter()
                .map(|(&index, summary)| {
                    (
                        index,
                        transcript::SummaryLayout {
                            visible_files: summary.visible_files(reading, self.session),
                            reply_actions: summary.copy_reply_index.is_some()
                                || (actions.can_fork_replies && summary.fork_reply_index.is_some()),
                        },
                    )
                })
                .collect();
            if self.transcript.search.open {
                input.search_jump = self.transcript.search.jump_row();
            } else {
                input.first = reading.first_row(page.scroll, &input);
            }
            Rc::new(input)
        })
    }

    fn transcript_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.transcript.focus.is_focused(window) {
            return;
        }
        let key = &event.keystroke;
        let modifiers = key.modifiers;
        if modifiers.control || modifiers.alt || modifiers.shift || modifiers.platform {
            return;
        }
        let (reading, scroll) = self.transcript.user_history.context.as_deref().map_or(
            (&self.transcript.reading, &self.transcript.scroll),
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
            self.load_earlier_near_top(next, cx);
        }
        self.transcript.reading_keyboard_focus = true;
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn scroll_region(
        &self,
        messages: &Messages<'_>,
        has_messages: bool,
        virtualized: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let Page {
            browsing, scroll, ..
        } = messages.page;
        let palette = self.palette;
        let keyboard = messages.keyboard;
        div()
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
                    .on_key_down(cx.listener(Self::transcript_key_down))
            })
            .overflow_y_scroll()
            .track_scroll(scroll)
            .when(!browsing && has_messages, |region| {
                region.on_scroll_wheel(cx.listener(
                    move |shell, event: &gpui::ScrollWheelEvent, window, cx| {
                        let delta = event.delta.pixel_delta(window.line_height()).y;
                        if virtualized && delta != px(0.) {
                            shell.repaint_transcript(cx);
                        }
                        if delta > px(0.) {
                            shell.load_earlier_near_top(shell.transcript.scroll.offset().y, cx);
                        }
                    },
                ))
            })
    }

    fn transcript_status(
        &self,
        column: Div,
        messages: &Messages<'_>,
        has_messages: bool,
        cx: &Context<Self>,
    ) -> Div {
        let Messages {
            progress_label,
            compacting,
            ..
        } = *messages;
        let browsing = messages.page.browsing;
        let context = self.transcript.user_history.context.as_deref();
        let keyboard = messages.keyboard;
        let palette = self.palette;
        let compaction_label = self.tr("正在压缩消息…", "Compacting messages…");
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
        column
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
                            self.button("retry", self.tr("重新读取会话", "Reload Conversation"))
                                .tab_stop(keyboard)
                                .tab_index(0)
                                .focus(|button| button.bg(palette.hover))
                                .on_click(cx.listener(|shell, _, _, cx| {
                                    shell.change_session(shell.session, cx);
                                })),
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
            )
    }

    fn transcript_frame(
        &self,
        transcript: Stateful<Div>,
        history_rail: Option<Div>,
        history_preview: Option<AnyElement>,
        messages: &Messages<'_>,
        has_messages: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Page {
            reading,
            scroll,
            browsing,
            ..
        } = messages.page;
        let keyboard = messages.keyboard;
        let palette = self.palette;
        let scrollbar = reading.scrollbar(scroll, cx);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_actions_moved_to_a_summary_leave_only_the_other_actions_inline() {
        let mut actions = TurnActions::new(HashMap::new(), true);
        actions.copies_below_summary.insert(2);
        actions.forks_below_summary.insert(3);
        assert!(!actions.can_copy(2) && actions.can_fork(2));
        assert!(actions.can_copy(3) && !actions.can_fork(3));
        assert!(actions.can_copy(4) && actions.can_fork(4));
        let history = TurnActions::new(HashMap::new(), false);
        assert!(history.can_copy(4) && !history.can_fork(4));
    }
}
