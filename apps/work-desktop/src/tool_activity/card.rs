//! Tool input, result, progress and file actions.

use super::{
    READING_WIDTH, Shell, desktop_plugins::Input as PluginInput, rich_text,
    tool_activity::tool_glyph, tool_files, tool_progress, tool_result, tool_timing,
};
use crate::icons::icon;
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px, relative};
use serde_json::Value;
use std::time::Instant;
use work_plugin_api::UiSlot;
use work_viewmodel::conversation::tool_display;
use work_viewmodel::conversation::transcript_view::ToolView;

impl Shell {
    pub(super) fn tool_card(
        &self,
        group: Option<&str>,
        key: &str,
        block: &ToolView,
        cx: &Context<Self>,
    ) -> AnyElement {
        use tool_files::FileButton;

        let palette = &self.palette;
        let size = self.preferences.activity_size();
        let ToolView {
            name,
            status,
            attachments,
            ..
        } = block;
        let shell_tool = tool_display::is_shell(name);
        let read_tool = tool_display::is_read(name);
        let edit_tool = tool_display::is_edit(name);
        let compact_file = read_tool || edit_tool;
        let context = self.transcript.user_history.context.as_deref();
        let history = context.map_or(&self.transcript.history, |page| &page.messages);
        let arguments = block.display_arguments(history);
        let arguments = arguments.as_ref();
        let target = tool_display::target(name, arguments);
        let mut result = tool_result::ToolResult::present(block, history, arguments);
        let file = tool_files::FileLocation::from_call(name, arguments);
        let has_attachments = result.image_result || !attachments.is_empty();
        let captured_text = read_tool.then(|| result.captured_text(block)).flatten();
        let preview_button = file.as_ref().and_then(|file| {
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
        let project_file_button = file.as_ref().and_then(|file| {
            let action = if preview_button.is_some() {
                FileButton::ProjectIcon
            } else if compact_file {
                FileButton::ProjectFilename
            } else {
                FileButton::ProjectLocation
            };
            self.tool_file_button("tool-file-link", file, action, cx)
        });
        let has_preview_button = preview_button.is_some();
        let has_file_button = has_preview_button || project_file_button.is_some();
        let read_excerpt = file.as_ref().filter(|_| captured_text.is_some());
        let open = self.transcript.reading.is_open(
            self.session,
            key,
            tool_result::show_read_preview(block) || group.is_none() || result.prefers_open(),
        );
        let timing = context
            .is_none()
            .then(|| self.runtime.tool_timings.get(&block.id))
            .flatten();
        let running = *status == "running";
        let animate = matches!(timing, Some(tool_timing::ToolTiming::Running(_)));
        let has_output =
            !result.text.trim().is_empty() || has_attachments || read_excerpt.is_some();
        let elapsed = timing
            .and_then(|timing| timing.duration(Instant::now()))
            .map(tool_timing::format_elapsed);
        let empty_result = !running && matches!(*status, "completed" | "failed") && !has_output;
        let has_raw_arguments = !matches!(arguments.trim(), "" | "{}");
        let tool_key = name.strip_prefix("functions.").unwrap_or(name);
        let progress = self.delegate_progress(block);
        let progress_input = PluginInput {
            instance: Some(key),
            tool: Some(tool_key),
            message: None,
        };
        let expandable = has_output
            || empty_result
            || result.diff.is_some()
            || result.shell.is_some()
            || has_raw_arguments
            || progress.is_some();
        let live_images = std::mem::take(&mut result.live_images);
        let label = self.navigation_tooltip(
            self.text(tool_key.to_owned(), size, palette.text)
                .id("tool-name")
                .font_family(rich_text::CODE_FONT)
                .line_clamp(1)
                .truncate(),
            name.clone(),
        );
        let mut detail_has_progress = false;
        let detail = (open && expandable).then(|| {
            use tool_result::Tab;

            let raw = result.raw_text(block);
            let has_raw_output = !raw.trim().is_empty();
            let available = Tab::ALL.into_iter().filter(|tab| match tab {
                Tab::Result => true,
                Tab::Arguments => has_raw_arguments,
                Tab::Raw => has_raw_output,
            });
            let active = available
                .clone()
                .rev()
                .find(|tab| {
                    self.transcript
                        .reading
                        .is_open(self.session, &tab.key(key), false)
                })
                .unwrap_or(Tab::Result);
            let (copy, copy_label) = match active {
                Tab::Arguments => (arguments, self.tr("复制参数", "Copy arguments")),
                _ => (raw, self.tr("复制输出", "Copy output")),
            };
            let toolbar = self.tool_detail_tabs(
                key,
                active,
                available,
                (!copy.trim().is_empty()).then_some((copy, copy_label)),
                cx,
            );
            let code_panel = || {
                div()
                    .min_w_0()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(palette.line)
                    .bg(palette.subtle)
                    .px_2()
                    .py_1()
            };
            let content = match active {
                Tab::Raw => code_panel().child(self.tool_output(
                    "tool-raw-result",
                    raw,
                    rich_text::ToolSyntax::Output,
                    true,
                )),
                Tab::Arguments => {
                    let (primary, other) = tool_detail_arguments(arguments, shell_tool, read_tool);
                    let syntax = if shell_tool {
                        rich_text::ToolSyntax::Shell
                    } else {
                        rich_text::ToolSyntax::Output
                    };
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(primary.as_deref().map(|value| {
                            code_panel().child(self.tool_output(
                                "tool-primary",
                                value,
                                syntax,
                                true,
                            ))
                        }))
                        .children(other.as_deref().map(|value| {
                            code_panel().child(self.tool_output(
                                "tool-arguments",
                                value,
                                rich_text::ToolSyntax::Output,
                                true,
                            ))
                        }))
                }
                Tab::Result => {
                    let structured = result.render_structured(self, block, history, arguments, cx);
                    let progress_items = self.plugin_tool_message_slot(
                        work_plugin_api::slots::TOOL_MESSAGE_PROGRESS,
                        progress_input,
                        progress,
                        progress
                            .into_iter()
                            .map(|progress| {
                                progress.render(self, Default::default()).into_any_element()
                            })
                            .collect(),
                        cx,
                    );
                    detail_has_progress = progress.is_some() && !progress_items.is_empty();
                    let show_empty = !has_output
                        && result.diff.is_none()
                        && progress_items.is_empty()
                        && structured.is_none();
                    let command = shell_tool
                        .then(|| tool_detail_arguments(arguments, true, false).0)
                        .flatten();
                    let output_syntax = if read_tool {
                        rich_text::ToolSyntax::File(
                            file.as_ref().map_or(target.as_str(), |file| &file.path),
                        )
                    } else {
                        rich_text::ToolSyntax::Output
                    };
                    let write_content = file
                        .as_ref()
                        .and_then(|_| tool_result::write_content(block, history, arguments));
                    let output = result.text.as_ref();
                    let shell_output = result.shell.as_ref();
                    let stderr = shell_output
                        .and_then(|output| output.stderr)
                        .filter(|text| !text.trim().is_empty());
                    let stdout = shell_output.and_then(|output| output.stdout);
                    let shell_empty =
                        shell_tool && *status == "completed" && output.trim() == "(no output)";
                    let text = stdout.unwrap_or(output);
                    let show_text = structured.is_none()
                        && read_excerpt.is_none()
                        && !(shell_empty && stdout.is_none())
                        && !text.trim().is_empty()
                        && !(stdout.is_none() && stderr == Some(text))
                        && write_content.as_deref() != Some(text);
                    let section_label = |label, color| {
                        self.text(label, size - 1.0, color)
                            .font_weight(FontWeight::MEDIUM)
                    };
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(progress_items)
                        .when(command.is_some(), |panel| {
                            panel.child(section_label(self.tr("命令", "Command"), palette.muted))
                        })
                        .children(command.as_deref().map(|value| {
                            code_panel()
                                .id("tool-command-panel")
                                .flex()
                                .items_start()
                                .gap_1()
                                .child(div().flex_1().min_w_0().child(self.tool_output(
                                    "tool-command",
                                    value,
                                    rich_text::ToolSyntax::Shell,
                                    true,
                                )))
                                .child(rich_text::CopyCode {
                                    code: SharedString::from(value.to_owned()),
                                    label: self.tr("复制命令", "Copy command"),
                                    icon_only: true,
                                    keyboard: self.navigation_keyboard_enabled()
                                        && self.layout.overlay.is_none(),
                                    palette: *palette,
                                })
                        }))
                        .children(
                            result
                                .diff
                                .as_ref()
                                .map(|diff| self.tool_diff_preview(diff)),
                        )
                        .when(*status == "completed" && structured.is_none(), |panel| {
                            panel.children(self.grep_file_links(name, arguments, output, cx))
                        })
                        .when(has_attachments, |panel| {
                            panel.child(
                                self.tool_attachment_cards(
                                    history,
                                    attachments,
                                    live_images,
                                    read_tool.then(|| {
                                        file.as_ref().map_or(target.as_str(), |file| &file.path)
                                    }),
                                    (read_tool && project_file_button.is_some())
                                        .then(|| self.tr("读取快照", "Read Snapshot")),
                                    READING_WIDTH,
                                ),
                            )
                        })
                        .when_some(read_excerpt, |panel, file| {
                            let first_line = file.line.unwrap_or(1);
                            let (excerpt, note) =
                                result.read_excerpt(block, history, arguments, first_line);
                            panel
                                .when(excerpt.is_empty(), |panel| {
                                    panel.child(code_panel().child(self.text(
                                        self.tr("空文件", "Empty file"),
                                        size,
                                        palette.muted,
                                    )))
                                })
                                .when(!excerpt.is_empty(), |panel| {
                                    panel.child(code_panel().child(self.tool_file_excerpt(
                                        "tool-read-excerpt",
                                        excerpt,
                                        &file.path,
                                        first_line,
                                    )))
                                })
                                .when(!note.is_empty(), |panel| {
                                    panel.child(self.text(
                                        note.to_owned(),
                                        size - 1.0,
                                        palette.muted,
                                    ))
                                })
                        })
                        .when(show_text, |panel| {
                            panel
                                .when(shell_tool, |panel| {
                                    let label = if stdout.is_some() {
                                        self.tr("标准输出", "Standard output")
                                    } else {
                                        self.tr("输出", "Output")
                                    };
                                    panel.child(section_label(label, palette.muted))
                                })
                                .child(code_panel().child(self.tool_output(
                                    "tool-result",
                                    text,
                                    output_syntax,
                                    result.image_result || !read_tool && !shell_tool,
                                )))
                        })
                        .when_some(stderr, |panel, text| {
                            panel
                                .child(section_label(
                                    self.tr("错误输出", "Standard error"),
                                    palette.danger,
                                ))
                                .child(code_panel().child(self.tool_output(
                                    "tool-stderr",
                                    text,
                                    rich_text::ToolSyntax::Output,
                                    false,
                                )))
                        })
                        .when_some(
                            shell_output.and_then(|output| output.exit_code),
                            |panel, code| {
                                let label = self.tr("退出码", "Exit code");
                                panel.child(self.text(
                                    format!("{label} {code}"),
                                    size - 1.0,
                                    if code == 0 {
                                        palette.muted
                                    } else {
                                        palette.danger
                                    },
                                ))
                            },
                        )
                        .when_some(
                            file.as_ref().zip(write_content.as_deref()),
                            |panel, (file, content)| {
                                panel
                                    .child(section_label(
                                        self.tr(
                                            "写入内容（调用参数）",
                                            "Written content (arguments)",
                                        ),
                                        palette.muted,
                                    ))
                                    .child(if content.is_empty() {
                                        code_panel().child(self.text(
                                            self.tr("空文件", "Empty file"),
                                            size,
                                            palette.muted,
                                        ))
                                    } else {
                                        code_panel().child(self.tool_file_excerpt(
                                            "tool-write-content",
                                            content,
                                            &file.path,
                                            1,
                                        ))
                                    })
                            },
                        )
                        .children(structured)
                        .when(
                            !running
                                && (show_empty || shell_empty)
                                && !show_text
                                && stderr.is_none()
                                && write_content.is_none(),
                            |panel| {
                                panel.child(self.text(
                                    self.tr("无输出", "No output"),
                                    size - 2.0,
                                    palette.muted,
                                ))
                            },
                        )
                }
            };
            div()
                .flex()
                .min_w_0()
                .flex_col()
                .gap_2()
                .px_2()
                .pb_2()
                .child(div().id("tool-detail-toolbar").child(toolbar))
                .child(content)
        });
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
        let status_items = self.plugin_tool_message_slot(
            work_plugin_api::slots::TOOL_MESSAGE_STATUS,
            progress_input,
            status_progress,
            status_content,
            cx,
        );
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
            .child(
                self.button("tool-summary", "")
                    .w_full()
                    .min_w_0()
                    .justify_start()
                    .h(px((size + 8.0).max(28.0)))
                    .px_2()
                    .gap(px(7.0))
                    .tab_index(0)
                    .tab_stop(
                        expandable
                            && self.navigation_keyboard_enabled()
                            && self.layout.overlay.is_none(),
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
                    .child(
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
                                let (label, tooltip) = match file.as_ref().filter(|_| compact_file)
                                {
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
                            }),
                    )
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
                                shell.transcript.reading.set_open(
                                    shell.session,
                                    key.clone(),
                                    !open,
                                );
                                if !open && let Some(group) = &group {
                                    shell.transcript.reading.set_open(
                                        shell.session,
                                        group.clone(),
                                        true,
                                    );
                                }
                                shell.schedule_reading_save(cx);
                                cx.notify();
                            }
                        }))
                    }),
            )
            .children(detail)
            .when(
                !running && matches!(*status, "completed" | "failed"),
                |card| {
                    card.children(self.plugin_items(
                        UiSlot::ConversationToolResult,
                        PluginInput {
                            instance: Some(key),
                            tool: Some(name),
                            message: None,
                        },
                        cx,
                    ))
                },
            )
            .into_any_element()
    }

    fn tool_detail_tabs(
        &self,
        key: &str,
        active: tool_result::Tab,
        tabs: impl IntoIterator<Item = tool_result::Tab>,
        copy: Option<(&str, &'static str)>,
        cx: &Context<Self>,
    ) -> Div {
        use tool_result::Tab;

        let palette = self.palette;
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .gap_1()
            .border_b_1()
            .border_color(palette.line)
            .children(tabs.into_iter().map(|tab| {
                let label = match tab {
                    Tab::Result => self.tr("结果", "Result"),
                    Tab::Arguments => self.tr("调用参数", "Arguments"),
                    Tab::Raw => self.tr("原始输出", "Raw output"),
                };
                let selected = tab == active;
                let button = self
                    .navigation_control(
                        self.button_frame(SharedString::from(tab.key("tab"))),
                        keyboard,
                    )
                    .rounded_b(px(0.0))
                    .border_0()
                    .border_b_2()
                    .when(selected, |button| button.border_color(palette.text))
                    .hover(move |button| button.bg(palette.hover))
                    .child(self.text(
                        label,
                        12.0,
                        if selected {
                            palette.text
                        } else {
                            palette.muted
                        },
                    ));
                button.on_click(cx.listener({
                    let arguments = Tab::Arguments.key(key);
                    let raw = Tab::Raw.key(key);
                    move |shell, _, _, cx| {
                        if !selected {
                            shell.transcript.reading.set_open(
                                shell.session,
                                arguments.clone(),
                                tab == Tab::Arguments,
                            );
                            shell.transcript.reading.set_open(
                                shell.session,
                                raw.clone(),
                                tab == Tab::Raw,
                            );
                            shell.schedule_reading_save(cx);
                            cx.notify();
                        }
                    }
                }))
            }))
            .child(div().flex_1())
            .children(copy.map(|(text, label)| rich_text::CopyCode {
                code: SharedString::from(text.to_owned()),
                label,
                icon_only: true,
                keyboard,
                palette,
            }))
    }
}
fn tool_detail_arguments(
    arguments: &str,
    shell: bool,
    read: bool,
) -> (Option<String>, Option<String>) {
    let arguments = arguments.trim();
    if matches!(arguments, "" | "{}") {
        return (None, None);
    }
    let Ok(mut value) = serde_json::from_str::<Value>(arguments) else {
        return (None, Some(arguments.to_owned()));
    };
    let keys: &[&str] = if shell {
        &["command", "cmd", "script"]
    } else if read {
        &[
            "path",
            "filePath",
            "file_path",
            "file",
            "directory",
            "paths",
        ]
    } else {
        &[]
    };
    let primary = value.as_object_mut().and_then(|object| {
        let key = keys.iter().find(|&&key| {
            object
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })?;
        match object.remove(*key) {
            Some(Value::String(value)) => Some(value),
            _ => None,
        }
    });
    let other = (primary.is_none() || !value.as_object().is_some_and(|object| object.is_empty()))
        .then(|| serde_json::to_string_pretty(&value).unwrap_or_else(|_| arguments.to_owned()));
    (primary, other)
}
