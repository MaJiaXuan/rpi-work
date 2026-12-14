//! Room history, authentication, task leases and deduplication belong to Mess.
//! Bindings, pending replies and lease handles are scoped to a live batch.
mod automatic;
mod local;
mod peer;
use super::*;
pub(super) use automatic::{Automation, wake};
use rpi_mess::{
    client::{self, Client, Membership},
    wire::{FinishTask, MemberKind, Read, Send as Post, TaskResult, TaskState},
};
use uuid::Uuid;

fn worker_dir(dir: &Path, index: usize) -> PathBuf {
    dir.join("agent-flow").join(format!("worker-{}", index + 1))
}
#[derive(Clone)]
struct Identity {
    local: Option<Arc<local::Local>>,
    room: Uuid,
    kind: MemberKind,
    member: Uuid,
    origin: String,
    name: String,
    display: String,
}
impl Identity {
    fn load(room: Uuid, kind: MemberKind) -> Result<(Self, Membership), String> {
        Self::load_in(room, kind, None)
    }
    fn directory(local: Option<&local::Local>) -> Result<PathBuf, String> {
        match local {
            Some(host) => host.directory(),
            None => client::state_dir(),
        }
    }
    fn load_in(
        room: Uuid,
        kind: MemberKind,
        local: Option<Arc<local::Local>>,
    ) -> Result<(Self, Membership), String> {
        let m = client::load(&Self::directory(local.as_deref())?, room, kind)
            .map_err(|_| "未找到对应的本机 Mess 成员。请先通过 rpi-mess 加入房间。")?;
        let origin = client::parse_origin(m.origin.as_str())?.to_string();
        if origin.len() > 512 {
            return Err("Mess 服务地址过长。".into());
        }
        Ok((
            Self {
                local,
                room,
                kind,
                origin,
                member: m.member.id,
                name: clip(&m.room.name, 100),
                display: clip(&m.member.name, 100),
            },
            m,
        ))
    }
    fn member(&self) -> Result<Membership, String> {
        let (current, m) = Self::load_in(self.room, self.kind, self.local.clone())?;
        if current.member != self.member
            || current.origin != self.origin
            || current.name != self.name
            || current.display != self.display
        {
            return Err("本机成员或服务已变化，请断开并重新连接。".into());
        }
        Ok(m)
    }
    fn description(&self) -> String {
        format!(
            "{} · {}\n{}\n{} · {} ({})",
            self.name,
            self.room,
            self.origin,
            self.display,
            self.member,
            if self.kind == MemberKind::Agent {
                "Agent"
            } else {
                "用户"
            }
        )
    }
}
#[derive(Clone)]
struct Claim {
    attempt: Uuid,
    seq: i64,
    text: String,
}
#[derive(Clone)]
pub(super) struct Room {
    identity: Identity,
    key: Uuid,
    claim: Option<Claim>,
    peers: Vec<peer::Peer>,
    thread: Option<peer::Thread>,
}
impl Room {
    pub(super) fn has_pending_work(&self) -> bool {
        self.claim.is_some() || self.thread.is_some()
    }
    pub(super) fn view(&self) -> Value {
        let i = &self.identity;
        let peers: Vec<_> = self.peers.iter().map(peer::Peer::view).collect();
        json!({"local":i.local.is_some(),"peers":peers,"thread":self.thread,"room":i.room,"key":self.key,"name":i.name,"kind":i.kind,"display":i.display,"member":i.member,"claim":self.claim.as_ref().map(|c|json!({"seq":c.seq,"text":clip(&c.text,1800),"truncated":c.text.len()>1800}))})
    }
}
#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Operation {
    #[serde(rename = "roomCreate")]
    Create { id: String, count: usize },
    #[serde(rename = "roomAutomate")]
    Automate(automatic::Grant),
    #[serde(rename = "roomRevoke")]
    Revoke { id: String, token: Uuid },
    #[serde(rename = "roomAsk")]
    Ask(peer::Transfer),
    #[serde(rename = "roomAnswer")]
    Answer(peer::Transfer),
    #[serde(rename = "roomBind")]
    Bind {
        id: String,
        room: Uuid,
        kind: MemberKind,
    },
    #[serde(rename = "roomLeave")]
    Leave { id: String, key: Uuid },
    #[serde(rename = "roomPost")]
    Post {
        id: String,
        key: Uuid,
        message_id: Uuid,
        text: String,
        mention: Option<Uuid>,
        #[serde(default)]
        task: bool,
    },
    #[serde(rename = "roomClaim")]
    Claim { id: String, key: Uuid },
    #[serde(rename = "roomFinish")]
    Finish {
        id: String,
        key: Uuid,
        seq: i64,
        text: String,
        failed: bool,
    },
}
pub(crate) struct RoomRequest {
    op: Operation,
    binding: Option<Identity>,
}
impl RoomRequest {
    pub(crate) fn parse(args: Value) -> Result<Self, String> {
        let op: Operation =
            serde_json::from_value(args).map_err(|_| "请检查房间 UUID、成员类型和消息参数。")?;
        let binding = match &op {
            Operation::Bind { room, kind, .. } => Some(Identity::load(*room, *kind)?.0),
            _ => None,
        };
        Ok(Self { op, binding })
    }
    fn id(&self) -> &str {
        match &self.op {
            Operation::Automate(g) => &g.id,
            Operation::Revoke { id, .. } => id,
            Operation::Ask(t) | Operation::Answer(t) => &t.id,
            Operation::Create { id, .. }
            | Operation::Bind { id, .. }
            | Operation::Leave { id, .. }
            | Operation::Post { id, .. }
            | Operation::Claim { id, .. }
            | Operation::Finish { id, .. } => id,
        }
    }
    fn review(&self, b: &Batch) -> Result<(&'static str, String, &'static str), String> {
        if let Operation::Revoke { id, token } = &self.op {
            if *id == b.id && b.automation.as_ref().is_some_and(|a| a.matches(*token)) {
                return Ok((
                    "撤销本批次自动问答？",
                    "停止后续发送和唤醒。已经提交的操作可能完成，请核对房间和原会话。".into(),
                    "撤销授权",
                ));
            }
            return Err("授权已变化。".into());
        }
        if b.automating() {
            return Err("请先撤销自动问答。".into());
        }
        if b.id != self.id() || b.room_busy || b.checking {
            return Err("批次或房间状态已变化。".into());
        }
        if let Operation::Create { count, .. } = &self.op {
            if b.room.is_some() || *count != b.workers.len() || !(1..=8).contains(count) {
                return Err("请核对批次人数并先断开当前房间。".into());
            }
            let roster = b
                .workers
                .iter()
                .enumerate()
                .map(|(i, w)| format!("Worker {} · {}", i + 1, w.role))
                .collect::<Vec<_>>()
                .join("\n");
            return Ok((
                "创建临时 Mess 团队？",
                format!(
                    "仅监听本机 127.0.0.1，为你和以下 {count} 位成员创建独立身份，并允许面板读取房间。\n{roster}\n\n断开、替换批次或退出时清理临时房间与消息。不会自动发送消息、调用模型或对外开放 A2A。"
                ),
                "创建并连接",
            ));
        }
        if let Some(i) = &self.binding {
            if b.room.is_some() {
                return Err("请先断开当前房间。".into());
            }
            return Ok((
                "连接已加入的 Mess 房间？",
                format!(
                    "{}\n\n允许本批次面板读取房间消息和 Agent 名单。用户身份还会匹配本机 Worker 的专用成员。断开、切换批次或重启后失效。发送、认领和继续会话需另行确认。",
                    i.description()
                ),
                "连接并读取",
            ));
        }
        let room = b.room.as_ref().ok_or("请先连接 Mess 房间。")?;
        let dest = room.identity.description();
        let agent = room.identity.kind == MemberKind::Agent;
        let valid = |s: &str| {
            !s.trim().is_empty()
                && s.len() <= 2400
                && !s
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
        };
        let result = match &self.op {
            Operation::Automate(g) => ("授权本批次自动公开问答？", g.review(b)?, "授权并开始"),
            Operation::Ask(t) => (
                "公开提问并唤醒协助者？",
                t.validate(b, false)?.0,
                "点名并继续",
            ),
            Operation::Answer(t) => (
                "公开答复并继续原任务？",
                t.validate(b, true)?.0,
                "答复并继续",
            ),
            Operation::Leave { key, .. } if *key == room.key && room.identity.local.is_some() => (
                "关闭本机团队？",
                format!(
                    "{dest}\n将停止本机服务并清理临时房间、消息、成员和问答关联。Worker 会话及批次报告会保留。"
                ),
                "关闭并清理",
            ),
            Operation::Leave { key, .. } if *key == room.key => (
                "断开房间？",
                format!(
                    "{dest}\n不退出成员身份。断开后将丢弃当前问答关联。未交付的认领不会自动完成，租约到期后可重新认领。"
                ),
                "断开",
            ),
            Operation::Post {
                key,
                message_id,
                text,
                mention,
                task,
                ..
            } if *key == room.key
                && valid(text)
                && !message_id.is_nil()
                && (!*task || (mention.is_some() && room.identity.local.is_none()))
                && (!agent || mention.is_none()) =>
            {
                let to = mention
                    .map(|id| format!("点名 Agent {id}，可能触发模型费用"))
                    .unwrap_or_else(|| "普通消息".into());
                (
                    if *task {
                        "派发 Mess 房间任务？"
                    } else {
                        "发送 Mess 消息？"
                    },
                    format!("{dest}\n{to} · 全房间可见\n\n{text}"),
                    "确认发送",
                )
            }
            Operation::Claim { key, .. } if *key == room.key && agent && room.claim.is_none() => (
                "认领下一项 Mess 任务？",
                format!(
                    "{dest}\n可能包含外部 A2A 请求。认领会将任务改为运行中，不会自动调用模型或执行任务。"
                ),
                "认领",
            ),
            Operation::Finish {
                key,
                seq,
                text,
                failed,
                ..
            } if *key == room.key
                && agent
                && room.claim.as_ref().is_some_and(|c| c.seq == *seq)
                && (if *failed {
                    text.is_empty()
                } else {
                    valid(text)
                }) =>
            {
                (
                    if *failed {
                        "将任务标为失败？"
                    } else {
                        "回传任务结果？"
                    },
                    format!(
                        "{dest}\n任务 #{seq} · 房间成员和对应 A2A 调用方可见，结果为最终状态。\n\n{text}"
                    ),
                    "提交结果",
                )
            }
            _ => return Err("房间权限、消息或认领状态不匹配。正文上限 2400 字节。".into()),
        };
        Ok(result)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Query {
    id: String,
    room_page: Uuid,
    #[serde(default, deserialize_with = "deserialize_after")]
    after: Option<i64>,
    anchor: Option<Uuid>,
}
// Only an omitted cursor requests the latest page. Reject explicit null as before.
fn deserialize_after<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    i64::deserialize(d).map(Some)
}
fn bound<'a>(b: &'a Batch, q: &Query) -> Result<&'a Identity, String> {
    b.room
        .as_ref()
        .filter(|r| b.id == q.id && r.key == q.room_page)
        .map(|r| &r.identity)
        .ok_or_else(|| "房间已断开或绑定已变化。".into())
}
async fn page(i: &Identity, after: Option<i64>, anchor: Option<Uuid>) -> Result<Value, String> {
    let seq = after.unwrap_or(0);
    if seq < 0 || (seq > 0) != anchor.is_some() {
        return Err("消息游标无效。".into());
    }
    let member = i.member()?;
    let client = Client::new()?;
    let after = if let Some(seq) = after {
        seq
    } else {
        let head = client
            .read(
                &member,
                Read {
                    after: 0,
                    limit: Some(1),
                },
            )
            .await?;
        head.latest.unwrap_or(0).saturating_sub(8).max(0)
    };
    let page = client
        .read_anchored(
            &member,
            Read {
                after,
                limit: Some(8),
            },
            anchor,
        )
        .await?;
    let agents = if i.kind == MemberKind::Human {
        client.agents(&member).await?
    } else {
        vec![]
    };
    let mut value = json!({"messages":page.messages,"hasMore":page.has_more,"agents":agents});
    if value.to_string().len() > 60000 {
        for m in value["messages"].as_array_mut().unwrap() {
            m["text"] = json!(clip(m["text"].as_str().unwrap_or_default(), 1200));
            m["truncated"] = json!(true);
        }
    }
    if value.to_string().len() > 60000 {
        return Err("消息过大，请通过 Mess 查看。".into());
    }
    Ok(value)
}
impl Node {
    pub(crate) fn room_page(
        &self,
        owner: Owner,
        args: Value,
    ) -> Result<tokio::task::JoinHandle<Result<Value, String>>, String> {
        let q: Query = serde_json::from_value(args).map_err(|_| "无效的房间读取请求。")?;
        let shared = self.flows.find(&owner).ok_or("批次不可用。")?;
        let identity = {
            let b = shared.lock().map_err(|_| "批次不可用。")?;
            let identity = bound(&b, &q)?;
            if b.room_busy {
                return Ok(self.runtime.spawn(async { Ok(json!({"busy":true})) }));
            }
            identity.clone()
        };
        let flows = self.flows.clone();
        Ok(self.runtime.spawn(async move {
            let value = page(&identity, q.after, q.anchor).await;
            let current = flows.find(&owner).ok_or("批次已切换。")?;
            let b = current.lock().map_err(|_| "批次不可用。")?;
            bound(&b, &q)?;
            if b.room_busy {
                return Ok(json!({"busy":true}));
            }
            value
        }))
    }
    pub(crate) fn room_review(
        &self,
        owner: &Owner,
        req: &RoomRequest,
    ) -> Result<(&'static str, String, &'static str), String> {
        if !self.is_local() {
            return Err("需要本机节点。".into());
        }
        let shared = self.flows.find(owner).ok_or("批次不可用。")?;
        let b = shared.lock().map_err(|_| "批次不可用。")?;
        req.review(&b)
    }
    pub(crate) fn room_action(
        &self,
        owner: &Owner,
        req: RoomRequest,
    ) -> Result<tokio::task::JoinHandle<Result<Value, String>>, String> {
        if !self.is_local() {
            return Err("需要本机节点。".into());
        }
        let registry = self.flows.0.lock().map_err(|_| "批次不可用。")?;
        let shared = registry
            .iter()
            .find(|s| s.lock().is_ok_and(|b| &b.owner == owner))
            .ok_or("批次不可用。")?
            .clone();
        let (room, continuation) = {
            let mut b = shared.lock().map_err(|_| "批次不可用。")?;
            req.review(&b)?;
            if matches!(req.op, Operation::Automate(_) | Operation::Revoke { .. }) {
                if let Operation::Automate(g) = &req.op {
                    g.start(&mut b);
                    let handle = self.runtime.enter();
                    wake(&mut b, &shared, self.client.clone());
                    drop(handle);
                } else {
                    b.stop_automatic("已撤销。请核对已经提交的操作。");
                }
                let result =
                    json!({"binding":b.room.as_ref().map(Room::view),"automation":b.automation});
                return Ok(self.runtime.spawn(async move { Ok(result) }));
            }
            let continuation = match &req.op {
                Operation::Ask(t) => Some(t.validate(&b, false)?.1),
                Operation::Answer(t) => Some(t.validate(&b, true)?.1),
                _ => None,
            };
            b.room_busy = true;
            (b.room.clone(), continuation)
        };
        let node = self.clone();
        Ok(self.runtime.spawn(async move {
            let result = tokio::time::timeout(Duration::from_secs(30), perform(room, req)).await;
            let mut b = shared.lock().map_err(|_| "批次不可用。")?;
            b.room_busy = false;
            let (room, receipt) =
                result.map_err(|_| "Mess 操作超时，结果未知，请先刷新核对。")??;
            if room.is_none() {
                b.automation = None;
            }
            b.room = room;
            if let Some(control) = continuation {
                b.resume_worker(&control, &shared, &node)
                    .map_err(|e| format!("房间消息已发送，本机未继续。{e}"))?;
            }
            Ok(json!({"binding":b.room.as_ref().map(Room::view),"receipt":receipt}))
        }))
    }
}
async fn connect(identity: Identity) -> Result<(Option<Room>, Value), String> {
    let first = page(&identity, None, None).await?;
    let peers = peer::Peer::discover(&identity, &first["agents"]);
    Ok((
        Some(Room {
            identity,
            key: Uuid::new_v4(),
            claim: None,
            peers,
            thread: None,
        }),
        first,
    ))
}
async fn perform(room: Option<Room>, req: RoomRequest) -> Result<(Option<Room>, Value), String> {
    if let Operation::Create { count, .. } = &req.op {
        return local::create(*count).await;
    }
    if let Some(identity) = req.binding {
        return connect(identity).await;
    }
    let mut room = room.ok_or("房间不可用。")?;
    if matches!(req.op, Operation::Leave { .. }) {
        return Ok((None, Value::Null));
    }
    let member = room.identity.member()?;
    let client = Client::new()?;
    let receipt = match req.op {
        Operation::Ask(ref t) | Operation::Answer(ref t) => {
            let sent = t
                .send(
                    &client,
                    &member,
                    &mut room,
                    matches!(req.op, Operation::Answer(_)),
                    || true,
                )
                .await?;
            json!({"seq":sent.seq,"replyTo":sent.reply_to})
        }
        Operation::Post {
            message_id,
            text,
            mention,
            task,
            ..
        } => {
            let mut post = Post::new(message_id, text);
            post.mention = mention;
            post.task = task;
            let sent = client.send(&member, post).await?;
            if sent.message_id != message_id || sent.sender.id != member.member.id {
                return Err("发送回执不匹配，请核对房间。".into());
            }
            json!({"seq":sent.seq,"messageId":sent.message_id})
        }
        Operation::Claim { .. } => {
            let attempt = Uuid::new_v4();
            let msg = client
                .claim_task(&member, attempt)
                .await?
                .ok_or("暂无可认领任务，或已有其他处理者。")?;
            if msg.mention != Some(member.member.id)
                || !msg
                    .task
                    .as_ref()
                    .is_some_and(|t| t.task_seq == msg.seq && t.state == TaskState::Queued)
            {
                return Err("任务身份不匹配。".into());
            }
            room.claim = Some(Claim {
                attempt,
                seq: msg.seq,
                text: msg.text,
            });
            room.key = Uuid::new_v4();
            json!({"seq":msg.seq})
        }
        Operation::Finish {
            seq, text, failed, ..
        } => {
            let attempt_id = room.claim.as_ref().ok_or("没有认领中的任务。")?.attempt;
            let result = if failed {
                TaskResult::Failed
            } else {
                TaskResult::Completed { text: text.clone() }
            };
            let result = client
                .finish_task(&member, seq, &FinishTask { attempt_id, result })
                .await?;
            let Some(msg) = result else {
                return Err("认领已失效，请刷新房间并重新连接。".into());
            };
            let expected = if failed {
                TaskState::Failed
            } else {
                TaskState::Completed
            };
            if msg.sender.id != member.member.id
                || !msg
                    .task
                    .is_some_and(|t| t.task_seq == seq && t.state == expected)
                || (!failed && msg.text != text)
            {
                return Err("任务已有不同结果，请刷新核对。".into());
            }
            room.claim = None;
            room.key = Uuid::new_v4();
            json!({"seq":msg.seq})
        }
        _ => return Err("无效的房间操作。".into()),
    };
    Ok((Some(room), receipt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_query_distinguishes_latest_from_start() {
        let mut args = json!({"id":"batch","roomPage":Uuid::new_v4()});
        let parse = |args| serde_json::from_value::<Query>(args);
        assert_eq!(parse(args.clone()).unwrap().after, None);
        args["after"] = json!(0);
        assert_eq!(parse(args.clone()).unwrap().after, Some(0));
        args["after"] = Value::Null;
        assert!(parse(args).is_err());
    }
}
