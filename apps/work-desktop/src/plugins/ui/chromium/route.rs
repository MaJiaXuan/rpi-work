//! A native, user-confirmed sequence. Only explicit same-origin destinations
//! may advance it. Never follow links or obtain instructions from a document.
use super::{Engine, Page, Result, STALE, string, url};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(300);
const LIMIT: usize = 8;
struct Step {
    address: String,
    text: String,
}
pub(crate) struct Plan {
    source: Page,
    steps: Vec<Step>,
}
impl Plan {
    pub(crate) fn parse(source: &Page, raw: &str) -> Result<Self> {
        if source.origin.is_empty() {
            return Err("请先打开 HTTP(S) 网页。".into());
        }
        let mut steps = Vec::new();
        for (i, line) in raw.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let invalid = || format!("第 {} 行请填写同源路径或完整网址、竖线和等待文字。", i + 1);
            let (address, text) = line.split_once('|').ok_or_else(invalid)?;
            let (address, text) = (address.trim(), text.trim());
            if text.is_empty()
                || text.len() > 256
                || text.chars().any(char::is_control)
                || address.len() > 1024
                || address.contains(['#', '\\'])
                || address.chars().any(char::is_whitespace)
            {
                return Err(invalid());
            }
            let full = if address.starts_with('/') && !address.starts_with("//") {
                format!("{}{address}", source.origin)
            } else if address.starts_with("https://") || address.starts_with("http://") {
                address.to_owned()
            } else {
                return Err(invalid());
            };
            let address = url(&full).map_err(|_| invalid())?;
            if !address.starts_with(&format!("{}/", source.origin)) {
                return Err(invalid());
            }
            if steps.len() >= LIMIT {
                return Err("一次最多检查 8 个页面。".into());
            }
            steps.push(Step {
                address,
                text: text.to_owned(),
            });
        }
        if steps.is_empty() {
            return Err("请至少添加一行页面检查。".into());
        }
        Ok(Self {
            source: source.clone(),
            steps,
        })
    }
    pub(crate) fn review(&self) -> String {
        self.steps
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}. {}\n   等待「{}」", i + 1, s.address, s.text))
            .collect::<Vec<_>>()
            .join("\n")
    }
}
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Progress {
    pub id: Uuid,
    pub completed: usize,
    pub total: usize,
    pub state: &'static str,
    pub paused: bool,
    pub active: bool,
    // Display only ordinal progress and elapsed time. Do not retain URLs or page text.
    pub durations: Vec<Duration>,
}
impl Progress {
    pub fn summary(&self) -> String {
        format!("跨页 · {} {}/{}", self.state, self.completed, self.total)
    }
}
struct Navigation {
    loader: String,
    address: String,
}
pub(super) struct Run {
    plan: Plan,
    progress: Progress,
    bound: Page,
    loading: Option<Navigation>,
    navigate: bool,
    next: Instant,
    deadline: Instant,
    step_started: Instant,
    paused_at: Option<Instant>,
    object: Option<String>,
    halted: Arc<AtomicBool>,
}
impl Run {
    pub(super) fn active(&self) -> bool {
        self.progress.active
    }
    pub(super) fn progress(&self) -> Progress {
        self.progress.clone()
    }
    fn finish(&mut self, state: &'static str) {
        self.progress.state = state;
        self.progress.active = false;
        self.progress.paused = false;
        self.plan.steps.clear();
        self.bound = Page::default();
        self.plan.source = Page::default();
        self.loading = None;
    }
    fn pause(&mut self, reason: &'static str, now: Instant) {
        if !self.active() || self.progress.paused {
            return;
        }
        self.paused_at = Some(now);
        self.progress.state = reason;
        self.progress.paused = true;
    }
    fn accepts(&mut self, page: &Page) -> bool {
        if page.id != self.bound.id || page.origin != self.bound.origin {
            self.finish("网页已变更");
            return false;
        }
        if let Some(expected) = &self.loading {
            if page == &self.bound {
                return false;
            }
            if page.loader != expected.loader
                || page.location_digest != super::location_digest(&expected.address, "")
            {
                self.finish("跳转与计划不符");
                return false;
            }
            self.bound = page.clone();
            self.loading = None;
        } else if self.bound != *page {
            self.finish("网页已变更");
            return false;
        }
        true
    }
    fn tick(&mut self, engine: &mut Engine, page: &Page, now: Instant) -> Result<()> {
        if self.halted.load(Ordering::Acquire) {
            self.pause("已暂停", now);
        }
        if self.progress.paused {
            return Ok(());
        }
        if now >= self.deadline {
            self.finish("超时");
            return Ok(());
        }
        if !self.accepts(page) || self.next > now {
            return Ok(());
        }
        self.next = now + Duration::from_millis(650);
        if self.object.is_none() {
            // A committed navigation may still be parsing the document.
            let Ok(id) = engine.object(page) else {
                return Ok(());
            };
            self.object = Some(id);
        }
        let step = &self.plan.steps[self.progress.completed];
        let status = engine.invoke(
            self.object.as_ref().ok_or(STALE)?.clone(),
            "route",
            json!({"text":step.text}),
        )?;
        if engine.page()? != *page {
            return Err(STALE.into());
        }
        match status["status"].as_str() {
            Some("manual") => {
                self.pause("请人工处理", now);
                return Ok(());
            }
            Some("loading") => return Ok(()),
            Some("checked") => (),
            _ => return Err(STALE.into()),
        }
        if self.halted.load(Ordering::Acquire) || engine.epoch.load(Ordering::Acquire) == u64::MAX {
            self.pause("已暂停", now);
            return Ok(());
        }
        if self.navigate {
            let reply = engine.command(
                "Page.navigate",
                json!({"url":step.address,"frameId":page.id}),
            )?;
            if reply["errorText"].is_string()
                || reply["isDownload"] == true
                || reply["frameId"] != page.id
            {
                return Err(STALE.into());
            }
            self.loading = Some(Navigation {
                loader: string(&reply, "loaderId")?,
                address: step.address.clone(),
            });
            self.object = None;
            self.navigate = false;
            self.progress.state = "等待文字";
        } else if status["matched"] == true {
            self.progress
                .durations
                .push(now.saturating_duration_since(self.step_started));
            self.step_started = now;
            self.progress.completed += 1;
            if self.progress.completed == self.progress.total {
                self.finish("完成");
            } else {
                self.navigate = true;
                self.progress.state = "准备下一页";
            }
        }
        Ok(())
    }
}
impl Engine {
    pub(super) fn begin_route(&mut self, plan: Plan, halted: Arc<AtomicBool>) -> Result<()> {
        if self.route_active() || self.queue.len() != 0 {
            return Err("请先完成或取消当前任务。".into());
        }
        if self.page()? != plan.source || halted.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        self.grant = None;
        self.retire_batch();
        self.queue.stop(true);
        let now = Instant::now();
        self.route = Some(Run {
            progress: Progress {
                id: Uuid::new_v4(),
                completed: 0,
                durations: Vec::new(),
                total: plan.steps.len(),
                state: "准备打开",
                paused: false,
                active: true,
            },
            bound: plan.source.clone(),
            plan,
            loading: None,
            navigate: true,
            next: now,
            deadline: now + TIMEOUT,
            step_started: now,
            paused_at: None,
            object: None,
            halted,
        });
        Ok(())
    }
    pub fn route_active(&self) -> bool {
        self.route.as_ref().is_some_and(Run::active)
    }
    pub(super) fn tick_route(&mut self, page: &Page) {
        let Some(mut run) = self.route.take() else {
            return;
        };
        if run.active() && run.tick(self, page, Instant::now()).is_err() {
            run.finish("页面检查中断");
        }
        if !run.active()
            && let Some(id) = run.object.take()
        {
            let _ = self.command("Runtime.releaseObject", json!({"objectId":id}));
        }
        self.route = Some(run);
    }
    pub(super) fn route_control(&mut self, id: Option<Uuid>, action: Control) {
        let Some(run) = self
            .route
            .as_mut()
            .filter(|r| r.active() && id.is_none_or(|v| v == r.progress.id))
        else {
            return;
        };
        let now = Instant::now();
        match action {
            Control::Stop => run.finish("已取消"),
            Control::Pause => run.pause("已暂停", now),
            Control::Resume => {
                if let Some(start) = run.paused_at.take() {
                    let paused = now.saturating_duration_since(start);
                    run.deadline += paused;
                    run.step_started += paused;
                    run.next = now;
                    run.progress.paused = false;
                    run.progress.state = "恢复检查";
                    run.halted.store(false, Ordering::Release);
                }
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Control {
    Pause,
    Resume,
    Stop,
}

#[test]
fn chromium_routes_require_explicit_same_origin_and_bounded_checks() {
    let source = Page {
        origin: "https://example.org".into(),
        ..Default::default()
    };
    for bad in [
        "",
        "//example.org/a | ok",
        "https://example.org.evil/a | ok",
        "http://example.org/ | ok",
        "https://user@example.org/ | ok",
        "https://example.org:8080/ | ok",
        "javascript:void(0) | ok",
        "/a#section | ok",
        "/a | ",
        "/a\\b | ok",
    ] {
        assert!(Plan::parse(&source, bad).is_err(), "{bad}");
    }
    assert!(Plan::parse(&source, &"/a | ok\n".repeat(9)).is_err());
    let plan = Plan::parse(&source, "/a | One\nhttps://example.org/b?q=2 | Two").unwrap();
    assert_eq!(plan.steps.len(), 2);
    assert!(plan.review().contains("https://example.org/a"));
}

#[test]
#[ignore = "requires installed Chromium or Google Chrome"]
fn chromium_route_live_navigation_and_takeover() {
    use super::Input;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    let site = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", site.local_addr().unwrap());
    let unexpected = Arc::new(AtomicBool::new(false));
    let seen = unexpected.clone();
    thread::spawn(move || {
        for mut stream in site.incoming().flatten() {
            let seen = seen.clone();
            thread::spawn(move || {
                let mut buf = [0; 1024];
                let _ = stream.read(&mut buf);
                let content = if buf.starts_with(b"GET /blocked ") {
                    "<title>Sign in</title><body>found<input autocomplete=one-time-code>"
                } else if buf.starts_with(b"GET /redirect ") {
                    let _ = stream.write_all(
                        b"HTTP/1.1 302 Found\r\nLocation: /different\r\nConnection: close\r\n\r\n",
                    );
                    return;
                } else if buf.starts_with(b"GET /never ") {
                    seen.store(true, Ordering::Release);
                    "unexpected"
                } else if buf.starts_with(b"GET /two?q=2 ") {
                    "<body>second"
                } else {
                    "<body>first"
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<!doctype html>{content}"
                );
            });
        }
    });
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("profiles");
    let mut engine = Engine::launch(&root, "route", Arc::default()).unwrap();
    let until = |engine: &mut Engine, check: &dyn Fn(&Progress) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            engine.background().unwrap();
            let progress = engine.route_progress().unwrap();
            if check(&progress) {
                return progress;
            }
            assert!(Instant::now() < deadline, "{progress:?}");
            thread::sleep(Duration::from_millis(70));
        }
    };
    let start = |engine: &mut Engine, lines: &str| {
        engine
            .input(Input::Navigate(format!("{origin}/")), 0)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let page = loop {
            if let Ok(p) = engine.page()
                && p.address == format!("{origin}/")
                && engine.object(&p).is_ok()
            {
                break p;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(40));
        };
        let plan = Plan::parse(&page, lines).unwrap();
        engine.input(Input::Grant(page, false), 0).unwrap();
        engine
            .input(Input::StartRoute(plan, Arc::default()), 0)
            .unwrap();
        assert!(engine.agent(0, "snapshot", json!({})).is_err());
    };
    start(&mut engine, "/one | first\n/two?q=2 | second");
    let first = until(&mut engine, &|p| p.completed == 1 || !p.active);
    assert!(first.active, "{first:?}");
    engine
        .input(Input::RouteControl(first.id, Control::Pause), 0)
        .unwrap();
    engine.background().unwrap();
    assert!(engine.route_progress().unwrap().paused);
    engine
        .input(Input::RouteControl(first.id, Control::Resume), 0)
        .unwrap();
    let finished = until(&mut engine, &|p| !p.active);
    assert_eq!(finished.completed, 2, "{finished:?}");
    assert_eq!(finished.durations.len(), 2);
    assert!(engine.route.as_ref().unwrap().plan.steps.is_empty());
    start(&mut engine, "/redirect | first\n/never | unexpected");
    let redirect = until(&mut engine, &|p| !p.active);
    assert_eq!(redirect.state, "跳转与计划不符");
    start(&mut engine, "/blocked | found\n/never | unexpected");
    let blocked = until(&mut engine, &|p| p.paused || !p.active);
    assert_eq!(blocked.state, "请人工处理");
    engine.input(Input::StopAll, 0).unwrap();
    assert!(!engine.route_active());
    start(&mut engine, "/never | unexpected");
    engine
        .input(Input::Mouse("mousePressed", 1., 1.), 0)
        .unwrap();
    assert!(engine.route_progress().unwrap().paused);
    engine.input(Input::StopAll, 0).unwrap();
    start(&mut engine, "/never | unexpected");
    engine.route.as_mut().unwrap().deadline = Instant::now();
    engine.background().unwrap();
    assert_eq!(engine.route_progress().unwrap().state, "超时");
    assert!(!unexpected.load(Ordering::Acquire));
    engine.shutdown();
}
