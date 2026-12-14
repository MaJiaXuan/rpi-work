//! Worker actions are scoped to an observed attempt. Never accept a session ID from HTML.
use super::*;
use crate::shell::session_action::abort_admission;

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Operation {
    Steer,
    Stop,
    Continue,
    Retry,
    Cancel,
    Add,
    Coordinate,
    Pause,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Control {
    id: String,
    index: usize,
    attempt: u32,
    operation: Operation,
    // Set only by the native peer route, never by panel arguments.
    #[serde(skip)]
    pub(super) assisting: bool,
    #[serde(default)]
    text: String,
    #[serde(default)]
    task: Option<Task>,
}

impl Control {
    pub(crate) fn confirmation_title(&self) -> &'static str {
        match self.operation {
            Operation::Coordinate => "开启本批次自动复核？",
            Operation::Pause => "暂停后续复核？",
            _ => "确认操作此 Worker？",
        }
    }
    pub fn parse(value: Value) -> Result<Self, String> {
        let request: Self = serde_json::from_value(value).map_err(|e| e.to_string())?;
        let message = matches!(request.operation, Operation::Steer | Operation::Continue);
        if (request.operation == Operation::Add) != request.task.is_some()
            || request.text.len() > 3000
            || request
                .text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            || (message && request.text.trim().is_empty())
            || (!message && !request.text.is_empty())
        {
            return Err("操作与消息不匹配。追加内容须为 1–3000 字节。".into());
        }
        Ok(request)
    }
    fn target<'a>(&self, b: &'a Batch) -> Result<&'a Worker, String> {
        if b.checking && !matches!(self.operation, Operation::Stop | Operation::Steer) {
            return Err("正在核对原会话，请稍后操作。".into());
        }
        let w = b
            .workers
            .get(self.index)
            .filter(|w| self.id == b.id && self.attempt == w.attempt && !w.pending)
            .ok_or("任务已更新，请重新核对。")?;
        let valid = match self.operation {
            Operation::Add | Operation::Coordinate | Operation::Pause => false,
            Operation::Cancel => w.state == State::Waiting && w.session.is_none(),
            Operation::Steer => w.state == State::Running,
            Operation::Stop => matches!(w.state, State::Running | State::Approval),
            Operation::Retry => matches!(w.state, State::Failed | State::Stopped),
            Operation::Continue => matches!(
                w.state,
                State::Done | State::Question | State::Failed | State::Stopped
            ),
        };
        if !valid || (self.operation != Operation::Cancel && w.session.is_none()) {
            return Err("任务状态已改变或没有可用会话，请刷新后检查。".into());
        }
        Ok(w)
    }
    fn label(&self) -> &'static str {
        match self.operation {
            Operation::Steer => "追加指令",
            Operation::Stop => "停止当前运行",
            Operation::Cancel => "取消排队任务",
            Operation::Add => "新建独立任务",
            Operation::Coordinate => "开启协调",
            Operation::Pause => "暂停协调",
            Operation::Continue => "在原会话继续",
            Operation::Retry => "在原工作树重试",
        }
    }
    fn message(&self, w: &Worker) -> String {
        if self.operation == Operation::Retry {
            format!(
                "请在当前工作树中检查已完成的更改，继续原任务。不要重复已有修改。原分工：{}",
                w.task
            )
        } else {
            self.text.clone()
        }
    }
    fn addition<'a>(&'a self, b: &Batch) -> Result<&'a Task, String> {
        let task = self.task.as_ref().ok_or("缺少新任务。")?;
        if b.checking
            || b.id != self.id
            || self.index != b.workers.len()
            || self.attempt != 0
            || b.base.is_empty()
        {
            return Err("批次已改变，请刷新后核对。".into());
        }
        b.validate_plan(Some(task))?;
        Ok(task)
    }
    pub(super) fn confirmation(&self, b: &Batch) -> Result<String, String> {
        if matches!(self.operation, Operation::Coordinate | Operation::Pause) {
            if self.id != b.id || self.index != coordinator::INDEX {
                return Err("协调批次不匹配。".into());
            }
            return b
                .coordinator
                .review(b, self.attempt, self.operation == Operation::Coordinate);
        }
        if self.operation == Operation::Add {
            let t = self.addition(b)?;
            return Ok(format!(
                "新增 #{} {}\n{}\n依赖 {:?}\n从批次原始提交 {} 创建新的工作树和会话。{}。可能产生费用及文件修改。",
                self.index + 1,
                t.role,
                t.task,
                t.deps,
                b.base,
                t.tools.summary(t.model.as_ref())
            ));
        }
        let w = self.target(b)?;
        Ok(format!(
            "{}\n#{} {} · 第 {} 次\n{}\n{}\n{}\n\n{}",
            self.label(),
            self.index + 1,
            w.role,
            w.attempt,
            w.tools.summary(w.model.as_ref()),
            w.branch,
            self.message(w),
            match self.operation {
                Operation::Stop | Operation::Cancel =>
                    "未完成的依赖任务将被阻塞。已落盘修改会保留。",
                Operation::Steer => "仅向该会话的当前运行追加消息。可能产生模型费用及文件修改。",
                _ =>
                    "复用原会话和分支。成功后将继续尚未启动的依赖任务，已执行的下游不会重跑。可能产生模型费用及文件修改。",
            }
        ))
    }
}

impl Batch {
    fn mark_stale(&mut self) {
        self.test_log.clear();
        if let Some(r) = &mut self.integration {
            r["stale"] = json!(true);
        }
    }
    pub(super) fn note(&mut self, index: usize, kind: &str, text: &str) {
        if self.inbox.len() >= 40 {
            self.inbox.pop_front();
        }
        self.seq += 1;
        self.inbox.push_back(json!({
            "seq":self.seq,"ms":self.since.elapsed().as_millis() as u64,
            "index":index,"attempt":self.workers[index].attempt,"kind":kind,"text":clip(text,360)
        }));
        self.checkpoint();
    }
    pub(super) fn resume_worker(
        &mut self,
        request: &Control,
        shared: &Shared,
        node: &Node,
    ) -> Result<(), String> {
        if self.delivering {
            return Err("正在处理集成交付。".into());
        }
        self.requeue(request)?;
        self.reviewed.clear();
        self.ensure_dispatch(shared, node);
        Ok(())
    }
    fn ensure_dispatch(&mut self, shared: &Shared, node: &Node) {
        if self.scheduling {
            self.notify.notify_one();
        } else {
            self.scheduling = true;
            node.runtime
                .spawn(dispatch(node.client.clone(), shared.clone()));
        }
    }
    pub(super) fn requeue(&mut self, request: &Control) -> Result<(), String> {
        let i = request.index;
        let input = request.message(request.target(self)?);
        let worker = &mut self.workers[i];
        if request.assisting {
            if worker.delivery_report.is_none() {
                worker.delivery_report = Some(std::mem::take(&mut worker.text));
            }
        } else {
            worker.delivery_report = None;
        }
        worker.auto_token = None;
        worker.resume = Some(input.clone());
        worker.state = State::Waiting;
        worker.end = None;
        worker.start = None;
        worker.attempt += 1;
        worker.text.clear();
        worker.activity.clear();
        // Only unblock descendants that never ran. Forward numbering is topological.
        for j in i + 1..self.workers.len() {
            if self.workers[j].state == State::Blocked
                && self.workers[j].deps.iter().all(|&d| {
                    let state = self.workers[d - 1].state;
                    !state.terminal() || state == State::Done
                })
            {
                self.workers[j].state = State::Waiting;
                self.workers[j].end = None;
                self.workers[j].text.clear();
            }
        }
        self.coordinator.invalidate();
        self.mark_stale();
        self.note(i, request.label(), &input);
        Ok(())
    }
}

impl Node {
    pub(crate) fn flow_control_review(
        &self,
        owner: &Owner,
        request: &Control,
    ) -> Result<String, String> {
        let batch = self.flows.find(owner).ok_or("找不到这批任务。")?;
        let guard = batch.lock().map_err(|_| "无法读取任务。")?;
        request.confirmation(&guard)
    }
    pub(crate) fn control_flow(&self, owner: &Owner, request: Control) -> Result<Value, String> {
        let client = self.client.clone();
        let i = request.index;
        // Keep registry membership stable until the operation is reserved.
        let registry = self.flows.0.lock().map_err(|_| "找不到任务。")?;
        let shared = registry
            .iter()
            .find(|s| s.lock().is_ok_and(|b| b.owner == *owner))
            .ok_or("找不到这批任务。")?
            .clone();
        let mut b = shared.lock().map_err(|_| "无法读取任务。")?;
        if b.automating() && !matches!(request.operation, Operation::Stop | Operation::Pause) {
            return Err("请先撤销自动问答。".into());
        }
        if b.room_busy && !matches!(request.operation, Operation::Stop | Operation::Steer) {
            return Err("房间正在投递，请稍后再试。".into());
        }
        if b.delivering {
            return Err("正在核对 Git 交付，请稍后操作。".into());
        }
        if matches!(request.operation, Operation::Coordinate | Operation::Pause) {
            request.confirmation(&b)?;
        } else if request.operation != Operation::Add {
            request.target(&b)?;
        }
        match request.operation {
            Operation::Coordinate | Operation::Pause => {
                let enable = request.operation == Operation::Coordinate;
                b.coordinator.toggle(enable);
                b.checkpoint();
                if enable {
                    coordinator::wake(&mut b, &shared, client, self.runtime.handle());
                }
            }
            Operation::Cancel => {
                b.finish(i, State::Cancelled, "已取消，未派发。".into());
            }
            Operation::Add => {
                let worker = Worker::new(&b.id, i, request.addition(&b)?);
                b.reviewed.clear();
                b.workers.push(worker);
                b.coordinator.invalidate();
                b.mark_stale();
                b.note(i, "新增任务", "已加入当前批次");
                b.ensure_dispatch(&shared, self);
            }
            Operation::Continue | Operation::Retry => b.resume_worker(&request, &shared, self)?,
            Operation::Stop | Operation::Steer => {
                if request.operation == Operation::Stop {
                    b.stop_automatic("手动停止成员，已撤销自动问答。");
                }
                let session = b.workers[i].session.clone().ok_or("会话不可用。")?;
                b.workers[i].pending = true;
                b.note(i, "已请求", request.label());
                let batch = shared.clone();
                self.runtime.spawn(async move {
                    let result = tokio::time::timeout(
                        Duration::from_secs(30),
                        send(&client, &session, &request),
                    )
                    .await
                    .unwrap_or_else(|_| Err("操作超时，请打开会话核对，勿重复操作。".into()));
                    let mut b = batch.lock().unwrap();
                    b.workers[i].pending = false;
                    match result {
                        Ok(msg) => b.note(i, "节点已受理", &msg),
                        Err(err) => b.note(i, "操作需核对", &err),
                    }
                });
            }
        }
        Ok(json!({"submitted":true}))
    }
}

async fn send(
    client: &WorkspaceClient,
    session: &str,
    request: &Control,
) -> Result<String, String> {
    if request.operation == Operation::Stop {
        let reply = client.abort(session).await.map_err(|e| e.to_string())?;
        abort_admission(reply).ok_or("无法核对停止回执，请检查会话。")??;
        Ok("停止请求已受理，以会话最终结果为准。".into())
    } else {
        let ack = client
            .queue_message(session, &request.text, "steer")
            .await
            .map_err(|e| e.to_string())?;
        if ack.accepted != Some(true)
            || ack.queue.as_deref() != Some("steer")
            || !ack.entry_id.is_some_and(|id| !id.trim().is_empty())
        {
            return Err("未收到有效的追加回执，请核对会话队列。".into());
        }
        Ok(format!("指令已入队：{}", request.text))
    }
}
