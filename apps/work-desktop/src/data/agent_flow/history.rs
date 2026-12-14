//! Device-local checkpoints hold scheduling metadata and bounded excerpts only.
//! Session history, event replay and approval state remain owned by the node.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};

fn scope(owner: &Owner) -> Result<PathBuf, String> {
    let key = Sha256::digest(
        json!([owner.plugin, owner.digest, owner.project, owner.session]).to_string(),
    );
    let base = work_client::native_config_directory().ok_or("找不到桌面配置目录。")?;
    Ok(base.join("agent-flow-v1").join(format!("{key:x}")))
}
pub(super) fn file(owner: &Owner, id: &str) -> Result<PathBuf, String> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("无效的批次编号。".into());
    }
    Ok(scope(owner)?.join(format!("{id}.json")))
}
fn stamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Serialize, Deserialize)]
struct Saved {
    #[serde(skip)]
    fingerprint: [u8; 32],
    version: u8,
    updated: u64,
    elapsed: u64,
    owner: Owner,
    root: PathBuf,
    dir: PathBuf,
    batch: Batch,
}

impl Batch {
    pub(super) fn checkpoint(&mut self) {
        if self.root.as_os_str().is_empty() || self.base.is_empty() {
            return;
        }
        self.storage_error = self.save().err().map(|_| "无法保存本地批次。".into());
    }
    fn save(&self) -> Result<(), String> {
        let path = file(&self.owner, &self.id)?;
        let dir = path.parent().ok_or("批次存储路径无效。")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut staging = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        let value = json!({"version":1,"updated":stamp(),"elapsed":self.since.elapsed().as_millis() as u64,"owner":self.owner,"root":self.root,"dir":self.dir,"batch":self});
        serde_json::to_writer(&mut staging, &value).map_err(|e| e.to_string())?;
        staging
            .flush()
            .and_then(|_| staging.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        staging.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn read(owner: &Owner, id: &str) -> Result<Saved, String> {
    let path = file(owner, id)?;
    let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > 192 * 1024 {
        return Err("批次文件无效。".into());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let mut saved: Saved = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    saved.fingerprint = Sha256::digest(&bytes).into();
    let b = &mut saved.batch;
    if saved.version != 1
        || &saved.owner != owner
        || b.id != id
        || b.inbox.len() > 40
        || b.seq > 1_000_000_000
        || ![40, 64].contains(&b.base.len())
        || !b.base.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err("批次绑定或版本不匹配。".into());
    }
    b.validate_plan(None)?;
    for (i, w) in b.workers.iter().enumerate() {
        if w.attempt == 0
            || w.attempt > 1_000_000
            || w.branch != format!("rpi-agent-flow/{id}/{}", i + 1)
            || w.session.is_some() != w.project.is_some()
            || (matches!(w.state, State::Done | State::Question) && w.session.is_none())
            || (w.state == State::Waiting
                && w.session.is_none()
                && (w.attempt != 1 || !w.path.is_empty() || w.start.is_some()))
            || (w.state == State::Blocked
                && (w.session.is_some() || !w.path.is_empty() || w.attempt != 1))
            || w.activity.len() > 6
            || w.text.len() > 2003
            || w.delivery_report.as_ref().is_some_and(|report| {
                report.is_empty() || report.len() > 2003 || w.session.is_none() || w.attempt < 2
            })
            || (!w.path.is_empty()
                && Path::new(&w.path) != saved.dir.join(format!("worker-{}", i + 1)))
            || (w.session.is_some() && w.path.is_empty())
        {
            return Err("任务记录不匹配。".into());
        }
    }
    if let Some(r) = &b.integration {
        let branch = r["branch"].as_str().ok_or("集成分支无效。")?;
        let suffix = branch
            .strip_prefix(&format!("rpi-agent-flow/{id}/integration-"))
            .ok_or("集成分支不匹配。")?;
        if suffix.len() != 32
            || !suffix.bytes().all(|b| b.is_ascii_hexdigit())
            || r["path"].as_str().map(Path::new)
                != Some(&saved.dir.join(format!("integration-{suffix}")))
            || !r["applied"].as_array().is_some_and(|items| {
                items.len() <= 8
                    && items.iter().all(|n| {
                        n.as_u64()
                            .is_some_and(|v| v > 0 && v <= b.workers.len() as u64)
                    })
            })
            || r.to_string().len() > 4096
        {
            return Err("集成记录无效。".into());
        }
    }
    b.owner = owner.clone();
    b.coordinator.validate_saved(b)?;
    b.root = saved.root.clone();
    b.dir = saved.dir.clone();
    b.storage_error = None;
    b.since = Instant::now()
        .checked_sub(Duration::from_millis(saved.elapsed))
        .unwrap_or_else(Instant::now);
    Ok(saved)
}

pub(crate) struct Recovery {
    saved: Saved,
}
impl Recovery {
    pub(crate) fn load(owner: &Owner, id: &str, root: &Path) -> Result<Self, String> {
        let saved = read(owner, id)?;
        if saved.root != root
            || saved.dir.parent() != root.canonicalize().map_err(|e| e.to_string())?.parent()
            || !saved
                .dir
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("rpi-agent-flow-"))
            || saved.dir.canonicalize().ok().as_ref() != Some(&saved.dir)
        {
            return Err("原项目或工作树目录已变化，未恢复。".into());
        }
        Ok(Self { saved })
    }
    pub(crate) fn matches(&self, owner: &Owner, root: &str) -> bool {
        &self.saved.owner == owner && self.saved.root == Path::new(root)
    }
    pub(crate) fn review(&self) -> String {
        let b = &self.saved.batch;
        let list = b
            .workers
            .iter()
            .enumerate()
            .map(|(i, w)| {
                format!(
                    "#{} {} · {} · {}",
                    i + 1,
                    w.role,
                    w.tools.summary(w.model.as_ref()),
                    if w.state == State::Waiting && w.session.is_none() {
                        w.task.as_str()
                    } else {
                        "核对已有记录"
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "{}\n{}\n{}\n\n{}\n\n只派发未启动的任务，可能修改文件并产生费用。已提交的任务只核对或重新连接，不自动重发。",
            self.saved.root.display(),
            b.goal,
            b.base,
            list
        )
    }
}
impl Node {
    pub(crate) fn flow_history(
        &self,
        owner: Owner,
    ) -> tokio::task::JoinHandle<Result<Value, String>> {
        self.runtime.spawn_blocking(move || history_list(&owner))
    }
    pub(crate) fn restore_flow(&self, recovery: Recovery) -> Result<Value, String> {
        let mut b = recovery.saved.batch;
        if !self.is_local() {
            return Err("只能恢复本机任务。".into());
        }
        let latest = Recovery::load(&b.owner, &b.id, &b.root)?.saved;
        if latest.fingerprint != recovery.saved.fingerprint {
            return Err("批次已更新，请重新选择。".into());
        }
        if self
            .flows
            .find(&b.owner)
            .is_some_and(|s| s.lock().is_ok_and(|old| old.id == b.id))
        {
            return Err("此批次已加载。".into());
        }
        b.scheduling = true;
        b.checking = true;
        b.coordinator.restored();
        if let Some(r) = &mut b.integration {
            r["token"] = json!(verification::token());
            if r["verification"]["status"] == "running" {
                r["verification"]["status"] = json!("error");
            }
        }
        for w in &mut b.workers {
            w.pending = false;
            if !w.state.terminal() && !(w.state == State::Waiting && w.session.is_none()) {
                w.state = State::Reconnecting;
            }
        }
        let receipt = json!({"id":b.id});
        let shared = self.flows.insert(b)?;
        let client = self.client.clone();
        self.runtime.spawn(async move {
            recover(client, shared).await;
        });
        Ok(receipt)
    }
}

fn history_list(owner: &Owner) -> Result<Value, String> {
    let path = scope(owner)?;
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(json!([]));
    }
    let mut paths = fs::read_dir(path)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension()? != "json" {
                return None;
            }
            Some((
                e.metadata().ok()?.modified().ok()?,
                path.file_stem()?.to_str()?.to_owned(),
            ))
        })
        .collect::<Vec<_>>();
    paths.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
    let mut items = vec![];
    for (_, id) in paths {
        let Ok(saved) = read(owner, &id) else {
            continue;
        };
        let b = saved.batch;
        let done = b.workers.iter().filter(|w| w.state == State::Done).count();
        let waiting = b
            .workers
            .iter()
            .filter(|w| w.state == State::Waiting && w.session.is_none())
            .count();
        items.push(json!({"id":id,"goal":clip(&b.goal,180),"updated":saved.updated,"total":b.workers.len(),"done":done,"waiting":waiting}));
        if items.len() == 24 {
            break;
        }
    }
    Ok(Value::Array(items))
}

pub(super) async fn verify_worker(
    client: &WorkspaceClient,
    id: &str,
    project: &str,
    root: PathBuf,
    path: String,
    branch: String,
) -> Result<(), (State, String)> {
    let s = client.get_session(id).await.map_err(unknown)?;
    if s.session_id != id
        || s.archived
        || s.project_id.as_deref() != Some(project)
        || !client
            .projects()
            .await
            .map_err(unknown)?
            .iter()
            .any(|p| p.id == project && p.path == path)
    {
        return Err(unknown("会话和项目不匹配。"));
    }
    let matches = tokio::task::spawn_blocking(move || -> Result<bool, String> {
        let path = Path::new(&path);
        let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        Ok(path.canonicalize().ok().as_deref() == Some(path)
            && git(path, &["branch", "--show-current"])? == branch
            && git(path, &common)? == git(&root, &common)?)
    })
    .await
    .map_err(unknown)?
    .map_err(unknown)?;
    if !matches {
        return Err(unknown("工作树或分支已发生变化。"));
    }
    Ok(())
}

async fn reconcile(
    client: &WorkspaceClient,
    shared: &Shared,
    i: usize,
) -> Result<Option<String>, (State, String)> {
    let (state, session, project, root, path, branch, marker) = {
        let b = shared.lock().unwrap();
        let w = &b.workers[i];
        (
            w.state,
            w.session.clone(),
            w.project.clone(),
            b.root.clone(),
            w.path.clone(),
            w.branch.clone(),
            b.marker(i),
        )
    };
    if session.is_none() && (state.terminal() || state == State::Waiting) {
        return Ok(None);
    }
    let (id, project) = session
        .zip(project)
        .ok_or_else(|| unknown("创建中断，未重发。"))?;
    verify_worker(client, &id, &project, root, path, branch).await?;
    if state.terminal() {
        return Ok(None);
    }
    let mut conn = client.connect_session(id).await.map_err(unknown)?;
    let latest = conn.messages().iter().rev().find(|m| m["role"] == "user");
    if !latest.is_some_and(|m| {
        let body = &m["content"];
        body.as_str()
            .or_else(|| body[0]["text"].as_str())
            .is_some_and(|s| s.starts_with(&marker))
    }) {
        return Err(unknown("无法确认最后一条指令属于本次尝试。"));
    }
    if let RunPhase::Settled(outcome) = &conn.projection().phase {
        // Cold snapshots can project operation_finished as Settled. Only the native
        // main-lane settlement receipt can authorize a dependent dispatch.
        if conn.latest_settlement().is_none() {
            return Err(unknown("缺少最终回执，未重发。"));
        }
        let last = conn
            .messages()
            .last()
            .filter(|m| m["role"] == "assistant")
            .ok_or_else(|| unknown("缺少可核对的最终回复。"))?;
        let body = &last["content"];
        let text = body
            .as_str()
            .or_else(|| {
                body.as_array()?
                    .iter()
                    .rev()
                    .find(|b| b["type"] == "text")?["text"]
                    .as_str()
            })
            .unwrap_or_default();
        return outcome_report(outcome, text, conn.projection().settlement_error.as_deref())
            .map(Some);
    }
    if conn.projection().phase == RunPhase::Ready {
        return Err(unknown("未找到活动运行。"));
    }
    {
        let mut b = shared.lock().unwrap();
        b.workers[i].state = if conn.pending_dialogs().is_empty()
            && conn.projection().phase != RunPhase::AwaitingInput
        {
            State::Running
        } else {
            State::Approval
        };
        b.note(i, "已重新连接", "没有再次发送指令。");
    }
    let previous = conn.latest_settlement();
    let cursor = conn.projection().cursor.unwrap_or_default();
    observe_turn(shared, i, &mut conn, previous, cursor, Default::default())
        .await
        .map(Some)
}
async fn recover(client: WorkspaceClient, shared: Shared) {
    use futures_util::FutureExt;
    let mut tasks = JoinSet::new();
    let count = shared.lock().unwrap().workers.len();
    for i in 0..count {
        let shared = shared.clone();
        let client = client.clone();
        tasks.spawn(async move {
            let task =
                tokio::time::timeout(Duration::from_secs(1830), reconcile(&client, &shared, i));
            let outcome = std::panic::AssertUnwindSafe(task).catch_unwind().await;
            let (state, text) = match outcome {
                Ok(Ok(Ok(None))) => return,
                Ok(Ok(Ok(Some(text)))) => (State::Done, text),
                Ok(Ok(Err(e))) => e,
                _ => unknown("核对中断或超时。"),
            };
            shared.lock().unwrap().finish(i, state, text);
        });
    }
    while tasks.join_next().await.is_some() {}
    {
        let mut b = shared.lock().unwrap();
        b.checking = false;
        b.note(0, "恢复批次", "已核对原会话，继续检查依赖。");
    }
    dispatch(client, shared).await;
}
