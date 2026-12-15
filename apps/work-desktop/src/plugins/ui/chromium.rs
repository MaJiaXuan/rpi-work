//! Native Chromium inspector. No plugin HTML, system WebView, external window or TCP debugger.
mod attachments;
mod batch;
mod engine;
mod route_ui;
mod tasks;
mod upload_ui;
mod workspace;
use crate::theme::Palette;
use engine::{Engine, Input as Event, Page, Tab};
use gpui::{
    Bounds, Context, Entity, FocusHandle, MouseButton, Pixels, Point, PromptButton, PromptLevel,
    RenderImage, Window, canvas, div, prelude::*, px,
};
use gpui_component::input::{Input, InputState};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
pub(super) use workspace::View;

type Reply = Result<Value, String>;
struct Rendered {
    route: Option<engine::route::Progress>,
    upload: Option<batch::Progress>,
    generation: u64,
    jobs: Vec<tasks::Job>,
    page: Page,
    tabs: Vec<Tab>,
    image: Arc<RenderImage>,
    size: (u32, u32),
    access: Option<bool>,
}
enum Update {
    Picture(Rendered),
    Progress(Vec<tasks::Job>, Option<engine::route::Progress>),
    Saved,
}
enum Message {
    Shutdown,
    Background,
    Frame((u32, u32)),
    Link(
        Page,
        (f32, f32),
        u64,
        oneshot::Sender<Result<String, String>>,
    ),
    Download(Page, (f32, f32), u64, String, std::path::PathBuf),
    Input(Event, u64),
    Agent(u64, String, Value, oneshot::Sender<Reply>),
}
struct Worker {
    tx: SyncSender<Message>,
    epoch: Arc<AtomicU64>,
    _updates: gpui::Task<()>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        // Do not wait for the next GPUI timer tick to drop its sender clone.
        self.epoch.store(u64::MAX, Ordering::Release);
        let _ = self.tx.try_send(Message::Shutdown);
    }
}
fn render(engine: &mut Engine, size: (u32, u32)) -> Result<Rendered, String> {
    let generation = engine.epoch.load(Ordering::Acquire);
    let f = engine.frame(size)?;
    let mut pixels = image::load_from_memory_with_format(&f.jpeg, image::ImageFormat::Jpeg)
        .map_err(|_| "无法解码 Chromium 画面。")?
        .into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2)
    }
    Ok(Rendered {
        route: f.route,
        generation,
        upload: f.upload,
        jobs: f.jobs,
        page: f.page,
        tabs: f.tabs,
        image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
        size: f.size,
        access: f.access,
    })
}
struct Pane {
    route_halt: Arc<AtomicBool>,
    route_input: Option<Entity<InputState>>,
    route_editor: bool,
    review: Option<upload_ui::Review>,
    batch_panel: bool,
    foreground: bool,
    in_grid: bool,
    task_input: Option<Entity<InputState>>,
    task_panel: bool,
    palette: Palette,
    focus: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    address: Option<Entity<InputState>>,
    profile: Option<Entity<InputState>>,
    worker: Option<Worker>,
    frame: Option<Rendered>,
    label: String,
    error: Option<String>,
    last: String,
    move_at: Instant,
    pressed: bool,
    revision: u64,
    plugin: String,
    digest: String,
    session: String,
}
impl Pane {
    pub(super) fn new(
        palette: Palette,
        revision: u64,
        plugin: String,
        digest: String,
        session: String,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            if let Some(frame) = this.frame.take() {
                cx.drop_image(frame.image, None);
            }
        })
        .detach();
        Self {
            route_halt: Arc::default(),
            route_input: None,
            route_editor: false,
            review: None,
            batch_panel: false,
            foreground: true,
            in_grid: false,
            task_input: None,
            task_panel: false,
            palette,
            focus: cx.focus_handle(),
            bounds: Rc::new(Cell::new(Bounds::default())),
            address: None,
            profile: None,
            worker: None,
            frame: None,
            label: String::new(),
            error: None,
            last: String::new(),
            move_at: Instant::now(),
            pressed: false,
            revision,
            plugin,
            digest,
            session,
        }
    }
    fn name(&self, index: usize) -> String {
        if self.worker.is_some() {
            self.label.clone()
        } else {
            format!("账号 {}", index + 1)
        }
    }
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.worker.is_some() {
            return;
        }
        let profile = self.profile.as_ref().unwrap().read(cx).value();
        let label = if profile.trim().is_empty() {
            "默认账号".to_owned()
        } else {
            profile.trim().to_owned()
        };
        let address = self
            .address
            .as_ref()
            .unwrap()
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if !address.is_empty()
            && let Err(e) = engine::url(&address)
        {
            self.error = Some(e);
            cx.notify();
            return;
        }
        let Some(root) = work_client::native_config_directory().filter(|p| p.is_absolute()) else {
            self.error = Some("无法定位本机配置目录。".into());
            cx.notify();
            return;
        };
        let (tx, rx) = mpsc::sync_channel(64);
        let (updates, mut events) = tokio::sync::mpsc::channel::<(bool, Result<Update, String>)>(4);
        let epoch = Arc::new(AtomicU64::new(0));
        let gate = epoch.clone();
        let profile = label.clone();
        let (revision, plugin, digest) = (self.revision, self.plugin.clone(), self.digest.clone());
        let launch = std::thread::Builder::new()
            .name("workrpi-chromium".into())
            .spawn(move || {
                let admit = || {
                    work_host::plugins::Store::admit_inspector_call(
                        revision,
                        &plugin,
                        &digest,
                        "desktop.chromium",
                    )
                };
                let mut engine = match admit().and_then(|_guard| {
                    Engine::launch(&root.join("chromium-profiles"), &profile, gate.clone())
                }) {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = updates.blocking_send((true, Err(e)));
                        return;
                    }
                };
                let mut checked = Instant::now();
                while let Ok(msg) = rx.recv() {
                    // A full queue can reject the wake-up message on close.
                    if gate.load(Ordering::Acquire) == u64::MAX {
                        break;
                    }
                    // A route may navigate without another request from the agent. Recheck
                    // the registry on every route tick, including hidden accounts.
                    if checked.elapsed() >= Duration::from_secs(1)
                        || (engine.route_active()
                            && matches!(msg, Message::Frame(_) | Message::Background))
                    {
                        if admit().is_err() {
                            let _ =
                                updates.blocking_send((true, Err("插件已更新或授权失效。".into())));
                            break;
                        }
                        checked = Instant::now();
                    }
                    let is_frame = matches!(msg, Message::Frame(_) | Message::Background);
                    let download = matches!(msg, Message::Download(..));
                    let result = match msg {
                        Message::Shutdown => break,
                        Message::Background => engine
                            .background()
                            .map(|jobs| Update::Progress(jobs, engine.route_progress())),
                        Message::Frame(size) => {
                            let before = gate.load(Ordering::Acquire);
                            render(&mut engine, size).map(|mut frame| {
                                if before != gate.load(Ordering::Acquire) {
                                    frame.access = None;
                                    frame.upload = None;
                                }
                                Update::Picture(frame)
                            })
                        }
                        Message::Input(event, n) => {
                            // User-owned watches are scoped to their document. Switching
                            // accounts only invalidates the AI lease and pending interactions.
                            if n != gate.load(Ordering::Acquire)
                                && !matches!(
                                    event,
                                    Event::Watch(..)
                                        | Event::Pause(_)
                                        | Event::Cancel(_)
                                        | Event::StopAll
                                )
                            {
                                continue;
                            }
                            match engine.input(event, n) {
                                Ok(()) => continue,
                                Err(e) => Err(e),
                            }
                        }
                        Message::Link(page, at, n, reply) => {
                            let _ = reply.send(engine.download(&page, at, None, n));
                            continue;
                        }
                        Message::Download(page, at, n, link, path) => engine
                            .download(&page, at, Some(&link), n)
                            .and_then(|encoded| {
                                use base64::Engine as _;
                                use std::io::Write;
                                let bytes = base64::engine::general_purpose::STANDARD
                                    .decode(encoded)
                                    .map_err(|_| "文件解码失败。")?;
                                let root = path.parent().ok_or("无效的保存位置。")?;
                                let mut tmp = tempfile::NamedTempFile::new_in(root)
                                    .map_err(|_| "无法创建临时文件。")?;
                                tmp.write_all(&bytes).map_err(|_| "文件写入失败。")?;
                                if gate.load(Ordering::Acquire) != n {
                                    return Err("下载目标已变更。".into());
                                }
                                tmp.persist_noclobber(path)
                                    .map_err(|_| "保存失败。请选择未使用的文件名。")?;
                                Ok(Update::Saved)
                            }),
                        Message::Agent(n, op, args, send) => {
                            if !send.is_closed() {
                                let result = admit().and_then(|_grant| engine.agent(n, &op, args));
                                let _ = send.send(result);
                            }
                            continue;
                        }
                    };
                    if (download || is_frame || result.is_err())
                        && updates.blocking_send((is_frame, result)).is_err()
                    {
                        break;
                    }
                }
                engine.shutdown();
            });
        if let Err(e) = launch {
            self.error = Some(e.to_string());
            cx.notify();
            return;
        }
        let next = tx.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut failures = 0;
            let mut pending = false;
            loop {
                let Ok((size, interval, hidden)) = this.read_with(cx, |view, _| {
                    let size = view.bounds.get().size;
                    let interval = if view.foreground {
                        110
                    } else if view.in_grid {
                        850
                    } else {
                        1200
                    };
                    (
                        (
                            (f32::from(size.width) as u32).clamp(320, 1920),
                            (f32::from(size.height) as u32).clamp(240, 1440),
                        ),
                        interval,
                        !view.foreground && !view.in_grid,
                    )
                }) else {
                    break;
                };
                if !pending {
                    match next.try_send(if hidden {
                        Message::Background
                    } else {
                        Message::Frame(size)
                    }) {
                        Ok(()) => pending = true,
                        Err(mpsc::TrySendError::Disconnected(_)) => break,
                        Err(mpsc::TrySendError::Full(_)) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(60))
                                .await;
                            continue;
                        }
                    }
                }
                let Some((is_frame, event)) = events.recv().await else {
                    break;
                };
                let failed = event.is_err();
                if is_frame {
                    pending = false;
                    failures = if failed { failures + 1 } else { 0 };
                }
                if this
                    .update_in(cx, |view, window, cx| {
                        match event {
                            Ok(Update::Progress(jobs, route)) => {
                                if let Some(frame) = view.frame.as_mut() {
                                    frame.route = route;
                                    frame.jobs = jobs;
                                    frame.access = None;
                                    frame.upload = None;
                                }
                            }
                            Ok(Update::Picture(mut frame)) => {
                                // A native takeover can race the delivery of an already captured frame.
                                if !view.foreground
                                    || view.worker.as_ref().is_none_or(|w| {
                                        w.epoch.load(Ordering::Acquire) != frame.generation
                                    })
                                {
                                    frame.access = None;
                                    frame.upload = None;
                                }
                                if view.frame.as_ref().is_none_or(|f| f.page != frame.page)
                                    && let Some(addr) = &view.address
                                {
                                    view.route_editor = false;
                                    view.route_input = None;
                                    view.review = None;
                                    view.batch_panel = false;
                                    addr.update(cx, |a, cx| {
                                        a.set_value(frame.page.address.clone(), window, cx)
                                    });
                                }
                                if frame.upload.is_some() {
                                    view.last = "清单已授权".into();
                                } else if view.frame.as_ref().is_some_and(|f| f.upload.is_some()) {
                                    view.last = "附件授权已结束".into();
                                }
                                if let Some(old) = view.frame.replace(frame) {
                                    let _ = window.drop_image(old.image);
                                }
                            }
                            Err(e) => {
                                if view.last == "正在核对文件框" {
                                    view.last = "未批准附件".into();
                                }
                                if view.last == "正在下载" {
                                    view.last = "下载失败".into()
                                }
                                view.error = Some(e);
                            }
                            Ok(Update::Saved) => view.last = "下载完成".into(),
                        }
                        cx.notify();
                    })
                    .is_err()
                    || failures >= 4
                {
                    break;
                }
                if !is_frame {
                    continue;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(if failed { 350 } else { interval }))
                    .await;
            }
            let _ = this.update(cx, |view, cx| view.exit(cx));
        });
        self.worker = Some(Worker {
            tx,
            epoch,
            _updates: task,
        });
        self.label = label;
        self.error = None;
        self.last = "手动浏览".into();
        if !address.is_empty() {
            self.send(Event::Navigate(address), cx)
        }
        cx.notify();
    }
    fn exit(&mut self, cx: &mut Context<Self>) {
        self.route_halt.store(true, Ordering::Release);
        self.route_editor = false;
        self.route_input = None;
        self.worker = None;
        self.review = None;
        self.batch_panel = false;
        self.task_panel = false;
        self.task_input = None;
        if let Some(old) = self.frame.take() {
            cx.drop_image(old.image, None)
        }
        self.pressed = false;
        self.last.clear();
        cx.notify();
    }
    fn send(&mut self, event: Event, cx: &mut Context<Self>) {
        let Some(worker) = &self.worker else { return };
        use engine::route::Control;
        if matches!(
            event,
            Event::Mouse("mousePressed", ..)
                | Event::Key(..)
                | Event::Text(_)
                | Event::Wheel(..)
                | Event::StopAll
                | Event::Navigate(_)
                | Event::Switch(_)
                | Event::History(_)
                | Event::Reload
                | Event::New
                | Event::Close
                | Event::RouteControl(_, Control::Stop | Control::Pause)
        ) {
            self.route_halt.store(true, Ordering::Release);
        }
        let manual = self
            .frame
            .as_ref()
            .is_some_and(|f| f.access.is_some() || f.upload.is_some())
            && matches!(
                event,
                Event::Mouse("mousePressed", ..)
                    | Event::Text(_)
                    | Event::Key(..)
                    | Event::Wheel(..)
            );
        if manual {
            self.last = "已接管".into();
        }
        if manual
            || matches!(
                event,
                Event::Grant(..)
                    | Event::StartRoute(..)
                    | Event::Batch(..)
                    | Event::StopAll
                    | Event::Revoke
                    | Event::Navigate(_)
                    | Event::Switch(_)
                    | Event::History(_)
                    | Event::Reload
                    | Event::New
                    | Event::Close
            )
        {
            self.route_editor = false;
            self.route_input = None;
            self.review = None;
            self.batch_panel = false;
            worker.epoch.fetch_add(1, Ordering::AcqRel);
            if let Some(f) = self.frame.as_mut() {
                f.access = None;
                f.upload = None;
            }
        }
        let n = worker.epoch.load(Ordering::Acquire);
        if worker.tx.try_send(Message::Input(event, n)).is_err() {
            self.error = Some("浏览器正忙，操作未派发。".into());
            cx.notify()
        }
    }
    pub(super) fn suspend(&mut self, cx: &mut Context<Self>) {
        if self
            .frame
            .as_ref()
            .is_some_and(|f| f.access.is_some() || f.upload.is_some())
        {
            self.revoke(cx)
        }
    }
    fn revoke(&mut self, cx: &mut Context<Self>) {
        self.send(Event::Revoke, cx);
        self.last = "已接管".into();
        cx.notify()
    }
    pub(super) fn ticket(&self) -> Option<impl Fn() -> bool + use<>> {
        let gate = self.worker.as_ref()?.epoch.clone();
        let epoch = gate.load(Ordering::Acquire);
        Some(move || gate.load(Ordering::Acquire) == epoch)
    }
    pub(super) fn agent(
        &mut self,
        op: &str,
        args: Value,
        cx: &mut Context<Self>,
    ) -> Result<oneshot::Receiver<Reply>, String> {
        let worker = self.worker.as_ref().ok_or("请先在右栏启动 Chromium。")?;
        let frame = self.frame.as_ref().ok_or("等待浏览器就绪。")?;
        let (tx, rx) = oneshot::channel();
        if (self.route_editor || self.active_route().is_some()) && op != "status" {
            return Err("正在执行本机跨页检查，不能同时调用网页工具。".into());
        }
        if self.batch_panel && op != "status" {
            return Err("正在核对清单，请等用户确认。".into());
        }
        if op == "status" {
            let access = match frame.access {
                None => "manual",
                Some(false) => "read",
                Some(true) => "interact",
            };
            let _ = tx.send(Ok(
                json!({"engine":"chromium","access":access,"upload":frame.upload.is_some()}),
            ));
            return Ok(rx);
        }
        if op == "upload_next" && frame.upload.is_none() {
            return Err("请先在右栏批准批量附件清单。".into());
        }
        if !matches!(op, "upload_status" | "upload_next") && frame.access.is_none() {
            return Err("请用户在 Chromium 面板核对网页并授权。".into());
        }
        let n = worker.epoch.load(Ordering::Acquire);
        worker
            .tx
            .try_send(Message::Agent(n, op.to_string(), args, tx))
            .map_err(|_| "浏览器正忙。")?;
        self.last = format!("最近请求 · {op}");
        cx.notify();
        Ok(rx)
    }
    fn authorize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(f), Some(worker)) = (&self.frame, &self.worker) else {
            return;
        };
        if f.access.is_some() || f.upload.is_some() {
            return self.revoke(cx);
        }
        if f.page.origin.is_empty() {
            self.error = Some("请先打开 HTTP(S) 网页。".into());
            cx.notify();
            return;
        }
        let page = f.page.clone();
        let epoch = worker.epoch.clone();
        let n = epoch.load(Ordering::Acquire);
        let detail = format!(
            "会话 {}\n账号容器 {}\n网站 {}\n请核对登录账号。可读取当前文档、可见同源内嵌页文字和同源 HTTP 错误摘要，空闲 15 分钟失效。操作权限允许点击和填写，网站可能立即处理。",
            self.session, self.label, page.origin
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            "允许当前会话使用 Chromium？",
            Some(&detail),
            &[
                PromptButton::ok("仅查看"),
                PromptButton::ok("允许操作"),
                PromptButton::cancel("取消"),
            ],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(i @ 0..=1) = answer.await {
                let _ = this.update(cx, |v, cx| {
                    if v.worker
                        .as_ref()
                        .is_some_and(|w| Arc::ptr_eq(&epoch, &w.epoch))
                        && epoch.load(Ordering::Acquire) == n
                    {
                        v.send(Event::Grant(page, i == 1), cx);
                        v.last = "已核对目标".into();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
    fn files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(f), Some(_)) = (&self.frame, &self.worker) else {
            return;
        };
        let page = f.page.clone();
        if page.origin.is_empty() {
            return;
        }
        self.revoke(cx);
        let w = self.worker.as_ref().unwrap();
        let epoch = w.epoch.clone();
        let n = epoch.load(Ordering::Acquire);
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择附件".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let selection = match cx
                .background_executor()
                .spawn(async move { attachments::Selection::open(paths) })
                .await
            {
                Ok(files) => files,
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        v.error = Some(e);
                        cx.notify()
                    });
                    return;
                }
            };
            let detail = format!(
                "目标网站 {}\n选择后网站可能立即上传。{}",
                page.origin,
                selection.summary()
            );
            let Ok(answer) = cx.update(|window, cx| {
                window.prompt(
                    PromptLevel::Warning,
                    "将这批文件交给网页？",
                    Some(&detail),
                    &[PromptButton::ok("附加文件"), PromptButton::cancel("取消")],
                    cx,
                )
            }) else {
                return;
            };
            if answer.await == Ok(0) {
                let _ = this.update(cx, |v, cx| {
                    if v.worker
                        .as_ref()
                        .is_some_and(|w| Arc::ptr_eq(&epoch, &w.epoch))
                        && epoch.load(Ordering::Acquire) == n
                    {
                        v.send(Event::Files(page, selection), cx);
                        v.last = "请核对网页附件".into();
                        cx.notify()
                    }
                });
            }
        })
        .detach();
    }
    fn save_link(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        let Some(page) = self.frame.as_ref().map(|f| f.page.clone()) else {
            return;
        };
        self.revoke(cx);
        let Some(worker) = &self.worker else { return };
        let gate = worker.epoch.clone();
        let n = gate.load(Ordering::Acquire);
        let (tx, rx) = oneshot::channel();
        if worker
            .tx
            .try_send(Message::Link(page.clone(), at, n, tx))
            .is_err()
        {
            self.error = Some("浏览器正忙，未开始下载。".into());
            return;
        }
        cx.spawn(async move |this, cx| {
            let link = match rx.await {
                Ok(Ok(link)) if gate.load(Ordering::Acquire) == n => link,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |v, cx| {
                        v.error = Some(e);
                        cx.notify()
                    });
                    return;
                }
                _ => return,
            };
            let directory = std::env::current_dir().unwrap_or_default();
            let Some(picker) = this
                .update(cx, |v, cx| {
                    v.last = "下载同源链接 · 最大 4 MiB".into();
                    cx.notify();
                    cx.prompt_for_new_path(&directory, Some("download.bin"))
                })
                .ok()
            else {
                return;
            };
            let path = picker.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(worker) = &v.worker
                    && Arc::ptr_eq(&worker.epoch, &gate)
                    && gate.load(Ordering::Acquire) == n
                {
                    v.last = match path {
                        Ok(Ok(Some(path))) => {
                            if worker
                                .tx
                                .try_send(Message::Download(page, at, n, link, path))
                                .is_ok()
                            {
                                "正在下载"
                            } else {
                                "浏览器正忙，未开始下载"
                            }
                        }
                        _ => "已取消下载",
                    }
                    .into();
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn task_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let p = self.palette;
        let input = self
            .task_input
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder("等待文字，用 | 分隔步骤"))
            })
            .clone();
        let mut list = div()
            .id("tasks-list")
            .max_h(px(205.))
            .overflow_y_scroll()
            .flex_none()
            .p_2()
            .bg(p.subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(Input::new(&input)))
                    .child(self.button("watch", "加入").text_color(p.keyword).on_click(
                        cx.listener(|v, _, window, cx| {
                            let Some(page) = v.frame.as_ref().map(|f| f.page.clone()) else {
                                return;
                            };
                            let field = v.task_input.as_ref().unwrap().clone();
                            let steps = field
                                .read(cx)
                                .value()
                                .split('|')
                                .map(|s| s.trim().to_owned())
                                .collect();
                            v.send(Event::Watch(page, steps), cx);
                            field.update(cx, |input, cx| input.set_value("", window, cx));
                        }),
                    )),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child("本机只读检查 · 切换账号后继续 · 每项任务限时 5 分钟"),
            );
        if let Some(frame) = &self.frame {
            for (i, job) in frame.jobs.iter().enumerate() {
                let id = job.id;
                let mut row = div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().child(job.summary()));
                if i == 0 && job.active() {
                    row = row.child(
                        self.button("pause", if job.paused() { "恢复" } else { "暂停" })
                            .on_click(cx.listener(move |v, _, _, cx| v.send(Event::Pause(id), cx))),
                    );
                }
                if job.active() {
                    row =
                        row.child(self.button(("cancel", i), "取消").on_click(
                            cx.listener(move |v, _, _, cx| v.send(Event::Cancel(id), cx)),
                        ));
                }
                list = list.child(row);
                if let Some(step) = job.current() {
                    list = list.child(div().text_color(p.muted).truncate().child(step.to_owned()));
                }
            }
        }
        list = list.child(
            self.button("route-start", "跨页检查…")
                .debug_selector(|| "chromium-route-start".into())
                .text_color(p.keyword)
                .on_click(cx.listener(|v, _, _, cx| {
                    if let Some(f) = &v.frame
                        && !f.page.origin.is_empty()
                        && !f.jobs.iter().any(tasks::Job::active)
                    {
                        v.revoke(cx);
                        v.route_editor = true;
                    } else {
                        v.error = Some("请先打开网页并结束当前任务。".into());
                    }
                    cx.notify();
                })),
        );
        list.child(
            self.button("stop-all", "停止此账号全部任务并接管")
                .text_color(p.danger)
                .on_click(cx.listener(|v, _, _, cx| {
                    v.send(Event::StopAll, cx);
                    v.last = "已接管".into();
                    cx.notify()
                })),
        )
    }
    fn xy(&self, p: Point<Pixels>) -> Option<(f32, f32)> {
        let b = self.bounds.get();
        let f = self.frame.as_ref()?;
        if !b.contains(&p) {
            return None;
        }
        Some((
            f32::from(p.x - b.origin.x) * f.size.0 as f32 / f32::from(b.size.width),
            f32::from(p.y - b.origin.y) * f.size.1 as f32 / f32::from(b.size.height),
        ))
    }
    fn button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<gpui::SharedString>,
    ) -> gpui::Stateful<gpui::Div> {
        let p = self.palette;
        div()
            .id(id)
            .flex_none()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(p.text)
            .hover(move |s| s.bg(p.hover))
            .child(label.into())
    }
}
impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let profile = self
            .profile
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("默认账号")))
            .clone();
        let address = self
            .address
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("输入网址")))
            .clone();
        let bar = || {
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .py_1()
                .flex_none()
                .min_w_0()
        };
        let mut body = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(13.));
        if let Some(msg) = self.error.clone() {
            body = body.child(
                bar()
                    .bg(p.warning_bg)
                    .child(div().flex_1().min_w_0().text_color(p.warning).child(msg))
                    .child(
                        self.button("dismiss", "×")
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.error = None;
                                cx.notify()
                            })),
                    ),
            );
        }
        if self.worker.is_none() {
            let shortcuts = [
                ("小红书", "https://creator.xiaohongshu.com/"),
                ("公众号", "https://mp.weixin.qq.com/"),
                ("抖音", "https://creator.douyin.com/"),
            ];
            let sites = shortcuts.into_iter().map(|(name, url)| {
                self.button(name, name).bg(p.subtle).on_click(cx.listener(
                    move |v, _, window, cx| {
                        v.address
                            .as_ref()
                            .unwrap()
                            .update(cx, |a, cx| a.set_value(url, window, cx));
                    },
                ))
            });
            let launch = self
                .button("launch", "打开 Chromium")
                .debug_selector(|| "chromium-launch".to_string())
                .bg(p.keyword)
                .text_color(p.bg)
                .text_center()
                .py_2()
                .on_click(cx.listener(|v, _, window, cx| v.start(window, cx)));
            let note = div().text_size(px(12.)).text_color(p.muted)
                .child("同名账号保留登录状态，其他账号使用独立资料。网页由本机 Chromium 或 Chrome 渲染。右键点击同源链接可另存文件。");
            body = body.child(
                div()
                    .id("chromium-start")
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .child(div().text_size(px(20.)).child("Chromium"))
                    .child(
                        div()
                            .text_color(p.muted)
                            .child("独立账号 · 本机运行 · 默认手动操作"),
                    )
                    .child("账号名称")
                    .child(Input::new(&profile))
                    .child("起始网址")
                    .child(Input::new(&address))
                    .child(bar().flex_wrap().children(sites))
                    .child(launch)
                    .child(note),
            );
            return body;
        }
        if self.route_editor {
            return body.child(self.edit_route(window, cx));
        }
        if self.batch_panel {
            return body.child(self.upload_panel(cx));
        }
        let upload = self.frame.as_ref().and_then(|f| f.upload);
        let running = self.active_route().is_some();
        let active_count = usize::from(running)
            + self
                .frame
                .as_ref()
                .map_or(0, |f| f.jobs.iter().filter(|job| job.active()).count());
        let access = self.frame.as_ref().and_then(|f| f.access);
        let site = self
            .frame
            .as_ref()
            .map(|f| f.page.origin.clone())
            .unwrap_or_default();
        body = body.child(
            bar()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("Chromium · {}", self.label)),
                )
                .child(
                    self.button(
                        "grant",
                        match access {
                            None if running => "接管",
                            None if upload.is_some() => "撤销附件",
                            None => "授权 AI",
                            Some(true) => "操作中 · 接管",
                            Some(false) => "只读 · 接管",
                        },
                    )
                    .bg(p.subtle)
                    .text_color(if access.is_some() || upload.is_some() || running {
                        p.danger
                    } else {
                        p.keyword
                    })
                    .on_click(cx.listener(|v, _, w, cx| {
                        if v.active_route().is_some() {
                            v.send(Event::StopAll, cx);
                            v.last = "已接管".into();
                            cx.notify();
                        } else {
                            v.authorize(w, cx);
                        }
                    })),
                )
                .child(
                    self.button("tasks", format!("任务 {active_count}"))
                        .debug_selector(|| "chromium-task-list".into())
                        .bg(if self.task_panel { p.subtle } else { p.bg })
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.task_panel = !v.task_panel;
                            cx.notify()
                        })),
                )
                .child(
                    self.button("exit", "关闭")
                        .on_click(cx.listener(|v, _, _, cx| v.exit(cx))),
                ),
        );
        if let Some(progress) = upload {
            let title = if progress.uncertain {
                "结果未知，请核对网站".to_owned()
            } else {
                format!(
                    "已附加 {}/{} · 请核对网站处理结果",
                    progress.attached, progress.total
                )
            };
            body = body.child(bar().bg(p.subtle).child(title));
        }
        if let Some(route) = self.frame.as_ref().and_then(|f| f.route.as_ref())
            && (route.active || self.task_panel)
        {
            body = body.child(self.route_bar(route, cx));
        }
        if self.task_panel {
            if let Some(progress) = self.frame.as_ref().and_then(|f| f.route.as_ref()) {
                body = body.child(self.route_details(progress));
            }
            if !running {
                body = body.child(self.task_list(window, cx));
            }
        }
        if let Some(f) = self.frame.as_ref() {
            body = body.child(
                bar()
                    .child(
                        div()
                            .id("tabs")
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_x_scroll()
                            .children(f.tabs.iter().enumerate().map(|(i, t)| {
                                let id = t.id.clone();
                                self.button(
                                    ("tab", i),
                                    if t.title.is_empty() {
                                        "新标签".to_owned()
                                    } else {
                                        t.title.clone()
                                    },
                                )
                                .max_w(px(150.))
                                .truncate()
                                .when(id == f.page.id, |v| v.bg(p.subtle).text_color(p.keyword))
                                .on_click(cx.listener(
                                    move |v, _, _, cx| v.send(Event::Switch(id.clone()), cx),
                                ))
                            })),
                    )
                    .child(
                        self.button("new", "＋")
                            .on_click(cx.listener(|v, _, _, cx| v.send(Event::New, cx))),
                    )
                    .child(
                        self.button("close", "×")
                            .on_click(cx.listener(|v, _, _, cx| v.send(Event::Close, cx))),
                    ),
            );
        }
        body = body.child(
            bar()
                .child(
                    self.button("back", "←")
                        .on_click(cx.listener(|v, _, _, cx| v.send(Event::History(-1), cx))),
                )
                .child(
                    self.button("forward", "→")
                        .on_click(cx.listener(|v, _, _, cx| v.send(Event::History(1), cx))),
                )
                .child(
                    self.button("reload", "↻")
                        .on_click(cx.listener(|v, _, _, cx| v.send(Event::Reload, cx))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&address))
                        .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, _, cx| {
                            if e.keystroke.key == "enter" {
                                let raw = v.address.as_ref().unwrap().read(cx).value().to_string();
                                v.send(Event::Navigate(raw), cx);
                                cx.stop_propagation()
                            }
                        })),
                )
                .child(
                    self.button("go", "前往")
                        .on_click(cx.listener(|v, _, _, cx| {
                            let raw = v.address.as_ref().unwrap().read(cx).value().to_string();
                            v.send(Event::Navigate(raw), cx)
                        })),
                ),
        );
        let bounds = self.bounds.clone();
        let image = self.frame.as_ref().map(|f| f.image.clone());
        body.child(
            div()
                .id("chromium-viewport")
                .track_focus(&self.focus)
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, window, _| {
                            bounds.set(b);
                            if let Some(image) = image {
                                let _ = window.paint_image(b, Default::default(), image, 0, false);
                            }
                        },
                    )
                    .size_full(),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|v, e: &gpui::MouseDownEvent, w, cx| {
                        if let Some(at) = v.xy(e.position) {
                            v.save_link(at, cx);
                        }
                        w.prevent_default();
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, e: &gpui::MouseDownEvent, window, cx| {
                        v.focus.focus(window);
                        if let Some((x, y)) = v.xy(e.position) {
                            v.pressed = true;
                            v.send(Event::Mouse("mousePressed", x, y), cx)
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|v, e: &gpui::MouseUpEvent, _, cx| {
                        if v.pressed
                            && let Some((x, y)) = v.xy(e.position)
                        {
                            v.send(Event::Mouse("mouseReleased", x, y), cx)
                        }
                        v.pressed = false;
                    }),
                )
                .on_mouse_move(cx.listener(|v, e: &gpui::MouseMoveEvent, _, cx| {
                    if v.move_at.elapsed() > Duration::from_millis(35)
                        && let Some((x, y)) = v.xy(e.position)
                    {
                        v.move_at = Instant::now();
                        v.send(Event::Mouse("mouseMoved", x, y), cx)
                    }
                }))
                .on_scroll_wheel(cx.listener(|v, e: &gpui::ScrollWheelEvent, w, cx| {
                    let d = e.delta.pixel_delta(w.line_height());
                    if let Some((x, y)) = v.xy(e.position) {
                        v.send(Event::Wheel(x, y, -f32::from(d.x), -f32::from(d.y)), cx)
                    }
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, w, cx| {
                    let key = &e.keystroke;
                    let event = if key.modifiers.platform && key.key == "v" {
                        cx.read_from_clipboard()
                            .and_then(|item| item.text())
                            .filter(|s| s.len() <= 65536)
                            .map(Event::Text)
                    } else if key.modifiers.platform || key.modifiers.control {
                        None
                    } else {
                        match key.key.as_str() {
                            "enter" => Some(Event::Key("Enter".into(), 13)),
                            "backspace" => Some(Event::Key("Backspace".into(), 8)),
                            "escape" => Some(Event::Key("Escape".into(), 27)),
                            "tab" => Some(Event::Key("Tab".into(), 9)),
                            "left" => Some(Event::Key("ArrowLeft".into(), 37)),
                            "right" => Some(Event::Key("ArrowRight".into(), 39)),
                            "up" => Some(Event::Key("ArrowUp".into(), 38)),
                            "down" => Some(Event::Key("ArrowDown".into(), 40)),
                            "space" => Some(Event::Text(" ".into())),
                            _ => key.key_char.clone().map(Event::Text),
                        }
                    };
                    if let Some(event) = event {
                        v.send(event, cx);
                        w.prevent_default();
                        cx.stop_propagation()
                    }
                })),
        )
        .child(
            bar()
                .border_t_1()
                .border_color(p.line)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.muted)
                        .text_size(px(11.))
                        .child(if self.frame.is_none() {
                            "正在启动 Chromium…".to_owned()
                        } else {
                            format!("{} · {}", site, self.last)
                        }),
                )
                .when(!running, |bar| {
                    bar.child(
                        self.button("batch", "批量")
                            .debug_selector(|| "chromium-batch".into())
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.revoke(cx);
                                v.batch_panel = true;
                                cx.notify()
                            })),
                    )
                    .child(
                        self.button("files", "选择附件")
                            .on_click(cx.listener(|v, _, window, cx| v.files(window, cx))),
                    )
                }),
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn chromium_native_inspector_fits_narrow_panel(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| gpui_component::init(cx));
    for dark in [false, true] {
        let (_, cx) = cx.add_window_view(|window, cx| {
            let palette = Palette::from_theme(&crate::theme::presets()[0], dark, false);
            let view = cx.new(|cx| {
                View::new(
                    palette,
                    1,
                    "rpi-browser".into(),
                    "a".repeat(64),
                    "local".into(),
                    cx,
                )
            });
            gpui_component::Root::new(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(320.), px(600.)));
        cx.run_until_parked();
        let launch = cx
            .debug_bounds("chromium-launch")
            .expect("native launch button");
        assert!(launch.size.width > px(100.) && launch.origin.x >= px(0.));
        assert!(launch.origin.x + launch.size.width <= px(320.));
        assert!(launch.origin.y + launch.size.height <= px(600.));
    }
}
