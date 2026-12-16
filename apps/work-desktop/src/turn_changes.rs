//! Per-turn file changes derived from successful tool results captured in the transcript.
use super::{
    Row, Shell,
    change_location::Change,
    tool_files,
    tool_preview::{MAX_PATCH_BYTES, MAX_PATCH_ROWS},
};
use crate::icons::icon;
use gpui::{Context, Div, FontWeight, div, prelude::*, px};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
    sync::{Arc, Weak},
};
use work_viewmodel::{
    conversation::{
        markdown::FileReference,
        tool_display,
        transcript_view::{ActivityItem, ToolView},
    },
    diff_view::{self, LineCounts},
};

#[derive(Clone)]
struct Edit {
    path: String,
    diff: Option<(LineCounts, Rc<str>)>,
}

fn patch_path<'a>(old: &'a str, new: &'a str) -> &'a str {
    if new == "/dev/null" {
        old.strip_prefix("a/").unwrap_or(old)
    } else if old == "/dev/null" || old != new && old.starts_with("a/") {
        new.strip_prefix("b/").unwrap_or(new)
    } else {
        new
    }
}

// Use the same validated hunk marks as the file inspector. A removed source line
// beginning with two hyphens must not be mistaken for the next file header.
fn patch_edits(patch: &str) -> Vec<Edit> {
    if patch.len() > MAX_PATCH_BYTES
        || patch.lines().take(MAX_PATCH_ROWS + 1).count() > MAX_PATCH_ROWS
    {
        return Vec::new();
    }
    let view = diff_view::present(patch, "");
    if !view.structured {
        return Vec::new();
    }
    let mut files = Vec::new();
    let mut start = 0;
    let mut old = "";
    let mut path = None;
    let mut counts = LineCounts::default();
    let mut offset = 0;
    let mut finish = |path: Option<&str>, start: usize, end: usize, counts: LineCounts| {
        if let Some(path) = path
            && counts != LineCounts::default()
        {
            files.push(Edit {
                path: path.into(),
                diff: Some((counts, Rc::from(&patch[start..end]))),
            });
        }
    };
    for (row, line) in view.rows.iter().zip(patch.split_inclusive('\n')) {
        let text = line.trim_end_matches(['\n', '\r']);
        match row.line.kind {
            "meta" if text.starts_with("diff --git ") || text.starts_with("--- ") => {
                finish(path.take(), start, offset, counts);
                counts = LineCounts::default();
                start = offset;
                old = text
                    .strip_prefix("--- ")
                    .unwrap_or("")
                    .split('\t')
                    .next()
                    .unwrap_or("");
            }
            "meta" if text.starts_with("+++ ") => {
                let new = text[4..].split('\t').next().unwrap_or("");
                path = Some(patch_path(old, new)).filter(|p| !p.is_empty());
            }
            "add" => counts.added += 1,
            "remove" => counts.removed += 1,
            _ => (),
        }
        offset += line.len();
    }
    finish(path, start, offset, counts);
    files
}

fn observed_edits(tool: &ToolView, history: &[Value]) -> Vec<Edit> {
    let location = || match tool.historical_arguments(history) {
        Some(value) if value.is_object() => tool_files::FileLocation::from_arguments(value),
        _ => tool_files::FileLocation::from_call(&tool.name, &tool.display_arguments(history))
            .map(|loc| loc.path),
    };
    let result = tool.result_message.and_then(|index| history.get(index));
    let patch = result
        .and_then(|msg| msg["details"]["patch"].as_str())
        .or_else(|| {
            (tool.output.starts_with("diff --git ") || tool.output.starts_with("--- "))
                .then_some(tool.output.as_str())
        });
    if let Some(patch) = patch {
        if patch.is_empty() {
            return Vec::new();
        }
        let mut edits = patch_edits(patch);
        // A single-file edit may report a repo-relative diff header even
        // when its tool argument explicitly named another checkout.
        if let [edit] = edits.as_mut_slice()
            && let Some(raw) = location()
            && let Some(file) = FileReference::parse(raw.strip_prefix('@').unwrap_or(&raw))
            && file.absolute()
            && file.line.is_none()
            && let Some(header) = FileReference::parse(&edit.path)
            && !header.absolute()
            && header.line.is_none()
            && file
                .path
                .strip_suffix(&header.path)
                .is_some_and(|prefix| prefix.ends_with('/'))
        {
            edit.path = file.path;
        }
        if !edits.is_empty() {
            return edits;
        }
    }
    if tool
        .name
        .rsplit('.')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("apply_patch"))
    {
        let mut lines = tool.output.lines();
        if lines.next() == Some("Success. Updated the following files:") {
            return lines
                .filter_map(|line| {
                    let (status, path) = line.split_once(' ')?;
                    (matches!(status, "A" | "M" | "D") && !path.is_empty()).then(|| Edit {
                        path: path.into(),
                        diff: None,
                    })
                })
                .collect();
        }
    }
    // Legacy or oversized writes can have a successful receipt without a diff.
    location()
        .into_iter()
        .map(|path| Edit { path, diff: None })
        .collect()
}

#[derive(Default)]
struct File {
    patches: Vec<Rc<str>>,
    counts: LineCounts,
    incomplete: bool,
}

pub(super) struct Summary {
    key: String,
    files: BTreeMap<String, File>,
    pub(super) copy_reply_index: Option<usize>,
    pub(super) fork_reply_index: Option<usize>,
}

impl Summary {
    fn is_open(&self, reading: &super::transcript::Reading, session: Option<usize>) -> bool {
        reading.is_open(session, &self.key, self.files.len() <= 3)
    }

    pub(super) fn visible_files(
        &self,
        reading: &super::transcript::Reading,
        session: Option<usize>,
    ) -> usize {
        if self.is_open(reading, session) {
            self.files.len()
        } else {
            0
        }
    }
}

#[derive(Default)]
pub(super) struct Summaries {
    pub(super) rows: HashMap<usize, Summary>,
    pub(super) copies: HashSet<usize>,
    pub(super) forks: HashSet<usize>,
}

struct LiveSummaries {
    revision: u64,
    len: usize,
    tail_finished: bool,
    root: String,
    summaries: Rc<Summaries>,
}

#[derive(Default)]
pub(super) struct Cache {
    history: Weak<Vec<Value>>,
    receipts: HashMap<usize, Vec<Edit>>,
    live: Option<LiveSummaries>,
}

impl Cache {
    pub(super) fn for_page(
        &mut self,
        rows: &[Row],
        history: &Arc<Vec<Value>>,
        root: &str,
        tail_finished: bool,
        live_revision: Option<u64>,
    ) -> Rc<Summaries> {
        if let Some(revision) = live_revision
            && let Some(cached) = &self.live
            && cached.revision == revision
            && cached.len == rows.len()
            && cached.tail_finished == tail_finished
            && cached.root == root
            && Weak::ptr_eq(&self.history, &Arc::downgrade(history))
        {
            return cached.summaries.clone();
        }
        let rows_count = rows.len();
        let rows = self.summaries(rows, history, root, tail_finished);
        let summaries = Rc::new(Summaries {
            copies: rows
                .values()
                .filter_map(|summary| summary.copy_reply_index)
                .collect(),
            forks: rows
                .values()
                .filter_map(|summary| summary.fork_reply_index)
                .collect(),
            rows,
        });
        if let Some(revision) = live_revision {
            self.live = Some(LiveSummaries {
                revision,
                len: rows_count,
                tail_finished,
                root: root.to_owned(),
                summaries: summaries.clone(),
            });
        }
        summaries
    }

    fn summaries(
        &mut self,
        rows: &[Row],
        history: &Arc<Vec<Value>>,
        root: &str,
        tail_finished: bool,
    ) -> HashMap<usize, Summary> {
        let history_id = Arc::downgrade(history);
        if !Weak::ptr_eq(&self.history, &history_id) {
            self.history = history_id;
            self.receipts.clear();
            self.live = None;
        }
        let mut result = HashMap::new();
        let mut starts = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.starts_turn())
            .peekable();
        while let Some((start, first)) = starts.next() {
            let end = match starts.peek() {
                Some((i, _)) => *i,
                None if tail_finished => rows.len(),
                None => break,
            };
            let mut files = BTreeMap::<String, File>::new();
            for row in &rows[start + 1..end] {
                let Row::Activity { items, .. } = row else {
                    continue;
                };
                for item in items {
                    let ActivityItem::Tool { block, .. } = item else {
                        continue;
                    };
                    if block.status != "completed" || !tool_display::is_file_change(&block.name) {
                        continue;
                    }
                    let live;
                    let edits = match block.result_message {
                        Some(i) => &*self
                            .receipts
                            .entry(i)
                            .or_insert_with(|| observed_edits(block, history)),
                        None => {
                            live = observed_edits(block, history);
                            &live
                        }
                    };
                    for edit in edits {
                        let path = tool_files::project_path(&edit.path, root)
                            .unwrap_or_else(|| edit.path.clone());
                        let file = files.entry(path).or_default();
                        if let Some((counts, patch)) = &edit.diff {
                            file.counts = file.counts + *counts;
                            file.patches.push(Rc::clone(patch));
                        } else {
                            file.incomplete = true;
                        }
                    }
                }
            }
            if !files.is_empty() {
                let mut replies =
                    rows[start + 1..end]
                        .iter()
                        .enumerate()
                        .rev()
                        .filter_map(|(offset, row)| {
                            row.reply_target()
                                .map(|(_, reply)| (start + 1 + offset, reply))
                        });
                let fork_reply_index = replies
                    .clone()
                    .next()
                    .and_then(|(index, reply)| reply.entry_id.as_ref().map(|_| index));
                let copy_reply_index =
                    replies.find_map(|(index, reply)| reply.can_copy().then_some(index));
                result.insert(
                    end - 1,
                    Summary {
                        key: format!("turn-changes/{}", first.key()),
                        files,
                        copy_reply_index,
                        fork_reply_index,
                    },
                );
            }
        }
        result
    }
}

impl Shell {
    fn change_counts(&self, counts: LineCounts) -> Div {
        div()
            .flex()
            .flex_none()
            .gap_2()
            .font_family(super::rich_text::CODE_FONT)
            .child(self.text(format!("+{}", counts.added), 12.0, self.palette.success))
            .child(self.text(format!("−{}", counts.removed), 12.0, self.palette.danger))
    }

    pub(super) fn turn_changes_panel(&self, summary: &Summary, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let n = summary.files.len();
        let open = summary.is_open(&self.transcript.reading, self.session);
        let title = if self.preferences.locale == super::settings::Locale::ZhCn {
            format!("已更改 {n} 个文件")
        } else if n == 1 {
            "1 file changed".into()
        } else {
            format!("{n} files changed")
        };
        let repeated = summary.files.values().any(|f| f.patches.len() > 1);
        let total = summary
            .files
            .values()
            .try_fold(LineCounts::default(), |sum, f| {
                (!f.incomplete).then_some(sum + f.counts)
            });
        let header = self
            .activity_disclosure("turn-changes", &summary.key, open, cx)
            .w_full()
            .px_3()
            .gap_2()
            .child(icon("file-diff", 14.0, palette.muted))
            .child(
                self.text(title, 13.0, palette.text)
                    .font_weight(FontWeight::MEDIUM),
            )
            .when(repeated && total.is_some(), |row| {
                row.child(self.text(self.tr("累计", "Total edits"), 11.0, palette.muted))
            })
            .when_some(total, |row, c| row.child(self.change_counts(c)))
            .child(div().flex_1())
            .child(icon(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.0,
                palette.muted,
            ));
        div()
            .w_full()
            .min_w_0()
            .mt_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.line)
            .overflow_hidden()
            .child(self.navigation_tooltip(
                header,
                self.tr(
                    "查看本轮工具记录的文件改动，行数按操作累计",
                    "View recorded changes for this turn; line counts are cumulative",
                ),
            ))
            .when(open, |panel| {
                panel.child(div().border_t_1().border_color(palette.line).children(
                    summary.files.iter().enumerate().map(|(i, (path, file))| {
                        let label = path.to_owned();
                        let session = self.session;
                        let patches = file.patches.clone();
                        let incomplete = file.incomplete;
                        let (directory, name) =
                            path.rsplit_once(['/', '\\']).unwrap_or(("", path.as_str()));
                        let row = self
                            .button(("turn-change-file", i), "")
                            .flex_1()
                            .min_w_0()
                            .h(px(30.0))
                            .px_3()
                            .gap_2()
                            .tab_index(0)
                            .tab_stop(
                                self.navigation_keyboard_enabled() && self.layout.overlay.is_none(),
                            )
                            .focus(|row| row.bg(palette.hover))
                            .child(icon("file", 13.0, palette.muted))
                            .child(
                                self.text(name.to_owned(), 12.0, palette.text)
                                    .min_w_0()
                                    .truncate(),
                            )
                            .when(!directory.is_empty(), |row| {
                                row.child(
                                    self.text(directory.to_owned(), 11.0, palette.muted)
                                        .min_w_0()
                                        .truncate(),
                                )
                            })
                            .child(div().flex_1())
                            .when(!incomplete, |row| {
                                row.child(self.change_counts(file.counts))
                            })
                            .child(icon("chevron-right", 11.0, palette.muted))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                if shell.session == session {
                                    shell.preview_turn_changes(
                                        &label, &patches, incomplete, window, cx,
                                    );
                                }
                            }));
                        let source = self.change_location_button(
                            ("turn-change-source", i),
                            Change::Turn(path),
                            cx,
                        );
                        let diff_tooltip =
                            format!("{} · {path}", self.tr("查看文件改动", "View File Changes"));
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .child(self.navigation_tooltip(row, diff_tooltip))
                            .child(source.mr_2())
                    }),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use work_viewmodel::transcript::TranscriptOrder;

    fn append_tool(
        messages: &mut Vec<Value>,
        id: &str,
        name: &str,
        path: &str,
        patch: Option<&str>,
        failed: bool,
    ) {
        messages.push(
            json!({"entryId":format!("call-{id}"),"role":"assistant","content":[
                {"type":"toolCall","id":id,"name":name,"arguments":{"path":path}}
            ]}),
        );
        messages.push(json!({"entryId":format!("result-{id}"),"role":"toolResult","toolCallId":id,"toolName":name,
            "isError":failed,"details":{"patch":patch},"content":[{"type":"text","text":"ok"}]}));
    }

    #[test]
    fn historical_turns_group_only_successful_changes_and_keep_their_recorded_diffs() {
        let user = |id| json!({"entryId":id,"role":"user","content":"edit"});
        let reply = |id| json!({"entryId":id,"role":"assistant","content":"done"});
        let p1 = "--- /repo/a.rs\n+++ /repo/a.rs\n@@ -1 +1 @@\n-old\n+first\n";
        let p2 = "--- a.rs\n+++ a.rs\n@@ -1 +1,2 @@\n-first\n+second\n+third\n";
        let mut messages = vec![user("u1"), reply("progress")];
        append_tool(
            &mut messages,
            "first",
            "edit",
            "/repo/a.rs",
            Some(p1),
            false,
        );
        append_tool(&mut messages, "second", "write", "a.rs", Some(p2), false);
        append_tool(&mut messages, "failed", "edit", "bad", Some(p1), true);
        append_tool(&mut messages, "look", "read", "readonly", None, false);
        append_tool(&mut messages, "noop", "write", "unchanged", Some(""), false);
        messages.extend([reply("r1"), user("u2")]);
        append_tool(&mut messages, "legacy", "write", "large.dat", None, false);
        messages.push(reply("r2"));
        messages.push(json!({"entryId":"attachment","role":"assistant","content":[
            {"type":"file","name":"output.zip","mimeType":"application/zip","data":"fixture"}
        ]}));
        let history = Arc::new(messages);
        let present = |history: &Arc<Vec<Value>>| {
            super::super::present_rows(
                &mut TranscriptOrder::default(),
                "turn-test",
                history,
                &[],
                None,
                Default::default(),
                &[],
            )
        };
        let mut rows = present(&history);
        let mut cache = Cache::default();
        let running = cache.summaries(&rows, &history, "/repo", false);
        let anchor = rows.iter().position(|r| r.key().contains("r1")).unwrap();
        assert_eq!(running.len(), 1);
        assert_eq!(running[&anchor].copy_reply_index, Some(anchor));
        assert_eq!(running[&anchor].fork_reply_index, Some(anchor));
        assert_eq!(running[&anchor].files.len(), 1);
        let file = &running[&anchor].files["a.rs"];
        assert_eq!(
            file.counts,
            LineCounts {
                added: 3,
                removed: 2
            }
        );
        assert_eq!(
            file.patches.iter().map(|p| p.as_ref()).collect::<Vec<_>>(),
            [p1, p2]
        );
        let cached = cache.for_page(&rows, &history, "/repo", false, Some(1));
        let same = cache.for_page(&rows, &history, "/repo", false, Some(1));
        assert!(Rc::ptr_eq(&cached, &same));
        assert!(cached.copies.contains(&anchor) && cached.forks.contains(&anchor));
        let different_root = cache.for_page(&rows, &history, "/elsewhere", false, Some(1));
        assert!(
            different_root.rows[&anchor]
                .files
                .contains_key("/repo/a.rs")
        );
        let settled = cache.for_page(&rows, &history, "/repo", true, Some(1));
        assert_eq!(settled.rows.len(), 2);
        let preview = cache.for_page(&rows[1..], &history, "/repo", true, None);
        assert_ne!(preview.rows.len(), settled.rows.len());
        let rebased = cache.for_page(&rows, &history, "/repo", true, Some(2));
        assert!(!Rc::ptr_eq(&settled, &rebased));
        assert_eq!(settled.rows.len(), rebased.rows.len());

        let finished = cache.summaries(&rows, &history, "/repo", true);
        assert_eq!(finished.len(), 2);
        let unmeasured = &finished[&(rows.len() - 1)].files["large.dat"];
        assert!(unmeasured.incomplete && unmeasured.patches.is_empty());
        let last_text_reply = rows.iter().position(|r| r.key().contains("r2")).unwrap();
        let final_reply = rows.len() - 1;
        rows.push(Row::Stopped { key: "stop".into() });
        let stopped = cache.summaries(&rows, &history, "/repo", true);
        assert_eq!(
            stopped[&(rows.len() - 1)].copy_reply_index,
            Some(last_text_reply)
        );
        assert_eq!(
            stopped[&(rows.len() - 1)].fork_reply_index,
            Some(final_reply)
        );
        let partial = cache.summaries(&rows[1..], &history, "/repo", false);
        assert!(partial.is_empty());
        let mut changed = (*history).clone();
        changed[3]["details"]["patch"] = json!("");
        let replacement = Arc::new(changed);
        let counts = cache.summaries(&present(&replacement), &replacement, "/repo", false);
        assert_eq!(
            counts[&anchor].files["a.rs"].counts,
            LineCounts {
                added: 2,
                removed: 1
            }
        );
    }

    #[test]
    fn relative_patch_headers_do_not_merge_edits_from_different_checkouts() {
        let mut messages = vec![json!({"entryId":"u","role":"user","content":"edit"})];
        let patch = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new\n";
        append_tool(
            &mut messages,
            "one",
            "edit",
            "/main/src/a.rs",
            Some(patch),
            false,
        );
        append_tool(
            &mut messages,
            "two",
            "edit",
            "/linked checkout/src/a.rs",
            Some(patch),
            false,
        );
        messages.push(json!({"entryId":"r","role":"assistant","content":"done"}));
        let history = Arc::new(messages);
        let rows = super::super::present_rows(
            &mut TranscriptOrder::default(),
            "different-checkouts",
            &history,
            &[],
            None,
            Default::default(),
            &[],
        );
        let turns = Cache::default().summaries(&rows, &history, "/main", true);
        let files = &turns.values().next().unwrap().files;
        assert_eq!(files.len(), 2);
        assert_eq!(files["src/a.rs"].counts.added, 1);
        assert_eq!(files["/linked checkout/src/a.rs"].counts.added, 1);
    }

    #[test]
    fn multi_file_patch_uses_validated_headers_and_never_counts_header_like_content_as_files() {
        let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n--- old\n+++ new\ndiff --git a/gone b/gone\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-removed\n";
        let files = patch_edits(patch);
        assert_eq!(
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["a", "gone"]
        );
        for f in &files {
            let (counts, source) = f.diff.as_ref().unwrap();
            assert_eq!(
                super::super::tool_preview::ToolDiff::observed(source)
                    .unwrap()
                    .counts(),
                (counts.added, counts.removed)
            );
        }
        assert!(patch_edits(patch.trim_end_matches("-removed\n")).is_empty());
        assert_eq!(patch_path("b/file", "b/file"), "b/file");
    }
}
