//! Project usage from bounded reads of the native main branch.
use super::{LocalError, LocalWorkspace, WorkspaceError};
use rpi_extcore::{
    history::page::{BranchAnchor, validate_page},
    host::HostSession,
    resources::{ResourceErrorKind, ResourceHistoryRequest},
    service::Service,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};
use tokio::time::{Instant, timeout_at};
use work_node_api::api::usage::{
    SessionUsage, UsageBatchQuery, UsageBucket, UsageMetrics, UsageQuery, UsageReport,
};

mod changes;
pub(super) use changes::Feeds;

const LIVE_PAGE: usize = 32;
const SAVED_PAGE: usize = 128;
const MAX_SESSION_MESSAGES: usize = 1024;
const MAX_QUERY_MESSAGES: usize = 16_384;
const MAX_QUERY_PAGES: usize = 512;
const MAX_SESSIONS: usize = 256;
const QUERY_TIME: Duration = Duration::from_secs(15);
const LIVE_PAGE_TIME: Duration = Duration::from_secs(3);

fn busy() -> WorkspaceError {
    LocalError::Service {
        kind: rpi_extcore::reply::ReplyKind::Conflict,
        message: "a usage query is already running".into(),
    }
    .into()
}

impl LocalWorkspace {
    /// Read registered workspace history without starting a session.
    pub async fn usage_query(&self, request: UsageQuery) -> Result<UsageReport, WorkspaceError> {
        self.usage_batch(UsageBatchQuery {
            start_ms: request.start_ms,
            end_ms: request.end_ms,
            ranges: Vec::new(),
        })
        .await
    }

    /// Read each native page once even for overlapping time windows.
    pub async fn usage_batch(&self, batch: UsageBatchQuery) -> Result<UsageReport, WorkspaceError> {
        let request = UsageQuery {
            start_ms: batch.start_ms,
            end_ms: batch.end_ms,
        };
        if batch.ranges.len() > 168
            || batch.ranges.iter().any(|range| {
                range.start_ms < request.start_ms
                    || range.end_ms > request.end_ms
                    || range.start_ms >= range.end_ms
            })
        {
            return Err(LocalError::InvalidInput(
                "Expected at most 168 nonempty ranges inside the query window".into(),
            )
            .into());
        }
        if request.start_ms >= request.end_ms {
            return Err(LocalError::InvalidInput("startMs must be less than endMs".into()).into());
        }
        let _query = self.inner.usage_query.try_lock().map_err(|_| busy())?;
        let deadline = Instant::now() + QUERY_TIME;
        let scan = timeout_at(deadline, self.inner.lifecycle.read()).await;
        let mut report = UsageReport {
            buckets: batch
                .ranges
                .iter()
                .map(|range| UsageBucket {
                    start_ms: range.start_ms,
                    end_ms: range.end_ms,
                    requests: 0,
                    metrics: UsageMetrics::default(),
                })
                .collect(),
            ..UsageReport::default()
        };
        let Ok(_lifecycle) = scan else {
            report.truncated = true;
            return Ok(report);
        };
        let Ok(sessions) = timeout_at(deadline, self.sessions()).await else {
            report.truncated = true;
            return Ok(report);
        };
        let mut sessions = sessions?;
        // Prefer the earliest registered copy when native forks share entries.
        sessions.sort_unstable_by(|a, b| {
            (a.created_at, &a.session_id).cmp(&(b.created_at, &b.session_id))
        });
        let mut budget = Budget::new(deadline);
        let mut buckets: Vec<_> = batch.ranges.iter().map(|_| Totals::default()).collect();
        let mut native_origins = HashSet::new();
        for (index, summary) in sessions.iter().enumerate() {
            if index == MAX_SESSIONS || budget.exhausted() {
                report.truncated = true;
                report.incomplete_sessions += (sessions.len() - index) as u64;
                break;
            }
            let (Some(project_id), Ok(service)) = (
                &summary.project_id,
                self.native_service(&summary.session_id),
            ) else {
                report.incomplete_sessions += 1;
                continue;
            };
            let mut usage = SessionScan::new(request, &mut native_origins);
            let mut reader = Reader::default();
            let outcome = loop {
                match reader
                    .page(self, &service, &summary.session_id, &mut budget)
                    .await
                {
                    Ok(page) => {
                        usage.ingest_ranges(page.messages, &batch.ranges, &mut buckets);
                        if page.done {
                            break ScanOutcome::Complete;
                        }
                    }
                    Err(outcome) => break outcome,
                }
            };
            report.incomplete_sessions +=
                u64::from(usage.incomplete || outcome != ScanOutcome::Complete);
            report.truncated |= outcome == ScanOutcome::Limited;
            report.skipped_records += usage.skipped;
            report
                .sessions
                .extend(usage.rows(&summary.session_id, project_id));
        }
        for (bucket, totals) in report.buckets.iter_mut().zip(buckets) {
            bucket.requests = totals.requests;
            bucket.metrics = totals.metrics();
        }
        Ok(report)
    }
}

struct Budget {
    deadline: Instant,
    pages: usize,
    messages: usize,
}

impl Budget {
    fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            pages: 0,
            messages: 0,
        }
    }

    fn exhausted(&self) -> bool {
        self.pages >= MAX_QUERY_PAGES
            || self.messages >= MAX_QUERY_MESSAGES
            || Instant::now() >= self.deadline
    }

    fn next(&mut self) -> bool {
        if self.exhausted() {
            return false;
        }
        self.pages += 1;
        true
    }
}

#[derive(PartialEq, Eq)]
enum ScanOutcome {
    Complete,
    Unavailable,
    Limited,
}

#[derive(Default)]
struct Reader {
    count: usize,
    saved: Option<rpi_extcore::resources::ResourceHistoryCursor>,
    saved_limit: Option<usize>,
    before: Option<String>,
    anchor: Option<BranchAnchor>,
    ids: HashSet<String>,
}

struct Page {
    messages: Vec<Value>,
    source: Option<String>,
    done: bool,
}

impl Reader {
    async fn page(
        &mut self,
        workspace: &LocalWorkspace,
        service: &Service,
        id: &str,
        budget: &mut Budget,
    ) -> Result<Page, ScanOutcome> {
        let remaining =
            (MAX_SESSION_MESSAGES - self.count).min(MAX_QUERY_MESSAGES - budget.messages);
        if remaining == 0 || !budget.next() {
            return Err(ScanOutcome::Limited);
        }
        let live = timeout_at(budget.deadline, async {
            let host = service.live_session(id).await?;
            (host.snapshot().await.status != "closed").then_some(host)
        })
        .await
        .map_err(|_| ScanOutcome::Limited)?;
        let page = match live {
            Some(host) if self.saved.is_none() => {
                let reads = workspace
                    .native_retirement_gate(id)
                    .map_err(|_| ScanOutcome::Unavailable)?;
                self.live(&host, &reads, budget, remaining.min(LIVE_PAGE))
                    .await?
            }
            None if self.anchor.is_none() => self.saved(service, id, budget, remaining).await?,
            _ => return Err(ScanOutcome::Unavailable),
        };
        self.count += page.messages.len();
        budget.messages += page.messages.len();
        Ok(page)
    }

    async fn saved(
        &mut self,
        service: &Service,
        id: &str,
        budget: &mut Budget,
        remaining: usize,
    ) -> Result<Page, ScanOutcome> {
        let mut limit = self.saved_limit.unwrap_or(SAVED_PAGE).min(remaining);
        loop {
            let request = ResourceHistoryRequest {
                limit,
                cursor: self.saved.clone(),
            };
            let page = match timeout_at(
                budget.deadline,
                service.resource_saved_history(id.to_owned(), request),
            )
            .await
            {
                Ok(Ok(page)) => page,
                Ok(Err(error)) if error.kind == ResourceErrorKind::LimitExceeded => {
                    if limit == 1 || !budget.next() {
                        return Err(ScanOutcome::Limited);
                    }
                    limit /= 2;
                    self.saved_limit = Some(limit);
                    continue;
                }
                Ok(Err(_)) => return Err(ScanOutcome::Unavailable),
                Err(_) => return Err(ScanOutcome::Limited),
            };
            if self.saved.as_ref().is_some_and(|old| {
                old.source != page.source
                    || old.leaf_id != page.leaf_id
                    || page
                        .cursor
                        .as_ref()
                        .is_some_and(|next| next.after_seq <= old.after_seq)
            }) {
                return Err(ScanOutcome::Unavailable);
            }
            self.saved = page.cursor;
            return Ok(Page {
                messages: page.messages,
                source: Some(page.source),
                done: self.saved.is_none(),
            });
        }
    }

    async fn live(
        &mut self,
        host: &HostSession,
        reads: &tokio::sync::RwLock<()>,
        budget: &Budget,
        limit: usize,
    ) -> Result<Page, ScanOutcome> {
        if !host.supports_command("get_messages") {
            return Err(ScanOutcome::Unavailable);
        }
        let command = async {
            let _read = reads.read().await;
            host.command(
                "get_messages",
                json!({"limit":limit, "beforeId":self.before}),
                LIVE_PAGE_TIME,
            )
            .await
        };
        let data = timeout_at(budget.deadline, command)
            .await
            .map_err(|_| ScanOutcome::Limited)?
            .map_err(|_| ScanOutcome::Unavailable)?;
        let page = validate_page(data, self.before.as_deref(), limit, self.anchor.as_ref())
            .map_err(|_| ScanOutcome::Unavailable)?;
        for message in &page.messages {
            let id = message["entryId"]
                .as_str()
                .ok_or(ScanOutcome::Unavailable)?;
            if !self.ids.insert(id.to_owned()) {
                return Err(ScanOutcome::Unavailable);
            }
        }
        let records = self.ids.len() as u64;
        if (page.has_more && records >= page.anchor.total)
            || (!page.has_more && records != page.anchor.total)
        {
            return Err(ScanOutcome::Unavailable);
        }
        self.before = page.first_id;
        self.anchor = Some(page.anchor);
        Ok(Page {
            messages: page.messages,
            source: None,
            done: !page.has_more,
        })
    }
}

#[derive(Default)]
struct Totals {
    requests: u64,
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    total_tokens: Option<u64>,
    cost: Option<f64>,
}

impl Totals {
    fn metrics(&self) -> UsageMetrics {
        UsageMetrics {
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            total_tokens: self.total_tokens,
            cost: self.cost,
        }
    }

    fn record(&mut self, usage: &Value) -> bool {
        fn tokens(total: &mut Option<u64>, value: &Value, first: bool) -> bool {
            let value = value.as_u64();
            *total = if first {
                value
            } else {
                total.zip(value).and_then(|(a, b)| a.checked_add(b))
            };
            total.is_some()
        }

        let first = self.requests == 0;
        self.requests += 1;
        let input = tokens(&mut self.input, &usage["input"], first);
        let output = tokens(&mut self.output, &usage["output"], first);
        let read = tokens(&mut self.cache_read, &usage["cacheRead"], first);
        let write = tokens(&mut self.cache_write, &usage["cacheWrite"], first);
        let total = tokens(&mut self.total_tokens, &usage["totalTokens"], first);
        let cost = usage["cost"]["total"]
            .as_f64()
            .filter(|value| *value >= 0.0 && value.is_finite());
        self.cost = if first {
            cost
        } else {
            self.cost
                .zip(cost)
                .map(|(a, b)| a + b)
                .filter(|value| value.is_finite())
        };
        input && output && read && write && total && self.cost.is_some()
    }
}

struct SessionScan<'a> {
    request: UsageQuery,
    native_origins: &'a mut HashSet<String>,
    entries: HashSet<String>,
    groups: BTreeMap<(Option<String>, Option<String>), Totals>,
    skipped: u64,
    incomplete: bool,
}

impl<'a> SessionScan<'a> {
    fn new(request: UsageQuery, native_origins: &'a mut HashSet<String>) -> Self {
        Self {
            request,
            native_origins,
            entries: HashSet::new(),
            groups: BTreeMap::new(),
            skipped: 0,
            incomplete: false,
        }
    }

    #[cfg(test)]
    fn ingest(&mut self, messages: Vec<Value>) {
        self.ingest_ranges(messages, &[], &mut []);
    }

    fn ingest_ranges(
        &mut self,
        messages: Vec<Value>,
        ranges: &[UsageQuery],
        buckets: &mut [Totals],
    ) {
        for message in messages {
            match message["role"].as_str() {
                Some("assistant") => self.assistant(&message, ranges, buckets),
                Some(_) => (),
                None => self.skip(),
            }
        }
    }

    fn assistant(&mut self, message: &Value, ranges: &[UsageQuery], buckets: &mut [Totals]) {
        let Some(timestamp) = message["timestamp"].as_u64() else {
            self.skip();
            return;
        };
        if !(self.request.start_ms..self.request.end_ms).contains(&timestamp) {
            return;
        }
        let Some(id) = recorded_text(&message["entryId"]) else {
            self.skip();
            return;
        };
        if !self.entries.insert(id.clone()) {
            self.skip();
            return;
        }
        if native_origin(&id) {
            if !self.native_origins.insert(id) {
                return;
            }
        } else {
            // Older entry IDs are only usable within the transcript that owns them.
            self.incomplete = true;
        }
        for (range, bucket) in ranges.iter().zip(buckets) {
            if (range.start_ms..range.end_ms).contains(&timestamp) {
                bucket.record(&message["usage"]);
            }
        }
        let provider = recorded_text(&message["provider"]);
        let model = recorded_text(&message["model"]);
        self.incomplete |= provider.is_none() || model.is_none();
        let totals = self.groups.entry((provider, model)).or_default();
        self.incomplete |= !totals.record(&message["usage"]);
    }

    fn skip(&mut self) {
        self.skipped += 1;
        self.incomplete = true;
    }

    fn rows(self, session_id: &str, project_id: &str) -> impl Iterator<Item = SessionUsage> {
        self.groups
            .into_iter()
            .map(move |((provider, model), totals)| SessionUsage {
                session_id: session_id.to_owned(),
                project_id: project_id.to_owned(),
                provider,
                model,
                requests: totals.requests,
                input: totals.input,
                output: totals.output,
                cache_read: totals.cache_read,
                cache_write: totals.cache_write,
                total_tokens: totals.total_tokens,
                cost: totals.cost,
            })
    }
}

fn recorded_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn native_origin(id: &str) -> bool {
    // DefaultIdGenerator uses UUIDv7; JSONL forks preserve these IDs while
    // resequencing the copied entries. A legacy session-local ID cannot prove origin.
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes[14] == b'7'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assistant(id: &str, timestamp: u64) -> Value {
        json!({"role":"assistant", "entryId":id, "timestamp":timestamp, "provider":"test", "model":"one",
            "usage":{"input":8,"output":4,"cacheRead":0,"cacheWrite":2,"totalTokens":12,"cost":{"total":0.25}}})
    }

    #[test]
    fn counts_recorded_fields_in_the_requested_window() {
        let mut origins = HashSet::new();
        let mut scan = SessionScan::new(
            UsageQuery {
                start_ms: 10,
                end_ms: 20,
            },
            &mut origins,
        );
        let first = assistant("019a0000-0000-7000-8000-000000000001", 10);
        let mut partial = assistant("019a0000-0000-7000-8000-000000000002", 19);
        partial["usage"]["input"] = Value::Null;
        partial["usage"]["cost"] = json!({"input": 4.0});
        let mut untimed = first.clone();
        untimed["timestamp"] = Value::Null;
        scan.ingest(vec![
            assistant("019a0000-0000-7000-8000-000000000003", 9),
            first,
            partial,
            assistant("019a0000-0000-7000-8000-000000000004", 20),
            json!({"role":"user"}),
            untimed,
            assistant("", 12),
        ]);
        assert!(scan.incomplete);
        assert_eq!(scan.skipped, 2);
        let row = scan.rows("source", "project").next().unwrap();
        assert_eq!(
            serde_json::to_value(row).unwrap(),
            json!({
                "sessionId":"source", "projectId":"project", "provider":"test", "model":"one",
                "requests":2, "output":8, "cacheRead":0, "cacheWrite":4, "totalTokens":24
            })
        );
    }

    #[test]
    fn deduplicates_native_fork_entries_but_keeps_unrelated_legacy_ids() {
        let mut origins = HashSet::new();
        let request = UsageQuery {
            start_ms: 10,
            end_ms: 20,
        };
        let shared = assistant("019a0000-0000-7000-8000-000000000001", 12);
        let mut parent = SessionScan::new(request, &mut origins);
        parent.ingest(vec![shared.clone(), assistant("legacy", 12)]);
        assert_eq!(parent.rows("source", "project").next().unwrap().requests, 2);
        let mut child = SessionScan::new(request, &mut origins);
        let mut another_model = assistant("019a0000-0000-7000-8000-000000000002", 13);
        another_model["model"] = json!("two");
        child.ingest(vec![shared, assistant("legacy", 12), another_model]);
        assert!(child.incomplete);
        assert_eq!(child.skipped, 0);
        let rows: Vec<_> = child.rows("fork", "project").collect();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.requests == 1));
    }
}
