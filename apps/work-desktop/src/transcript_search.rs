use gpui::{
    App, Bounds, Context, FocusHandle, IntoElement, Pixels, WeakFocusHandle, Window, div,
    prelude::*, px,
};

use super::{
    ActivityItem, Row, Shell, ToolView, editor::SearchInput, message_attachments, tool_result,
    transcript::RowChange, transcript_history::SearchScope,
};
use crate::icons::icon;
use serde_json::Value;

#[cfg_attr(test, derive(Debug, PartialEq))]
struct Hit {
    row: usize,
    key: String,
    tool_preview: Option<String>,
}

fn tool_excerpt(block: &ToolView, history: &[Value], query: &str) -> Option<String> {
    // Only search the public output (or an observed patch), never request
    // arguments, internal notes, or the encoded bytes of image attachments.
    let images = block
        .result_message
        .is_none()
        .then(|| message_attachments::live_tool_images(&block.output))
        .flatten();
    let patch = (block.output.trim().is_empty() && block.result_message.is_some())
        .then(|| tool_result::ToolResult::present(block, history, ""));
    let text = if let Some(images) = &images {
        &images.text
    } else if let Some(patch) = &patch {
        patch.raw_text(block)
    } else {
        block.output.as_str()
    };
    let lower = text.to_lowercase();
    let offset = lower.find(query)?;
    // A lowercase byte offset may not be a character boundary in the original.
    let before = lower[..offset].chars().count();
    let mut chars = text.chars().skip(before.saturating_sub(18));
    let snippet: String = chars.by_ref().take(120).collect();
    let start = if before > 18 { "…" } else { "" };
    let end = if chars.next().is_some() { "…" } else { "" };
    Some(format!(
        "{} · {start}{}{end}",
        block.name,
        snippet.replace(['\n', '\r', '\t'], " ")
    ))
}

fn search_rows<'a>(
    rows: impl Iterator<Item = (usize, &'a Row)>,
    history: &[Value],
    query: &str,
    tools: bool,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    if query.is_empty() {
        return hits;
    }
    for (index, row) in rows {
        let text = match row {
            Row::User { text, .. } => text,
            Row::Assistant { view, .. } => &view.copy_text,
            Row::Notice { view, .. } => &view.copy_text,
            Row::Failure { detail, .. } => detail,
            Row::Activity { items, .. } if tools => {
                for item in items {
                    if let ActivityItem::Tool { key, block } = item
                        && let Some(preview) = tool_excerpt(block, history, query)
                    {
                        hits.push(Hit {
                            row: index,
                            key: format!("tool-output/{key}"),
                            tool_preview: Some(preview),
                        });
                    }
                }
                continue;
            }
            Row::Activity { .. } | Row::Stopped { .. } | Row::TurnBoundary { .. } => continue,
        };
        if text.to_lowercase().contains(query) {
            hits.push(Hit {
                row: index,
                key: row.key().to_owned(),
                tool_preview: None,
            });
        }
    }
    hits
}

fn search_status(
    scope: SearchScope,
    empty: bool,
    current: Option<usize>,
    count: usize,
    zh: bool,
) -> String {
    let range = match (scope, zh) {
        (SearchScope::All, true) => "全部历史",
        (SearchScope::All, false) => "All history",
        (_, true) => "已加载消息",
        (_, false) => "Loaded messages",
    };
    let mut status = match (current, empty, zh) {
        (Some(index), _, _) => format!("{range} · {} / {count}", index + 1),
        (None, true, _) => range.to_owned(),
        (None, false, _) if matches!(scope, SearchScope::Scanning(_)) => range.to_owned(),
        (None, false, true) => format!("{range}中没有匹配结果"),
        (None, false, false) => format!("No matches in {}", range.to_lowercase()),
    };
    match (scope, zh) {
        (SearchScope::Scanning(pages), true) => {
            status.push_str(&format!(" · 正在搜索，已读 {pages} 页"))
        }
        (SearchScope::Scanning(pages), false) => {
            status.push_str(&format!(" · Searching, {pages} pages read"))
        }
        (SearchScope::Retry, true) => status.push_str(" · 历史读取失败"),
        (SearchScope::Retry, false) => status.push_str(" · History read failed"),
        (SearchScope::Unavailable, true) => status.push_str(" · 暂时无法读取更早消息"),
        (SearchScope::Unavailable, false) => status.push_str(" · Earlier messages unavailable"),
        _ => {}
    }
    status
}

pub(super) struct Find {
    pub(super) open: bool,
    pub(super) input: SearchInput,
    scope: FocusHandle,
    pub(super) workbench_scope: FocusHandle,
    return_focus: Option<WeakFocusHandle>,
    query: String,
    tools: bool,
    matches: Vec<Hit>,
    current: Option<usize>,
    jump: bool,
}

impl Find {
    pub(super) fn new(cx: &Context<Shell>) -> Self {
        Self {
            open: false,
            input: SearchInput::new(cx),
            scope: cx.focus_handle(),
            workbench_scope: cx.focus_handle(),
            return_focus: None,
            query: String::new(),
            tools: false,
            matches: Vec::new(),
            current: None,
            jump: false,
        }
    }

    pub(super) fn reset(&mut self) {
        self.open = false;
        self.input.clear();
        self.return_focus = None;
        self.query.clear();
        self.tools = false;
        self.matches.clear();
        self.current = None;
        self.jump = false;
    }

    fn refresh(&mut self, rows: &[Row], history: &[Value], change: RowChange) -> bool {
        if !self.open {
            return false;
        }
        let query = self.input.buffer.text.trim();
        let mut narrowing = false;
        let query_changed = if self.input.buffer.is_committed() {
            let query = query.to_lowercase();
            if query != self.query {
                // Extending the committed query can only remove matches with
                // the same rows and tool settings. Rescan after any frame change.
                narrowing = change == RowChange::None
                    && !self.query.is_empty()
                    && query.starts_with(&self.query);
                self.query = query;
                true
            } else {
                false
            }
        } else {
            false
        };
        if !query_changed {
            if change == RowChange::None || self.query.is_empty() {
                return false;
            }
            if change == RowChange::StreamingTail
                && let Some(Row::Assistant { key, view, .. }) = rows.last()
            {
                // Only the final assistant hit can appear or disappear. Markdown
                // completion can remove previously searchable delimiters.
                let row = rows.len() - 1;
                let matched = self.matches.last().is_some_and(|hit| hit.row == row);
                let matches = view.copy_text.to_lowercase().contains(&self.query);
                if matches && !matched {
                    self.matches.push(Hit {
                        row,
                        key: key.clone(),
                        tool_preview: None,
                    });
                } else if !matches && matched {
                    self.matches.pop();
                }
                if self.current.is_none_or(|index| index >= self.matches.len()) {
                    self.current = (!self.matches.is_empty()).then_some(0);
                    self.jump = self.current.is_some();
                }
                return false;
            }
        }
        let previous = self.current.map(|index| self.matches[index].key.as_str());
        let matches = if narrowing {
            let mut previous_row = None;
            let candidates = self.matches.iter().filter_map(|hit| {
                (previous_row.replace(hit.row) != Some(hit.row))
                    .then(|| rows.get(hit.row).map(|row| (hit.row, row)))
                    .flatten()
            });
            search_rows(candidates, history, &self.query, self.tools)
        } else {
            search_rows(rows.iter().enumerate(), history, &self.query, self.tools)
        };
        let retained = previous
            .filter(|_| !query_changed)
            .and_then(|key| matches.iter().position(|hit| hit.key == key));
        self.current = retained.or_else(|| (!matches.is_empty()).then_some(0));
        self.jump = self.current.is_some() && (self.jump || retained.is_none());
        self.matches = matches;
        query_changed
    }

    pub(super) fn tool_preview(&self, row: usize) -> Option<&str> {
        let hit = self.matches.get(self.current?)?;
        hit.tool_preview.as_deref().filter(|_| hit.row == row)
    }

    pub(super) fn jump_row(&self) -> Option<usize> {
        self.active_row().filter(|_| self.jump)
    }

    pub(super) fn active_row(&self) -> Option<usize> {
        self.current.map(|index| self.matches[index].row)
    }
}

impl Shell {
    pub(super) fn transcript_search_visible(&self) -> bool {
        self.session.is_some()
            && self.layout.overlay.is_none()
            && !self.layout.inspector_fullscreen
            && self.navigation_keyboard_enabled()
    }

    pub(super) fn open_transcript_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_menus_for_search(window);
        let find = &mut self.transcript.search;
        if !find.open {
            find.return_focus = window.focused(cx).map(|focus| focus.downgrade());
            find.open = true;
        }
        self.browser.restore_composer_focus();
        self.composer.inputs.end_drag();
        find.input.buffer.select_all();
        find.input.focus.focus(window);
        cx.notify();
    }

    pub(super) fn close_transcript_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let find = &mut self.transcript.search;
        if !find.open {
            return false;
        }
        let focused = find.scope.contains_focused(window, cx);
        let return_focus = find.return_focus.take().and_then(|focus| focus.upgrade());
        find.reset();
        self.transcript.earlier.cancel_search();
        self.composer.inputs.end_drag();
        if focused {
            if let Some(focus) =
                return_focus.filter(|focus| find.workbench_scope.contains(focus, window))
            {
                focus.focus(window);
            } else {
                self.focus_composer(window);
            }
        }
        cx.notify();
        true
    }

    pub(super) fn sync_transcript_search(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !visible {
            self.close_transcript_search(window, cx);
        }
        if !self.transcript.search.open
            && self.transcript.search.scope.contains_focused(window, cx)
            && self.navigation_keyboard_enabled()
        {
            self.focus_composer(window);
        }
        self.refresh_transcript_search(RowChange::None);
    }

    pub(super) fn refresh_transcript_search(&mut self, change: RowChange) {
        let rows = if self.session.is_some() && self.session == self.transcript.session {
            self.transcript.rows.as_slice()
        } else {
            &[]
        };
        if self
            .transcript
            .search
            .refresh(rows, &self.transcript.history, change)
        {
            self.transcript.earlier.cancel_search();
        }
    }

    pub(super) fn step_transcript_search(&mut self, previous: bool, cx: &mut Context<Self>) {
        self.refresh_transcript_search(RowChange::None);
        let find = &mut self.transcript.search;
        if let Some(current) = find.current {
            let len = find.matches.len();
            find.current = Some(if previous {
                current.checked_sub(1).unwrap_or(len - 1)
            } else {
                (current + 1) % len
            });
            find.jump = true;
            cx.notify();
        }
    }

    pub(super) fn transcript_search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let find = &self.transcript.search;
        let palette = self.palette;
        let scope = self.history_search_scope();
        let searching = matches!(scope, SearchScope::Scanning(_));
        let ready = !find.query.is_empty() && find.input.buffer.is_committed();
        let status = search_status(
            scope,
            find.query.is_empty(),
            find.current,
            find.matches.len(),
            self.preferences.locale == super::settings::Locale::ZhCn,
        );
        let action = match scope {
            SearchScope::Available => Some(self.tr("搜索全部历史", "Search all history")),
            SearchScope::Scanning(_) => Some(self.tr("取消", "Cancel")),
            SearchScope::Retry => Some(self.tr("重试全部历史", "Retry full search")),
            _ => None,
        };
        let switches = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .when_some(action, |row, label| {
                let enabled = ready || searching;
                row.child(
                    self.navigation_control(self.button("find-history", label), enabled)
                        .when_some(self.transcript.earlier.search_error(), |button, detail| {
                            self.navigation_tooltip(button, detail.to_owned())
                        })
                        .when(!enabled, |button| button.opacity(0.5).cursor_default())
                        .when(enabled, |button| {
                            button.on_click(cx.listener(|shell, _, window, cx| {
                                shell.toggle_history_search(cx);
                                shell.transcript.search.input.focus.focus(window);
                            }))
                        }),
                )
            })
            .child(
                self.navigation_control(self.button("find-tools", ""), true)
                    .gap_1()
                    .child(
                        div()
                            .size(px(14.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .rounded(px(3.))
                            .border_color(if find.tools {
                                palette.info
                            } else {
                                palette.muted
                            })
                            .when(find.tools, |mark| {
                                mark.child(icon("check", 12., palette.info))
                            }),
                    )
                    .child(self.text(
                        self.tr("包含工具输出", "Include tool output"),
                        12.,
                        palette.text,
                    ))
                    .on_click(cx.listener(|shell, event: &gpui::ClickEvent, window, cx| {
                        shell.transcript.search.tools = !shell.transcript.search.tools;
                        shell.refresh_transcript_search(RowChange::All);
                        if event.mouse_position().is_some() {
                            shell.transcript.search.input.focus.focus(window);
                        }
                        cx.notify();
                    })),
            );
        div()
            .track_focus(&find.scope)
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(palette.line)
            .bg(palette.bg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .child(icon("search", 14.0, palette.muted))
                    .child(self.transcript_find_input(cx))
                    .children(
                        [
                            (
                                "find-previous",
                                "chevron-up",
                                self.tr("上一个", "Previous"),
                                true,
                            ),
                            (
                                "find-next",
                                "chevron-down",
                                self.tr("下一个", "Next"),
                                false,
                            ),
                        ]
                        .map(|(id, glyph, label, previous)| {
                            self.navigation_tooltip(
                                self.navigation_control(
                                    self.icon_button(id, glyph, 26.),
                                    find.current.is_some(),
                                )
                                .when(find.current.is_none(), |button| {
                                    button.opacity(0.5).cursor_default()
                                })
                                .when(
                                    find.current.is_some(),
                                    |button| {
                                        button.on_click(cx.listener(move |shell, _, _, cx| {
                                            shell.step_transcript_search(previous, cx);
                                        }))
                                    },
                                ),
                                label,
                            )
                        }),
                    )
                    .child(
                        self.navigation_tooltip(
                            self.navigation_control(self.icon_button("find-close", "x", 26.), true)
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    shell.close_transcript_search(window, cx);
                                })),
                            self.tr("关闭", "Close"),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_1()
                    .child(
                        self.text(
                            status,
                            12.,
                            if matches!(scope, SearchScope::Retry) {
                                palette.warning
                            } else {
                                palette.muted
                            },
                        )
                        .min_w_0(),
                    )
                    .child(switches),
            )
    }

    pub(super) fn transcript_search_layout(
        &self,
        reading_layout: impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
        let view = cx.weak_entity();
        let session = self.session;
        let find = &self.transcript.search;
        let active = find
            .current
            .filter(|_| find.jump)
            .map(|index| (find.matches[index].row, find.matches[index].key.clone()));
        let scroll = self.transcript.scroll.clone();
        move |bounds, window, cx| {
            let jump = active.as_ref().and_then(|(index, key)| {
                let row = bounds.get(*index)?;
                let target = (scroll.offset().y + scroll.bounds().top() + px(8.0) - row.top())
                    .clamp(-scroll.max_offset().height, px(0.0));
                Some((key, target))
            });
            reading_layout(bounds, window, cx);
            let Some((key, target)) = jump else { return };
            let view = view.clone();
            let key = key.clone();
            window.defer(cx, move |_, cx| {
                let _ = view.update(cx, |shell, cx| {
                    let find = &mut shell.transcript.search;
                    if shell.session == session
                        && find.jump
                        && find
                            .current
                            .is_some_and(|current| find.matches[current].key == key)
                    {
                        find.jump = false;
                        shell
                            .transcript
                            .reading
                            .scroll_to(&shell.transcript.scroll, target);
                        cx.notify();
                    }
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::present_rows;
    use serde_json::json;
    use work_viewmodel::transcript::TranscriptOrder;

    #[test]
    fn partial_results_never_claim_the_entire_conversation_was_searched() {
        for scope in [
            SearchScope::Loaded,
            SearchScope::Available,
            SearchScope::Unavailable,
            SearchScope::Retry,
            SearchScope::Scanning(3),
        ] {
            let status = search_status(scope, false, None, 0, true);
            assert!(status.contains("已加载消息"));
            assert!(!status.contains("全部历史"));
        }
        assert!(
            search_status(SearchScope::Scanning(3), false, None, 0, true).contains("已读 3 页")
        );
        assert!(search_status(SearchScope::All, false, None, 0, true).contains("全部历史"));
        assert_eq!(
            search_status(SearchScope::All, false, Some(1), 3, false),
            "All history · 2 / 3"
        );
    }

    #[test]
    fn tool_results_are_opt_in_and_individually_navigable_inside_one_row() {
        let history = [
            json!({"entryId":"question","role":"user","content":"看一下 Database"}),
            json!({"entryId":"calls","role":"assistant","content":[
                {"type":"thinking","thinking":"internal-note"},
                {"type":"toolCall","id":"one","name":"read","arguments":{"path":"argument-only"}},
                {"type":"toolCall","id":"two","name":"ls","arguments":{}}
            ]}),
            json!({"entryId":"first","role":"toolResult","toolCallId":"one","content":"Database 迁移"}),
            json!({"entryId":"second","role":"toolResult","toolCallId":"two","content":"DATABASE 备份"}),
        ];
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "fixture",
            &history,
            &[],
            None,
            Default::default(),
            &[],
        );
        assert!(search_rows(rows.iter().enumerate(), &history, "", true).is_empty());
        assert_eq!(
            search_rows(rows.iter().enumerate(), &history, "database", false).len(),
            1
        );
        let matches = search_rows(rows.iter().enumerate(), &history, "database", true);
        assert_eq!(matches.len(), 3);
        assert!(matches[0].tool_preview.is_none());
        assert_eq!(matches[1].row, matches[2].row);
        assert_ne!(matches[1].key, matches[2].key);
        assert!(matches[1].tool_preview.as_deref().unwrap().contains("迁移"));
        assert!(matches[2].tool_preview.as_deref().unwrap().contains("备份"));
        for hidden in ["internal-note", "argument-only"] {
            assert!(search_rows(rows.iter().enumerate(), &history, hidden, true).is_empty());
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn refining_the_query_preserves_full_scan_results_and_tool_previews(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        let history = [
            json!({"entryId":"first","role":"user","content":"Database migration"}),
            json!({"entryId":"calls","role":"assistant","content":[
                {"type":"toolCall","id":"one","name":"read","arguments":{}},
                {"type":"toolCall","id":"two","name":"bash","arguments":{}}
            ]}),
            json!({"entryId":"result-one","role":"toolResult","toolCallId":"one","content":"DATABASE migration succeeded"}),
            json!({"entryId":"result-two","role":"toolResult","toolCallId":"two","content":"Database backup"}),
            json!({"entryId":"last","role":"assistant","content":"Backup database completed"}),
        ];
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "refine",
            &history,
            &[],
            None,
            Default::default(),
            &[],
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            let shell = cx.new(|cx| {
                Shell::new(
                    crate::data::Snapshot::fixture(),
                    None,
                    gpui::WindowAppearance::Light,
                    cx,
                )
            });
            shell.update(cx, |shell, _| {
                let find = &mut shell.transcript.search;
                find.open = true;
                find.tools = true;
                for (query, change) in [
                    ("Data", RowChange::None),
                    ("Database", RowChange::None),
                    ("Database m", RowChange::None),
                    ("Database missing", RowChange::None),
                    ("Database missing longer", RowChange::None),
                    ("Database", RowChange::None),
                    ("Backup", RowChange::None),
                    ("Backup database", RowChange::All),
                ] {
                    find.input.buffer.select_all();
                    find.input.buffer.replace(None, query);
                    assert!(find.refresh(&rows, &history, change));
                    assert_eq!(
                        find.matches,
                        search_rows(
                            rows.iter().enumerate(),
                            &history,
                            &query.to_lowercase(),
                            true
                        )
                    );
                    assert_eq!(find.current, (!find.matches.is_empty()).then_some(0));
                }
            });
        });
    }

    #[test]
    fn live_tool_matches_exclude_image_data_and_show_nearby_unicode_text() {
        let output = json!([
            {"type":"text","text":format!("{}\n迁移成功", "结果".repeat(50))},
            {"type":"image","mimeType":"image/png","data":"encoded-bytes"}
        ]);
        let blocks = [work_core::MessageBlock::ToolCall {
            id: "call".into(),
            name: "read".into(),
            arguments: "{}".into(),
            output: output.to_string(),
            status: work_core::ToolStatus::Completed,
        }];
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "fixture",
            &[],
            &blocks,
            None,
            Default::default(),
            &[],
        );
        assert!(search_rows(rows.iter().enumerate(), &[], "encoded-bytes", true).is_empty());
        let matches = search_rows(rows.iter().enumerate(), &[], "迁移", true);
        assert_eq!(matches.len(), 1);
        assert!(
            matches[0]
                .tool_preview
                .as_deref()
                .unwrap()
                .contains("迁移成功")
        );
    }
}
