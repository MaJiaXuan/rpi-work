//! Readable presentation of the Codemode execution summary.

use gpui::{Div, div, prelude::*, px};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Shell, icon,
    rich_text::{CODE_FONT, ReadingScroll, ToolSyntax},
    session_context::format_run_duration,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    status: String,
    result: Value,
    error: Option<String>,
    logs: Vec<Log>,
    calls: Vec<Call>,
    duration_ms: u64,
}

#[derive(Deserialize)]
struct Log {
    level: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Call {
    name: String,
    status: String,
    duration_ms: u64,
}

impl Summary {
    fn parse(output: &str) -> Option<Self> {
        let trimmed = output.trim();
        if trimmed.len() > 1024 * 1024 || !trimmed.starts_with('{') {
            return None;
        }
        let summary: Self = serde_json::from_str(trimmed).ok()?;
        (matches!(
            summary.status.as_str(),
            "completed" | "error" | "cancelled" | "timed_out" | "terminated"
        ) && summary.logs.len() <= 256
            && summary.calls.len() <= 128)
            .then_some(summary)
    }
}

pub(super) fn render(shell: &Shell, raw: &str) -> Option<Div> {
    let summary = Summary::parse(raw)?;
    Some(shell.codemode_output(&summary))
}

impl Shell {
    fn codemode_output(&self, summary: &Summary) -> Div {
        let palette = self.palette;
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let elapsed = |millis| format_run_duration(std::time::Duration::from_millis(millis));
        let result = match &summary.result {
            Value::String(text) if !text.trim().is_empty() => text.clone(),
            value => serde_json::to_string_pretty(value).unwrap_or_default(),
        };
        let heading = |label: &str, count: usize| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(self.text(label.to_owned(), 12.0, palette.text))
                .child(self.text(count.to_string(), 11.0, palette.muted))
        };
        let sections = [
            (
                "codemode-logs",
                self.tr("日志", "Logs"),
                summary.logs.len(),
                summary
                    .logs
                    .iter()
                    .map(|log| {
                        let (level, color) = match log.level.as_str() {
                            "warn" => (self.tr("警告", "WARN"), palette.warning),
                            "error" => (self.tr("错误", "ERROR"), palette.danger),
                            "info" => (self.tr("信息", "INFO"), palette.info),
                            "debug" => (self.tr("调试", "DEBUG"), palette.muted),
                            "log" => (self.tr("记录", "LOG"), palette.muted),
                            other => (other, palette.muted),
                        };
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .child(
                                self.text(level.to_owned(), 11.0, color)
                                    .w(px(48.0))
                                    .flex_none()
                                    .truncate(),
                            )
                            .child(
                                self.text(log.text.clone(), 12.0, palette.text)
                                    .min_w_0()
                                    .flex_1(),
                            )
                    })
                    .collect::<Vec<_>>(),
            ),
            (
                "codemode-calls",
                self.tr("子工具", "Tool calls"),
                summary.calls.len(),
                summary
                    .calls
                    .iter()
                    .enumerate()
                    .map(|(index, call)| {
                        let status = match call.status.as_str() {
                            "done" => "completed",
                            "error" => "failed",
                            other => other,
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .child(icon(
                                super::tool_activity::tool_glyph(&call.name),
                                13.0,
                                palette.muted,
                            ))
                            .child(
                                self.text(call.name.clone(), 12.0, palette.text)
                                    .min_w_0()
                                    .flex_1()
                                    .font_family(CODE_FONT)
                                    .truncate(),
                            )
                            .child(
                                div()
                                    .id(("codemode-call", index))
                                    .child(self.tool_state_icon(status, false)),
                            )
                            .child(
                                self.text(elapsed(call.duration_ms), 11.0, palette.muted)
                                    .w(px(52.0))
                                    .text_right()
                                    .flex_none(),
                            )
                    })
                    .collect::<Vec<_>>(),
            ),
        ];
        let section_frame = || div().min_w_0().rounded(px(5.0)).bg(palette.subtle);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .child(icon("clock", 13.0, palette.muted))
                    .child(
                        self.text(elapsed(summary.duration_ms), 11.0, palette.muted)
                            .font_family(CODE_FONT)
                            .flex_none(),
                    ),
            )
            .when_some(
                summary.error.as_deref().filter(|error| !error.is_empty()),
                |body, error| {
                    body.child(
                        div()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded(px(5.0))
                            .bg(palette.diff_remove_bg)
                            .child(self.tool_output(
                                "codemode-error",
                                error,
                                ToolSyntax::Output,
                                true,
                            )),
                    )
                },
            )
            .when(
                !summary.result.is_null() || summary.error.is_none(),
                |body| {
                    body.child(section_frame().px_2().py_1().child(self.tool_output(
                        "codemode-result",
                        &result,
                        ToolSyntax::Output,
                        true,
                    )))
                },
            )
            .children(
                sections
                    .into_iter()
                    .filter(|(_, _, count, _)| *count > 0)
                    .map(|(id, label, count, rows)| {
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .gap_1()
                            .child(heading(label, count))
                            .child(ReadingScroll {
                                id,
                                keyboard,
                                click_to_scroll: true,
                                focus: palette.info,
                                viewport: section_frame()
                                    .max_h(px(150.0))
                                    .border_1()
                                    .border_color(gpui::transparent_black())
                                    .child(div().flex().flex_col().min_w_0().children(rows)),
                            })
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_codemode_execution_summaries_without_consuming_native_output() {
        let output = r#"{"status":"completed","result":{"files":["theme.rs"]},"error":null,"logs":[{"level":"info","text":"Read theme"}],"calls":[{"name":"read","status":"done","durationMs":34}],"durationMs":38,"terminate":false,"isError":false}"#;
        let summary = Summary::parse(output).unwrap();
        assert_eq!(summary.result["files"][0], "theme.rs");
        assert_eq!(summary.logs[0].text, "Read theme");
        assert_eq!(summary.calls[0].name, "read");
        assert!(
            Summary::parse(r#"{"status":"completed","result":"promoted native text"}"#).is_none()
        );
        assert!(Summary::parse(&format!("{output}\npromoted text")).is_none());
    }
}
