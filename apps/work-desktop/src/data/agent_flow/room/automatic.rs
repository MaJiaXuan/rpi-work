//! One live authorization for a single directed pair. Only local settled turns
//! produce text. A matching Mess event acknowledges delivery, never supplies it.
use super::*;
use peer::Transfer;
use rpi_mess::wire::Message;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Grant {
    pub(super) id: String,
    key: Uuid,
    from: usize,
    to: usize,
    attempt: u32,
    peer_attempt: u32,
    rounds: u8,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Automation {
    token: Uuid,
    from: usize,
    to: usize,
    rounds: u8,
    calls: u8,
    active: bool,
    status: String,
    #[serde(skip)]
    seen: Vec<[u8; 32]>,
}
impl Batch {
    pub(crate) fn automating(&self) -> bool {
        self.automation.as_ref().is_some_and(|a| a.active)
    }
    pub(crate) fn stop_automatic(&mut self, reason: &str) {
        if let Some(a) = self.automation.as_mut().filter(|a| a.active) {
            a.active = false;
            a.status = reason.into();
            let i = a.from;
            self.note(i, "自动问答结束", reason);
        }
    }
}
fn question(w: &Worker, to: usize) -> Result<String, String> {
    let text = w
        .text
        .strip_prefix(&format!("#{}", to + 1))
        .filter(|s| s.starts_with([' ', '\n', '\t']))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if w.state != State::Question || w.text.ends_with('…') {
        return Err("未收到完整的定向问题，请人工核对。".into());
    }
    text.map(str::to_owned)
        .ok_or_else(|| "仅允许指定成员之间的定向问题。".into())
}
fn prepare(t: &Transfer, b: &Batch, answer: bool) -> Result<(String, Control), String> {
    let instruction = if answer {
        format!(
            "继续原任务。如仍需同一成员协助，用 QUESTION: #{} 问题。问题会公开，勿含敏感内容。",
            t.to + 1
        )
    } else {
        "仅用 ANSWER: 公开答复 结束本轮。正文将发给整个房间。若有敏感内容或不能公开请用 BLOCKED: 说明。".into()
    };
    t.prepare(b, answer, Some(&instruction))
}
impl Grant {
    pub(super) fn review(&self, b: &Batch) -> Result<String, String> {
        b.room
            .as_ref()
            .filter(|r| r.key == self.key)
            .ok_or("房间已改变。")?;
        if !(1..=3).contains(&self.rounds)
            || b.scheduling
            || b.coordinator.busy
            || b.storage_error.is_some()
            || b.automating()
            || b.workers.iter().any(|w| !w.state.terminal() || w.pending)
        {
            return Err("请等本批次稳定后再授权 1–3 轮。".into());
        }
        let from = b.workers.get(self.from).ok_or("提问者不存在。")?;
        let to = b.workers.get(self.to).ok_or("协助者不存在。")?;
        if from.tools != Tools::None || to.tools != Tools::None {
            return Err("自动问答要求双方均已配置无工具，请改用手动问答。".into());
        }
        let t = Transfer {
            id: self.id.clone(),
            key: self.key,
            from: self.from,
            to: self.to,
            attempt: self.attempt,
            peer_attempt: self.peer_attempt,
            text: question(from, self.to)?,
        };
        let (first, _) = prepare(&t, b, false)?;
        Ok(format!(
            "仅限本批次 #{} → #{}，最多 {} 轮，共 {} 次无工具模型续跑。服务商重试及费用另计。\n将自动公开定向问题、协助者标记为 ANSWER 的正文及后续同向追问，不再逐条确认。全房间可见，内容可能包含敏感信息。\n关闭面板后仍会执行。可在团队通信撤销，已提交的消息和运行无法撤回。重启后授权失效。\n提问者 {}\n\n首轮操作\n{}",
            self.from + 1,
            self.to + 1,
            self.rounds,
            self.rounds * 2,
            from.tools.summary(from.model.as_ref()),
            first
        ))
    }
    pub(super) fn start(&self, b: &mut Batch) {
        b.automation = Some(Automation {
            token: Uuid::new_v4(),
            from: self.from,
            to: self.to,
            rounds: self.rounds,
            calls: 0,
            active: true,
            status: String::new(),
            seen: vec![],
        });
        b.room.as_mut().unwrap().key = Uuid::new_v4();
        b.note(
            self.from,
            "已授权自动问答",
            &format!("向 #{} 求助，最多 {} 轮。", self.to + 1, self.rounds),
        );
    }
}
impl Automation {
    pub(crate) fn matches(&self, token: Uuid) -> bool {
        self.active && self.token == token
    }
    fn next(&self, b: &Batch, room: &Room) -> Result<(Transfer, Control, bool, [u8; 32]), String> {
        if b.storage_error.is_some() || b.checking || b.delivering || b.room_busy {
            return Err("批次状态不确定，请人工核对。".into());
        }
        let from = &b.workers[self.from];
        let to = &b.workers[self.to];
        let answer = self.calls % 2 == 1;
        if from.state == State::Done && !answer {
            return Err("提问者已完成。".into());
        }
        if self.calls >= self.rounds * 2 {
            return Err("授权次数已用完，后续请人工处理。".into());
        }
        let text = if answer {
            to.text
                .strip_prefix("ANSWER:")
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.ends_with('…'))
                .ok_or("协助者未给出完整的公开答复，请人工处理。")?
                .to_owned()
        } else {
            question(from, self.to)?
        };
        let digest = Sha256::digest(text.split_whitespace().collect::<Vec<_>>().join(" ")).into();
        if self.seen.contains(&digest) {
            return Err("检测到重复内容，已停止自动问答。".into());
        }
        let t = Transfer {
            id: b.id.clone(),
            key: room.key,
            from: self.from,
            to: self.to,
            attempt: from.attempt,
            peer_attempt: to.attempt,
            text,
        };
        let (_, control) = prepare(&t, b, answer)?;
        Ok((t, control, answer, digest))
    }
}

fn receipt_matches(sent: &Message, event: &Message) -> bool {
    event.seq == sent.seq
        && event.message_id == sent.message_id
        && event.sender.id == sent.sender.id
        && event.mention == sent.mention
        && event.reply_to == sent.reply_to
        && event.task.is_none()
        && event.text == sent.text
}

// Subscribe to exactly the acknowledged sequence. Replays, unrelated room text
// and incoming A2A tasks cannot enqueue a prompt.
async fn confirm(api: &Client, human: &Membership, sent: &Message) -> Result<(), String> {
    let after = sent
        .seq
        .checked_sub(1)
        .filter(|n| *n >= 0)
        .ok_or("消息序号无效。")?;
    let mut matched = false;
    let _ = api
        .watch(human, after, None, |event| {
            matched = receipt_matches(sent, &event);
            // The public watch callback stops the stream by returning Err.
            Err("single receipt".into())
        })
        .await;
    matched
        .then_some(())
        .ok_or_else(|| "订阅回执不匹配，请核对房间。".into())
}

pub(crate) fn wake(b: &mut Batch, shared: &Shared, client: WorkspaceClient) {
    let Some(a) = b.automation.as_ref().filter(|a| a.active) else {
        return;
    };
    let Some(mut room) = b.room.clone() else {
        b.stop_automatic("房间已断开。");
        return;
    };
    let (t, control, answer, digest) = match a.next(b, &room) {
        Ok(v) => v,
        Err(e) => {
            b.stop_automatic(&e);
            return;
        }
    };
    let token = a.token;
    let index = if answer { a.from } else { a.to };
    b.room_busy = true;
    b.automation.as_mut().unwrap().status = if answer {
        "正在核对公开答复"
    } else {
        "正在核对公开提问"
    }
    .into();
    let shared = shared.clone();
    tokio::spawn(async move {
        use futures_util::FutureExt;
        let post = async {
            let api = Client::new()?;
            let human = room.identity.member()?;
            let sent = t
                .send(&api, &human, &mut room, answer, || {
                    shared
                        .lock()
                        .is_ok_and(|b| b.automation.as_ref().is_some_and(|a| a.matches(token)))
                })
                .await?;
            confirm(&api, &human, &sent).await?;
            room.identity.member()?;
            t.member(&room)?;
            Ok::<_, String>(sent.seq)
        };
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            std::panic::AssertUnwindSafe(post).catch_unwind(),
        )
        .await;
        let mut b = shared.lock().unwrap();
        b.room_busy = false;
        if !b.automation.as_ref().is_some_and(|a| a.matches(token)) {
            return;
        }
        let Ok(Ok(Ok(seq))) = result else {
            b.stop_automatic("身份、发送或订阅结果未确认，请先核对房间。未自动重试。");
            return;
        };
        b.room = Some(room);
        if let Err(e) = b.requeue(&control) {
            b.stop_automatic(&format!("已发送，未继续。{e}"));
            return;
        }
        b.reviewed.clear();
        let a = b.automation.as_mut().unwrap();
        a.calls += 1;
        a.seen.push(digest);
        a.status = format!("消息 #{seq} 已核对，等待 #{}", index + 1);
        b.workers[index].auto_token = Some(token);
        b.scheduling = true;
        tokio::spawn(dispatch(client, shared.clone()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directed_questions_require_an_exact_number_and_a_body() {
        let mut w = Worker::new(
            "session",
            0,
            &Task {
                role: "helper".into(),
                task: "test".into(),
                deps: vec![],
                tools: Tools::None,
                model: None,
            },
        );
        w.state = State::Question;
        for raw in ["#2 test", "#2\n  test", "#2\t test"] {
            w.text = raw.into();
            assert_eq!(question(&w, 1).unwrap(), "test");
        }
        for raw in [
            "#20 test",
            "#02 test",
            "#2test",
            "#2\n  ",
            "#2 clipped…",
            "#3 test",
        ] {
            w.text = raw.into();
            assert!(question(&w, 1).is_err());
        }
    }
    #[test]
    fn unrelated_room_events_cannot_wake_a_worker() {
        let sent:Message=serde_json::from_value(json!({"seq":4,"messageId":Uuid::new_v4(),"sender":{"id":Uuid::new_v4(),"kind":"human","name":"fixture"},"text":"Which format?","sentAt":1,"mention":Uuid::new_v4()})).unwrap();
        assert!(receipt_matches(&sent, &sent));
        for (field, value) in [
            ("seq", json!(5)),
            ("messageId", json!(Uuid::new_v4())),
            ("text", json!("QUESTION: #1 other")),
            ("mention", json!(Uuid::new_v4())),
            ("replyTo", json!(3)),
            ("task", json!({"taskSeq":4,"state":"queued"})),
        ] {
            let mut event = json!(sent);
            event[field] = value;
            assert!(!receipt_matches(
                &sent,
                &serde_json::from_value(event).unwrap()
            ));
        }
        let mut other = sent.clone();
        other.sender.id = Uuid::new_v4();
        assert!(!receipt_matches(&sent, &other));
    }
}
