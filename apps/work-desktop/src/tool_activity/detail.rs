//! Expanded tool tabs and the sections of a structured result.

use super::{FileLocation, ToolDetail};
use crate::shell::{READING_WIDTH, Shell, rich_text, tool_result};
use gpui::{Context, Div, FontWeight, SharedString, div, prelude::*, px};
use serde_json::Value;
use work_viewmodel::conversation::tool_display;
use work_viewmodel::conversation::transcript_view::ToolView;

impl Shell {
    fn tool_code_panel(&self) -> Div {
        let palette = &self.palette;
        div()
            .min_w_0()
            .rounded(px(5.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.subtle)
            .px_2()
            .py_1()
    }

    pub(super) fn tool_detail(
        &self,
        detail: &ToolDetail<'_>,
        live_images: Vec<Value>,
        cx: &Context<Self>,
    ) -> (Div, bool) {
        let ToolDetail {
            key,
            block,
            result,
            arguments,
            ..
        } = *detail;
        let name = &block.name;
        let has_raw_arguments = detail.raw_arguments();
        let shell_tool = tool_display::is_shell(name);
        let read_tool = tool_display::is_read(name);
        let mut detail_has_progress = false;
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
        let content = match active {
            Tab::Raw => self.tool_code_panel().child(self.tool_output(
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
                        self.tool_code_panel().child(self.tool_output(
                            "tool-primary",
                            value,
                            syntax,
                            true,
                        ))
                    }))
                    .children(other.as_deref().map(|value| {
                        self.tool_code_panel().child(self.tool_output(
                            "tool-arguments",
                            value,
                            rich_text::ToolSyntax::Output,
                            true,
                        ))
                    }))
            }
            Tab::Result => {
                let (view, meter) = self.tool_result_panel(detail, live_images, cx);
                detail_has_progress = meter;
                view
            }
        };
        let panel = div()
            .flex()
            .min_w_0()
            .flex_col()
            .gap_2()
            .px_2()
            .pb_2()
            .child(div().id("tool-detail-toolbar").child(toolbar))
            .child(content);
        (panel, detail_has_progress)
    }

    fn tool_result_panel(
        &self,
        detail: &ToolDetail<'_>,
        live_images: Vec<Value>,
        cx: &Context<Self>,
    ) -> (Div, bool) {
        let ToolDetail {
            block,
            result,
            history,
            arguments,
            has_output,
            progress,
            ..
        } = *detail;
        let progress_input = detail.progress_input();
        let shell_tool = tool_display::is_shell(&block.name);
        let palette = &self.palette;
        let size = self.preferences.activity_size();
        let structured = result.render_structured(self, block, history, arguments, cx);
        let progress_items = self.plugin_tool_message_slot(
            work_plugin_api::slots::TOOL_MESSAGE_PROGRESS,
            progress_input,
            progress,
            progress
                .into_iter()
                .map(|progress| progress.render(self, Default::default()).into_any_element())
                .collect(),
            cx,
        );
        let detail_has_progress = progress.is_some() && !progress_items.is_empty();
        let show_empty = !has_output
            && result.diff.is_none()
            && progress_items.is_empty()
            && structured.is_none();
        let command = shell_tool
            .then(|| tool_detail_arguments(arguments, true, false).0)
            .flatten();
        let section_label = |label, color| {
            self.text(label, size - 1.0, color)
                .font_weight(FontWeight::MEDIUM)
        };
        let panel = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .children(progress_items)
            .when(command.is_some(), |panel| {
                panel.child(section_label(self.tr("命令", "Command"), palette.muted))
            })
            .children(command.as_deref().map(|value| {
                self.tool_code_panel()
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
            .map(|panel| {
                self.tool_result_files(panel, detail, live_images, structured.is_none(), cx)
            });
        let panel = self.tool_result_output(panel, detail, structured, show_empty);
        (panel, detail_has_progress)
    }

    fn tool_result_files(
        &self,
        panel: Div,
        detail: &ToolDetail<'_>,
        live_images: Vec<Value>,
        plain: bool,
        cx: &Context<Self>,
    ) -> Div {
        let ToolDetail {
            block,
            result,
            history,
            arguments,
            ..
        } = *detail;
        let palette = &self.palette;
        let size = self.preferences.activity_size();
        let ToolView {
            name,
            status,
            attachments,
            ..
        } = block;
        let read_tool = tool_display::is_read(name);
        let has_attachments = result.image_result || !attachments.is_empty();
        let output = result.text.as_ref();
        let read_excerpt = detail.read_excerpt();
        panel
            .when(*status == "completed" && plain, |panel| {
                panel.children(self.grep_file_links(name, arguments, output, cx))
            })
            .when(has_attachments, |panel| {
                panel.child(
                    self.tool_attachment_cards(
                        history,
                        attachments,
                        live_images,
                        read_tool.then(|| detail.path()),
                        (read_tool && detail.project_link)
                            .then(|| self.tr("读取快照", "Read Snapshot")),
                        READING_WIDTH,
                    ),
                )
            })
            .when_some(read_excerpt, |panel, file| {
                let first_line = file.line.unwrap_or(1);
                let (excerpt, note) = result.read_excerpt(block, history, arguments, first_line);
                panel
                    .when(excerpt.is_empty(), |panel| {
                        panel.child(self.tool_code_panel().child(self.text(
                            self.tr("空文件", "Empty file"),
                            size,
                            palette.muted,
                        )))
                    })
                    .when(!excerpt.is_empty(), |panel| {
                        panel.child(self.tool_code_panel().child(self.tool_file_excerpt(
                            "tool-read-excerpt",
                            excerpt,
                            &file.path,
                            first_line,
                        )))
                    })
                    .when(!note.is_empty(), |panel| {
                        panel.child(self.text(note.to_owned(), size - 1.0, palette.muted))
                    })
            })
    }

    fn tool_result_output(
        &self,
        panel: Div,
        detail: &ToolDetail<'_>,
        structured: Option<Div>,
        show_empty: bool,
    ) -> Div {
        let ToolDetail {
            block,
            result,
            history,
            arguments,
            file,
            ..
        } = *detail;
        let ToolView { name, status, .. } = block;
        let read_excerpt = detail.read_excerpt();
        let running = *status == "running";
        let palette = &self.palette;
        let size = self.preferences.activity_size();
        let shell_tool = tool_display::is_shell(name);
        let write_content = file
            .as_ref()
            .and_then(|_| tool_result::write_content(block, history, arguments));
        let output = result.text.as_ref();
        let shell_output = result.shell.as_ref();
        let stderr = shell_output
            .and_then(|output| output.stderr)
            .filter(|text| !text.trim().is_empty());
        let stdout = shell_output.and_then(|output| output.stdout);
        let shell_empty = shell_tool && *status == "completed" && output.trim() == "(no output)";
        let text = stdout.unwrap_or(output);
        let show_text = structured.is_none()
            && read_excerpt.is_none()
            && !(shell_empty && stdout.is_none())
            && !text.trim().is_empty()
            && !(stdout.is_none() && stderr == Some(text))
            && write_content.as_deref() != Some(text);
        let show_no_output = !running
            && (show_empty || shell_empty)
            && !show_text
            && stderr.is_none()
            && write_content.is_none();
        self.tool_text_output(
            panel,
            detail,
            show_text.then_some(text),
            stderr,
            stdout.is_some(),
        )
        .when_some(
            file.zip(write_content.as_deref()),
            |panel, (file, content)| self.tool_write_preview(panel, file, content),
        )
        .children(structured)
        .when(show_no_output, |panel| {
            panel.child(self.text(self.tr("无输出", "No output"), size - 2.0, palette.muted))
        })
    }

    fn tool_text_output(
        &self,
        panel: Div,
        detail: &ToolDetail<'_>,
        text: Option<&str>,
        stderr: Option<&str>,
        has_stdout: bool,
    ) -> Div {
        let result = detail.result;
        let name = &detail.block.name;
        let shell_output = result.shell.as_ref();
        let palette = &self.palette;
        let size = self.preferences.activity_size();
        let shell_tool = tool_display::is_shell(name);
        let read_tool = tool_display::is_read(name);
        let output_syntax = if read_tool {
            rich_text::ToolSyntax::File(detail.path())
        } else {
            rich_text::ToolSyntax::Output
        };
        let section_label = |label, color| {
            self.text(label, size - 1.0, color)
                .font_weight(FontWeight::MEDIUM)
        };
        panel
            .when_some(text, |panel, text| {
                panel
                    .when(shell_tool, |panel| {
                        let label = if has_stdout {
                            self.tr("标准输出", "Standard output")
                        } else {
                            self.tr("输出", "Output")
                        };
                        panel.child(section_label(label, palette.muted))
                    })
                    .child(self.tool_code_panel().child(self.tool_output(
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
                    .child(self.tool_code_panel().child(self.tool_output(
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
    }

    fn tool_write_preview(&self, panel: Div, file: &FileLocation, content: &str) -> Div {
        let palette = &self.palette;
        let size = self.preferences.activity_size();
        let section_label = |label, color| {
            self.text(label, size - 1.0, color)
                .font_weight(FontWeight::MEDIUM)
        };
        panel
            .child(section_label(
                self.tr("写入内容（调用参数）", "Written content (arguments)"),
                palette.muted,
            ))
            .child(if content.is_empty() {
                self.tool_code_panel().child(self.text(
                    self.tr("空文件", "Empty file"),
                    size,
                    palette.muted,
                ))
            } else {
                self.tool_code_panel().child(self.tool_file_excerpt(
                    "tool-write-content",
                    content,
                    &file.path,
                    1,
                ))
            })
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
