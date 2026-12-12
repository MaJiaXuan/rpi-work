use gpui::{Div, PathBuilder, canvas, div, point, prelude::*, px, relative};
use serde::Deserialize;
use serde_json::Value;
use work_core::DelegateProgress;
use work_plugin_api::ToolProgressStyle;
use work_viewmodel::conversation::transcript_view::ToolView;

use super::{Shell, rich_text::CODE_FONT};

fn reported_percent(output: &str, details: Option<&Value>) -> Option<u8> {
    #[derive(Deserialize)]
    struct Report {
        #[serde(rename = "progressPercent")]
        percent: u8,
    }
    details
        .and_then(work_core::api::events::progress_percent)
        .or_else(|| {
            let text = output.trim_start();
            if !text.starts_with('{') {
                return None;
            }
            let report = serde_json::from_str::<Report>(text).ok()?;
            (report.percent <= 100).then_some(report.percent)
        })
}

#[derive(Clone, Copy)]
pub(super) struct Progress {
    pub percent: u8,
    pub completed: bool,
    pub estimated: bool,
    pub compact: bool,
}

impl Progress {
    pub(super) fn resolve(
        name: &str,
        status: &str,
        output: &str,
        details: Option<&Value>,
        projected: Option<DelegateProgress>,
    ) -> Option<Self> {
        if name != "delegate_task" {
            return None;
        }
        let projected = projected.filter(|progress| match progress {
            DelegateProgress::Estimated(_) => status == "running",
            DelegateProgress::Reported(_) => matches!(status, "completed" | "failed"),
        });
        // The final event's details are authoritative even if its text contains an older value.
        let value = match projected {
            Some(value @ DelegateProgress::Reported(_)) => value,
            estimate => reported_percent(output, details)
                .map(DelegateProgress::Reported)
                .or(estimate)?,
        };
        let (percent, estimated) = match value {
            DelegateProgress::Estimated(p) => (p, true),
            DelegateProgress::Reported(p) => (p, false),
        };
        Some(Self {
            percent,
            estimated,
            completed: status == "completed",
            compact: false,
        })
    }

    fn label(self, style: ToolProgressStyle) -> String {
        if self.compact && style == ToolProgressStyle::Ring {
            self.percent.to_string()
        } else if self.estimated {
            format!("≈{}%", self.percent)
        } else {
            format!("{}%", self.percent)
        }
    }

    pub fn render(self, shell: &Shell, style: ToolProgressStyle) -> Div {
        let fraction = f32::from(self.percent) / 100.0;
        let compact_ring = self.compact && style == ToolProgressStyle::Ring;
        let track = if compact_ring {
            shell.palette.muted.opacity(0.32)
        } else {
            shell.palette.line
        };
        let color = if self.completed {
            shell.palette.success
        } else {
            shell.palette.info
        };
        let tooltip = if self.estimated {
            shell.tr("预计进度约", "Estimated progress")
        } else {
            shell.tr("工具上报的进度", "Progress reported by the tool")
        };
        let label = shell.navigation_tooltip(
            shell
                .text(
                    self.label(style),
                    if compact_ring { 10.0 } else { 11.0 },
                    color,
                )
                .id("tool-progress-value")
                .when(compact_ring, |label| {
                    label.size_full().flex().items_center().justify_center()
                })
                .font_family(CODE_FONT),
            format!("{tooltip} {}%", self.percent),
        );
        match style {
            ToolProgressStyle::Bar => {
                let bar = div()
                    .h(px(4.0))
                    .rounded_full()
                    .bg(track)
                    .overflow_hidden()
                    .child(div().h_full().w(relative(fraction)).bg(color));
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(!self.compact, |row| row.w_full())
                    .child(if self.compact {
                        bar.w(px(32.0))
                    } else {
                        bar.flex_1()
                    })
                    .child(label)
            }
            ToolProgressStyle::Ring => {
                let size = if self.compact { 24.0 } else { 46.0 };
                let stroke = if self.compact { 1.8 } else { 3.0 };
                let ring = div().size(px(size)).relative().child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let center = bounds.center();
                            let radius = (size - stroke) / 2.0;
                            let position = |turn: f32| {
                                let angle = turn * std::f32::consts::TAU;
                                center + point(px(radius * angle.sin()), px(-radius * angle.cos()))
                            };
                            let radii = point(px(radius), px(radius));
                            let make_arc = |turn: f32| {
                                let mut path = PathBuilder::stroke(px(stroke));
                                path.move_to(position(0.0));
                                if turn > 0.5 {
                                    path.arc_to(radii, px(0.0), false, true, position(0.5));
                                }
                                path.arc_to(radii, px(0.0), false, true, position(turn));
                                path.build().ok()
                            };
                            if let Some(path) = make_arc(1.0) {
                                window.paint_path(path, track);
                            }
                            if fraction > 0.0
                                && let Some(path) = make_arc(fraction)
                            {
                                window.paint_path(path, color);
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                );
                ring.flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(label)
            }
        }
    }
}

impl Shell {
    pub(super) fn delegate_progress(&self, block: &ToolView) -> Option<Progress> {
        let name = block.name.strip_prefix("functions.").unwrap_or(&block.name);
        if name != "delegate_task" {
            return None;
        }
        let context = self.transcript.user_history.context.as_deref();
        let history = context.map_or(&self.transcript.history, |page| &page.messages);
        let details = block
            .result_message
            .and_then(|index| history.get(index))
            .and_then(|message| message.get("details"));
        let projected = if context.is_none() && block.result_message.is_none() {
            self.runtime
                .frame
                .as_ref()
                .and_then(|frame| frame.projection.delegate_progress(&block.id))
        } else {
            None
        };
        Progress::resolve(name, block.status, &block.output, details, projected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_compact_rings_omit_the_percent_and_estimate_markers() {
        for percent in [0, 5, 48, 99, 100] {
            for estimated in [true, false] {
                let progress = Progress {
                    percent,
                    estimated,
                    completed: false,
                    compact: true,
                };
                let full = format!("{}{percent}%", if estimated { "≈" } else { "" });
                assert_eq!(progress.label(ToolProgressStyle::Ring), percent.to_string());
                assert_eq!(progress.label(ToolProgressStyle::Bar), full);
                let detail = Progress {
                    compact: false,
                    ..progress
                };
                assert_eq!(detail.label(ToolProgressStyle::Ring), full);
            }
        }
    }

    #[test]
    fn progress_uses_only_explicit_valid_percentages() {
        for (output, expected) in [
            (r#"{"progressPercent":0}"#, Some(0)),
            (r#"{"progressPercent":100}"#, Some(100)),
            (r#"{"progressPercent":101}"#, None),
            (r#"{"progressPercent":50.5}"#, None),
            (r#"{"progressPercent":"50"}"#, None),
            (r#"{"progressPercent":-1}"#, None),
            (r#"{"turns":2,"maxTurns":4}"#, None),
            ("Partial stream output", None),
        ] {
            assert_eq!(reported_percent(output, None), expected);
            assert!(Progress::resolve("other", "running", output, None, None).is_none());
        }
        assert_eq!(
            reported_percent("final output", Some(&json!({"progressPercent":75}))),
            Some(75)
        );
    }
    #[test]
    fn planned_and_observed_progress_keep_their_provenance() {
        let resolve = |status, output, projected| {
            Progress::resolve("delegate_task", status, output, None, projected)
                .map(|p| (p.percent, p.estimated, p.completed))
        };
        let estimate = Some(DelegateProgress::Estimated(32));
        let final_report = Some(DelegateProgress::Reported(88));
        assert_eq!(
            resolve("running", "Working", estimate),
            Some((32, true, false))
        );
        assert_eq!(
            resolve("running", r#"{"progressPercent":0}"#, estimate),
            Some((0, false, false))
        );
        assert_eq!(resolve("completed", "Done", estimate), None);
        assert_eq!(resolve("cancelled", "", estimate), None);
        assert_eq!(
            resolve("completed", r#"{"progressPercent":12}"#, final_report),
            Some((88, false, true))
        );
        assert_eq!(
            resolve("failed", "Stopped", final_report),
            Some((88, false, false))
        );
        assert_eq!(resolve("running", "", final_report), None);
    }
}
