//! Resolve the tool output shown by the conversation card.

use std::{borrow::Cow, sync::Arc};

use gpui::{Context, Div, div, prelude::*, px};
use serde::Deserialize;
use serde_json::Value;
use work_viewmodel::conversation::{markdown, tool_display, transcript_view::ToolView};

use super::{Shell, codemode_output, message_attachments, tool_preview::ToolDiff};

#[path = "tool_search_result.rs"]
mod search;
#[path = "tool_workflow.rs"]
mod workflow;

type Renderer = for<'a> fn(&Shell, ToolOutput<'a>, &Context<Shell>) -> Option<Div>;

#[derive(Clone, Copy)]
struct ToolOutput<'a> {
    text: &'a str,
    details: Option<&'a Value>,
    arguments: &'a str,
    name: &'a str,
}

// A renderer may decline an output. The card then displays the original text.
const RENDERERS: &[(&str, Renderer)] = &[
    ("codemode", |shell, output, _| {
        codemode_output::render(shell, output.text)
    }),
    ("delegate_task", |shell, output, _| {
        render_delegation(shell, output.text)
    }),
    ("plan", workflow::render),
    ("todo", workflow::render),
    ("durable", workflow::render),
    ("grep", search::render),
    ("rg", search::render),
    ("find", search::render),
    ("glob", search::render),
    ("codegraph_search", search::render),
    ("search", search::render),
    ("websearch", search::render),
    ("web_search", search::render),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DelegationReport {
    kind: String,
    report: String,
    turn_limited: Option<bool>,
}

impl DelegationReport {
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 1024 * 1024 || !raw.trim_start().starts_with('{') {
            return None;
        }
        let value: Self = serde_json::from_str(raw).ok()?;
        (value.kind == "rpi-delegation").then_some(value)
    }
}

fn render_delegation(shell: &Shell, raw: &str) -> Option<Div> {
    let report = DelegationReport::parse(raw)?;
    let keyboard = shell.navigation_keyboard_enabled() && shell.layout.overlay.is_none();
    let palette = shell.palette;
    Some(
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .rounded(px(5.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.subtle)
            .p_2()
            .when(report.turn_limited == Some(true), |panel| {
                panel.child(shell.text(
                    shell.tr("已达到委托轮次上限", "Delegation reached its turn limit"),
                    12.0,
                    palette.warning,
                ))
            })
            .when(report.report.trim().is_empty(), |panel| {
                panel.child(shell.text(shell.tr("无报告", "No report"), 12.0, palette.muted))
            })
            .when(!report.report.trim().is_empty(), |panel| {
                panel.child(shell.user_message_text(
                    "delegation-report",
                    &markdown::present(&report.report),
                    keyboard,
                ))
            }),
    )
}

// The meter already presents this payload. Keep the original available in the raw tab.
fn only_progress(text: &str) -> bool {
    if text.len() > 128 || !text.trim_start().starts_with('{') {
        return false;
    }
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    value.as_object().is_some_and(|fields| fields.len() == 1)
        && work_core::api::events::progress_percent(&value).is_some()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Result,
    Arguments,
    Raw,
}

impl Tab {
    pub(super) const ALL: [Self; 3] = [Self::Result, Self::Arguments, Self::Raw];

    pub(super) fn key(self, tool: &str) -> String {
        let suffix = match self {
            Self::Result => "result",
            Self::Arguments => "arguments",
            Self::Raw => "raw",
        };
        format!("{tool}/{suffix}")
    }
}

pub(super) struct ToolResult<'a> {
    pub(super) text: Cow<'a, str>,
    pub(super) live_images: Vec<Value>,
    pub(super) image_result: bool,
    pub(super) diff: Option<Arc<ToolDiff>>,
    pub(super) shell: Option<ShellOutput<'a>>,
    renderer: Option<Renderer>,
}

pub(super) struct ShellOutput<'a> {
    pub(super) stdout: Option<&'a str>,
    pub(super) stderr: Option<&'a str>,
    pub(super) exit_code: Option<i64>,
}

impl<'a> ShellOutput<'a> {
    fn from_details(details: &'a Value) -> Option<Self> {
        let stdout = details.get("stdout").and_then(Value::as_str);
        let stderr = details.get("stderr").and_then(Value::as_str);
        let exit_code = details
            .get("exit_code")
            .and_then(Value::as_i64)
            .or_else(|| details.get("exitCode").and_then(Value::as_i64));
        (stdout.is_some() || stderr.is_some() || exit_code.is_some()).then_some(Self {
            stdout,
            stderr,
            exit_code,
        })
    }
}

pub(super) fn show_read_preview(block: &ToolView) -> bool {
    tool_display::is_read(&block.name)
        && (block.status == "completed"
            || block.status == "unknown" && block.result_message.is_some())
}

pub(super) fn has_tool_images(block: &ToolView, history: &[Value]) -> bool {
    if block.result_message.is_none() {
        return message_attachments::live_tool_has_images(&block.output);
    }
    block.attachments.iter().any(|reference| {
        reference
            .get(history)
            .is_some_and(work_core::api::events::has_image_content)
    })
}

pub(super) fn write_content<'a>(
    block: &ToolView,
    history: &'a [Value],
    arguments: &str,
) -> Option<Cow<'a, str>> {
    if block.status != "completed" || !tool_display::is_write(&block.name) {
        return None;
    }
    if let Some(content) = block
        .historical_arguments(history)
        .and_then(|arguments| arguments.get("content"))
        .and_then(Value::as_str)
    {
        return Some(Cow::Borrowed(content));
    }
    let mut arguments = serde_json::from_str::<Value>(arguments).ok()?;
    match arguments.get_mut("content")?.take() {
        Value::String(content) => Some(Cow::Owned(content)),
        _ => None,
    }
}

impl<'a> ToolResult<'a> {
    pub(super) fn present(block: &'a ToolView, history: &'a [Value], arguments: &str) -> Self {
        let name = block.name.as_str();
        let (mut text, live_images) = block
            .result_message
            .is_none()
            .then(|| message_attachments::live_tool_images(&block.output))
            .flatten()
            .map_or_else(
                || (Cow::Borrowed(block.output.as_str()), Vec::new()),
                |output| (Cow::Owned(output.text), output.blocks),
            );
        let image_result = !live_images.is_empty()
            || block.attachments.iter().any(|reference| {
                reference
                    .get(history)
                    .is_some_and(work_core::api::events::has_image_content)
            });
        let rendered_text = text.as_ref();
        let details = block
            .result_message
            .and_then(|index| history.get(index))
            .and_then(|message| message.get("details"));
        let observed_patch = tool_display::is_file_change(name)
            .then(|| {
                details
                    .and_then(|details| details.get("patch"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        (rendered_text.starts_with("diff --git ")
                            || rendered_text.starts_with("--- "))
                        .then_some(rendered_text)
                    })
            })
            .flatten();
        let observed_diff = observed_patch.and_then(ToolDiff::observed);
        let name_key = name.strip_prefix("functions.").unwrap_or(name);
        if observed_diff.is_some() && observed_patch == Some(rendered_text)
            || name_key == "delegate_task" && only_progress(rendered_text)
        {
            text = Cow::Borrowed("");
        }
        let renderer = RENDERERS
            .iter()
            .find_map(|&(kind, render)| (kind == name_key).then_some(render));
        Self {
            text,
            live_images,
            image_result,
            diff: observed_diff
                .or_else(|| ToolDiff::requested(name, arguments))
                .map(Arc::new),
            shell: details
                .filter(|_| tool_display::is_shell(name))
                .and_then(ShellOutput::from_details),
            renderer,
        }
    }

    pub(super) fn raw_text<'b>(&'b self, block: &'b ToolView) -> &'b str {
        let text = if self.image_result {
            self.text.as_ref()
        } else {
            &block.output
        };
        if text.trim().is_empty() {
            self.diff
                .as_deref()
                .and_then(ToolDiff::observed_source)
                .unwrap_or(text)
        } else {
            text
        }
    }

    pub(super) fn captured_text(&self, block: &ToolView) -> Option<&str> {
        // Structured files already have their own preview action in the result.
        (block.status == "completed" && !self.image_result && block.attachments.is_empty())
            .then_some(self.text.as_ref())
    }

    pub(super) fn read_excerpt(
        &self,
        block: &ToolView,
        history: &[Value],
        arguments: &str,
        first_line: u32,
    ) -> (&str, &str) {
        let text = self.text.as_ref();
        let truncated = block
            .result_message
            .and_then(|index| history.get(index))
            .and_then(|message| message.pointer("/details/truncation/content"))
            .and_then(Value::as_str);
        if let Some(content) = truncated
            && let Some(note) = text.strip_prefix(content)
        {
            return (&text[..content.len()], note.trim());
        }
        // A read with an explicit line limit can have a continuation note without truncation metadata.
        if let Some((excerpt, note)) = text.rsplit_once("\n\n[")
            && let Some((remaining, resume)) = note.split_once(" more lines in file. Use offset=")
            && let Some(resume) = resume.strip_suffix(" to continue.]")
            && remaining.parse::<u32>().is_ok_and(|count| count > 0)
            && let Ok(resume) = resume.parse::<u32>()
            && let Some(limit) = resume.checked_sub(first_line)
            && serde_json::from_str::<Value>(arguments)
                .ok()
                .and_then(|value| value["limit"].as_u64())
                == Some(u64::from(limit))
            && excerpt.lines().count() == limit as usize
        {
            return (excerpt, &text[excerpt.len() + 2..]);
        }
        (text, "")
    }

    pub(super) fn prefers_open(&self) -> bool {
        self.image_result || self.diff.is_some() || self.renderer.is_some()
    }

    pub(super) fn render_structured(
        &self,
        shell: &Shell,
        block: &ToolView,
        history: &[Value],
        arguments: &str,
        cx: &Context<Shell>,
    ) -> Option<Div> {
        let name = block.name.strip_prefix("functions.").unwrap_or(&block.name);
        if block.status != "completed" && !matches!(name, "codemode" | "delegate_task") {
            return None;
        }
        let details = block
            .result_message
            .and_then(|index| history.get(index))
            .and_then(|message| message.get("details"));
        (self.renderer?)(
            shell,
            ToolOutput {
                text: &self.text,
                details,
                arguments,
                name,
            },
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use work_core::{MessageBlock, ToolStatus};
    use work_viewmodel::{
        conversation::transcript_view::{self, ActivityItem, Part},
        transcript::TranscriptOrder,
    };

    fn tool(name: &str, output: &str) -> ToolView {
        let blocks = [MessageBlock::ToolCall {
            id: "call".into(),
            name: name.into(),
            arguments: "{}".into(),
            output: output.into(),
            status: ToolStatus::Completed,
        }];
        let rows = TranscriptOrder::default().update("fixture", &[], &blocks);
        let view = transcript_view::present(&rows, &[], &blocks, None, None, Default::default());
        let Ok([Part::Activity { items, .. }]) = <[Part; 1]>::try_from(view.parts) else {
            panic!("expected a tool card");
        };
        let Ok([ActivityItem::Tool { block, .. }]) = <[ActivityItem; 1]>::try_from(items) else {
            panic!("expected a single tool call");
        };
        block
    }

    #[test]
    fn richer_output_registration_preserves_the_raw_text_and_open_default() {
        let raw = r#"{"status":"completed","result":"ok","logs":[],"calls":[],"durationMs":1}"#;
        for name in ["codemode", "functions.codemode", "other"] {
            let block = tool(name, raw);
            let result = ToolResult::present(&block, &[], &block.arguments);
            assert_eq!(result.renderer.is_some(), name != "other");
            assert_eq!(result.prefers_open(), name != "other");
            assert_eq!(result.text, raw);
        }
        let block = tool("codemode", "Unstructured output");
        let result = ToolResult::present(&block, &[], &block.arguments);
        assert!(result.prefers_open());
        assert_eq!(result.text, "Unstructured output");
    }

    #[test]
    fn a_progress_only_payload_stays_available_as_raw_output() {
        for (raw, meter_only) in [
            (r#"{"progressPercent":0}"#, true),
            (r#"{"progressPercent":100}"#, true),
            (r#"{"progressPercent":101}"#, false),
            (r#"{"progressPercent":50,"notice":"reviewing"}"#, false),
        ] {
            let block = tool("functions.delegate_task", raw);
            let result = ToolResult::present(&block, &[], "{}");
            assert_eq!(result.text.is_empty(), meter_only);
            assert_eq!(result.raw_text(&block), raw);
        }
    }

    #[test]
    fn delegation_report_uses_native_fields_and_preserves_raw_output() {
        let raw = r#"{"kind":"rpi-delegation","report":"Reviewed the layout.\n\n- Sidebar","turnLimited":true}"#;
        let report = DelegationReport::parse(raw).unwrap();
        assert_eq!(report.report, "Reviewed the layout.\n\n- Sidebar");
        assert_eq!(report.turn_limited, Some(true));
        assert!(DelegationReport::parse(r#"{"kind":"other","report":"ok"}"#).is_none());
        assert!(DelegationReport::parse("Streaming a report").is_none());
        let block = tool("functions.delegate_task", raw);
        let result = ToolResult::present(&block, &[], &block.arguments);
        assert!(result.renderer.is_some());
        assert_eq!(result.raw_text(&block), raw);
    }

    #[test]
    fn observed_diff_consumes_only_an_output_that_it_can_display() {
        let patch = "--- a/test.rs\n+++ b/test.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let block = tool("edit", patch);
        let result = ToolResult::present(&block, &[], &block.arguments);
        assert!(result.prefers_open());
        assert!(result.diff.as_deref().is_some_and(ToolDiff::is_observed));
        assert!(result.text.is_empty());
        assert_eq!(result.raw_text(&block), patch);

        let bad_patch = "--- a/test.rs\n+++ b/test.rs\n@@ -1 +1 @@\n-old\n";
        let block = tool("edit", bad_patch);
        let result = ToolResult::present(&block, &[], &block.arguments);
        assert!(result.diff.is_none());
        assert_eq!(result.text, bad_patch);
    }

    #[test]
    fn shell_details_are_typed_and_do_not_change_raw_output() {
        let mut block = tool("functions.bash", "combined text");
        block.result_message = Some(0);
        let history = [json!({ "details": {
            "stdout": "output\n", "stderr": "error\n", "exit_code": 17
        }})];
        let result = ToolResult::present(&block, &history, "{}");
        let shell = result.shell.as_ref().unwrap();
        assert_eq!(shell.stdout, Some("output\n"));
        assert_eq!(shell.stderr, Some("error\n"));
        assert_eq!(shell.exit_code, Some(17));
        assert_eq!(result.raw_text(&block), "combined text");

        let block = tool("bash", r#"{"exit_code":17}"#);
        assert!(ToolResult::present(&block, &[], "{}").shell.is_none());
    }

    #[test]
    fn write_content_requires_completion_and_preserves_exact_input() {
        let mut block = tool("functions.Write", "Successfully wrote to theme.rs");
        let arguments = r#"{"path":"theme.rs","content":"first\r\nsecond\n"}"#;
        assert_eq!(
            write_content(&block, &[], arguments).as_deref(),
            Some("first\r\nsecond\n")
        );
        assert_eq!(
            write_content(&block, &[], r#"{"content":""}"#).as_deref(),
            Some("")
        );
        block.status = "failed";
        assert!(write_content(&block, &[], arguments).is_none());
    }

    #[test]
    fn completed_reads_open_inline_including_empty_files() {
        for output in [
            "",
            "source code",
            r#"{"type":"image","mimeType":"image/png","data":"fixture"}"#,
        ] {
            assert!(show_read_preview(&tool("read", output)));
        }
        let mut read = tool("read", "partial response");
        read.status = "running";
        assert!(!show_read_preview(&read));
        read.status = "unknown";
        assert!(!show_read_preview(&read));
        read.result_message = Some(0);
        assert!(show_read_preview(&read));
        assert!(!show_read_preview(&tool("write", "saved")));
    }

    #[test]
    fn read_excerpt_keeps_truncation_note_outside_numbered_source() {
        let mut block = tool("read", "line 18\nline 19\n\n[More lines available.]");
        block.result_message = Some(0);
        let history = [json!({ "details": { "truncation": { "content": "line 18\nline 19" } } })];
        let result = ToolResult::present(&block, &history, "{}");
        assert_eq!(
            result.read_excerpt(&block, &history, "{}", 18),
            ("line 18\nline 19", "[More lines available.]")
        );
        assert_eq!(result.raw_text(&block), block.output);

        let block = tool(
            "read",
            "line 18\nline 19\n\n[20 more lines in file. Use offset=20 to continue.]",
        );
        let result = ToolResult::present(&block, &[], "{}");
        assert_eq!(
            result.read_excerpt(&block, &[], r#"{"limit":2}"#, 18).0,
            "line 18\nline 19"
        );
        assert_eq!(
            result.read_excerpt(&block, &[], "{}", 18),
            (block.output.as_str(), "")
        );
    }

    #[test]
    fn live_images_are_separate_from_the_caption() {
        let image = json!({"type":"image","data":"fixture","mimeType":"image/png"});
        let raw = json!([{"type":"text","text":"Caption"}, image]).to_string();
        let block = tool("browser.screenshot", &raw);
        let result = ToolResult::present(&block, &[], &block.arguments);
        assert!(has_tool_images(&block, &[]));
        assert!(result.prefers_open());
        assert!(result.image_result);
        assert_eq!(result.live_images, [image]);
        assert_eq!(result.text, "Caption");
        assert_eq!(result.raw_text(&block), "Caption");
    }
}
