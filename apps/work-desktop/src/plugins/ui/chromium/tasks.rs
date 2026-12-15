//! Ordered document checks. Only progress crosses the agent boundary.
use super::engine::Page;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_PENDING: usize = 8;
const MAX_HISTORY: usize = 12;
#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Pending,
    Waiting,
    Paused,
    Completed,
    Cancelled,
    Expired,
    Changed,
}
impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Waiting => "waiting",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Expired => "timeout",
            Self::Changed => "stale_target",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Pending => "排队",
            Self::Waiting => "检查中",
            Self::Paused => "已暂停",
            Self::Completed => "完成",
            Self::Cancelled => "已取消",
            Self::Expired => "超时",
            Self::Changed => "网页已变更",
        }
    }
}
#[derive(Clone)]
pub(super) struct Job {
    pub id: Uuid,
    pub agent: bool,
    page: Page,
    steps: Vec<String>,
    total: usize,
    done: usize,
    state: State,
    remaining: Duration,
    started: Option<Instant>,
}
impl Job {
    pub fn title(&self) -> &'static str {
        self.state.title()
    }
    pub fn summary(&self) -> String {
        format!(
            "{} · {} {}/{}",
            if self.agent { "AI" } else { "本机" },
            self.state.title(),
            self.done,
            self.total
        )
    }
    pub fn current(&self) -> Option<&str> {
        self.steps.get(self.done).map(String::as_str)
    }
    pub fn paused(&self) -> bool {
        self.state == State::Paused
    }
    pub fn active(&self) -> bool {
        matches!(self.state, State::Pending | State::Waiting | State::Paused)
    }
    fn status(&self) -> Value {
        json!({"task":self.id,"status":self.state.name(),"completed":self.done,"total":self.total})
    }
}
#[derive(Default)]
pub(super) struct Queue {
    pending: VecDeque<Job>,
    history: VecDeque<Job>,
    next: Option<Instant>,
}
impl Queue {
    pub fn push(&mut self, page: Page, agent: bool, steps: Vec<String>) -> Result<Value, String> {
        if page.origin.is_empty() {
            return Err("请先打开网页。".into());
        }
        if self.pending.len() >= MAX_PENDING {
            return Err("任务已满，请先取消或等待完成。".into());
        }
        if !(1..=8).contains(&steps.len())
            || steps
                .iter()
                .any(|s| s.trim().is_empty() || s.len() > 256 || s.chars().any(char::is_control))
        {
            return Err("请输入 1–8 个非空条件，每项不超过 256 字节。".into());
        }
        let job = Job {
            id: Uuid::new_v4(),
            agent,
            page,
            total: steps.len(),
            steps,
            done: 0,
            state: State::Pending,
            remaining: Duration::from_secs(300),
            started: None,
        };
        let receipt = job.status();
        self.pending.push_back(job);
        Ok(receipt)
    }
    pub fn all(&self) -> impl Iterator<Item = &Job> {
        self.pending.iter().chain(&self.history)
    }
    pub fn len(&self) -> usize {
        self.pending.len()
    }
    pub fn agent_state(&self, page: &Page) -> Value {
        json!({"tasks":self.all().filter(|j|j.agent && &j.page==page).map(Job::status).collect::<Vec<_>>()})
    }
    fn finish(&mut self, index: usize, state: State) {
        let Some(mut job) = self.pending.remove(index) else {
            return;
        };
        job.state = state;
        job.steps.clear();
        job.started = None;
        self.history.push_front(job);
        self.history.truncate(MAX_HISTORY);
        if index == 0 {
            self.next = None;
        }
    }
    pub fn stop(&mut self, agent_only: bool) {
        for i in (0..self.pending.len()).rev() {
            if !agent_only || self.pending[i].agent {
                self.finish(i, State::Cancelled);
            }
        }
        if agent_only {
            self.history.retain(|j| !j.agent);
        }
    }
    pub fn cancel(&mut self, id: Uuid, agent_only: bool) -> Result<(), String> {
        let i = self
            .pending
            .iter()
            .position(|j| j.id == id && (!agent_only || j.agent))
            .ok_or("没有对应的活动任务。")?;
        self.finish(i, State::Cancelled);
        Ok(())
    }
    pub fn toggle(&mut self, id: Uuid, now: Instant) {
        if let Some(job) = self.pending.front_mut().filter(|j| j.id == id) {
            if job.paused() {
                job.state = State::Pending;
                self.next = None;
            } else {
                if let Some(start) = job.started.take() {
                    job.remaining = job
                        .remaining
                        .saturating_sub(now.saturating_duration_since(start));
                }
                job.state = State::Paused;
            }
        }
    }
    pub fn poll(
        &mut self,
        page: &Page,
        has_access: bool,
        now: Instant,
        mut check: impl FnMut(&str, bool) -> Result<bool, String>,
    ) {
        if !has_access {
            self.stop(true);
        }
        for i in (0..self.pending.len()).rev() {
            if self.pending[i].page != *page {
                self.finish(i, State::Changed);
            }
        }
        let Some(job) = self.pending.front_mut() else {
            return;
        };
        if job.paused() || self.next.is_some_and(|t| now < t) {
            return;
        }
        let start = *job.started.get_or_insert(now);
        if now.saturating_duration_since(start) >= job.remaining {
            self.finish(0, State::Expired);
            return;
        }
        job.state = State::Waiting;
        self.next = Some(now + Duration::from_secs(1));
        match check(&job.steps[job.done], job.agent) {
            Ok(true) => {
                job.done += 1;
                if job.done == job.total {
                    self.finish(0, State::Completed);
                }
            }
            Ok(false) => (),
            Err(_) => self.finish(0, State::Changed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn site() -> Page {
        Page {
            origin: "https://example.org".into(),
            ..Default::default()
        }
    }
    #[test]
    fn chromium_queue_is_ordered_pausable_and_bounded() {
        let mut queue = Queue::default();
        let page = site();
        let now = Instant::now();
        for _ in 0..8 {
            queue
                .push(page.clone(), false, vec!["first".into(), "last".into()])
                .unwrap();
        }
        assert!(
            queue
                .push(page.clone(), false, vec!["extra".into()])
                .is_err()
        );
        queue.poll(&page, false, now, |s, _| Ok(s == "first"));
        let id = queue.pending[0].id;
        assert!(queue.cancel(id, true).is_err());
        queue.toggle(id, now);
        queue.poll(
            &page,
            false,
            now + Duration::from_secs(500),
            |_, _| panic!(),
        );
        queue.toggle(id, now + Duration::from_secs(501));
        queue.poll(&page, false, now + Duration::from_secs(502), |s, _| {
            Ok(s == "last")
        });
        assert_eq!(queue.history[0].state, State::Completed);
        queue.poll(&page, false, now + Duration::from_secs(503), |_, _| {
            Ok(false)
        });
        queue.poll(
            &page,
            false,
            now + Duration::from_secs(804),
            |_, _| panic!(),
        );
        assert_eq!(queue.history[0].state, State::Expired);
        queue.poll(&Page::default(), false, now, |_, _| panic!());
        assert_eq!(queue.len(), 0);
    }
    #[test]
    fn chromium_queue_isolates_local_checks_and_clears_revoked_work() {
        let mut q = Queue::default();
        let page = site();
        q.push(page.clone(), true, vec!["private".into()]).unwrap();
        q.push(page.clone(), false, vec!["local".into()]).unwrap();
        let state = q.agent_state(&page);
        assert_eq!(state["tasks"].as_array().unwrap().len(), 1);
        assert!(!state.to_string().contains("private"));
        q.poll(&page, false, Instant::now(), |text, agent| {
            assert!(!agent);
            Ok(text == "local")
        });
        assert_eq!(q.len(), 0);
        assert_eq!(q.agent_state(&page), json!({"tasks":[]}));
    }
}
