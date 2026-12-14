//! One user-approved job per archive and registered project. The window may close.
use crate::data::project_task::{self, Suite};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::watch;

// An archive digest also covers the plugin ID. Never key solely on a JS request ID.
type Owner = (String, String, String);
struct Job {
    started: Instant,
    state: watch::Receiver<Value>,
}
static JOBS: LazyLock<Mutex<HashMap<Owner, Job>>> = LazyLock::new(Mutex::default);
const RETENTION: Duration = Duration::from_secs(15 * 60);

pub(super) fn start(owner: Owner, suite: Suite) -> Result<Value, String> {
    let mut jobs = JOBS.lock().map_err(|_| "Task registry unavailable")?;
    jobs.retain(|_, j| j.started.elapsed() < RETENTION);
    if jobs
        .get(&owner)
        .is_some_and(|j| j.state.has_changed().is_ok())
    {
        return Err("A task is already running".into());
    }
    if jobs.len() >= 32 && !jobs.contains_key(&owner) {
        return Err("Task registry full".into());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let running = json!({"id":id,"status":"running"});
    let (send, state) = watch::channel(running.clone());
    let root = owner.2.clone();
    jobs.insert(
        owner,
        Job {
            started: Instant::now(),
            state,
        },
    );
    drop(jobs);
    tokio::spawn(async move {
        let result = project_task::run(Path::new(&root), suite, Duration::from_secs(180)).await;
        let (status, code, log) = result.unwrap_or_else(|error| ("error", None, error));
        send.send_replace(json!({"id":id,"status":status,"code":code,"log":log}));
    });
    Ok(running)
}

pub(super) fn status(owner: &Owner) -> Result<Value, String> {
    let mut jobs = JOBS.lock().map_err(|_| "Task registry unavailable")?;
    jobs.retain(|_, j| j.started.elapsed() < RETENTION);
    let Some(job) = jobs.get(owner) else {
        return Ok(json!({"status":"idle"}));
    };
    let closed = job.state.has_changed().is_err();
    let mut state = job.state.borrow().clone();
    if closed && state["status"] == "running" {
        state["status"] = json!("interrupted");
    }
    Ok(state)
}
