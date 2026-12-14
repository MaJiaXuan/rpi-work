//! Short-lived, bounded sync cursors. Only normalized usage data survives a page.
use super::{
    Budget, LocalError, LocalWorkspace, Reader, ScanOutcome, Totals, WorkspaceError, native_origin,
    recorded_text,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};
use tokio::time::{Instant, timeout_at};
use work_node_api::api::usage::{
    UsageChanges, UsageEntriesQuery, UsageEntry, UsageKey, UsageQuery,
};

const MAX_FEEDS: usize = 4;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_ROWS: usize = 16_384;
const PAGE_BYTES: usize = 56 * 1024;
const PAGES_PER_CALL: usize = 4;

#[derive(Default)]
pub(crate) struct Feeds(VecDeque<Feed>);

#[derive(Default)]
struct Feed {
    token: String,
    // A lost response can be retried without advancing the stream twice.
    replay: Option<(String, UsageQuery, usize, UsageChanges)>,
    window: Option<UsageQuery>,
    order: Vec<String>,
    remaining: VecDeque<String>,
    current: History,
    reader: Reader,
    scanned: usize,
    histories: HashMap<String, History>,
    published: HashMap<UsageKey, Arc<UsageEntry>>,
    removed: VecDeque<UsageKey>,
    changed: VecDeque<Arc<UsageEntry>>,
    bytes: usize,
    rows: usize,
    incomplete: u64,
    skipped: u64,
    truncated: bool,
}

#[derive(Default)]
struct History {
    source: Option<String>,
    // Nearest timestamps omitted on either side, for sliding or wider windows.
    before: Option<u64>,
    after: Option<u64>,
    entries: Vec<Arc<UsageEntry>>,
    ids: HashSet<String>,
    bytes: usize,
    incomplete: bool,
    skipped: u64,
}

fn invalid(message: &str) -> WorkspaceError {
    LocalError::InvalidInput(message.into()).into()
}

impl LocalWorkspace {
    /// Poll an existing cursor or start a bounded backfill on this node.
    pub async fn usage_entries(
        &self,
        request: UsageEntriesQuery,
    ) -> Result<UsageChanges, WorkspaceError> {
        let window = UsageQuery {
            start_ms: request.start_ms,
            end_ms: request.end_ms,
        };
        let limit = request.limit.unwrap_or(128);
        if window.start_ms >= window.end_ms
            || !(1..=128).contains(&limit)
            || request
                .cursor
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 128)
        {
            return Err(invalid(
                "Expected startMs < endMs, a valid cursor and limit 1..128",
            ));
        }
        let mut feeds = self
            .inner
            .usage_query
            .try_lock()
            .map_err(|_| super::busy())?;
        let cursor = request.cursor.as_deref().unwrap_or_default();
        if let Some((_, _, _, reply)) = feeds
            .0
            .iter()
            .filter_map(|f| f.replay.as_ref())
            .find(|(token, range, count, _)| token == cursor && *range == window && *count == limit)
        {
            return Ok(reply.clone());
        }
        let index = feeds.0.iter().position(|f| f.token == cursor);
        if index.is_some_and(|i| feeds.0[i].window.is_some_and(|w| w != window)) {
            return Err(invalid(
                "Keep startMs and endMs unchanged while hasMore is true",
            ));
        }
        let reset = index.is_none();
        let mut feed = index.and_then(|i| feeds.0.remove(i)).unwrap_or_default();
        let deadline = Instant::now() + super::QUERY_TIME;
        let _lease = timeout_at(deadline, self.inner.lifecycle.read())
            .await
            .map_err(|_| super::busy())?;
        if feed.window.is_none() {
            let mut sessions = timeout_at(deadline, self.sessions())
                .await
                .map_err(|_| super::busy())??;
            // Match aggregate ownership even when a fork is more recently active.
            sessions.sort_unstable_by(|a, b| {
                (a.created_at, &a.session_id).cmp(&(b.created_at, &b.session_id))
            });
            if sessions.len() > 4096 {
                return Err(invalid("Usage session catalog exceeds the sync limit"));
            }
            feed.begin(
                window,
                sessions.iter().map(|s| s.session_id.clone()).collect(),
            );
            // A recently active session is more likely to contain the first hour.
            // This is a scheduling hint only, never a timestamp exclusion test.
            sessions.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
            feed.remaining = sessions.into_iter().map(|s| s.session_id).collect();
        }
        if !feed.remaining.is_empty() && feed.changed.is_empty() && feed.removed.is_empty() {
            feed.advance(self, &mut Budget::new(deadline)).await;
        }
        let mut reply = feed.drain(limit)?;
        reply.reset = reset;
        if !reset {
            feed.replay = Some((feed.token.clone(), window, limit, reply.clone()));
        }
        feed.token.clone_from(&reply.next_cursor);
        if feeds.0.len() == MAX_FEEDS {
            feeds.0.pop_front();
        }
        feeds.0.push_back(feed);
        Ok(reply)
    }
}

impl Feed {
    fn begin(&mut self, window: UsageQuery, ids: Vec<String>) {
        let present: HashSet<_> = ids.iter().collect();
        self.histories.retain(|id, _| present.contains(id));
        self.bytes = self.histories.values().map(|h| h.bytes).sum();
        self.rows = self.histories.values().map(|h| h.entries.len()).sum();
        self.window = Some(window);
        self.incomplete = 0;
        self.skipped = 0;
        self.truncated = false;
        self.order = ids;
        if self.order.is_empty() {
            self.reconcile();
        }
    }

    async fn advance(&mut self, workspace: &LocalWorkspace, budget: &mut Budget) {
        let started = Instant::now();
        let window = self.window.expect("active sync");
        // Each continuation is a fresh bounded read. Keep native anchors across requests.
        self.reader.count = 0;
        for _ in 0..PAGES_PER_CALL {
            let Some(id) = self.remaining.front().cloned() else {
                break;
            };
            let result = match workspace.native_service(&id) {
                Ok(service) => self.reader.page(workspace, &service, &id, budget).await,
                Err(_) => Err(ScanOutcome::Unavailable),
            };
            match result {
                Ok(page) => {
                    let previous = self.histories.get(&id);
                    // The native source fingerprint covers the entire saved branch,
                    // including changes with an old timestamp. Never trust updatedAt alone.
                    self.scanned += page.messages.len();
                    if self.scanned > MAX_ROWS {
                        self.truncated = true;
                        self.finish(&id, false);
                    } else if page.source.is_some()
                        && previous.is_some_and(|h| h.source == page.source && h.covers(window))
                    {
                        self.finish(&id, true);
                    } else {
                        self.current.source = page.source;
                        let bytes = self.bytes - previous.map_or(0, |h| h.bytes);
                        let rows = self.rows - previous.map_or(0, |h| h.entries.len());
                        if !self.current.ingest(
                            &id,
                            page.messages,
                            window,
                            MAX_BYTES - bytes,
                            MAX_ROWS - rows,
                        ) {
                            self.truncated = true;
                            self.finish(&id, false);
                        } else if page.done {
                            // A malformed identity or time cannot prove that an old row disappeared.
                            let trustworthy = self.current.skipped == 0;
                            if trustworthy || previous.is_none() {
                                self.current.ids = HashSet::new();
                                self.bytes = bytes + self.current.bytes;
                                self.rows = rows + self.current.entries.len();
                                self.histories
                                    .insert(id.clone(), std::mem::take(&mut self.current));
                            }
                            self.finish(&id, trustworthy);
                        }
                    }
                }
                Err(outcome) => {
                    self.truncated |= outcome == ScanOutcome::Limited;
                    self.finish(&id, false);
                }
            }
            if started.elapsed() >= Duration::from_millis(500) || budget.exhausted() {
                break;
            }
        }
        // Publish the first available batch during cold backfill. Later pages
        // reconcile ownership if an earlier fork is discovered.
        if self.remaining.is_empty() || (self.published.is_empty() && self.rows != 0) {
            self.reconcile();
        }
    }

    fn finish(&mut self, id: &str, success: bool) {
        let history = self.histories.get(id);
        self.incomplete +=
            u64::from(!success || history.is_some_and(|h| h.incomplete || h.skipped != 0));
        self.skipped += if self.current.skipped > 0 {
            self.current.skipped
        } else {
            history.map_or(0, |h| h.skipped)
        };
        self.reader = Reader::default();
        self.scanned = 0;
        self.current = History::default();
        self.remaining.pop_front();
    }

    fn reconcile(&mut self) {
        let range = self.window.expect("active sync");
        let mut next = HashMap::new();
        let mut origins = HashSet::new();
        for history in self.order.iter().filter_map(|id| self.histories.get(id)) {
            for row in &history.entries {
                if (range.start_ms..range.end_ms).contains(&row.timestamp)
                    && (!native_origin(&row.key.entry_id) || origins.insert(&row.key.entry_id))
                {
                    next.insert(row.key.clone(), row.clone());
                }
            }
        }
        self.removed = self
            .published
            .keys()
            .filter(|k| !next.contains_key(*k))
            .cloned()
            .collect();
        self.changed = next
            .iter()
            .filter(|(key, row)| self.published.get(*key) != Some(*row))
            .map(|(_, row)| row.clone())
            .collect();
        self.changed
            .make_contiguous()
            .sort_unstable_by_key(|row| std::cmp::Reverse(row.timestamp));
        self.published = next;
    }

    fn drain(&mut self, limit: usize) -> Result<UsageChanges, WorkspaceError> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| invalid("Could not allocate usage cursor"))?;
        let mut reply = UsageChanges {
            next_cursor: format!("{:032x}", u128::from_le_bytes(nonce)),
            incomplete_sessions: self.incomplete,
            skipped_records: self.skipped,
            truncated: self.truncated,
            ..Default::default()
        };
        let mut bytes = 0;
        while reply.entries.len() + reply.removed.len() < limit {
            let item = if let Some(key) = self.removed.front() {
                serde_json::to_vec(key)
            } else if let Some(row) = self.changed.front() {
                serde_json::to_vec(row.as_ref())
            } else {
                break;
            }
            .map_err(LocalError::from)?;
            bytes += item.len() + 1;
            if bytes > PAGE_BYTES {
                break;
            }
            if let Some(key) = self.removed.pop_front() {
                reply.removed.push(key);
            } else if let Some(row) = self.changed.pop_front() {
                reply.entries.push((*row).clone());
            }
        }
        reply.has_more =
            !self.remaining.is_empty() || !self.removed.is_empty() || !self.changed.is_empty();
        if !reply.has_more {
            self.window = None;
        }
        Ok(reply)
    }
}

impl History {
    fn covers(&self, window: UsageQuery) -> bool {
        self.before.is_none_or(|time| time < window.start_ms)
            && self.after.is_none_or(|time| time >= window.end_ms)
    }

    fn ingest(
        &mut self,
        id: &str,
        messages: Vec<serde_json::Value>,
        window: UsageQuery,
        max_bytes: usize,
        max_rows: usize,
    ) -> bool {
        for message in messages {
            match message["role"].as_str() {
                Some("assistant") => (),
                Some(_) => continue,
                None => {
                    self.skipped += 1;
                    continue;
                }
            }
            let (Some(entry_id), Some(timestamp)) = (
                recorded_text(&message["entryId"]),
                message["timestamp"].as_u64(),
            ) else {
                self.skipped += 1;
                continue;
            };
            if timestamp < window.start_ms {
                self.before = Some(self.before.map_or(timestamp, |time| time.max(timestamp)));
                continue;
            }
            if timestamp >= window.end_ms {
                self.after = Some(self.after.map_or(timestamp, |time| time.min(timestamp)));
                continue;
            }
            if !self.ids.insert(entry_id.clone()) {
                self.skipped += 1;
                continue;
            }
            let mut totals = Totals::default();
            let provider = recorded_text(&message["provider"]);
            let model = recorded_text(&message["model"]);
            self.incomplete |= !totals.record(&message["usage"])
                || provider.is_none()
                || model.is_none()
                || !native_origin(&entry_id);
            let row = UsageEntry {
                key: UsageKey {
                    session_id: id.to_owned(),
                    entry_id,
                },
                timestamp,
                provider,
                model,
                metrics: totals.metrics(),
            };
            let Ok(encoded) = serde_json::to_vec(&row) else {
                return false;
            };
            self.bytes += encoded.len();
            if encoded.len() > 8192 || self.bytes > max_bytes || self.entries.len() >= max_rows {
                return false;
            }
            self.entries.push(Arc::new(row));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(start_ms: u64, end_ms: u64) -> UsageQuery {
        UsageQuery { start_ms, end_ms }
    }

    #[test]
    fn widening_a_window_requires_backfill_only_when_it_crosses_an_omitted_row() {
        let mut history = History::default();
        let messages = [1, 10, 10, 12, 100]
            .into_iter()
            .map(|time| {
                json!({
                    "role":"assistant", "entryId":format!("e{time}"), "timestamp":time,
                    "content":"private", "usage":{"input":1, "cost":{"total":0.3}}
                })
            })
            .collect();
        assert!(history.ingest("s", messages, range(10, 100), MAX_BYTES, MAX_ROWS));
        assert_eq!(history.skipped, 1);
        assert_eq!(history.entries.len(), 2);
        assert!(history.covers(range(2, 100)));
        assert!(!history.covers(range(1, 100)));
        assert!(!history.covers(range(10, 101)));
        assert!(history.incomplete);
    }

    #[test]
    fn page_budget_splits_large_rows_and_removed_sessions_emit_tombstones() {
        let mut feed = Feed::default();
        let mut history = History::default();
        let items = (1..=20)
            .map(|t| {
                json!({"role":"assistant", "timestamp":t,
            "entryId":format!("e{t}"), "model":"m".repeat(4000)})
            })
            .collect();
        let query = range(0, 30);
        assert!(history.ingest("s", items, query, MAX_BYTES, MAX_ROWS));
        feed.histories.insert("s".into(), history);
        feed.begin(query, vec![String::from("s")]);
        feed.reconcile();
        let first = feed.drain(128).unwrap();
        assert!(first.has_more && serde_json::to_vec(&first).unwrap().len() < 60 * 1024);
        assert_eq!(
            first.entries.len() + feed.drain(128).unwrap().entries.len(),
            20
        );
        feed.begin(query, Vec::new());
        let deleted = feed.drain(128).unwrap();
        assert!(!deleted.has_more && deleted.entries.is_empty());
        assert_eq!(deleted.removed.len(), 20);
    }
}
