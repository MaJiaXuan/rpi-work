//! File reference completion uses the selected node's project directory API.

use std::ops::Range;

use gpui::{
    AnyElement, Context, IntoElement, ScrollStrategy, Task, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};
use rpi_extcore::reply::ReplyKind;
use work_client::{ClientError, FileEntry, FileListing, LocalError};

use crate::{icons::icon, prompt::FileReference};

use super::{
    DraftKey, Shell,
    project_files::{Contents, Route},
};

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    draft: DraftKey,
    project: String,
    directory: String,
}

#[derive(Default)]
pub(super) struct Panel {
    scope: Option<Scope>,
    request: Option<(Task<()>, tokio::task::AbortHandle)>,
    listing: Option<FileListing>,
    error: bool,
    selected: usize,
    filter: String,
    scroll: UniformListScrollHandle,
    dismissed: Option<(DraftKey, u64)>,
}

impl Panel {
    fn next_page(&self) -> Option<String> {
        self.listing
            .as_ref()?
            .pagination
            .as_ref()?
            .next_cursor
            .clone()
    }

    fn matching_entries(&self, name: &str) -> Vec<usize> {
        let name = name.to_lowercase();
        self.listing
            .iter()
            .flat_map(|listing| &listing.entries)
            .enumerate()
            .filter(|(_, entry)| {
                !entry.path.contains(['@', '\\', '"']) && entry.name.to_lowercase().contains(&name)
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn entry(&self, index: usize) -> Option<&FileEntry> {
        self.listing.as_ref()?.entries.get(index)
    }

    fn has_page_row(&self) -> bool {
        self.request.is_some() || self.error || self.next_page().is_some()
    }

    fn reset(&mut self) {
        if let Some((_, request)) = self.request.take() {
            request.abort();
        }
        *self = Self {
            dismissed: self.dismissed,
            ..Self::default()
        };
    }
}

fn directory_changed(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Local(LocalError::Service {
            kind: ReplyKind::Conflict,
            ..
        })
    ) || matches!(error, ClientError::Api { status, .. } if status.as_u16() == 409)
}

fn query(text: &str, head: usize) -> Option<(Range<usize>, &str, &str)> {
    let prefix = text.get(..head)?;
    if text[head..].starts_with(|ch: char| !ch.is_whitespace()) {
        return None;
    }
    let quoted = prefix.rmatch_indices("@\"").find_map(|(start, _)| {
        let at_boundary = start == 0 || prefix[..start].ends_with(char::is_whitespace);
        let token = &prefix[start + 2..];
        (at_boundary && !token.contains('"')).then_some((start, token))
    });
    let (start, token) = match quoted {
        Some(reference) => reference,
        None => {
            let start = prefix.rfind(char::is_whitespace).map_or(0, |i| {
                i + prefix[i..].chars().next().map_or(0, char::len_utf8)
            });
            (start, prefix[start..].strip_prefix('@')?)
        }
    };
    if token.starts_with('/') || token.contains(['@', '\\', '"']) {
        return None;
    }
    let (directory, name) = token.rsplit_once('/').unwrap_or(("", token));
    if directory.split('/').any(|part| matches!(part, "." | "..")) {
        return None;
    }
    Some((start..head, directory, name))
}

impl Shell {
    fn reference_query(&self) -> Option<(Scope, Range<usize>, &str)> {
        if self.node.is_none()
            || !self.navigation_keyboard_enabled()
            || self.layout.overlay.is_some()
            || self.composer.commands.add.is_some()
        {
            return None;
        }
        let draft = self.draft_key();
        let buffer = &self.drafts.get(&draft)?.input;
        if self.composer.file_references.dismissed == Some((draft, buffer.revision)) {
            return None;
        }
        let (text, head) = buffer.completion_text()?;
        let (range, directory, name) = query(text, head)?;
        let project = self.snapshot.projects.get(self.project?)?.id.clone();
        Some((
            Scope {
                draft,
                project,
                directory: directory.into(),
            },
            range,
            name,
        ))
    }

    pub(super) fn sync_file_references(&mut self, window: &Window, cx: &mut Context<Self>) {
        let query = self
            .composer
            .inputs
            .focus
            .is_focused(window)
            .then(|| self.reference_query())
            .flatten()
            .map(|(scope, _, name)| (scope, name.to_owned()));
        let (scope, filter) = query.unzip();
        let filter = filter.unwrap_or_default();
        if self.composer.file_references.scope == scope {
            if self.composer.file_references.filter != filter {
                self.composer.file_references.filter = filter;
                self.composer.file_references.selected = 0;
                self.composer
                    .file_references
                    .scroll
                    .scroll_to_item(0, ScrollStrategy::Top);
            }
            return;
        }
        self.composer.file_references.reset();
        self.composer.file_references.scope = scope;
        self.composer.file_references.filter = filter;
        self.read_reference_page(cx);
    }

    fn read_reference_page(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.composer.file_references;
        if panel.request.is_some() {
            return;
        }
        let (Some(node), Some(scope)) = (self.node.as_ref(), panel.scope.clone()) else {
            return;
        };
        let cursor = panel.next_page();
        panel.error = false;
        let read = node.read_project(
            scope.project.clone(),
            Route::Directory {
                path: scope.directory.clone(),
                cursor: cursor.clone(),
            },
        );
        let request = read.abort_handle();
        let display = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |shell, cx| {
                let panel = &mut shell.composer.file_references;
                if panel.scope.as_ref() != Some(&scope) {
                    return;
                }
                panel.request = None;
                match result {
                    Ok(Ok(Contents::Directory(page))) => {
                        match panel.listing.as_mut().filter(|_| cursor.is_some()) {
                            Some(listing) => {
                                listing.entries.extend(page.entries);
                                listing.pagination = page.pagination;
                            }
                            None => panel.listing = Some(page),
                        }
                    }
                    Ok(Err(error)) if directory_changed(&error) => {
                        // A cursor belongs to one directory revision. Retry this one from the start.
                        panel.listing = None;
                        panel.selected = 0;
                        panel.error = true;
                    }
                    _ => panel.error = true,
                }
                cx.notify();
            });
        });
        self.composer.file_references.request = Some((display, request));
        cx.notify();
    }

    fn file_reference_matches(&self) -> Option<(Range<usize>, Vec<usize>)> {
        let (scope, range, name) = self.reference_query()?;
        if self.composer.file_references.scope.as_ref() != Some(&scope) {
            return None;
        }
        Some((range, self.composer.file_references.matching_entries(name)))
    }

    fn insert_file_reference(&mut self, path: &str, directory: bool, cx: &mut Context<Self>) {
        let Some((range, entries)) = self.file_reference_matches() else {
            return;
        };
        if !entries
            .into_iter()
            .filter_map(|index| self.composer.file_references.entry(index))
            .any(|entry| entry.path == path && (entry.kind == "directory") == directory)
        {
            return;
        }
        let key = self.draft_key();
        let draft = self.drafts.edit(key);
        if directory {
            let value = if path.contains(char::is_whitespace) {
                format!("@\"{path}/")
            } else {
                format!("@{path}/")
            };
            draft.input.replace_completion(range, &value);
        } else if draft.add_file_reference(path) {
            draft.input.replace_completion(range, "");
            self.track_reference(path, cx);
        }
        self.composer.file_references.selected = 0;
        cx.notify();
    }

    pub(super) fn file_reference_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some((_, entries)) = self.file_reference_matches() else {
            return false;
        };
        let len = entries.len() + usize::from(self.composer.file_references.has_page_row());
        let index = self
            .composer
            .file_references
            .selected
            .min(len.saturating_sub(1));
        match key {
            "up" | "down" if len > 0 => {
                let step = if key == "up" { len - 1 } else { 1 };
                let selected = (index + step) % len;
                self.composer.file_references.selected = selected;
                self.composer.file_references.scroll.scroll_to_item(
                    selected,
                    if key == "up" {
                        ScrollStrategy::Top
                    } else {
                        ScrollStrategy::Bottom
                    },
                );
            }
            "tab" | "enter" if len > 0 => {
                if let Some(entry) = entries
                    .get(index)
                    .and_then(|&index| self.composer.file_references.entry(index))
                {
                    let (path, directory) = (entry.path.clone(), entry.kind == "directory");
                    self.insert_file_reference(&path, directory, cx);
                } else {
                    self.read_reference_page(cx);
                }
            }
            "escape" => {
                let draft = self.draft_key();
                self.composer.file_references.dismissed = self
                    .drafts
                    .get(&draft)
                    .map(|draft_state| (draft, draft_state.input.revision));
                self.composer.file_references.reset();
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn file_reference_chips(
        &self,
        items: &[FileReference],
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if items.is_empty() {
            return None;
        }
        let palette = self.palette;
        let key = self.draft_key();
        Some(
            div()
                .id("file-reference-chips")
                .flex()
                .flex_wrap()
                .gap_1()
                .max_h(px(100.0))
                .overflow_y_scroll()
                .pb_2()
                .children(items.iter().map(|item| {
                    let id = item.id;
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .max_w_full()
                        .pl_2()
                        .rounded(px(5.0))
                        .bg(palette.subtle)
                        .child(icon("code-xml", 13.0, palette.muted).flex_none())
                        .child(
                            self.text(item.path.clone(), 12.0, palette.text)
                                .min_w_0()
                                .truncate(),
                        )
                        .child(
                            self.navigation_tooltip(
                                self.navigation_control(
                                    self.button(("remove-file-reference", id), "")
                                        .w(px(22.0))
                                        .px_0()
                                        .child(icon("x", 14.0, palette.muted)),
                                    self.layout.overlay.is_none(),
                                )
                                .h(px(24.0))
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        if shell.draft_key() != key {
                                            return;
                                        }
                                        if let Some(draft) = shell.drafts.get_mut(&key) {
                                            draft.references.retain(|item| item.id != id);
                                            draft.attachment_notice = None;
                                        }
                                        shell.focus_composer(window);
                                        cx.notify();
                                    },
                                )),
                                format!("移除文件引用 {}", item.path),
                            ),
                        )
                }))
                .into_any_element(),
        )
    }

    fn file_reference_row(
        &self,
        index: usize,
        entry: Option<&FileEntry>,
        selected: usize,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let palette = self.palette;
        let button = self
            .button(("file-reference", index), "")
            .justify_start()
            .min_w_0()
            .when(index == selected, |button| button.bg(palette.subtle));
        if let Some(entry) = entry {
            let path = entry.path.clone();
            let directory = entry.kind == "directory";
            let label = if directory {
                format!("{path}/")
            } else {
                path.clone()
            };
            let text = self
                .text(label.clone(), 12.0, palette.muted)
                .min_w_0()
                .truncate();
            self.navigation_tooltip(button.child(text), label)
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.insert_file_reference(&path, directory, cx);
                    shell.focus_composer(window);
                }))
        } else if self.composer.file_references.request.is_some() {
            button.cursor_default().child(self.text(
                self.tr("正在读取项目文件…", "Loading project files…"),
                12.0,
                palette.muted,
            ))
        } else {
            let label = if self.composer.file_references.error {
                self.tr(
                    "无法读取项目目录 · 重试",
                    "Could not load directory · Retry",
                )
            } else {
                self.tr("加载更多", "Load more")
            };
            button
                .child(self.text(label, 12.0, palette.muted))
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.read_reference_page(cx);
                    shell.focus_composer(window);
                }))
        }
    }

    pub(super) fn file_reference_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (_, entries) = self.file_reference_matches()?;
        let palette = self.palette;
        let panel = &self.composer.file_references;
        let row_count = entries.len() + usize::from(panel.has_page_row());
        let selected = panel.selected.min(row_count.saturating_sub(1));
        Some(
            div()
                .flex()
                .flex_col()
                .w_full()
                .my_1()
                .rounded(px(8.0))
                .border_1()
                .border_color(palette.line)
                .p_1()
                .when(row_count == 0, |menu| {
                    menu.child(
                        self.text(
                            self.tr(
                                "当前目录没有匹配的文件",
                                "No matching files in this directory",
                            ),
                            12.0,
                            palette.muted,
                        )
                        .p_1(),
                    )
                })
                .when(row_count > 0, |menu| {
                    menu.child(
                        uniform_list(
                            "file-reference-options",
                            row_count,
                            cx.processor(move |shell, range: Range<usize>, _, cx| {
                                range
                                    .map(|index| {
                                        let entry = entries
                                            .get(index)
                                            .and_then(|&i| shell.composer.file_references.entry(i));
                                        shell.file_reference_row(index, entry, selected, cx)
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(panel.scroll.clone())
                        .w_full()
                        .h(px(28.0 * row_count.min(6) as f32)),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_matching_file_can_be_selected_in_a_directory_larger_than_the_menu() {
        let files = (1..=12)
            .map(|n| FileEntry {
                path: format!("src/Module{n}.rs"),
                name: format!("Module{n}.rs"),
                kind: "file".into(),
                size: 0,
            })
            .collect();
        let panel = Panel {
            listing: Some(FileListing {
                path: "src".into(),
                entries: files,
                pagination: None,
            }),
            ..Default::default()
        };
        let matches = panel.matching_entries("module");
        assert_eq!(matches.len(), 12);
        assert_eq!(panel.entry(matches[11]).unwrap().path, "src/Module12.rs");
        assert_eq!(panel.matching_entries("12"), vec![11]);
    }

    #[test]
    fn only_a_relative_reference_near_the_caret_opens_the_menu() {
        assert_eq!(query("查 @src/主", 12), Some((4..12, "src", "主")));
        assert_eq!(query("name@example.org", 16), None);
        assert_eq!(query("@../secret", 10), None);
        assert_eq!(query("@/tmp", 5), None);
    }
}
