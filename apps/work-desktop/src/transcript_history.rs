//! Earlier pages loaded into the main transcript.

use std::{
    collections::HashSet,
    sync::{Arc, Weak},
};

use gpui::{Context, Div, Pixels, Task, div, prelude::*, px};
use serde_json::Value;
use work_client::{ClientError, MessagePage, canonical_entry_id};
use work_core::ConnectionState;

use super::Shell;
use crate::data::{AbortRead, HistoryPage, HistoryQuery, SessionFrame};

type SharedHistory = Weak<Vec<Value>>;

/// Share the scrollback reader, but only rebuild a long transcript at
/// progressively larger intervals (pages 1, 2, 4, 8, ... and the last page).
#[derive(Default)]
struct Scan {
    pages: usize,
    pending: Vec<Value>,
    seen: HashSet<String>,
    limit: Option<u64>,
}

impl Scan {
    fn stage(&mut self, page: &mut MessagePage) -> Result<bool, ()> {
        let limit = *self.limit.get_or_insert(page.total);
        for message in &page.messages {
            let id = canonical_entry_id(message).ok_or(())?;
            if !self.seen.insert(id.to_owned()) || self.seen.len() as u64 >= limit {
                return Err(());
            }
        }
        self.pages += 1;
        // Keep the next cursor at the end, without shifting prior pages.
        self.pending.extend(page.messages.drain(..).rev());
        if page.has_more && !self.pages.is_power_of_two() {
            return Ok(false);
        }
        self.pending.reverse();
        page.messages = std::mem::take(&mut self.pending);
        Ok(true)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SearchScope {
    Loaded,
    All,
    Available,
    Scanning(usize),
    Retry,
    Unavailable,
}

#[derive(Default)]
pub(super) struct History {
    // Older messages occupy the prefix of the same Arc the transcript renders.
    // Retain only the boundary, not a second deep copy of every page.
    loaded: Arc<Vec<Value>>,
    prefix: usize,
    source: Option<SharedHistory>,
    boundary: Option<String>,
    has_more: bool,
    request: Option<(Task<()>, AbortRead)>,
    scan: Option<Scan>,
    error: Option<String>,
}

impl History {
    pub(super) fn has_status(&self) -> bool {
        self.request.is_some() || self.error.is_some()
    }

    pub(super) fn cancel_read(&mut self) {
        self.request = None;
        self.scan = None;
        self.error = None;
    }

    pub(super) fn search_error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn cancel_search(&mut self) {
        if self.scan.is_some() {
            self.cancel_read();
        }
    }

    fn next_cursor<'a>(&'a self, frame: &'a SessionFrame) -> Option<&'a str> {
        self.scan
            .as_ref()
            .and_then(|scan| scan.pending.last())
            .and_then(canonical_entry_id)
            .or_else(|| self.cursor(frame))
    }

    pub(super) fn has_more(&self, frame: &SessionFrame) -> bool {
        self.boundary
            .as_ref()
            .map_or(frame.message_page.has_more, |_| self.has_more)
    }

    fn cursor<'a>(&'a self, frame: &'a SessionFrame) -> Option<&'a str> {
        if self.boundary.is_some() {
            return if self.has_more {
                self.loaded[..self.prefix]
                    .first()
                    .and_then(canonical_entry_id)
            } else {
                None
            };
        }
        if !frame.message_page.has_more || frame.message_page.first_id.is_none() {
            return None;
        }
        frame.history.first().and_then(canonical_entry_id)
    }

    pub(super) fn merge(&mut self, frame: &SessionFrame, previous: &[Value]) -> Arc<Vec<Value>> {
        if frame.projection.connection != ConnectionState::Online {
            self.cancel_search();
        }
        let Some(boundary) = self.boundary.as_deref() else {
            return Arc::clone(&frame.history);
        };
        let Some(first) = frame.history.first().and_then(canonical_entry_id) else {
            return Arc::clone(&frame.history);
        };
        if !frame.message_page.has_more {
            *self = Self::default();
        } else if first != boundary {
            // A bounded reconnect snapshot can advance the live suffix. Keep
            // the old prefix only when an entry proves the two windows overlap.
            if let Some(index) = previous
                .iter()
                .position(|entry| canonical_entry_id(entry) == Some(first))
            {
                self.loaded = Arc::new(previous[..index].to_vec());
                self.prefix = index;
                self.source = None;
                self.boundary = (index != 0).then(|| first.to_owned());
            } else {
                *self = Self::default();
            }
        }
        if self.prefix == 0 {
            return Arc::clone(&frame.history);
        }
        if self
            .source
            .as_ref()
            .is_some_and(|source| std::ptr::eq(source.as_ptr(), Arc::as_ptr(&frame.history)))
        {
            return Arc::clone(&self.loaded);
        }
        let seen: HashSet<_> = frame
            .history
            .iter()
            .filter_map(canonical_entry_id)
            .collect();
        let merged = self.prefix_mut();
        merged.retain(|entry| canonical_entry_id(entry).is_none_or(|id| !seen.contains(id)));
        let prefix = merged.len();
        merged.extend(frame.history.iter().cloned());
        self.prefix = prefix;
        self.source = Some(Arc::downgrade(&frame.history));
        Arc::clone(&self.loaded)
    }

    fn prefix_mut(&mut self) -> &mut Vec<Value> {
        if Arc::strong_count(&self.loaded) != 1 {
            self.loaded = Arc::new(self.loaded[..self.prefix].to_vec());
        }
        let prefix = Arc::make_mut(&mut self.loaded);
        prefix.truncate(self.prefix);
        prefix
    }

    fn prepend(
        &mut self,
        frame: &SessionFrame,
        loaded: &mut Arc<Vec<Value>>,
        page: MessagePage,
    ) -> bool {
        let seen: HashSet<_> = loaded.iter().filter_map(canonical_entry_id).collect();
        let Some(boundary) = frame.history.first().and_then(canonical_entry_id) else {
            return false;
        };
        if page
            .messages
            .iter()
            .filter_map(canonical_entry_id)
            .any(|id| seen.contains(id))
        {
            return false;
        }
        let reuse_suffix = frame.message_page.has_more
            && self
                .source
                .as_ref()
                .is_some_and(|source| source.ptr_eq(&Arc::downgrade(&frame.history)));
        if Arc::ptr_eq(loaded, &self.loaded) {
            // The transcript is about to rebuild its rows, so its temporary
            // reference must not force a deep copy of the loaded history.
            *loaded = Arc::clone(&frame.history);
        }
        self.has_more = page.has_more;
        self.boundary = Some(boundary.into());
        let count = page.messages.len();
        if reuse_suffix {
            Arc::make_mut(&mut self.loaded).splice(..0, page.messages);
        } else {
            self.prefix_mut().splice(..0, page.messages);
            self.source = None;
        }
        self.prefix += count;
        true
    }
}

impl Shell {
    pub(super) fn history_search_scope(&self) -> SearchScope {
        let history = &self.transcript.earlier;
        let Some(frame) = self
            .runtime
            .frame
            .as_ref()
            .filter(|_| self.session == self.transcript.session)
        else {
            return SearchScope::Loaded;
        };
        if !history.has_more(frame) {
            return SearchScope::All;
        }
        if self.node.is_none()
            || self.transcript.user_history.browsing()
            || frame.projection.connection != ConnectionState::Online
            || history.cursor(frame).is_none()
        {
            return SearchScope::Unavailable;
        }
        if let Some(scan) = &history.scan {
            return SearchScope::Scanning(scan.pages);
        }
        if history.error.is_some() {
            SearchScope::Retry
        } else {
            SearchScope::Available
        }
    }

    pub(super) fn toggle_history_search(&mut self, cx: &mut Context<Self>) {
        match self.history_search_scope() {
            SearchScope::Scanning(_) => self.transcript.earlier.cancel_search(),
            SearchScope::Available | SearchScope::Retry => {
                self.transcript.earlier.scan = Some(Scan::default());
                // An in-flight scrollback page already has the correct cursor.
                self.load_earlier_messages(cx);
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn load_earlier_near_top(&mut self, offset: Pixels, cx: &mut Context<Self>) {
        if offset >= px(-96.0)
            && self.transcript.earlier.error.is_none()
            && self.transcript.earlier.scan.is_none()
        {
            self.load_earlier_messages(cx);
        }
    }

    fn load_earlier_messages(&mut self, cx: &mut Context<Self>) {
        if self.transcript.user_history.browsing()
            || self.transcript.earlier.request.is_some()
            || self.session != self.transcript.session
        {
            return;
        }
        let Some((node, frame)) = self.node.as_ref().zip(self.runtime.frame.as_ref()) else {
            return;
        };
        if frame.projection.connection != ConnectionState::Online {
            return;
        }
        let Some(cursor) = self
            .transcript
            .earlier
            .next_cursor(frame)
            .map(str::to_owned)
        else {
            return;
        };
        let read = node.read_message_history(
            frame.session_id.clone(),
            HistoryQuery::Earlier(cursor.clone()),
        );
        let abort = AbortRead(read.abort_handle());
        let task = cx.spawn(async move |this, cx| {
            let result = read
                .await
                .unwrap_or_else(|_| Err(ClientError::Protocol("历史消息读取中断".into())));
            let _ = this.update(cx, |shell, cx| {
                shell.finish_earlier_messages(&cursor, result, cx)
            });
        });
        self.transcript.earlier.request = Some((task, abort));
        self.transcript.earlier.error = None;
        cx.notify();
    }

    fn finish_earlier_messages(
        &mut self,
        cursor: &str,
        result: Result<HistoryPage, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.transcript.earlier.request = None;
        let Some(frame) = self.runtime.frame.as_ref().filter(|frame| {
            self.transcript.earlier.next_cursor(frame) == Some(cursor)
                && frame.projection.connection == ConnectionState::Online
        }) else {
            self.transcript.earlier.cancel_search();
            cx.notify();
            return;
        };
        let mut changed = false;
        let error = match result {
            Ok(HistoryPage::Earlier(mut page)) if page.validate_before(cursor).is_ok() => {
                if let Some(scan) = &mut self.transcript.earlier.scan {
                    match scan.stage(&mut page) {
                        Ok(true) => {}
                        Ok(false) => {
                            self.load_earlier_messages(cx);
                            return;
                        }
                        Err(()) => {
                            self.transcript.earlier.scan = None;
                            self.transcript.earlier.error = Some(
                                self.tr("历史消息分页不连续。", "Inconsistent history pages.")
                                    .into(),
                            );
                            cx.notify();
                            return;
                        }
                    }
                }
                if self
                    .transcript
                    .earlier
                    .prepend(frame, &mut self.transcript.history, page)
                {
                    self.transcript
                        .reading
                        .preserve_top_on_prepend(&self.transcript.scroll);
                    let pending = self.pending_session_requests();
                    self.transcript.refresh(frame, pending, None);
                    changed = true;
                    None
                } else {
                    Some(
                        self.tr(
                            "历史消息分页返回了重复记录。",
                            "The history page contained duplicate entries.",
                        )
                        .to_owned(),
                    )
                }
            }
            Ok(_) => Some(
                self.tr(
                    "节点返回了无效的历史消息页。",
                    "The node returned an invalid history page.",
                )
                .to_owned(),
            ),
            Err(error) => Some(error.to_string()),
        };
        let more = self.transcript.earlier.has_more(frame);
        self.transcript.earlier.error = error;
        if changed {
            self.refresh_transcript_search(super::transcript::RowChange::All);
        }
        if self.transcript.earlier.scan.is_some() {
            if self.transcript.earlier.error.is_none() && more {
                self.load_earlier_messages(cx);
            } else {
                self.transcript.earlier.scan = None;
            }
        }
        cx.notify();
    }

    pub(super) fn earlier_history_status(&self, cx: &mut Context<Self>) -> Option<Div> {
        let loading = self.transcript.earlier.request.is_some();
        let error = self.transcript.earlier.error.as_ref();
        if self.transcript.earlier.scan.is_some()
            || (self.transcript.search.open
                && error.is_some()
                && !self.transcript.search.input.buffer.text.trim().is_empty())
            || self.transcript.user_history.browsing()
            || !self.transcript.earlier.has_status()
        {
            return None;
        }
        Some(
            div()
                .absolute()
                .top_1()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .bg(self.palette.bg)
                        .px_2()
                        .py_1()
                        .when(loading, |row| {
                            row.child(self.text(
                                self.tr("正在加载更早的消息…", "Loading earlier messages…"),
                                12.0,
                                self.palette.muted,
                            ))
                        })
                        .when_some(error, |row, error| {
                            if !self.runtime.frame.as_ref().is_some_and(|frame| {
                                frame.projection.connection == ConnectionState::Online
                            }) {
                                return row.child(self.text(
                                    self.tr(
                                        "重新连接后可重试加载历史消息",
                                        "Reconnect to retry loading earlier messages",
                                    ),
                                    12.0,
                                    self.palette.muted,
                                ));
                            }
                            row.child(
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.button(
                                            "retry-earlier-transcript",
                                            self.tr(
                                                "重试加载历史消息",
                                                "Retry Loading Earlier Messages",
                                            ),
                                        ),
                                        self.layout.overlay.is_none(),
                                    )
                                    .on_click(cx.listener(
                                        |shell, event: &gpui::ClickEvent, window, cx| {
                                            shell.transcript.reading_keyboard_focus =
                                                event.mouse_position().is_none();
                                            shell.transcript.focus.focus(window);
                                            shell.load_earlier_messages(cx);
                                        },
                                    )),
                                    error.clone(),
                                ),
                            )
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use work_core::RunProjection;

    fn message(id: &str) -> Value {
        json!({"entryId":id,"role":"user","content":id})
    }

    fn frame(ids: &[&str]) -> SessionFrame {
        SessionFrame {
            session_id: "session".into(),
            history: Arc::new(ids.iter().copied().map(message).collect()),
            message_page: work_client::MessagePageInfo {
                first_id: ids.first().map(|id| (*id).to_owned()),
                has_more: true,
                ..Default::default()
            },
            settlement: None,
            projection: RunProjection::new("session"),
            access: None,
            dialogs: Vec::new(),
            pending_resume: false,
            event: String::new(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            observed_at: std::time::Instant::now(),
        }
    }

    fn page(id: &str, before: &str, has_more: bool) -> MessagePage {
        MessagePage {
            messages: vec![message(id)],
            total: 6,
            first_id: Some(id.into()),
            last_id: Some(id.into()),
            before_id: Some(before.into()),
            has_more,
        }
    }

    fn ids(messages: &[Value]) -> Vec<&str> {
        messages.iter().filter_map(canonical_entry_id).collect()
    }

    #[test]
    fn pages_prepend_and_survive_live_updates_and_overlapping_reconnect() {
        let mut history = History::default();
        let mut live = frame(&["c", "d"]);
        assert_eq!(history.cursor(&live), Some("c"));
        assert!(history.prepend(&live, &mut live.history.clone(), page("b", "c", true)));
        let mut loaded = history.merge(&live, &live.history);
        assert_eq!(ids(&loaded), ["b", "c", "d"]);
        assert_eq!(history.cursor(&live), Some("b"));

        assert!(history.prepend(&live, &mut loaded, page("a", "b", false)));
        live = frame(&["c", "d", "e"]);
        let loaded = history.merge(&live, &loaded);
        assert_eq!(ids(&loaded), ["a", "b", "c", "d", "e"]);
        assert_eq!(history.cursor(&live), None);

        live = frame(&["e", "f"]);
        let loaded = history.merge(&live, &loaded);
        assert_eq!(ids(&loaded), ["a", "b", "c", "d", "e", "f"]);
        assert_eq!(history.cursor(&live), None);

        live = frame(&["unrelated"]);
        assert_eq!(ids(&history.merge(&live, &loaded)), ["unrelated"]);
        assert_eq!(history.cursor(&live), Some("unrelated"));
    }

    #[test]
    fn full_search_batches_pages_in_chronological_order_and_stops_at_the_start() {
        let mut history = History {
            scan: Some(Scan::default()),
            ..Default::default()
        };
        let mut live = frame(&["e", "f"]);
        live.projection.connection = ConnectionState::Online;
        let mut loaded = live.history.clone();
        for (id, before, flush) in [
            ("d", "e", true),
            ("c", "d", true),
            ("b", "c", false),
            ("a", "b", true),
        ] {
            assert_eq!(history.next_cursor(&live), Some(before));
            let mut incoming = page(id, before, id != "a");
            assert_eq!(
                history.scan.as_mut().unwrap().stage(&mut incoming),
                Ok(flush)
            );
            if flush {
                assert!(history.prepend(&live, &mut loaded, incoming));
                loaded = history.merge(&live, &loaded);
            }
        }
        assert_eq!(ids(&loaded), ["a", "b", "c", "d", "e", "f"]);
        assert!(!history.has_more(&live));
        assert_eq!(history.next_cursor(&live), None);
    }

    #[test]
    fn cancellation_or_disconnect_discards_only_unmerged_pages() {
        let mut history = History::default();
        let mut live = frame(&["e", "f"]);
        live.projection.connection = ConnectionState::Online;
        assert!(history.prepend(&live, &mut live.history.clone(), page("d", "e", true)));
        let loaded = history.merge(&live, &live.history);
        for offline in [false, true] {
            history.scan = Some(Scan {
                pages: 2,
                ..Default::default()
            });
            assert_eq!(
                history
                    .scan
                    .as_mut()
                    .unwrap()
                    .stage(&mut page("c", "d", true)),
                Ok(false)
            );
            assert_eq!(history.next_cursor(&live), Some("c"));
            if offline {
                live.projection.connection = ConnectionState::Offline;
                history.merge(&live, &loaded);
            } else {
                history.cancel_search();
            }
            assert!(history.scan.is_none());
            assert_eq!(history.next_cursor(&live), Some("d"));
            assert!(history.has_more(&live));
            assert_eq!(ids(&history.loaded[..history.prefix]), ["d"]);
        }
    }

    #[test]
    fn full_search_rejects_cycles_and_respects_the_initial_page_limit() {
        let mut scan = Scan::default();
        let mut first = page("c", "d", true);
        first.total = 3;
        scan.stage(&mut first).unwrap();
        scan.stage(&mut page("b", "c", true)).unwrap();
        assert!(scan.stage(&mut page("a", "b", false)).is_err());
        let mut scan = Scan::default();
        scan.stage(&mut page("c", "d", true)).unwrap();
        scan.stage(&mut page("b", "c", true)).unwrap();
        assert!(scan.stage(&mut page("c", "b", true)).is_err());
    }

    #[test]
    fn duplicate_page_keeps_the_existing_cursor_and_entries() {
        let mut history = History::default();
        let live = frame(&["c", "d"]);
        assert!(!history.prepend(&live, &mut live.history.clone(), page("d", "c", true)));
        assert_eq!(history.cursor(&live), Some("c"));
        assert_eq!(ids(&history.merge(&live, &live.history)), ["c", "d"]);
    }

    #[test]
    fn merged_history_is_shared_until_either_window_changes() {
        let mut history = History::default();
        let mut live = frame(&["c", "d"]);
        assert!(history.prepend(&live, &mut live.history.clone(), page("b", "c", true)));
        let first = history.merge(&live, &live.history);
        assert!(Arc::ptr_eq(&first, &history.loaded));
        assert_eq!(history.prefix, 1);
        assert!(Arc::ptr_eq(&first, &history.merge(&live, &first)));

        let mut shared = first.clone();
        assert!(history.prepend(&live, &mut shared, page("a", "b", false)));
        let second = history.merge(&live, &shared);
        assert_eq!(ids(&first), ["b", "c", "d"]);
        assert_eq!(ids(&second), ["a", "b", "c", "d"]);
        assert!(!Arc::ptr_eq(&first, &second));

        live.history = Arc::new(vec![message("c"), message("d"), message("e")]);
        let third = history.merge(&live, &second);
        assert_eq!(ids(&third), ["a", "b", "c", "d", "e"]);
        assert!(Arc::ptr_eq(&third, &history.merge(&live, &third)));
    }

    #[test]
    fn next_page_reuses_the_loaded_message_payloads() {
        let mut history = History::default();
        let live = frame(&["c", "d"]);
        let mut loaded = live.history.clone();
        assert!(history.prepend(&live, &mut loaded, page("b", "c", true)));
        loaded = history.merge(&live, &loaded);
        let older = loaded[0]["content"].as_str().unwrap().as_ptr();
        let current = loaded[1]["content"].as_str().unwrap().as_ptr();

        assert!(history.prepend(&live, &mut loaded, page("a", "b", false)));
        loaded = history.merge(&live, &loaded);
        assert_eq!(ids(&loaded), ["a", "b", "c", "d"]);
        assert_eq!(loaded[1]["content"].as_str().unwrap().as_ptr(), older);
        assert_eq!(loaded[2]["content"].as_str().unwrap().as_ptr(), current);
    }
}
