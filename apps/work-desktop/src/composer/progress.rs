//! Live reply and tool status above the composer.

use super::{Shell, tool_activity::tool_glyph};
use crate::icons::icon;
use gpui::{Animation, AnimationExt, Context, Div, div, prelude::*, px};
use std::time::Duration;
use work_core::{ConnectionState, MessageBlock, RunPhase, ToolStatus};

impl Shell {
    pub(super) fn reply_progress(&self) -> Option<&'static str> {
        let frame = self.runtime.frame.as_ref()?;
        let run = &frame.projection;
        if run.connection != ConnectionState::Online || !frame.dialogs.is_empty() {
            return None;
        }
        let (chinese, english) = match run.phase {
            RunPhase::AwaitingInput | RunPhase::Cancelling => return None,
            RunPhase::Ready | RunPhase::Settled(_) => {
                let pending = self.drafts.get(&self.draft_key())?.pending();
                if !pending.submitting && !pending.awaiting_reply {
                    return None;
                }
                ("等待回复", "Waiting for reply")
            }
            RunPhase::Text => ("正在回复", "Responding"),
            RunPhase::AwaitingSettlement => ("正在收尾", "Finishing"),
            RunPhase::Accepted | RunPhase::Preparing | RunPhase::Tool => {
                ("等待回复", "Waiting for reply")
            }
        };
        Some(self.tr(chinese, english))
    }

    pub(super) fn reply_wait_indicator(
        &self,
        label: &'static str,
        animate: bool,
    ) -> gpui::Stateful<Div> {
        let color = self.palette.muted;
        self.navigation_tooltip(
            div()
                .id("reply-wait")
                .flex()
                .items_center()
                .gap_1()
                .children((0..3_u32).map(|index| {
                    let dot = div().size(px(4.0)).rounded_full().bg(color);
                    if animate {
                        dot.with_animation(
                            ("reply-wait-dot", index),
                            Animation::new(Duration::from_millis(1150)).repeat(),
                            move |dot, progress| {
                                let angle = (progress - index as f32 / 3.0) * std::f32::consts::TAU;
                                dot.opacity(0.55 + 0.45 * angle.cos())
                            },
                        )
                        .into_any_element()
                    } else {
                        dot.into_any_element()
                    }
                })),
            label,
        )
    }

    pub(super) fn composer_wait_indicator(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let frame = self.runtime.frame.as_ref()?;
        if self.session.is_none()
            || self.session != self.transcript.session
            || frame.projection.connection != ConnectionState::Online
        {
            return None;
        }

        let palette = self.palette;
        let badge = div()
            .id("composer-wait")
            .flex()
            .items_center()
            .justify_center()
            .gap_1()
            .ml_1()
            .mb_1()
            .w(px(42.0))
            .h(px(24.0))
            .rounded_full()
            .bg(palette.subtle);
        if !frame.dialogs.is_empty() {
            if frame
                .dialogs
                .iter()
                .all(|dialog| super::question::Question::preview(dialog).is_some())
            {
                return None;
            }
            return Some(self.pending_dialog_badge(badge, cx));
        }

        if self.session_is_compacting() {
            return None;
        }
        let label = self.reply_progress()?;
        if frame.projection.phase == RunPhase::Tool
            && let Some((name, output)) =
                frame
                    .projection
                    .blocks
                    .iter()
                    .rev()
                    .find_map(|block| match block {
                        MessageBlock::ToolCall {
                            name,
                            output,
                            status: ToolStatus::Running,
                            ..
                        } => Some((name, output)),
                        _ => None,
                    })
        {
            let state = if output.trim().is_empty() {
                self.tr("等待输出", "Waiting for output")
            } else {
                self.tr("工具运行中", "Tool running")
            };
            return Some(
                self.navigation_tooltip(
                    badge
                        .child(icon(tool_glyph(name), 14.0, palette.muted))
                        .child(icon("spinner", 12.0, palette.info).with_animation(
                            "composer-tool-spinner",
                            Animation::new(Duration::from_millis(800)).repeat(),
                            |ring, progress| {
                                ring.with_transformation(gpui::Transformation::rotate(
                                    gpui::radians(std::f32::consts::TAU * progress),
                                ))
                            },
                        )),
                    format!("{name} · {state}"),
                ),
            );
        }

        Some(badge.child(self.reply_wait_indicator(label, true)))
    }

    fn pending_dialog_badge(
        &self,
        badge: gpui::Stateful<Div>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let label = if self.pending_text_question().is_some() {
            self.tr("等待你的回答", "Waiting for your answer")
        } else {
            self.tr("等待审批回复", "Waiting for approval")
        };
        self.navigation_tooltip(
            badge
                .bg(palette.warning.opacity(0.13))
                .cursor_pointer()
                .tab_index(0)
                .tab_stop(self.navigation_keyboard_enabled() && self.layout.overlay.is_none())
                .focus(|badge| badge.bg(palette.warning.opacity(0.22)))
                .hover(|badge| badge.bg(palette.warning.opacity(0.22)))
                .child(icon("bell", 15.0, palette.warning))
                .on_click(cx.listener(|shell, _, window, cx| {
                    if shell.question.is_some() {
                        return;
                    }
                    if let Some(dialog) = shell.pending_text_question().cloned() {
                        shell.open_question(dialog, window, cx);
                    } else {
                        shell.approvals_focus.focus(window);
                        cx.notify();
                    }
                })),
            label,
        )
    }
}
