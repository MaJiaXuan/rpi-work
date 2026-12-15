//! A single document and file input get a fixed list. Only one-use, opaque tickets
//! leave the worker. A completed dispatch says nothing about the site's server.
use super::engine::Page;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use uuid::Uuid;

pub(super) const STALE: &str = "附件授权已失效，请核对账号和文件框。";
pub(super) const LIMIT: usize = 40;
pub(super) const TOTAL: u64 = 128 * 1024 * 1024;
const PER_SEND: u64 = 32 * 1024 * 1024;

pub(super) struct Batch {
    pub page: Page,
    pub epoch: u64,
    pub input: String,
    pub staged: TempDir,
    paths: Vec<PathBuf>,
    sizes: Vec<u64>,
    cursor: usize,
    ticket: Option<Uuid>,
    deadline: Instant,
    uncertain: bool,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Progress {
    pub attached: usize,
    pub total: usize,
    pub uncertain: bool,
}
impl Batch {
    pub fn new(
        page: Page,
        epoch: u64,
        input: String,
        staged: TempDir,
        paths: Vec<PathBuf>,
    ) -> Result<Self, String> {
        let sizes = paths
            .iter()
            .map(|p| p.metadata().map(|m| m.len()).map_err(|_| STALE.to_owned()))
            .collect::<Result<Vec<_>, _>>()?;
        if !(1..=LIMIT).contains(&sizes.len()) || sizes.iter().sum::<u64>() > TOTAL {
            return Err(STALE.into());
        }
        Ok(Self {
            page,
            epoch,
            input,
            staged,
            paths,
            sizes,
            cursor: 0,
            ticket: Some(Uuid::new_v4()),
            deadline: Instant::now() + Duration::from_secs(900),
            uncertain: false,
        })
    }
    pub fn valid(&self, page: &Page, epoch: u64) -> bool {
        self.page == *page && self.epoch == epoch && Instant::now() < self.deadline
    }
    pub fn progress(&self) -> Progress {
        Progress {
            attached: self.cursor,
            total: self.paths.len(),
            uncertain: self.uncertain,
        }
    }
    pub fn status(&self, empty: bool) -> Value {
        let status = if self.uncertain {
            "unknown"
        } else if self.ticket.is_none() {
            "attached"
        } else if empty {
            "ready"
        } else {
            "waiting_for_clear"
        };
        let mut reply = json!({"status":status,"attached":self.cursor,"total":self.paths.len()});
        if status == "ready" {
            reply["ticket"] = json!(self.ticket);
        }
        reply
    }
    pub fn reserve(&mut self, ticket: Uuid, limit: usize) -> Result<&[PathBuf], String> {
        if self.ticket != Some(ticket) || !(1..=8).contains(&limit) {
            return Err(STALE.into());
        }
        let mut end = self.cursor;
        let mut bytes = 0;
        for size in self.sizes.iter().skip(self.cursor).take(limit) {
            if bytes + size > PER_SEND {
                break;
            }
            bytes += size;
            end += 1;
        }
        if end == self.cursor {
            return Err(STALE.into());
        }
        // Consume before sending. A lost CDP reply must never cause a blind retry.
        self.ticket = None;
        self.uncertain = true;
        Ok(&self.paths[self.cursor..end])
    }
    pub fn confirm(&mut self, n: usize) -> Value {
        self.cursor += n;
        self.uncertain = false;
        self.ticket = (self.cursor < self.paths.len()).then(Uuid::new_v4);
        json!({"status":"dispatched","count":n,"attached":self.cursor,"total":self.paths.len()})
    }
    pub fn retire(self) -> Option<TempDir> {
        // Keep files already handed to Chromium readable for an in-flight site upload.
        if self.uncertain {
            return Some(self.staged);
        }
        for p in self.paths.iter().skip(self.cursor) {
            let _ = std::fs::remove_file(p);
        }
        (self.cursor > 0).then_some(self.staged)
    }
}

#[test]
fn chromium_batch_tickets_are_single_use_and_errors_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let paths = (0..4)
        .map(|i| {
            let p = dir.path().join(format!("private-{i}"));
            std::fs::File::create(&p)
                .unwrap()
                .set_len(15 * 1024 * 1024)
                .unwrap();
            p
        })
        .collect();
    let mut batch = Batch::new(Page::default(), 3, "node".into(), dir, paths).unwrap();
    assert!(!batch.valid(&Page::default(), 4));
    assert!(!batch.status(true).to_string().contains("private"));
    assert!(batch.status(false).get("ticket").is_none());
    let first = batch.ticket.unwrap();
    assert_eq!(batch.reserve(first, 8).unwrap().len(), 2);
    assert_eq!(batch.status(true)["status"], "unknown");
    assert!(batch.reserve(first, 1).is_err());
    batch.confirm(2);
    assert!(batch.reserve(first, 1).is_err());
    batch.deadline = Instant::now();
    assert!(!batch.valid(&Page::default(), 3));
    let pending = batch.paths[3].clone();
    let sent = batch.paths[0].clone();
    let keep = batch.retire().unwrap();
    assert!(!pending.exists());
    assert!(sent.exists());
    drop(keep);
    assert!(!sent.exists());
}
