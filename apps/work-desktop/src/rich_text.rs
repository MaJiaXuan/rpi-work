//! Native layout for the shared Markdown presentation tree.

use std::{ops::Range, time::Duration};

use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, FontStyle, FontWeight, HighlightStyle,
    IntoElement, MouseButton, RenderOnce, ScrollHandle, SharedString, StrikethroughStyle,
    StyledText, Task, TextAlign, TextRun, TextStyle, UnderlineStyle, Window, canvas,
    combine_highlights, div, point, prelude::*, px, relative,
};
use gpui_component::scroll::{Scrollbar, ScrollbarShow};
use work_viewmodel::conversation::{
    code_tokens,
    markdown::{CodeToken, Element as Tag, FileReference, MarkdownView, Node, safe_href},
};

use super::{
    Shell,
    message_attachments::ImagePolicy,
    text_selection::{
        LinkRef, LinkTarget, SelectableRegion, SelectionFragments, TextBlock, highlight_selection,
    },
};
use crate::{icons::icon, theme::Palette};

#[path = "mermaid.rs"]
mod mermaid;

#[cfg(target_os = "macos")]
pub(super) const CODE_FONT: &str = "Menlo";
#[cfg(target_os = "windows")]
pub(super) const CODE_FONT: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(super) const CODE_FONT: &str = "DejaVu Sans Mono";

enum MarkdownStyle {
    Answer,
    User,
    Preview,
    Body,
    Progress,
    Reasoning,
}

impl MarkdownStyle {
    fn images(&self) -> ImagePolicy {
        match self {
            Self::Answer => ImagePolicy::Answer,
            Self::Preview => ImagePolicy::Public,
            Self::User | Self::Body | Self::Progress | Self::Reasoning => ImagePolicy::LinksOnly,
        }
    }

    fn reply(progress: bool) -> Self {
        if progress { Self::Progress } else { Self::Body }
    }
}

impl Shell {
    pub(super) fn rich_answer(
        &self,
        key: &str,
        view: &MarkdownView,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let code_outlet = |language: &str, index, code| {
            let instance = format!("{key}/{index}/{language}");
            let input = super::desktop_plugins::Input {
                instance: Some(&instance),
                tool: Some(language),
                ..Default::default()
            };
            let mut elements = self.plugin_items_with_default(
                work_plugin_api::UiSlot::MarkdownCodeBlock,
                input,
                vec![code],
                cx,
            );
            elements.extend(self.plugin_items(
                work_plugin_api::UiSlot::MarkdownCodeAfter,
                input,
                cx,
            ));
            elements
        };
        self.render_markdown_with_code(
            key,
            view,
            MarkdownStyle::Answer,
            self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
            LinkTarget::Inspector,
            Some(Answer {
                key,
                shell: self,
                cx,
                code_outlet: &code_outlet,
            }),
        )
    }

    pub(super) fn render_markdown(
        &self,
        key: &str,
        view: &MarkdownView,
        progress: bool,
        keyboard: bool,
    ) -> impl IntoElement {
        self.render_markdown_with_code(
            key,
            view,
            MarkdownStyle::reply(progress),
            keyboard,
            LinkTarget::External,
            None,
        )
    }

    pub(super) fn preview_markdown(
        &self,
        key: &str,
        view: &MarkdownView,
        keyboard: bool,
    ) -> impl IntoElement {
        self.render_markdown_with_code(
            key,
            view,
            MarkdownStyle::Preview,
            keyboard,
            LinkTarget::External,
            None,
        )
    }

    pub(super) fn render_reasoning(&self, key: &str, source: &str) -> impl IntoElement {
        let view = work_viewmodel::conversation::markdown::present(source);
        self.render_markdown_with_code(
            key,
            &view,
            MarkdownStyle::Reasoning,
            self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
            LinkTarget::Inspector,
            None,
        )
    }

    fn render_markdown_with_code(
        &self,
        key: &str,
        view: &MarkdownView,
        style: MarkdownStyle,
        keyboard: bool,
        link_target: LinkTarget,
        answer: Option<Answer<'_>>,
    ) -> gpui::Stateful<Div> {
        let index = std::cell::Cell::new(0);
        let (font_size, line_height, spacing) = if matches!(style, MarkdownStyle::Reasoning) {
            (
                self.preferences.activity_size(),
                self.preferences.line_height() - 2.0,
                6.0,
            )
        } else {
            (
                self.preferences.font_size(),
                self.preferences.line_height(),
                if self.preferences.compact { 10.0 } else { 15.0 },
            )
        };
        let selection = SelectableRegion::new(
            self.palette,
            self.tr("在默认浏览器中打开", "Open in Default Browser"),
            |fragments| {
                let render = Markdown {
                    palette: self.palette,
                    font_size,
                    code_size: self.preferences.code_size(),
                    code_numbers: self.preferences.code_numbers,
                    wrap_code: self.preferences.wrap_code,
                    keyboard,
                    keyboard_focus: self.transcript.reading_keyboard_focus,
                    spacing,
                    fragments: fragments.with_link_target(link_target),
                    preview_images: style.images(),
                    diagram_locale: matches!(style, MarkdownStyle::Answer | MarkdownStyle::User)
                        .then_some(self.preferences.locale),
                    answer,
                    code_index: &index,
                };
                render
                    .blocks(&view.nodes, render.spacing)
                    .into_any_element()
            },
        );
        div()
            .id(SharedString::from(key.to_owned()))
            .min_w_0()
            .text_color(match style {
                MarkdownStyle::Body
                | MarkdownStyle::Answer
                | MarkdownStyle::User
                | MarkdownStyle::Preview => self.palette.text,
                MarkdownStyle::Progress | MarkdownStyle::Reasoning => self.palette.muted,
            })
            .text_size(px(font_size))
            .line_height(px(line_height))
            .child(selection)
            .when(view.plain, |answer| {
                answer.child(self.text("内容较复杂，已按原文显示。", 12.0, self.palette.muted))
            })
    }

    pub(super) fn selectable_message(&self, text: &str) -> impl IntoElement {
        selectable_plain(text, self.palette)
    }

    pub(super) fn user_message_text(
        &self,
        key: &str,
        view: &MarkdownView,
        keyboard: bool,
    ) -> impl IntoElement {
        self.render_markdown_with_code(
            key,
            view,
            MarkdownStyle::User,
            keyboard,
            LinkTarget::Inspector,
            None,
        )
    }

    pub(super) fn tool_output(
        &self,
        id: &'static str,
        source: &str,
        syntax: ToolSyntax<'_>,
    ) -> impl IntoElement {
        self.render_tool_output(id, source, syntax, None)
    }

    pub(super) fn tool_file_excerpt(
        &self,
        id: &'static str,
        source: &str,
        path: &str,
        first_line: u32,
    ) -> impl IntoElement {
        self.render_tool_output(id, source, ToolSyntax::File(path), Some(first_line))
    }

    fn render_tool_output(
        &self,
        id: &'static str,
        source: &str,
        syntax: ToolSyntax<'_>,
        first_line: Option<u32>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let wrap = self.preferences.wrap_code;
        let display = source
            .strip_suffix("\r\n")
            .or_else(|| source.strip_suffix('\n'))
            .unwrap_or(source);
        let display = SharedString::from(
            if matches!(syntax, ToolSyntax::File(_)) && display.contains("\r\n") {
                display.replace("\r\n", "\n")
            } else {
                display.to_owned()
            },
        );
        let lines = first_line.and_then(|first| {
            let count = display
                .bytes()
                .filter(|&byte| byte == b'\n')
                .take(10_000)
                .count();
            let last = first.checked_add(count as u32)?;
            (!display.is_empty() && count < 10_000).then_some(first as usize..=last as usize)
        });
        let numbers = if wrap {
            None
        } else {
            lines.as_ref().map(|lines| {
                let digits = lines.end().to_string().len();
                lines
                    .clone()
                    .map(|line| format!("{line:>digits$}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        };
        let wrapped_numbers = lines.filter(|_| wrap).map(|lines| (lines, palette.muted));
        let highlights = tool_highlights(&display, syntax, palette);
        ReadingScroll {
            id,
            keyboard: self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
            click_to_scroll: true,
            focus: palette.info,
            viewport: div()
                .debug_selector(|| id.into())
                .flex()
                .items_start()
                .w_full()
                .min_w_0()
                .max_h(px(320.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(gpui::transparent_black())
                .font_family(CODE_FONT)
                .text_color(palette.text)
                .text_size(px(self.preferences.code_size()))
                .line_height(px(self.preferences.code_size() * 1.5))
                .when(wrap, |viewport| viewport.whitespace_normal())
                .when(!wrap, |viewport| viewport.whitespace_nowrap())
                .children(numbers.map(|numbers| {
                    div()
                        .flex_none()
                        .mr_2()
                        .pr_2()
                        .border_r_1()
                        .border_color(palette.line)
                        .text_color(palette.muted)
                        .child(numbers)
                }))
                .child(
                    div()
                        .debug_selector(|| format!("{id}-content"))
                        .when(wrap, |text| text.flex_1().min_w_0())
                        .when(!wrap, |text| text.flex_none())
                        .child(SelectableRegion::new(
                            palette,
                            self.tr("在默认浏览器中打开", "Open in Default Browser"),
                            |fragments| {
                                SelectableCode {
                                    text: display,
                                    block: TextBlock::Code,
                                    highlights,
                                    fragments,
                                    wrapped_numbers,
                                }
                                .into_any_element()
                            },
                        )),
                ),
        }
    }
}

pub(super) fn selectable_plain(text: &str, palette: Palette) -> impl IntoElement {
    SelectableRegion::new(palette, "Open in Default Browser", |fragments| {
        SelectableCode {
            text: text.to_owned().into(),
            block: TextBlock::Plain,
            highlights: Vec::new(),
            fragments,
            wrapped_numbers: None,
        }
        .into_any_element()
    })
}

#[derive(Clone, Copy)]
pub(super) enum ToolSyntax<'a> {
    Output,
    Shell,
    File(&'a str),
}

fn detected_code_language(text: &str) -> &str {
    let text = text.trim_start();
    if text.starts_with("diff --git ")
        || text.starts_with("*** Begin Patch\n")
        || text.starts_with("*** Begin Patch\r\n")
        || (text.starts_with("--- ")
            && text
                .lines()
                .nth(1)
                .is_some_and(|line| line.starts_with("+++ ")))
    {
        "diff"
    } else if text.len() <= 64 * 1024
        && text.starts_with(['{', '['])
        && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
    {
        "json"
    } else {
        "text"
    }
}

fn tool_highlights(
    source: &str,
    syntax: ToolSyntax<'_>,
    palette: Palette,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let tokens = match syntax {
        ToolSyntax::Shell => code_tokens::tokenize(source, "shell"),
        ToolSyntax::File(path) => code_tokens::tokenize_path(source, path),
        ToolSyntax::Output => code_tokens::tokenize(source, detected_code_language(source)),
    };
    code_highlights(
        tokens.into_iter().map(|token| (token.text, token.class)),
        source.len(),
        palette,
    )
}

fn code_highlights<'a>(
    tokens: impl IntoIterator<Item = (&'a str, &'static str)>,
    display_len: usize,
    palette: Palette,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut offset = 0;
    tokens
        .into_iter()
        .filter_map(|(text, class)| {
            let start = offset;
            offset += text.len();
            let end = offset.min(display_len);
            if class.is_empty() || start >= end {
                return None;
            }
            let color = match class {
                "code-token-keyword" | "code-token-diff-meta" => palette.markdown_keyword,
                "code-token-number" | "code-token-literal" => palette.warning,
                "code-token-function" | "code-token-type" => palette.info,
                "code-token-diff-add" => palette.success,
                "code-token-diff-remove" => palette.danger,
                class => palette.code_token(class),
            };
            Some((
                start..end,
                HighlightStyle {
                    color: Some(color),
                    ..Default::default()
                },
            ))
        })
        .collect()
}

type CodeOutlet<'a> = dyn Fn(&str, usize, AnyElement) -> Vec<AnyElement> + 'a;

struct Answer<'a> {
    key: &'a str,
    shell: &'a Shell,
    cx: &'a Context<'a, Shell>,
    code_outlet: &'a CodeOutlet<'a>,
}

struct Markdown<'a> {
    palette: Palette,
    font_size: f32,
    code_size: f32,
    code_numbers: bool,
    wrap_code: bool,
    keyboard: bool,
    keyboard_focus: bool,
    preview_images: ImagePolicy,
    diagram_locale: Option<super::settings::Locale>,
    spacing: f32,
    fragments: SelectionFragments,
    answer: Option<Answer<'a>>,
    code_index: &'a std::cell::Cell<usize>,
}

impl Markdown<'_> {
    fn blocks(&self, nodes: &[Node], gap: f32) -> Div {
        let mut column = div().flex().flex_col().min_w_0();
        if let Some(card) = super::message_attachments::markdown_link(
            nodes,
            self.palette,
            self.keyboard,
            self.preview_images,
        ) {
            return column.child(card);
        }
        let mut inline_start = 0;
        for (index, node) in nodes.iter().enumerate() {
            if let Some(block) = self.block(node) {
                if inline_start < index {
                    column = column.child(
                        div()
                            .mt(px(block_gap(nodes, inline_start, gap)))
                            .child(self.inline(&nodes[inline_start..index])),
                    );
                }
                column = column.child(
                    div()
                        .id(("block", index))
                        .debug_selector(|| format!("markdown-block-{index}"))
                        .min_w_0()
                        .mt(px(block_gap(nodes, index, gap)))
                        .child(block),
                );
                inline_start = index + 1;
            }
        }
        if inline_start < nodes.len() {
            column = column.child(
                div()
                    .mt(px(block_gap(nodes, inline_start, gap)))
                    .child(self.inline(&nodes[inline_start..])),
            );
        }
        column
    }

    fn block(&self, node: &Node) -> Option<AnyElement> {
        let (tag, children, start) = match node {
            Node::Image { .. } if self.preview_images != ImagePolicy::LinksOnly => {
                return super::message_attachments::markdown_link(
                    std::slice::from_ref(node),
                    self.palette,
                    self.keyboard,
                    self.preview_images,
                )
                .map(IntoElement::into_any_element);
            }
            Node::Details {
                summary,
                open,
                offset,
                children,
            } => {
                let saved = self.answer.as_ref().and_then(|answer| {
                    let session = answer.shell.session?;
                    let key = format!("details/{}/{offset}", answer.key);
                    let reading = &answer.shell.transcript.reading;
                    let expanded = reading.is_open(Some(session), &key, *open);
                    Some((answer.cx.weak_entity(), key, expanded))
                });
                let body = if matches!(saved, Some((_, _, false))) {
                    // Keep later plugin IDs stable without building hidden code widgets.
                    self.code_index
                        .set(self.code_index.get() + code_blocks(children));
                    div()
                } else {
                    self.blocks(children, self.spacing)
                };
                return Some(
                    Disclosure {
                        summary: summary.clone(),
                        default_open: *open,
                        saved,
                        body,
                        keyboard: self.keyboard,
                        palette: self.palette,
                    }
                    .into_any_element(),
                );
            }
            Node::CodeBlock {
                code,
                language,
                tokens,
            } => {
                let index = self.code_index.get();
                self.code_index.set(index + 1);
                let code = self.code(code, language, tokens);
                let content = match &self.answer {
                    Some(answer) => (answer.code_outlet)(language, index, code),
                    None => vec![code],
                };
                return Some(div().min_w_0().children(content).into_any_element());
            }
            Node::Element {
                tag,
                children,
                start,
            } => (*tag, children.as_slice(), *start),
            _ => return None,
        };
        let block = match tag {
            Tag::Div => self.blocks(children, self.spacing),
            Tag::P
                if self.preview_images != ImagePolicy::LinksOnly
                    && children
                        .iter()
                        .any(|node| matches!(node, Node::Image { .. })) =>
            {
                self.blocks(children, 4.0)
            }
            Tag::P => super::message_attachments::markdown_link(
                children,
                self.palette,
                self.keyboard,
                self.preview_images,
            )
            .unwrap_or_else(|| div().child(self.inline(children))),
            Tag::H1 | Tag::H2 | Tag::H3 | Tag::H4 | Tag::H5 | Tag::H6 => {
                let size = match tag {
                    Tag::H1 => self.font_size + 6.0,
                    Tag::H2 => self.font_size + 3.0,
                    Tag::H3 => self.font_size + 1.0,
                    _ => self.font_size,
                };
                div()
                    .text_size(px(size))
                    .line_height(px(size * 1.36))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.inline(children))
            }
            Tag::Blockquote => div()
                .flex()
                .gap(px(12.0))
                .text_color(self.palette.muted)
                .child(
                    div()
                        .w(px(2.0))
                        .flex_none()
                        .rounded_full()
                        .bg(self.palette.line),
                )
                .child(
                    self.blocks(children, self.spacing * 0.6)
                        .flex_1()
                        .py(px(2.0)),
                ),
            Tag::Ul | Tag::Ol => self.list(children, start),
            Tag::Table => return Some(self.table(children).into_any_element()),
            Tag::Hr => div().h(px(1.0)).bg(self.palette.line),
            _ => return None,
        };
        Some(block.into_any_element())
    }

    fn list(&self, items: &[Node], start: Option<u64>) -> Div {
        let digits = start.map_or(1, |first| {
            first
                .saturating_add(items.len().saturating_sub(1) as u64)
                .to_string()
                .len()
        });
        let marker_width = self.font_size * (0.55 * digits as f32 + 0.45);
        div()
            .flex()
            .flex_col()
            .gap(px(self.spacing / 3.0))
            .children(items.iter().enumerate().filter_map(|(index, item)| {
                let Node::Element {
                    tag: Tag::Li,
                    children,
                    ..
                } = item
                else {
                    return None;
                };
                let task = matches!(children.first(), Some(Node::Task { .. }))
                    || matches!(children.first(), Some(Node::Element { tag: Tag::P, children, .. })
                        if matches!(children.first(), Some(Node::Task { .. })));
                let marker = if task {
                    String::new()
                } else {
                    start.map_or_else(
                        || "•".into(),
                        |first| format!("{}.", first.saturating_add(index as u64)),
                    )
                };
                Some(
                    div()
                        .id(("item", index))
                        .flex()
                        .gap(px(8.0))
                        .when(!task, |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .w(px(marker_width))
                                    .text_align(TextAlign::Right)
                                    .text_color(self.palette.muted)
                                    .child(marker),
                            )
                        })
                        .child(self.blocks(children, 4.0).flex_1()),
                )
            }))
    }

    fn table(&self, sections: &[Node]) -> impl IntoElement {
        let rows: Vec<_> = sections
            .iter()
            .flat_map(|section| match section {
                Node::Element { children, .. } => children.as_slice(),
                _ => &[],
            })
            .filter_map(|row| match row {
                Node::Element {
                    tag: Tag::Tr,
                    children,
                    ..
                } => Some(children.as_slice()),
                _ => None,
            })
            .collect();
        // Enforce the same minimum during cell measurement and final table layout.
        // Otherwise a narrow viewport can wrap more lines than the table reserves.
        const MIN_CELL_WIDTH: f32 = 128.0;
        let columns = rows.iter().map(|row| row.len()).max().unwrap_or(0).max(1);
        let cell_width = relative(1.0 / columns as f32);
        let cell_font_size = self.font_size - 2.0;
        let cell_line_height = cell_font_size * 1.55;
        let border = self.palette.line;
        let focus = if self.keyboard_focus {
            self.palette.muted
        } else {
            border
        };
        let viewport = div()
            .w_full()
            .min_w_0()
            .rounded(px(9.0))
            .border_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w(px(columns as f32 * MIN_CELL_WIDTH))
                    .children(rows.into_iter().enumerate().map(|(row, cells)| {
                        div()
                            .id(("row", row))
                            .debug_selector(|| format!("markdown-row-{columns}-{row}"))
                            .flex()
                            .flex_none()
                            .when(row > 0, |row| {
                                row.border_t_1().border_color(self.palette.line)
                            })
                            .when(row == 0, |row| {
                                row.rounded_t(px(8.0)).bg(self.palette.subtle)
                            })
                            .children(cells.iter().filter_map(|cell| {
                                let Node::Element { tag, children, .. } = cell else {
                                    return None;
                                };
                                Some(
                                    div()
                                        .flex_none()
                                        .w(cell_width)
                                        .min_w(px(MIN_CELL_WIDTH))
                                        .min_h(px(cell_line_height + 16.0))
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .text_size(px(cell_font_size))
                                        .line_height(px(cell_line_height))
                                        .when(*tag == Tag::Th, |cell| {
                                            cell.font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .child(self.inline(children)),
                                )
                            }))
                    })),
            );
        ReadingScroll {
            id: "table",
            viewport,
            keyboard: self.keyboard,
            click_to_scroll: false,
            focus,
        }
    }

    fn code(&self, code: &str, language: &str, tokens: &[CodeToken]) -> AnyElement {
        let copy = SharedString::from(code.to_owned());
        let display = code.strip_suffix('\n').unwrap_or(code);
        let lines = if code.is_empty() {
            0
        } else {
            display.split('\n').count()
        };
        let show_numbers = self.code_numbers && (1..=10_000).contains(&lines);
        let numbers = (show_numbers && !self.wrap_code).then(|| {
            (1..=lines)
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let highlights = if language.is_empty() || language.eq_ignore_ascii_case("text") {
            tool_highlights(display, ToolSyntax::Output, self.palette)
        } else {
            code_highlights(
                tokens
                    .iter()
                    .map(|token| (token.text.as_str(), token.class)),
                display.len(),
                self.palette,
            )
        };
        let display = SharedString::from(display.to_owned());
        let code_font_size = self.code_size;
        let language = match language {
            "" | "text" => "纯文本",
            language => language,
        };
        let source = ReadingScroll {
            id: "code-scroll",
            keyboard: self.keyboard,
            click_to_scroll: false,
            focus: if self.keyboard_focus {
                self.palette.info
            } else {
                gpui::transparent_black()
            },
            viewport: div()
                .debug_selector(|| "markdown-code-viewport".into())
                .flex()
                .items_start()
                .rounded_b(px(9.0))
                .border_1()
                .border_color(gpui::transparent_black())
                .px(px(12.0))
                .py(px(10.0))
                .font_family(CODE_FONT)
                .text_size(px(code_font_size))
                .line_height(px(code_font_size * 1.65))
                .when(self.wrap_code, |row| row.whitespace_normal())
                .when(!self.wrap_code, |row| row.whitespace_nowrap())
                .when_some(numbers, |row, numbers| {
                    row.child(
                        div()
                            .flex_none()
                            .min_w(px(20.0))
                            .mr(px(12.0))
                            .text_align(TextAlign::Right)
                            .text_color(self.palette.muted)
                            .child(StyledText::new(numbers)),
                    )
                })
                .child(
                    div()
                        .debug_selector(|| "markdown-code-content".into())
                        .when(self.wrap_code, |body| body.flex_1().min_w_0())
                        .when(!self.wrap_code, |body| body.flex_none())
                        .child(SelectableCode {
                            text: display,
                            block: TextBlock::Code,
                            highlights,
                            fragments: self.fragments.clone(),
                            wrapped_numbers: (self.wrap_code && show_numbers)
                                .then_some((1..=lines, self.palette.muted)),
                        }),
                ),
        };
        if language.eq_ignore_ascii_case("mermaid")
            && let Some(locale) = self.diagram_locale
        {
            return mermaid::Diagram {
                code: copy,
                source,
                keyboard: self.keyboard,
                palette: self.palette,
                locale,
            }
            .into_any_element();
        }
        div()
            .min_w(px(0.0))
            .overflow_hidden()
            .rounded(px(10.0))
            .border_1()
            .border_color(self.palette.line)
            .bg(self.palette.subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(34.0))
                    .pl(px(12.0))
                    .pr(px(6.0))
                    .bg(self.palette.bg)
                    .border_b_1()
                    .border_color(self.palette.line)
                    .text_size(px(12.0))
                    .text_color(self.palette.muted)
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .child(icon("code-xml", 13.0, self.palette.muted))
                            .child(div().min_w_0().truncate().child(language.to_owned())),
                    )
                    .child(CopyCode {
                        code: copy,
                        label: "复制代码",
                        icon_only: false,
                        keyboard: self.keyboard,
                        palette: self.palette,
                    }),
            )
            .child(source)
            .into_any_element()
    }

    fn inline(&self, nodes: &[Node]) -> impl IntoElement {
        let mut inline = Inline::default();
        for node in nodes {
            let in_workbench = self.fragments.opens_links_in_inspector();
            inline.push(
                node,
                InlineStyle::default(),
                self.palette,
                in_workbench,
                in_workbench,
            );
        }
        SelectableInline {
            inline,
            fragments: self.fragments.clone(),
        }
    }
}

fn code_blocks(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|node| match node {
            Node::CodeBlock { .. } => 1,
            Node::Details { children, .. } | Node::Element { children, .. } => {
                code_blocks(children)
            }
            _ => 0,
        })
        .sum()
}

#[derive(IntoElement)]
struct Disclosure {
    summary: String,
    default_open: bool,
    saved: Option<(gpui::WeakEntity<Shell>, String, bool)>,
    body: Div,
    keyboard: bool,
    palette: Palette,
}

impl RenderOnce for Disclosure {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Previews have no transcript reading state. Keep their toggles local.
        let (open, local) = match &self.saved {
            Some((_, _, expanded)) => (*expanded, None),
            None => {
                let state = window.use_state(cx, |_, _| self.default_open);
                (*state.read(cx), Some(state))
            }
        };
        let palette = self.palette;
        let button = div()
            .id("markdown-summary")
            .debug_selector(|| "markdown-summary".into())
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(6.0))
            .py(px(3.0))
            .px(px(4.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .tab_index(0)
            .tab_stop(self.keyboard)
            .hover(|style| style.bg(palette.hover))
            .focus(|style| style.bg(palette.hover))
            .child(
                icon(
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    14.0,
                    palette.muted,
                )
                .flex_none(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.summary),
            )
            .on_click(move |_, _, cx| {
                if let Some((shell, key, _)) = &self.saved {
                    let _ = shell.update(cx, |shell, cx| {
                        let reading = &mut shell.transcript.reading;
                        reading.preserve_offset(&shell.transcript.scroll);
                        reading.set_open(shell.session, key.clone(), !open);
                        shell.schedule_reading_save(cx);
                        cx.notify();
                    });
                } else if let Some(state) = &local {
                    state.update(cx, |expanded, cx| {
                        *expanded = !open;
                        cx.notify();
                    });
                }
            });
        div()
            .debug_selector(|| "markdown-details".into())
            .flex()
            .flex_col()
            .min_w_0()
            .child(button)
            .when(open, |section| {
                section.child(
                    self.body
                        .mt(px(6.0))
                        .ml(px(10.0))
                        .pl(px(12.0))
                        .border_l_1()
                        .border_color(palette.line),
                )
            })
    }
}

fn block_gap(nodes: &[Node], index: usize, gap: f32) -> f32 {
    let is_heading = |node: &Node| {
        matches!(
            node,
            Node::Element {
                tag: Tag::H1 | Tag::H2 | Tag::H3 | Tag::H4 | Tag::H5 | Tag::H6,
                ..
            }
        )
    };
    if index == 0 {
        0.0
    } else if is_heading(&nodes[index]) {
        gap * 1.5
    } else if is_heading(&nodes[index - 1]) {
        gap * 0.55
    } else {
        gap
    }
}

#[derive(IntoElement)]
struct SelectableInline {
    inline: Inline,
    fragments: SelectionFragments,
}

impl RenderOnce for SelectableInline {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let runs = self.inline.text_runs(&window.text_style());
        let source = SharedString::from(self.inline.text);
        self.fragments.render_text(
            window,
            cx,
            source.clone(),
            TextBlock::Markdown,
            self.inline.links,
            |range, color| {
                let runs = if let Some(range) = range {
                    highlight_selection(runs, range, color)
                } else {
                    runs
                };
                StyledText::new(source).with_runs(runs)
            },
        )
    }
}

#[derive(IntoElement)]
struct SelectableCode {
    text: SharedString,
    block: TextBlock,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    fragments: SelectionFragments,
    wrapped_numbers: Option<(std::ops::RangeInclusive<usize>, gpui::Hsla)>,
}

impl RenderOnce for SelectableCode {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let source = self.text.clone();
        let mut layout = None;
        let text = self.fragments.render_text(
            window,
            cx,
            source.clone(),
            self.block,
            Vec::new(),
            |range, color| {
                let text = StyledText::new(self.text);
                if self.wrapped_numbers.is_some() {
                    layout = Some(text.layout().clone());
                }
                if let Some(range) = range {
                    let highlight = HighlightStyle {
                        background_color: Some(color),
                        ..Default::default()
                    };
                    text.with_highlights(combine_highlights(self.highlights, [(range, highlight)]))
                } else {
                    text.with_highlights(self.highlights)
                }
            },
        );
        let (Some((lines, color)), Some(layout)) = (self.wrapped_numbers, layout) else {
            return text;
        };
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let digits = "0".repeat(lines.end().to_string().len());
        let run = style.to_run(digits.len());
        let gutter = window
            .text_system()
            .shape_line(digits.into(), font_size, &[run], None)
            .width
            .ceil()
            .max(px(20.));
        div()
            .relative()
            .pl(gutter + px(12.))
            .child(text)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        // Read positions from the same layout used for selection.
                        let height = layout.line_height();
                        let visible = window.content_mask().bounds.intersect(&layout.bounds());
                        if visible.size.height <= px(0.) {
                            return;
                        }
                        let index = layout
                            .index_for_position(point(layout.bounds().left(), visible.top()))
                            .unwrap_or_else(|index| index);
                        let prefix =
                            &source.as_ref()[..source.floor_char_boundary(index.min(source.len()))];
                        let mut start = prefix.rfind('\n').map_or(0, |end| end + 1);
                        let first =
                            lines.start() + prefix.bytes().filter(|&byte| byte == b'\n').count();
                        for (number, line) in (first..).zip(source[start..].split('\n')) {
                            let Some(position) = layout.position_for_index(start) else {
                                break;
                            };
                            if position.y >= visible.bottom() {
                                break;
                            }
                            if position.y + height > visible.top() {
                                let number: SharedString = number.to_string().into();
                                let mut run = style.to_run(number.len());
                                run.color = color;
                                let number = window.text_system().shape_line(
                                    number,
                                    font_size,
                                    &[run],
                                    None,
                                );
                                let origin =
                                    point(bounds.left() + gutter - number.width, position.y);
                                let _ = number.paint(origin, height, window, cx);
                            }
                            start += line.len() + 1;
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}

#[derive(IntoElement)]
pub(super) struct ReadingScroll {
    pub(super) id: &'static str,
    pub(super) viewport: Div,
    pub(super) keyboard: bool,
    pub(super) click_to_scroll: bool,
    pub(super) focus: gpui::Hsla,
}

#[derive(Default)]
struct ReadingScrollState {
    scroll: ScrollHandle,
    active: bool,
}

impl RenderOnce for ReadingScroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| ReadingScrollState::default());
        let scroll = state.read(cx).scroll.clone();
        let viewport = self
            .viewport
            .id(self.id)
            .overflow_hidden()
            .track_scroll(&scroll)
            .when(self.click_to_scroll, |viewport| {
                if state.read(cx).active {
                    let state = state.clone();
                    viewport
                        .border_color(self.focus)
                        .on_mouse_down_out(move |_, window, cx| {
                            state.update(cx, |state, _| state.active = false);
                            window.refresh();
                        })
                } else {
                    let state = state.clone();
                    viewport.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        state.update(cx, |state, _| state.active = true);
                        window.refresh();
                    })
                }
            })
            .on_scroll_wheel({
                let scroll = scroll.clone();
                move |event, window, cx| {
                    if self.click_to_scroll && !state.read(cx).active {
                        return;
                    }
                    let mut delta = event.delta.pixel_delta(window.line_height());
                    if delta.x.abs() > delta.y.abs() {
                        delta.y = px(0.0);
                    } else {
                        delta.x = px(0.0);
                    }
                    let current = scroll.offset();
                    let max = scroll.max_offset();
                    let mut next = current + delta;
                    next.x = next.x.clamp(-max.width, px(0.0));
                    next.y = next.y.clamp(-max.height, px(0.0));
                    if next != current {
                        scroll.set_offset(next);
                        window.refresh();
                    }
                    // Active previews keep wheel events at their edges.
                    if self.click_to_scroll || next != current {
                        cx.stop_propagation();
                    }
                }
            })
            .tab_index(0)
            .tab_stop(self.keyboard)
            .focus(|style| style.border_color(self.focus))
            .when(self.keyboard, |viewport| {
                viewport.on_key_down(reading_scroll_keys(scroll.clone()))
            });
        if self.click_to_scroll {
            div()
                .id((gpui::ElementId::from("reading-scrollbars"), self.id))
                .relative()
                .flex_none()
                .min_w_0()
                .child(viewport)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::new(&scroll).scrollbar_show(ScrollbarShow::Always)),
                )
                .into_any_element()
        } else {
            viewport.into_any_element()
        }
    }
}

pub(super) fn reading_scroll_keys(
    scroll: ScrollHandle,
) -> impl Fn(&gpui::KeyDownEvent, &mut Window, &mut App) {
    move |event, window, cx| {
        let key = &event.keystroke;
        if key.modifiers.modified() {
            return;
        }
        let max = scroll.max_offset();
        let current = scroll.offset();
        let mut next = current;
        let line = px(24.0);
        let page = (scroll.bounds().size.height - line).max(line);
        match key.key.as_str() {
            "left" => next.x += line,
            "right" => next.x -= line,
            "up" => next.y += line,
            "down" => next.y -= line,
            "pageup" => next.y += page,
            "pagedown" => next.y -= page,
            _ => return,
        }
        next.x = next.x.clamp(-max.width, px(0.0));
        next.y = next.y.clamp(-max.height, px(0.0));
        if next != current {
            scroll.set_offset(next);
            window.refresh();
            window.prevent_default();
            cx.stop_propagation();
        }
    }
}

#[derive(IntoElement)]
pub(super) struct CopyCode {
    pub(super) code: SharedString,
    pub(super) label: &'static str,
    pub(super) icon_only: bool,
    pub(super) keyboard: bool,
    pub(super) palette: Palette,
}

impl RenderOnce for CopyCode {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reset = window.use_state(cx, |_, _| None::<Task<()>>);
        let copied = reset.read(cx).is_some();
        let palette = self.palette;
        let color = if copied {
            palette.success
        } else {
            palette.muted
        };
        let button = div()
            .id("copy-code")
            .debug_selector(|| "copy-code".into())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(if self.icon_only { 28.0 } else { 84.0 }))
            .h(px(26.0))
            .gap(px(5.0))
            .tab_index(0)
            .tab_stop(self.keyboard)
            .cursor_pointer()
            .rounded(px(4.0))
            .hover(|style| style.bg(palette.hover))
            .focus(|style| style.bg(palette.hover))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(self.code.to_string()));
                reset.update(cx, |reset, cx| {
                    let timer = cx.background_executor().timer(Duration::from_secs(2));
                    *reset = Some(cx.spawn(async move |state, cx| {
                        timer.await;
                        let _ = state.update(cx, |reset, cx| {
                            *reset = None;
                            cx.notify();
                        });
                    }));
                    cx.notify();
                });
            })
            .text_size(px(11.0))
            .text_color(color)
            .child(icon(if copied { "check" } else { "copy" }, 13.0, color))
            .when(!self.icon_only, |button| {
                button.child(if copied { "已复制" } else { self.label })
            });
        super::navigation::tooltip(button, self.label, palette)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct InlineStyle {
    highlight: HighlightStyle,
    code: bool,
}

#[derive(Default)]
struct Inline {
    text: String,
    highlights: Vec<(Range<usize>, InlineStyle)>,
    links: Vec<(Range<usize>, LinkRef)>,
}

impl Inline {
    fn push(
        &mut self,
        node: &Node,
        mut style: InlineStyle,
        palette: Palette,
        bare_links: bool,
        project_links: bool,
    ) {
        match node {
            Node::Text { text } if bare_links && !style.code => {
                self.write_links(text, style, palette, project_links)
            }
            Node::Text { text } => self.write(text, style),
            Node::Task { checked } => self.write(if *checked { "☑ " } else { "☐ " }, style),
            Node::Image { alt, href, .. } => {
                let start = self.text.len();
                if let Some(url) = href {
                    style.highlight.color = Some(palette.info);
                    let label = if alt.trim().is_empty() {
                        "打开图片"
                    } else {
                        alt
                    };
                    self.write(label, style);
                    self.links
                        .push((start..self.text.len(), LinkRef::Url(url.clone())));
                } else {
                    style.highlight.color = Some(palette.muted);
                    self.write(&format!("图片（未加载）：{alt}"), style);
                }
            }
            Node::Link {
                href,
                path,
                children,
            } => {
                let path = path.as_ref().filter(|_| project_links);
                if href.is_some() || path.is_some() {
                    style.highlight.color = Some(palette.info);
                    style.highlight.underline = Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(palette.info.opacity(0.65)),
                        ..Default::default()
                    });
                }
                let start = self.text.len();
                let links = self.links.len();
                for child in children {
                    self.push(child, style, palette, false, project_links);
                }
                if let Some(url) = href {
                    if self.text[start..].trim().is_empty() {
                        self.write(url, style);
                    }
                    self.links.truncate(links);
                    self.links
                        .push((start..self.text.len(), LinkRef::Url(url.clone())));
                } else if let Some(path) = path {
                    if self.text[start..].trim().is_empty() {
                        self.write(path, style);
                    }
                    self.links.truncate(links);
                    self.links
                        .push((start..self.text.len(), LinkRef::File(path.clone())));
                }
            }
            Node::Element { tag, children, .. } => {
                match tag {
                    Tag::Br => self.write("\n", style),
                    Tag::Em => style.highlight.font_style = Some(FontStyle::Italic),
                    Tag::Strong => style.highlight.font_weight = Some(FontWeight::SEMIBOLD),
                    Tag::Del => {
                        style.highlight.strikethrough = Some(StrikethroughStyle {
                            thickness: px(1.0),
                            color: None,
                        })
                    }
                    Tag::Code => {
                        style.code = true;
                        // Only infer standalone code spans in chat, never code inside
                        // an explicit link, a fenced block or a document preview.
                        if project_links
                            && bare_links
                            && let [Node::Text { text }] = children.as_slice()
                            && let Some(file) = FileReference::infer(text)
                        {
                            style.highlight.background_color = Some(palette.subtle);
                            self.write_link(text, style, palette, LinkRef::File(file.target()));
                            return;
                        }
                        style.highlight.background_color =
                            Some(palette.subtle.blend(palette.warning_bg.opacity(0.25)));
                    }
                    _ => {}
                }
                for child in children {
                    self.push(child, style, palette, bare_links, project_links);
                }
            }
            Node::Details { summary, .. } => self.write(summary, style),
            Node::CodeBlock { code, .. } => self.write(code, style),
        }
    }

    fn write_links(
        &mut self,
        text: &str,
        style: InlineStyle,
        palette: Palette,
        project_links: bool,
    ) {
        let mut end = 0;
        let mut scanned = 0;
        for (start, initial) in text.char_indices() {
            if start < scanned || !matches!(initial, 'h' | 'H' | 'w' | 'W') {
                continue;
            }
            if start > 0 && {
                let previous = text.as_bytes()[start - 1];
                previous.is_ascii_alphanumeric() || b"_@-./".contains(&previous)
            } {
                continue;
            }
            let rest = &text[start..];
            let prefix = |value: &str| {
                rest.get(..value.len())
                    .is_some_and(|part| part.eq_ignore_ascii_case(value))
            };
            let www = prefix("www.");
            if !www && !prefix("http://") && !prefix("https://") {
                continue;
            }
            let length = rest
                .find(|ch: char| ch.is_whitespace() || "<>\"。，“”！？；：）】」》、".contains(ch))
                .unwrap_or(rest.len());
            scanned = start + length;
            let mut address = rest[..length].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
            for (opening, closing) in [('(', ')'), ('[', ']')] {
                if address.ends_with(closing) {
                    let excess = address
                        .matches(closing)
                        .count()
                        .saturating_sub(address.matches(opening).count());
                    let suffix = address.len() - address.trim_end_matches(closing).len();
                    address = &address[..address.len() - excess.min(suffix)];
                }
            }
            let Some(url) = (if www {
                (address.len() > "www.".len())
                    .then(|| safe_href(&format!("https://{address}")))
                    .flatten()
            } else {
                safe_href(address)
            }) else {
                continue;
            };
            self.write_file_links(&text[end..start], style, palette, project_links);
            self.write_link(address, style, palette, LinkRef::Url(url));
            end = start + address.len();
        }
        self.write_file_links(&text[end..], style, palette, project_links);
    }

    fn write_file_links(
        &mut self,
        text: &str,
        style: InlineStyle,
        palette: Palette,
        enabled: bool,
    ) {
        let mut written = 0;
        if enabled && text.contains([':', '#']) {
            let delimiter = |ch: char| {
                ch.is_whitespace() || ",;()[]{}<>\"'`。，“”！？；：（）【】「」《》、".contains(ch)
            };
            let mut start = 0;
            for token in text.split_inclusive(delimiter) {
                let label = token
                    .trim_end_matches(delimiter)
                    .trim_end_matches(['.', '!']);
                if label.contains([':', '#'])
                    && let Some(file) = FileReference::infer(label)
                    && file.line.is_some()
                {
                    self.write(&text[written..start], style);
                    self.write_link(label, style, palette, LinkRef::File(file.target()));
                    written = start + label.len();
                }
                start += token.len();
            }
        }
        self.write(&text[written..], style);
    }

    fn write_link(&mut self, label: &str, mut style: InlineStyle, palette: Palette, link: LinkRef) {
        let start = self.text.len();
        style.highlight.color = Some(palette.info);
        style.highlight.underline = Some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(palette.info.opacity(0.65)),
            ..Default::default()
        });
        self.write(label, style);
        self.links.push((start..self.text.len(), link));
    }

    fn write(&mut self, value: &str, style: InlineStyle) {
        let start = self.text.len();
        self.text.push_str(value);
        if !value.is_empty() && style != InlineStyle::default() {
            self.highlights.push((start..self.text.len(), style));
        }
    }

    fn text_runs(&self, base: &TextStyle) -> Vec<TextRun> {
        let mut runs = Vec::new();
        let mut end = 0;
        for (range, style) in &self.highlights {
            if end < range.start {
                runs.push(base.to_run(range.start - end));
            }
            let mut run = base.clone().highlight(style.highlight).to_run(range.len());
            if style.code {
                run.font.family = CODE_FONT.into();
                run.font.features = Default::default();
            }
            runs.push(run);
            end = range.end;
        }
        if end < self.text.len() {
            runs.push(base.to_run(self.text.len() - end));
        }
        runs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use work_viewmodel::conversation::markdown;

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn long_code_blocks_wrap_by_default_and_scroll_horizontally_when_disabled(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{ScrollDelta, ScrollWheelEvent, size};

        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let code = format!(
            "{}\n{}最后一行\n",
            "长标识符identifier".repeat(55),
            "// 注释\n".repeat(74)
        );
        let mut snapshot = crate::data::Snapshot::fixture();
        snapshot.blocks = vec![work_core::MessageBlock::Text {
            id: "long-code".into(),
            text: format!("```rust\n{code}```\n\n代码块之后的正文"),
        }];
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(snapshot, None, window.appearance(), cx);
                shell.preferences = Default::default();
                shell.preferences.code_numbers = true;
                shell
            });
            crate::prepare_node_view(&view, window, cx, false);
            crate::Workbench::root(view, window, cx)
        });
        cx.simulate_resize(size(px(1080.), px(760.)));
        cx.run_until_parked();
        let (shell, transcript) = cx.update(|window, cx| {
            let shell = crate::Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            assert!(shell.read(cx).preferences.wrap_code);
            let scroll = shell.read(cx).transcript.scroll.clone();
            (shell, scroll)
        });
        let bounds =
            |cx: &mut gpui::VisualTestContext, selector| cx.debug_bounds(selector).unwrap();
        let viewport = bounds(cx, "markdown-code-viewport");
        let wrapped = bounds(cx, "markdown-code-content");
        assert!(wrapped.right() <= viewport.right());
        assert!(wrapped.bottom() <= viewport.bottom());
        assert!(bounds(cx, "markdown-block-1").top() >= viewport.bottom());
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.preferences.wrap_code = false;
                cx.notify();
            });
        });
        cx.run_until_parked();
        let viewport = bounds(cx, "markdown-code-viewport");
        let content = bounds(cx, "markdown-code-content");
        assert!(wrapped.size.height > content.size.height);
        assert!(content.size.height > px(560.));
        assert!(content.bottom() <= viewport.bottom());
        assert!(content.size.width > viewport.size.width);
        assert!(bounds(cx, "markdown-block-1").top() >= viewport.bottom());

        let visible = viewport.intersect(&transcript.bounds());
        let position = visible.center();
        cx.simulate_mouse_move(position, None, Default::default());
        let wheel = |cx: &mut gpui::VisualTestContext, x, y| {
            cx.simulate_event(ScrollWheelEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(x), px(y))),
                ..Default::default()
            });
            cx.run_until_parked();
        };
        let initial = transcript.offset();
        wheel(cx, -60., 0.);
        assert_eq!(transcript.offset(), initial);
        assert!(bounds(cx, "markdown-code-content").left() < content.left());
        let dy = if initial.y < px(0.) { 25. } else { -25. };
        wheel(cx, 0., dy);
        assert_ne!(transcript.offset().y, initial.y);
        let content = bounds(cx, "markdown-code-content");
        let viewport = bounds(cx, "markdown-code-viewport");
        assert!(content.bottom() <= viewport.bottom());
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn long_tables_do_not_overlap_following_blocks(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        // Vary cell lengths across wrap thresholds at different font metrics.
        let mut text = String::from(
            "| 城市 | 管理员 | 编号 | 仓库 | 本月 | 上月 |\n|---|---|---|---|---|---|\n",
        );
        for index in 1..=89 {
            let warehouse = "仓".repeat(1 + index % 16);
            let code = "1".repeat(1 + index % 20);
            text.push_str(&format!(
                "| 武汉 | 管理员{index} | {code} | {warehouse} | 10.098 | 10.548 |\n"
            ));
        }
        text.push_str(
            "\n## 对比结果\n\n汇总如下。\n\n| 城市 | 原始数据 | 调整后 |\n|---|---|---|\n",
        );
        for _ in 0..5 {
            text.push_str(
                "| 天津 | 第一配送中心 10.253 / 第二配送中心 10.721 | 第三配送中心 10.733 |\n",
            );
        }
        text.push_str("\n注：按月统计。\n\n## 文件\n\n- `report.csv` 完整结果\n");
        let mut snapshot = crate::data::Snapshot::fixture();
        snapshot.blocks = vec![work_core::MessageBlock::Text {
            id: "tables".into(),
            text,
        }];
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(snapshot, None, window.appearance(), cx);
                // This fixture needs a reading column narrower than six 128px cells
                // even when the developer uses full-width messages.
                shell.preferences = Default::default();
                shell
            });
            crate::prepare_node_view(&view, window, cx, false);
            crate::Workbench::root(view, window, cx)
        });
        for width in [993., 460., 370., 1160.] {
            cx.simulate_resize(gpui::size(px(width), px(822.)));
            cx.run_until_parked();
            let bounds = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
                cx.debug_bounds(selector).expect(selector)
            };
            let first = bounds(cx, "markdown-block-0");
            let last_row = bounds(cx, "markdown-row-6-89");
            let heading = bounds(cx, "markdown-block-1");
            let second = bounds(cx, "markdown-block-3");
            let wrapped = bounds(cx, "markdown-row-3-5");
            let note = bounds(cx, "markdown-block-4");
            assert!(
                last_row.size.width > first.size.width,
                "expected horizontal overflow"
            );
            assert!(
                last_row.bottom() <= first.bottom(),
                "first table overflow at {width}"
            );
            assert!(heading.top() > first.bottom());
            assert!(
                wrapped.bottom() <= second.bottom(),
                "second table overflow at {width}"
            );
            assert!(note.top() > second.bottom());
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn message_details_toggle_and_copy(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let lines = "codex/rpi-startup-logo\n".repeat(26);
        let mut snapshot = crate::data::Snapshot::fixture();
        snapshot.blocks = vec![work_core::MessageBlock::Text {
            id: "answer".into(),
            text: format!(
                "前文\n\n<details>\n<summary>展开查看全部 26 个工作树</summary>\n\n```text\n{lines}```\n\n</details>\n\n后文"
            ),
        }];
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Shell::new(snapshot, None, window.appearance(), cx));
            crate::prepare_node_view(&view, window, cx, false);
            crate::Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1160.), px(720.)));
        cx.run_until_parked();
        let title = cx.debug_bounds("markdown-summary").unwrap().center();
        let collapsed = cx.debug_bounds("markdown-details").unwrap().size.height;
        assert!(cx.debug_bounds("copy-code").is_none());
        cx.simulate_click(title, Default::default());
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("markdown-summary").unwrap().center(), title);
        assert!(cx.debug_bounds("markdown-details").unwrap().size.height > collapsed);
        let copy = cx.debug_bounds("copy-code").unwrap().center();
        cx.simulate_click(copy, Default::default());
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some(lines)
        );
        cx.simulate_click(title, Default::default());
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("markdown-details").unwrap().size.height,
            collapsed
        );
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn active_tool_output_keeps_the_wheel_at_both_edges(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        struct Conversation(ScrollHandle);
        impl gpui::Render for Conversation {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let palette =
                    Palette::from_theme(crate::theme::preset("codex").unwrap(), false, false);
                div()
                    .id("conversation")
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.0)
                    .child(div().flex_none().h(px(64.0)))
                    .child(ReadingScroll {
                        id: "tool-output",
                        keyboard: true,
                        click_to_scroll: true,
                        focus: palette.info,
                        viewport: div()
                            .debug_selector(|| "tool-viewport".into())
                            .flex_none()
                            .h(px(100.0))
                            .line_height(px(20.0))
                            .child(
                                div()
                                    .debug_selector(|| "tool-content".into())
                                    .h(px(400.0))
                                    .child(selectable_plain("Tool output", palette)),
                            ),
                    })
                    .child(div().flex_none().h(px(600.0)))
            }
        }

        let transcript = ScrollHandle::new();
        let (_, cx) = cx.add_window_view(|_, _| Conversation(transcript.clone()));
        cx.simulate_resize(gpui::size(px(400.0), px(300.0)));
        cx.run_until_parked();
        let wheel = |cx: &mut gpui::VisualTestContext, y| {
            let position = cx.debug_bounds("tool-viewport").unwrap().center();
            cx.simulate_mouse_move(position, None, Default::default());
            cx.simulate_event(gpui::ScrollWheelEvent {
                position,
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(y))),
                ..Default::default()
            });
            cx.run_until_parked();
        };
        let inner_offset = |cx: &mut gpui::VisualTestContext| {
            cx.debug_bounds("tool-content").unwrap().top()
                - cx.debug_bounds("tool-viewport").unwrap().top()
        };
        let viewport = cx.debug_bounds("tool-viewport").unwrap();
        let track_x = viewport.right() - px(8.0);
        let click_track = |cx: &mut gpui::VisualTestContext, y| {
            cx.simulate_click(point(track_x, y), Default::default());
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        };

        click_track(cx, viewport.bottom() + px(64.0));
        assert_eq!(inner_offset(cx), px(0.0), "outside the scrollbar");
        click_track(cx, viewport.bottom() - px(8.0));
        assert_eq!(inner_offset(cx), px(-300.0), "scrollbar bottom");
        click_track(cx, viewport.top() + px(8.0));
        assert_eq!(inner_offset(cx), px(0.0), "scrollbar top");

        wheel(cx, -20.0);
        assert_eq!(transcript.offset().y, px(-20.0));
        assert_eq!(inner_offset(cx), px(0.0));

        let text = cx.debug_bounds("tool-content").unwrap().origin + gpui::point(px(8.0), px(8.0));
        cx.simulate_click(text, Default::default());
        wheel(cx, -20.0);
        assert_eq!(transcript.offset().y, px(-20.0));
        assert_eq!(inner_offset(cx), px(-20.0));

        wheel(cx, 20.0);
        wheel(cx, 20.0);
        assert_eq!(transcript.offset().y, px(-20.0));
        assert_eq!(inner_offset(cx), px(0.0));

        wheel(cx, -400.0);
        wheel(cx, -20.0);
        assert_eq!(transcript.offset().y, px(-20.0));
        assert_eq!(inner_offset(cx), px(-300.0));

        cx.simulate_click(gpui::point(px(8.0), px(8.0)), Default::default());
        wheel(cx, 20.0);
        assert_eq!(transcript.offset().y, px(0.0));
        assert_eq!(inner_offset(cx), px(-300.0));
    }

    #[test]
    fn inspector_previews_load_public_images_without_enabling_other_messages() {
        assert_eq!(MarkdownStyle::Preview.images(), ImagePolicy::Public);
        assert_eq!(MarkdownStyle::Answer.images(), ImagePolicy::Answer);
        for style in [
            MarkdownStyle::User,
            MarkdownStyle::Body,
            MarkdownStyle::Progress,
            MarkdownStyle::Reasoning,
        ] {
            assert_eq!(style.images(), ImagePolicy::LinksOnly);
        }
    }

    #[test]
    fn code_colors_match_between_messages_and_tool_files() {
        let view = markdown::present("```rust\nfn main() { let 名称 = \"界\"; }\n```");
        let Node::CodeBlock { code, tokens, .. } = &view.nodes[0] else {
            panic!("expected code block");
        };
        let source = code.strip_suffix('\n').unwrap();
        for dark in [false, true] {
            let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), dark, false);
            let message = code_highlights(
                tokens
                    .iter()
                    .map(|token| (token.text.as_str(), token.class)),
                source.len(),
                palette,
            );
            let tool = tool_highlights(source, ToolSyntax::File("src/main.RS"), palette);
            assert_eq!(message, tool);
            assert!(message.iter().any(|(range, style)| {
                &source[range.clone()] == "fn" && style.color == Some(palette.markdown_keyword)
            }));
            assert!(message.iter().any(|(range, style)| {
                &source[range.clone()] == "\"界\"" && style.color == Some(palette.string)
            }));
        }
    }

    #[test]
    fn tool_commands_structured_results_and_diffs_get_colors() {
        let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), false, false);
        let cases = [
            (
                "cargo test --locked",
                ToolSyntax::Shell,
                "cargo",
                palette.info,
            ),
            ("{\"exit\": 0}", ToolSyntax::Output, "0", palette.warning),
            (
                "--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+new",
                ToolSyntax::Output,
                "+new",
                palette.success,
            ),
        ];
        for (source, syntax, expected, color) in cases {
            let highlights = tool_highlights(source, syntax, palette);
            assert!(highlights.iter().any(|(range, style)| {
                &source[range.clone()] == expected && style.color == Some(color)
            }));
        }
        for source in [
            "Running tests\n3 passed",
            "[INFO] ready",
            "--- heading\n+ item",
        ] {
            assert!(tool_highlights(source, ToolSyntax::Output, palette).is_empty());
        }
    }

    #[test]
    fn bare_web_addresses_keep_original_text_and_exclude_surrounding_punctuation() {
        let text = "见：https://example.org/a_(b)，也可看(HTTPS://example.net/a_(b))。www.example.com；http://[::1] file:///path";
        let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), false, false);
        let mut inline = Inline::default();
        inline.write_links(text, InlineStyle::default(), palette, false);
        assert_eq!(inline.text, text);
        assert_eq!(
            inline
                .links
                .iter()
                .map(|(range, _)| &text[range.clone()])
                .collect::<Vec<_>>(),
            [
                "https://example.org/a_(b)",
                "HTTPS://example.net/a_(b)",
                "www.example.com",
                "http://[::1]"
            ]
        );
        assert!(
            matches!(&inline.links[2].1, LinkRef::Url(url) if url == "https://www.example.com/")
        );
    }

    #[test]
    fn keeps_full_query_and_named_links_in_message_prose() {
        let view = markdown::present(
            "地址：https://example.org/a_b?a=1&amp;b=2。 [**下载报告**][report] [](https://example.net)\n\n[report]: https://example.org/report.pdf",
        );
        let Node::Element { children, .. } = &view.nodes[0] else {
            panic!("expected paragraph");
        };
        let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), false, false);
        let mut inline = Inline::default();
        for node in children {
            inline.push(node, InlineStyle::default(), palette, true, true);
        }
        assert_eq!(
            inline
                .links
                .iter()
                .map(|(range, link)| {
                    let text = &inline.text[range.clone()];
                    match link {
                        LinkRef::Url(url) => (text, url.as_str()),
                        LinkRef::File(path) => (text, path.as_str()),
                    }
                })
                .collect::<Vec<_>>(),
            [
                (
                    "https://example.org/a_b?a=1&b=2",
                    "https://example.org/a_b?a=1&b=2"
                ),
                ("下载报告", "https://example.org/report.pdf"),
                ("https://example.net/", "https://example.net/"),
            ]
        );
    }

    #[test]
    fn checkout_and_inline_links_preserve_identity_and_skip_commands() {
        let view = markdown::present(
            "`src/a.rs:5` [other](</repo B/src/a.rs#L12>) `cat src/a.rs` `../src/a.rs` [`src/a.rs`](https://example.org)",
        );
        let Node::Element { children, .. } = &view.nodes[0] else {
            panic!()
        };
        let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), false, false);
        let mut inline = Inline::default();
        for node in children {
            inline.push(node, InlineStyle::default(), palette, true, true);
        }
        assert_eq!(inline.links.len(), 3);
        assert!(matches!(&inline.links[0].1,LinkRef::File(p) if p=="src/a.rs:5"));
        assert!(matches!(&inline.links[1].1,LinkRef::File(p) if p=="/repo B/src/a.rs:12"));
        assert!(matches!(&inline.links[2].1, LinkRef::Url(_)));
    }

    #[test]
    fn message_source_locations_are_clickable_in_prose_and_code_spans() {
        let view = markdown::present(
            "入口：src/web/app.js:2696，app.js#L6935。 `README.md:7` \
             src/file_name.js:9 D:\\repo\\src\\app.js:12 \
             [src/main.rs:8](https://example.org) ../private.js:1 \
             src/.env.local:2 https://example.org/app.js:42",
        );
        let Node::Element { children, .. } = &view.nodes[0] else {
            panic!("expected paragraph");
        };
        let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), false, false);
        let mut inline = Inline::default();
        for node in children {
            inline.push(node, InlineStyle::default(), palette, true, true);
        }
        let links: Vec<_> = inline
            .links
            .iter()
            .filter_map(|(range, link)| match link {
                LinkRef::File(path) => Some((&inline.text[range.clone()], path.as_str())),
                LinkRef::Url(_) => None,
            })
            .collect();
        assert_eq!(
            links,
            [
                ("src/web/app.js:2696", "src/web/app.js:2696"),
                ("app.js#L6935", "app.js:6935"),
                ("README.md:7", "README.md:7"),
                ("src/file_name.js:9", "src/file_name.js:9"),
                (r"D:\repo\src\app.js:12", "D:/repo/src/app.js:12"),
            ]
        );
    }

    #[test]
    fn project_file_links_are_clickable_and_escapes_stay_plain() {
        let view = markdown::present("[正文](docs/article.md) 与 [越界](../secret.md)");
        let Node::Element { children, .. } = &view.nodes[0] else {
            panic!("expected paragraph");
        };
        let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), false, false);
        let mut inline = Inline::default();
        for node in children {
            inline.push(node, InlineStyle::default(), palette, true, true);
        }
        assert_eq!(inline.text, "正文 与 越界");
        assert_eq!(inline.links.len(), 1);
        let (range, link) = &inline.links[0];
        assert_eq!(&inline.text[range.clone()], "正文");
        assert!(matches!(link, LinkRef::File(path) if path == "docs/article.md"));
        assert!(inline.highlights.iter().any(|(range, style)| {
            &inline.text[range.clone()] == "正文"
                && style.highlight.color == Some(palette.info)
                && style.highlight.underline.is_some()
        }));

        // A preview has no single project to resolve against, so the same
        // reference stays plain instead of opening an unrelated project file.
        let mut preview = Inline::default();
        for node in children {
            preview.push(node, InlineStyle::default(), palette, true, false);
        }
        assert!(preview.links.is_empty());
        assert_eq!(preview.text, "正文 与 越界");
    }

    #[test]
    fn inline_ranges_follow_utf8_and_only_validated_links_are_clickable() {
        let view = markdown::present(
            "中文 **加粗** [安全 `路径` ](https://example.com/) [原文](file:///tmp/x) ![示例](https://example.com/image.png)",
        );
        let Node::Element { children, .. } = &view.nodes[0] else {
            panic!("expected paragraph");
        };
        let palette = Palette::from_theme(crate::theme::preset("codex").unwrap(), false, false);
        let mut inline = Inline::default();
        for node in children {
            inline.push(node, InlineStyle::default(), palette, true, true);
        }
        assert_eq!(inline.links.len(), 2);
        assert_eq!(&inline.text[inline.links[0].0.clone()], "安全 路径 ");
        assert!(matches!(&inline.links[0].1, LinkRef::Url(url) if url == "https://example.com/"));
        assert_eq!(&inline.text[inline.links[1].0.clone()], "示例");
        assert!(
            matches!(&inline.links[1].1, LinkRef::Url(url) if url == "https://example.com/image.png")
        );
        assert!(inline.text.contains("原文 示例"));
        assert!(inline.highlights.iter().any(|(range, style)| {
            &inline.text[range.clone()] == "加粗"
                && style.highlight.font_weight == Some(FontWeight::SEMIBOLD)
        }));
        let base = TextStyle::default();
        let runs = inline.text_runs(&base);
        assert_eq!(
            runs.iter().map(|run| run.len).sum::<usize>(),
            inline.text.len()
        );
        assert!(runs.iter().any(|run| {
            run.font.family == CODE_FONT
                && run.len == "路径".len()
                && run.underline.is_some()
                && run.background_color.is_some()
        }));
    }
}
