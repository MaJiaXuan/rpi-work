//! Tool card summary, file links and activity status.

#[path = "detail.rs"]
mod detail;

use super::{
    Shell, desktop_plugins::Input as PluginInput, rich_text, tool_activity::tool_glyph, tool_files,
    tool_progress, tool_result, tool_timing,
};
use crate::icons::icon;
use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, px, relative};
use serde_json::Value;
use std::time::Instant;
use work_plugin_api::UiSlot;
use work_viewmodel::conversation::tool_display;
use work_viewmodel::conversation::transcript_view::ToolView;

use std::sync::Arc;
use tool_files::{FileButton, FileLocation};
use tool_result::ToolResult;

/// All detail tabs use the same resolved arguments, history and result.
struct ToolDetail<'a> {
    key: &'a str,
    block: &'a ToolView,
    history: &'a Arc<Vec<Value>>,
    arguments: &'a str,
    target: &'a str,
    file: Option<&'a FileLocation>,
    result: &'a ToolResult<'a>,
    project_link: bool,
    progress: Option<tool_progress::Progress>,
}

impl ToolDetail<'_> {
    fn raw_arguments(&self) -> bool {
        !matches!(self.arguments.trim(), "" | "{}")
    }

    fn has_output(&self) -> bool {
        !self.result.text.trim().is_empty()
            || self.result.image_result
            || !self.block.attachments.is_empty()
            || self.read_excerpt().is_some()
    }

    fn expandable(&self) -> bool {
        self.has_output()
            || matches!(self.block.status, "completed" | "failed")
            || self.result.diff.is_some()
            || self.result.shell.is_some()
            || self.raw_arguments()
            || self.progress.is_some()
    }

    fn progress_input(&self) -> PluginInput<'_> {
        let name = &self.block.name;
        let tool_key = name.strip_prefix("functions.").unwrap_or(name);
        PluginInput {
            instance: Some(self.key),
            tool: Some(tool_key),
            message: None,
        }
    }

    fn read_excerpt(&self) -> Option<&FileLocation> {
        self.file.filter(|_| {
            tool_display::is_read(&self.block.name)
                && self.result.captured_text(self.block).is_some()
        })
    }

    fn path(&self) -> &str {
        self.file.map_or(self.target, |file| &file.path)
    }
}

struct ToolLinks {
    preview_button: Option<Div>,
    project_file_button: Option<Div>,
}

struct ToolSummary<'a> {
    key: &'a str,
    group: Option<&'a str>,
    open: bool,
    expandable: bool,
    elapsed: Option<String>,
    status_items: Vec<AnyElement>,
}

impl Shell {
    pub(super) fn tool_card(
        &self,
        group: Option<&str>,
        key: &str,
        block: &ToolView,
        cx: &Context<Self>,
    ) -> AnyElement {
        let palette = &self.palette;
        let ToolView { name, status, .. } = block;
        let context = self.transcript.user_history.context.as_deref();
        let history = context.map_or(&self.transcript.history, |page| &page.messages);
        let arguments = block.display_arguments(history);
        let arguments = arguments.as_ref();
        let target = tool_display::target(name, arguments);
        let mut result = tool_result::ToolResult::present(block, history, arguments);
        let file = tool_files::FileLocation::from_call(name, arguments);
        let links = self.tool_links(block, &result, file.as_ref(), cx);
        let open = self.transcript.reading.is_open(
            self.session,
            key,
            block.skill_name.is_none()
                && (tool_result::show_read_preview(block)
                    || group.is_none()
                    || result.prefers_open()),
        );
        let timing = context
            .is_none()
            .then(|| self.runtime.tool_timings.get(&block.id))
            .flatten();
        let animate = matches!(timing, Some(tool_timing::ToolTiming::Running(_)));
        let elapsed = timing
            .and_then(|timing| timing.duration(Instant::now()))
            .map(tool_timing::format_elapsed);
        let progress = self.delegate_progress(block);
        let live_images = std::mem::take(&mut result.live_images);

        let detail_data = ToolDetail {
            key,
            block,
            history,
            arguments,
            target: &target,
            file: file.as_ref(),
            result: &result,
            project_link: links.project_file_button.is_some(),
            progress,
        };
        let expandable = detail_data.expandable();
        let (detail, detail_has_progress) = if open && expandable {
            let (view, meter) = self.tool_detail(&detail_data, live_images, cx);
            (Some(view), meter)
        } else {
            (None, false)
        };
        let status_items = self.tool_status(&detail_data, animate, detail_has_progress, cx);
        let summary = ToolSummary {
            key,
            group,
            open,
            expandable,
            elapsed,
            status_items,
        };
        let title = self.tool_title(block, target, file.as_ref(), links);
        div()
            .id(SharedString::from(key.to_owned()))
            .w_full()
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.bg)
            .child(self.tool_summary(summary, name, title, &result, cx))
            .children(detail)
            .when(matches!(*status, "completed" | "failed"), |card| {
                card.children(self.plugin_items(
                    UiSlot::ConversationToolResult,
                    PluginInput {
                        instance: Some(key),
                        tool: Some(name),
                        message: None,
                    },
                    cx,
                ))
            })
            .into_any_element()
    }

    fn tool_links(
        &self,
        block: &ToolView,
        result: &ToolResult<'_>,
        file: Option<&FileLocation>,
        cx: &Context<Self>,
    ) -> ToolLinks {
        let name = &block.name;
        let read_tool = tool_display::is_read(name);
        let edit_tool = tool_display::is_edit(name);
        let compact_file = read_tool || edit_tool;
        let captured_text = read_tool.then(|| result.captured_text(block)).flatten();
        let preview_button = file.and_then(|file| {
            if let Some(text) = captured_text {
                self.tool_file_button(
                    "tool-read-snapshot",
                    file,
                    FileButton::ReadSnapshot(text),
                    cx,
                )
            } else {
                let diff = result.diff.as_ref().filter(|_| edit_tool)?;
                self.tool_file_button("tool-edit-diff", file, FileButton::EditDiff(diff), cx)
            }
        });
        let project_file_button = file.and_then(|file| {
            let action = if preview_button.is_some() {
                FileButton::ProjectIcon
            } else if compact_file {
                FileButton::ProjectFilename
            } else {
                FileButton::ProjectLocation
            };
            self.tool_file_button("tool-file-link", file, action, cx)
        });

        ToolLinks {
            preview_button,
            project_file_button,
        }
    }

    fn tool_title(
        &self,
        block: &ToolView,
        target: String,
        file: Option<&FileLocation>,
        links: ToolLinks,
    ) -> Div {
        let name = &block.name;
        let ToolLinks {
            preview_button,
            project_file_button,
        } = links;
        let compact_file = tool_display::is_read(name) || tool_display::is_edit(name);
        let palette = &self.palette;
        let size = self.preferences.activity_size();
        let has_preview_button = preview_button.is_some();
        let has_file_button = has_preview_button || project_file_button.is_some();
        let tool_key = name.strip_prefix("functions.").unwrap_or(name);
        let title = if let Some(skill) = &block.skill_name {
            let action = self.tr(
                tool_display::skill_read_action(block.status_label, block.status == "failed"),
                match block.status {
                    "completed" => "skills",
                    "running" => "Reading skill",
                    "failed" => "Failed to read skill",
                    "cancelled" => "Skill read cancelled",
                    _ => "Read skill",
                },
            );
            format!("{action} · {skill}")
        } else {
            tool_key.to_owned()
        };
        let label = self.navigation_tooltip(
            self.text(title, size, palette.text)
                .id("tool-name")
                .font_family(rich_text::CODE_FONT)
                .line_clamp(1)
                .truncate(),
            name.to_owned(),
        );
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .max_w(if target.is_empty() {
                        relative(1.0)
                    } else {
                        relative(0.6)
                    })
                    .child(label),
            )
            .children(preview_button.map(|link| link.flex_1()))
            .children(project_file_button.map(|link| {
                if has_preview_button {
                    link.flex_none()
                } else {
                    link.flex_1()
                }
            }))
            .when(!has_file_button && !target.is_empty(), |row| {
                let (label, tooltip) = match file.filter(|_| compact_file) {
                    Some(file) => (file.filename().to_owned(), file.label()),
                    None => (target.clone(), target),
                };
                row.child(
                    self.navigation_tooltip(
                        self.text(label, 12.0, palette.muted)
                            .id("tool-target")
                            .flex_1()
                            .min_w_0()
                            .font_family(rich_text::CODE_FONT)
                            .line_clamp(1)
                            .truncate(),
                        tooltip,
                    ),
                )
            })
    }

    fn tool_summary(
        &self,
        summary: ToolSummary<'_>,
        name: &str,
        title: Div,
        result: &ToolResult<'_>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let ToolSummary {
            key,
            group,
            open,
            expandable,
            elapsed,
            status_items,
        } = summary;
        let palette = &self.palette;
        let size = self.preferences.activity_size();
        self.button("tool-summary", "")
            .w_full()
            .min_w_0()
            .justify_start()
            .h(px((size + 8.0).max(28.0)))
            .px_2()
            .gap(px(7.0))
            .tab_index(0)
            .tab_stop(
                expandable && self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
            )
            .when(!expandable, |button| button.cursor_default())
            .when(open && expandable, |button| {
                button
                    .rounded_b(px(0.0))
                    .bg(palette.subtle)
                    .border_b_1()
                    .border_color(palette.line)
            })
            .focus({
                let hover = palette.hover;
                move |button| button.bg(hover)
            })
            .child(icon(tool_glyph(name), 14.0, palette.muted).flex_none())
            .child(title)
            .when_some(
                result.diff.as_ref().filter(|diff| diff.is_observed()),
                |row, diff| row.child(self.tool_diff_counts(diff)),
            )
            .when(!status_items.is_empty(), |row| {
                row.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .children(status_items),
                )
            })
            .when_some(elapsed, |row, elapsed| {
                row.child(
                    self.text(elapsed, size - 2.0, palette.muted)
                        .font_family(rich_text::CODE_FONT)
                        .flex_none(),
                )
            })
            .when(expandable, |row| {
                row.child(
                    icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        11.0,
                        palette.muted,
                    )
                    .flex_none(),
                )
            })
            .when(expandable, |row| {
                row.on_click(cx.listener({
                    let group = group.map(str::to_owned);
                    let key = key.to_owned();
                    move |shell, _, _, cx| {
                        shell
                            .transcript
                            .reading
                            .set_open(shell.session, key.clone(), !open);
                        if !open && let Some(group) = &group {
                            shell
                                .transcript
                                .reading
                                .set_open(shell.session, group.clone(), true);
                        }
                        shell.schedule_reading_save(cx);
                        cx.notify();
                    }
                }))
            })
    }

    fn tool_status(
        &self,
        detail: &ToolDetail<'_>,
        animate: bool,
        detail_has_progress: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let progress = detail.progress;
        let status = detail.block.status;
        let running = status == "running";
        let progress_input = detail.progress_input();
        // Only the Result tab renders a meter. Keep progress visible on the other tabs.
        let status_progress =
            progress
                .filter(|_| running && !detail_has_progress)
                .map(|progress| tool_progress::Progress {
                    compact: true,
                    ..progress
                });
        let status_content = match status_progress {
            Some(meter) => vec![meter.render(self, Default::default()).into_any_element()],
            None if running && detail_has_progress => Vec::new(),
            None => vec![self.tool_state_icon(status, animate).into_any_element()],
        };
        self.plugin_tool_message_slot(
            work_plugin_api::slots::TOOL_MESSAGE_STATUS,
            progress_input,
            status_progress,
            status_content,
            cx,
        )
    }
}
