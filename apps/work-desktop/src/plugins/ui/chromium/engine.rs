//! One child per profile. CDP is on the child's inherited descriptors, never a listening port.
#[path = "route.rs"]
pub(super) mod route;
use super::{
    batch::{self, Batch},
    tasks::Queue,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use command_fds::{CommandFdExt, FdMapping};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
type Result<T> = std::result::Result<T, String>;
const IO: &str = "Chromium 连接已断开，请重新打开账号。";
const STALE: &str = "网页已改变，请重新核对目标。";
const LIMIT: usize = 8 * 1024 * 1024;
const PAGE: &str = include_str!("page.js");
fn string(v: &Value, k: &str) -> Result<String> {
    v[k].as_str().map(str::to_owned).ok_or_else(|| STALE.into())
}
pub(super) fn url(raw: &str) -> Result<String> {
    let raw = raw.trim();
    let input = if !raw.contains(':') {
        format!("https://{raw}")
    } else {
        raw.to_owned()
    };
    reqwest::Url::parse(&input)
        .ok()
        .filter(|u| {
            raw.len() <= 4096
                && matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
                && !raw.chars().any(char::is_control)
        })
        .map(|u| u.to_string())
        .ok_or_else(|| "请填写 HTTP(S) 网址，不能包含账号密码。".into())
}
fn location_digest(raw: &str, fragment: &str) -> [u8; 32] {
    let mut location = Sha256::new();
    location.update(raw.as_bytes());
    location.update([0]);
    location.update(fragment.as_bytes());
    location.finalize().into()
}
fn directory(p: &Path) -> Result<()> {
    if let Err(e) = DirBuilder::new().mode(0o700).create(p)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.to_string());
    }
    let m = p.symlink_metadata().map_err(|e| e.to_string())?;
    if !m.is_dir() || m.mode() & 0o077 != 0 {
        return Err("浏览器数据目录不是私有目录。".into());
    }
    Ok(())
}
struct Pipe {
    input: UnixStream,
    out: BufReader<UnixStream>,
    child: Child,
    seq: u64,
    _lock: File,
}
impl Pipe {
    fn launch(root: &Path, label: &str) -> Result<Self> {
        if label.is_empty()
            || label.len() > 120
            || label.trim() != label
            || !label
                .chars()
                .all(|c| c.is_alphanumeric() || " _-.".contains(c))
        {
            return Err("请使用简短的账号名称。".into());
        }
        let folder = root.join(format!("{:x}", Sha256::digest(label.as_bytes())));
        let data = folder.join("profile");
        for p in [root, &folder, &data] {
            directory(p)?
        }
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(folder.join("lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|_| "该账号正由另一个会话使用。")?;
        if data.join("SingletonLock").symlink_metadata().is_ok() {
            return Err("此账号的 Chromium 尚未关闭。".into());
        }
        let exe = [
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/bin/google-chrome",
        ]
        .into_iter()
        .find(|s| Path::new(s).is_file())
        .ok_or("未检测到 Chromium 或 Google Chrome。")?;
        let (input, read) = UnixStream::pair().map_err(|_| IO)?;
        let (write, out) = UnixStream::pair().map_err(|_| IO)?;
        input
            .set_write_timeout(Some(Duration::from_secs(4)))
            .map_err(|_| IO)?;
        out.set_read_timeout(Some(Duration::from_secs(25)))
            .map_err(|_| IO)?;
        let mut cmd = Command::new(exe);
        cmd.env_clear().env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
        for name in [
            "HOME",
            "TMPDIR",
            "LANG",
            "USER",
            "LOGNAME",
            "XDG_RUNTIME_DIR",
            "__CF_USER_TEXT_ENCODING",
        ] {
            if let Some(v) = std::env::var_os(name) {
                cmd.env(name, v);
            }
        }
        cmd.arg(format!("--user-data-dir={}", data.display()))
            .args([
                "--remote-debugging-pipe",
                "--headless=new",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--disable-background-networking",
                "--disable-extensions",
                "about:blank",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.fd_mappings(vec![
            FdMapping {
                parent_fd: read.into(),
                child_fd: 3,
            },
            FdMapping {
                parent_fd: write.into(),
                child_fd: 4,
            },
        ])
        .map_err(|e| e.to_string())?;
        let child = cmd.spawn().map_err(|e| e.to_string())?;
        Ok(Self {
            input,
            out: BufReader::new(out),
            child,
            seq: 0,
            _lock: lock,
        })
    }
    fn call(&mut self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        let mut req = json!({"id":self.seq,"method":method,"params":params});
        if let Some(s) = session {
            req["sessionId"] = json!(s)
        }
        let mut bytes = serde_json::to_vec(&req).map_err(|_| IO)?;
        if bytes.len() > LIMIT {
            return Err("请求过大".into());
        }
        bytes.push(0);
        self.input.write_all(&bytes).map_err(|_| IO)?;
        let deadline = Instant::now() + Duration::from_secs(if self.seq == 1 { 25 } else { 8 });
        loop {
            bytes.clear();
            loop {
                if Instant::now() >= deadline {
                    return Err(IO.into());
                }
                let buf = self.out.fill_buf().map_err(|_| IO)?;
                if buf.is_empty() {
                    return Err(IO.into());
                }
                let end = buf.iter().position(|x| *x == 0);
                let n = end.unwrap_or(buf.len());
                if bytes.len() + n > LIMIT {
                    return Err(IO.into());
                }
                bytes.extend_from_slice(&buf[..n]);
                self.out.consume(n + usize::from(end.is_some()));
                if end.is_some() {
                    break;
                }
            }
            let mut msg: Value = serde_json::from_slice(&bytes).map_err(|_| IO)?;
            if msg["id"] != self.seq || msg["sessionId"].as_str() != session {
                continue;
            }
            if msg.get("error").is_some() {
                return Err(format!("Chromium 未完成 {method}，请核对网页。"));
            }
            return msg
                .get_mut("result")
                .map(Value::take)
                .ok_or_else(|| IO.into());
        }
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.input.shutdown(Shutdown::Both);
        let _ = self.out.get_ref().shutdown(Shutdown::Both);
        for _ in 0..40 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50))
        }
        // Only reap the private headless child created above.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct Page {
    pub id: String,
    pub loader: String,
    pub origin: String,
    pub address: String,
    pub location_digest: [u8; 32],
}
#[derive(Clone, Debug)]
pub(super) struct Tab {
    pub id: String,
    pub title: String,
}
pub(super) struct Frame {
    pub page: Page,
    pub tabs: Vec<Tab>,
    pub jpeg: Vec<u8>,
    pub size: (u32, u32),
    pub access: Option<bool>,
    pub upload: Option<batch::Progress>,
    pub jobs: Vec<super::tasks::Job>,
    pub route: Option<route::Progress>,
}
pub(super) enum Input {
    Navigate(String),
    Switch(String),
    New,
    Close,
    History(i32),
    Reload,
    Mouse(&'static str, f32, f32),
    Wheel(f32, f32, f32, f32),
    Text(String),
    Key(String, u32),
    Grant(Page, bool),
    Revoke,
    StartRoute(route::Plan, Arc<std::sync::atomic::AtomicBool>),
    RouteControl(Uuid, route::Control),
    Watch(Page, Vec<String>),
    Pause(Uuid),
    Cancel(Uuid),
    StopAll,
    Files(Page, super::attachments::Selection),
    Batch(Page, super::attachments::Selection),
}
struct Lease {
    page: Page,
    epoch: u64,
    object: String,
    write: bool,
    last: Instant,
}
pub(super) struct Engine {
    pipe: Pipe,
    session: String,
    target: String,
    size: (u32, u32),
    grant: Option<Lease>,
    queue: Queue,
    route: Option<route::Run>,
    watcher: Option<(Page, String)>,
    attachments: Option<tempfile::TempDir>,
    batch: Option<Batch>,
    pub epoch: Arc<AtomicU64>,
}
impl Engine {
    pub fn launch(root: &Path, label: &str, epoch: Arc<AtomicU64>) -> Result<Self> {
        let mut pipe = Pipe::launch(root, label)?;
        pipe.call(
            None,
            "Browser.setDownloadBehavior",
            json!({"behavior":"deny"}),
        )?;
        pipe.out
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(6)))
            .map_err(|_| IO)?;
        let mut engine = Self {
            pipe,
            session: String::new(),
            target: String::new(),
            size: (0, 0),
            grant: None,
            queue: Queue::default(),
            route: None,
            watcher: None,
            attachments: None,
            batch: None,
            epoch,
        };
        for _ in 0..40 {
            if let Some(tab) = engine.tabs()?.first() {
                engine.switch(&tab.id)?;
                return Ok(engine);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err(IO.into())
    }
    fn command(&mut self, method: &str, params: Value) -> Result<Value> {
        self.pipe.call(Some(&self.session), method, params)
    }
    fn tabs(&mut self) -> Result<Vec<Tab>> {
        let list = self.pipe.call(
            None,
            "Target.getTargets",
            json!({"filter":[{"type":"page"}]}),
        )?;
        Ok(list["targetInfos"]
            .as_array()
            .ok_or(IO)?
            .iter()
            .filter(|v| v["type"] == "page" && !v["subtype"].is_string())
            .filter_map(|v| {
                Some(Tab {
                    id: v["targetId"].as_str()?.into(),
                    title: v["title"]
                        .as_str()?
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(64)
                        .collect(),
                })
            })
            .collect())
    }
    fn switch(&mut self, id: &str) -> Result<()> {
        self.grant = None;
        if !self.session.is_empty() {
            let _ = self.pipe.call(
                None,
                "Target.detachFromTarget",
                json!({"sessionId":self.session}),
            );
        }
        let reply = self.pipe.call(
            None,
            "Target.attachToTarget",
            json!({"targetId":id,"flatten":true}),
        )?;
        self.session = string(&reply, "sessionId")?;
        self.target = id.into();
        self.size = (0, 0);
        self.pipe
            .call(None, "Target.activateTarget", json!({"targetId":id}))?;
        self.command(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        )?;
        Ok(())
    }
    fn page(&mut self) -> Result<Page> {
        let tree = self.command("Page.getFrameTree", json!({}))?;
        let f = &tree["frameTree"]["frame"];
        let raw = string(f, "url")?;
        let mut address = String::new();
        let mut origin = String::new();
        if let Ok(mut u) = reqwest::Url::parse(&raw)
            && matches!(u.scheme(), "http" | "https")
            && !f["unreachableUrl"].is_string()
        {
            u.set_query(None);
            u.set_fragment(None);
            let _ = u.set_username("");
            let _ = u.set_password(None);
            origin = u.origin().ascii_serialization();
            address = u.to_string();
        }
        // Include query and hash changes in the binding without displaying them.
        Ok(Page {
            location_digest: location_digest(&raw, f["urlFragment"].as_str().unwrap_or_default()),
            id: string(f, "id")?,
            loader: string(f, "loaderId")?,
            origin,
            address,
        })
    }
    fn allowed(&self, p: &Page) -> Option<bool> {
        self.grant
            .as_ref()
            .filter(|g| {
                g.page == *p
                    && g.epoch == self.epoch.load(Ordering::Acquire)
                    && g.last.elapsed() < Duration::from_secs(900)
            })
            .map(|g| g.write)
    }
    pub fn frame(&mut self, size: (u32, u32)) -> Result<Frame> {
        let tabs = self.tabs()?;
        if !tabs.iter().any(|t| t.id == self.target) {
            self.switch(&tabs.first().ok_or("全部标签已关闭")?.id)?;
        }
        if self.size != size {
            self.command(
                "Emulation.setDeviceMetricsOverride",
                json!({"width":size.0,"height":size.1,"deviceScaleFactor":1,"mobile":false}),
            )?;
            self.size = size;
        }
        let page = self.page()?;
        let access = self.allowed(&page);
        if access.is_none() {
            self.grant = None;
        }
        let shot = self.command(
            "Page.captureScreenshot",
            json!({"format":"jpeg","quality":80,"captureBeyondViewport":false,"fromSurface":true}),
        )?;
        let jpeg = STANDARD
            .decode(shot["data"].as_str().ok_or(IO)?)
            .map_err(|_| IO)?;
        if page != self.page()? {
            return Err(STALE.into());
        }
        self.poll_tasks(&page);
        self.check_batch(&page);
        self.tick_route(&page);
        Ok(Frame {
            route: self.route_progress(),
            upload: self.batch.as_ref().map(Batch::progress),
            jobs: self.queue.all().cloned().collect(),
            page,
            tabs,
            jpeg,
            size,
            access,
        })
    }
    pub fn route_progress(&self) -> Option<route::Progress> {
        self.route.as_ref().map(route::Run::progress)
    }
    pub fn background(&mut self) -> Result<Vec<super::tasks::Job>> {
        if self.batch.is_some() {
            self.retire_batch();
        }
        // No image capture, transfer or JPEG decoding for a hidden account.
        if self.queue.len() > 0 || self.watcher.is_some() || self.route_active() {
            let page = self.page()?;
            self.poll_tasks(&page);
            self.tick_route(&page);
        }
        Ok(self.queue.all().cloned().collect())
    }
    fn poll_tasks(&mut self, page: &Page) {
        let mut queue = std::mem::take(&mut self.queue);
        let epoch = self.epoch.load(Ordering::Acquire);
        queue.poll(
            page,
            self.allowed(page).is_some(),
            Instant::now(),
            |text, agent| {
                let object = if agent {
                    self.grant.as_ref().ok_or(STALE)?.object.clone()
                } else {
                    if self.watcher.as_ref().is_none_or(|(p, _)| p != page) {
                        self.watcher = Some((page.clone(), self.object(page)?));
                    }
                    self.watcher.as_ref().ok_or(STALE)?.1.clone()
                };
                if epoch != self.epoch.load(Ordering::Acquire) {
                    return Err(STALE.into());
                }
                let result = self.invoke(object, "watch", json!({"text":text}))?;
                if self.page()? != *page {
                    return Err(STALE.into());
                }
                result["matched"].as_bool().ok_or_else(|| STALE.into())
            },
        );
        if epoch != self.epoch.load(Ordering::Acquire) {
            queue.stop(true);
        }
        if queue.len() == 0
            && let Some((_, id)) = self.watcher.take()
        {
            let _ = self.command("Runtime.releaseObject", json!({"objectId":id}));
        }
        self.queue = queue;
    }
    fn object(&mut self, page: &Page) -> Result<String> {
        if page.origin.is_empty() || self.page()? != *page {
            return Err(STALE.into());
        }
        let world = self.command(
            "Page.createIsolatedWorld",
            json!({"frameId":page.id,"worldName":Uuid::new_v4()}),
        )?;
        let init=self.command("Runtime.callFunctionOn",json!({"executionContextId":world["executionContextId"],"functionDeclaration":PAGE,"arguments":[{"value":page.origin}]}))?;
        if self.page()? != *page || init["result"]["type"] != "function" {
            return Err(STALE.into());
        }
        string(&init["result"], "objectId")
    }
    pub fn download(
        &mut self,
        page: &Page,
        at: (f32, f32),
        expected: Option<&str>,
        epoch: u64,
    ) -> Result<String> {
        if page.origin.is_empty() || self.page()? != *page {
            return Err(STALE.into());
        }
        let world = self.command("Page.createIsolatedWorld", json!({"frameId":page.id}))?;
        if epoch != self.epoch.load(Ordering::Acquire) || self.page()? != *page {
            return Err(STALE.into());
        }
        let reply = self.command("Runtime.callFunctionOn", json!({
            "executionContextId":world["executionContextId"],
            "functionDeclaration":include_str!("download.js"),
            "arguments":[{"value":page.origin},{"value":at.0},{"value":at.1},{"value":expected}],
            "awaitPromise":true,"returnByValue":true
        }))?;
        if self.page()? != *page || epoch != self.epoch.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        reply["result"]["value"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "请右键点击同源直链。仅支持 4 MiB 以内、无需重定向的文件。".into())
    }
    fn invoke(&mut self, object: String, op: &str, args: Value) -> Result<Value> {
        let mut reply=self.command("Runtime.callFunctionOn",json!({"objectId":object,"functionDeclaration":"function(op,args){return this(op,args)}","arguments":[{"value":op},{"value":args}],"returnByValue":true}))?;
        let result = reply["result"]["value"].take();
        if !result["status"].is_string() {
            return Err(STALE.into());
        }
        Ok(result)
    }
    fn retire_batch(&mut self) {
        if let Some(batch) = self.batch.take() {
            let _ = self.command("Runtime.releaseObject", json!({"objectId":batch.input}));
            if let Some(files) = batch.retire() {
                self.attachments = Some(files);
            }
        }
    }
    fn check_batch(&mut self, page: &Page) {
        let epoch = self.epoch.load(Ordering::Acquire);
        if self
            .batch
            .as_ref()
            .is_some_and(|batch| !batch.valid(page, epoch))
        {
            self.retire_batch();
        }
    }
    fn file_input(&mut self, page: &Page, count: usize) -> Result<String> {
        let object = self.object(page)?;
        let target=self.command("Runtime.callFunctionOn",json!({"objectId":object,
            "functionDeclaration":"function(count){const f=[...document.querySelectorAll('input[type=file]')].filter(n=>!n.matches(':disabled')&&!n.webkitdirectory);return f.length===1 && (f[0].multiple || count===1)?f[0]:null}",
            "arguments":[{"value":count}]}));
        let _ = self.command("Runtime.releaseObject", json!({"objectId":object}));
        let target = target?;
        string(&target["result"], "objectId")
            .map_err(|_| "需要唯一可用的文件框，批量文件请确认支持多选。".into())
    }
    fn upload(&mut self, page: &Page, epoch: u64, op: &str, args: &Value) -> Result<Value> {
        self.check_batch(page);
        if epoch != self.epoch.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        let Some(batch) = self.batch.as_ref() else {
            return if op == "upload_status" {
                Ok(json!({"status":"not_authorized"}))
            } else {
                Err(batch::STALE.into())
            };
        };
        let input = batch.input.clone();
        // Check identity, not just a selector. Never replace a pending FileList.
        let state=self.command("Runtime.callFunctionOn",json!({"objectId":input,
            "functionDeclaration":"function(){const f=[...document.querySelectorAll('input[type=file]')].filter(n=>!n.matches(':disabled')&&!n.webkitdirectory);return f.length===1 && f[0]===this && this.isConnected ? {empty:this.files.length===0,multiple:this.multiple}:null}",
            "returnByValue":true}));
        let Some(info) = state
            .ok()
            .map(|v| v["result"]["value"].clone())
            .filter(|v| v["empty"].is_boolean())
        else {
            self.retire_batch();
            return Err(batch::STALE.into());
        };
        if self.page()? != *page || epoch != self.epoch.load(Ordering::Acquire) {
            self.retire_batch();
            return Err(STALE.into());
        }
        let batch = self.batch.as_mut().ok_or(batch::STALE)?;
        if !batch.valid(page, epoch) {
            return Err(batch::STALE.into());
        }
        let empty = info["empty"] == true;
        if op == "upload_status" {
            return Ok(batch.status(empty));
        }
        if !empty {
            // Never return a fresh ticket in response to an attachment request.
            return Ok(batch.status(false));
        }
        let ticket = Uuid::parse_str(args["ticket"].as_str().ok_or(batch::STALE)?)
            .map_err(|_| batch::STALE)?;
        let limit = args
            .get("limit")
            .map_or(Some(1), Value::as_u64)
            .filter(|n| (1..=8).contains(n))
            .ok_or(batch::STALE)?;
        let paths = batch.reserve(
            ticket,
            if info["multiple"] == true {
                limit as usize
            } else {
                1
            },
        )?;
        let count = paths.len();
        let command = json!({"objectId":input,"files":paths});
        if epoch != self.epoch.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        self.command("DOM.setFileInputFiles", command)
            .map_err(|_| "附件派发结果未知，请人工核实，勿重复上传。")?;
        let receipt = self.batch.as_mut().ok_or(batch::STALE)?.confirm(count);
        if epoch != self.epoch.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        Ok(receipt)
    }
    pub fn agent(&mut self, epoch: u64, op: &str, args: Value) -> Result<Value> {
        let page = self.page()?;
        if matches!(op, "upload_next" | "upload_status") {
            return self.upload(&page, epoch, op, &args);
        }
        let write = self
            .allowed(&page)
            .ok_or("请用户在 Chromium 右栏核对网页并授权。")?;
        if epoch != self.epoch.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        match op {
            "watch" => {
                let steps = serde_json::from_value::<Vec<String>>(args["conditions"].clone())
                    .map_err(|_| "条件必须是字符串数组。")?;
                return self.queue.push(page, true, steps);
            }
            "tasks" => return Ok(self.queue.agent_state(&page)),
            "cancel" => {
                let id = Uuid::parse_str(args["task"].as_str().ok_or(STALE)?).map_err(|_| STALE)?;
                self.queue.cancel(id, true)?;
                return Ok(json!({"status":"cancelled","task":id}));
            }
            _ => (),
        }
        let read = matches!(op, "snapshot" | "frames" | "frame_text" | "network_errors");
        if !(read || write && matches!(op, "click" | "fill" | "scroll")) {
            return Err("该操作未授权。".into());
        }
        let grant = self.grant.as_mut().ok_or(STALE)?;
        grant.last = Instant::now();
        let object = grant.object.clone();
        if epoch != self.epoch.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        self.invoke(object, op, args)
    }
    pub fn input(&mut self, event: Input, epoch: u64) -> Result<()> {
        use Input::*;
        if self.route_active() {
            match &event {
                Grant(..) | Files(..) | Batch(..) | Watch(..) => {
                    return Err("请先结束跨页检查。".into());
                }
                Navigate(_) | Switch(_) | New | Close | History(_) | Reload | StopAll => {
                    self.route_control(None, route::Control::Stop)
                }
                Mouse("mousePressed", ..) | Key(..) | Text(_) | Wheel(..) => {
                    self.route_control(None, route::Control::Pause)
                }
                _ => (),
            }
        }
        if matches!(
            event,
            Navigate(_) | Switch(_) | New | Close | History(_) | Reload | StopAll
        ) {
            self.queue.stop(false);
        }
        if matches!(
            event,
            Grant(..)
                | Revoke
                | StopAll
                | Batch(..)
                | Files(..)
                | Navigate(_)
                | Switch(_)
                | New
                | Close
                | History(_)
                | Reload
        ) {
            self.retire_batch();
        }
        if matches!(event, Grant(..) | Revoke | StopAll | Batch(..)) {
            self.queue.stop(true);
        }
        match event {
            StartRoute(plan, halted) => self.begin_route(plan, halted)?,
            RouteControl(id, control) => self.route_control(Some(id), control),
            Watch(page, steps) => {
                if self.page()? != page {
                    return Err(STALE.into());
                }
                self.queue.push(page, false, steps)?;
            }
            Pause(id) => self.queue.toggle(id, Instant::now()),
            Cancel(id) => self.queue.cancel(id, false)?,
            Navigate(raw) => {
                self.grant = None;
                let u = url(&raw)?;
                self.command("Page.navigate", json!({"url":u}))?;
            }
            Switch(id) => self.switch(&id)?,
            New => {
                let tab =
                    self.pipe
                        .call(None, "Target.createTarget", json!({"url":"about:blank"}))?;
                self.switch(&string(&tab, "targetId")?)?;
            }
            Close => {
                if self.tabs()?.len() < 2 {
                    return Err("请使用退出账号关闭最后一个标签。".into());
                }
                self.grant = None;
                self.pipe
                    .call(None, "Target.closeTarget", json!({"targetId":self.target}))?;
            }
            Reload => {
                self.grant = None;
                self.command("Page.reload", json!({}))?;
            }
            History(delta) => {
                let v = self.command("Page.getNavigationHistory", json!({}))?;
                let i = v["currentIndex"].as_i64().ok_or(STALE)? + delta as i64;
                let id = v["entries"][i as usize]["id"]
                    .as_i64()
                    .ok_or("没有该方向的历史记录。")?;
                self.grant = None;
                self.command("Page.navigateToHistoryEntry", json!({"entryId":id}))?;
            }
            Mouse(kind, x, y) => {
                let down = kind == "mousePressed";
                self.command("Input.dispatchMouseEvent",json!({"type":kind,"x":x,"y":y,"button":if kind=="mouseMoved"{"none"}else{"left"},"buttons":if down{1}else{0},"clickCount":if kind=="mouseMoved"{0}else{1}}))?;
            }
            Wheel(x, y, dx, dy) => {
                self.command(
                    "Input.dispatchMouseEvent",
                    json!({"type":"mouseWheel","x":x,"y":y,"deltaX":dx,"deltaY":dy}),
                )?;
            }
            Text(text) => {
                self.command("Input.insertText", json!({"text":text}))?;
            }
            Key(key, code) => {
                for kind in ["keyDown", "keyUp"] {
                    self.command("Input.dispatchKeyEvent",json!({"type":kind,"key":key,"windowsVirtualKeyCode":code,"text":if code==13&&kind=="keyDown"{"\r"}else{""}}))?;
                }
            }
            Grant(page, write) => {
                let object = self.object(&page)?;
                if epoch != self.epoch.load(Ordering::Acquire) {
                    return Err(STALE.into());
                }
                self.grant = Some(Lease {
                    page,
                    epoch,
                    object,
                    write,
                    last: Instant::now(),
                })
            }
            Revoke | StopAll => {
                self.grant = None;
            }
            Batch(page, selection) => {
                self.grant = None;
                let input = self.file_input(&page, 1)?;
                let (staged, paths) = selection.stage()?;
                if self.page()? != page || epoch != self.epoch.load(Ordering::Acquire) {
                    return Err(STALE.into());
                }
                self.batch = Some(batch::Batch::new(page, epoch, input, staged, paths)?);
            }
            Files(page, files) => {
                let (staged, paths) = files.stage()?;
                let input = self.file_input(&page, paths.len())?;
                if self.page()? != page || epoch != self.epoch.load(Ordering::Acquire) {
                    return Err(STALE.into());
                }
                self.command(
                    "DOM.setFileInputFiles",
                    json!({"objectId":input,"files":paths}),
                )?;
                self.attachments = Some(staged);
            }
        }
        Ok(())
    }
    pub fn shutdown(&mut self) {
        let _ = self.pipe.call(None, "Browser.close", json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, net::TcpListener, thread};
    #[test]
    fn chromium_urls_are_http_only() {
        for invalid in [
            "file:///etc/hosts",
            "chrome://settings",
            "https://user@example.org",
            "javascript:alert(1)",
            "data:text/html,hi",
        ] {
            assert!(url(invalid).is_err())
        }
        assert_eq!(url("example.org").unwrap(), "https://example.org/");
    }
    fn wait_for_fixture(engine: &mut Engine, previous: Option<&Page>) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Ok(page) = engine.page()
                && !page.origin.is_empty()
                && previous != Some(&page)
                && engine.object(&page).is_ok()
            {
                return;
            }
            thread::sleep(Duration::from_millis(80));
        }
        panic!("The fixture document did not become ready");
    }
    #[test]
    #[ignore = "requires installed Chromium or Google Chrome"]
    fn chromium_real_pipe() {
        let site = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", site.local_addr().unwrap());
        thread::spawn(move || {
            for mut stream in site.incoming().flatten() {
                thread::spawn(move || {
                    let mut buf = [0; 2048];
                    let _ = stream.read(&mut buf);
                    if buf.starts_with(b"GET /failure?") {
                        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecret");
                        return;
                    }
                    if buf.starts_with(b"GET /inner?") {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<!doctype html><body>nested visible text<textarea>private</textarea><span hidden>private</span></body>");
                        return;
                    }
                    if buf.starts_with(b"GET /fixture.txt ") {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
                        return;
                    }
                    let _=stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<!doctype html><body><p id=r>fixture</p><a aria-hidden=true style='position:fixed;top:200px;left:0;width:120px;height:50px' href=/fixture.txt>File</a><input aria-label=Title oninput='r.textContent=this.value'><input type=password value=private><button type=button onclick='r.textContent=localStorage.result=&quot;clicked&quot;' >Preview</button><input type=file multiple onchange='r.textContent=this.files.length+this.files[0].name'><button type=button>Delete</button><div style='height:1200px'></div><iframe src='/inner?redacted'></iframe><iframe sandbox srcdoc='private'></iframe><iframe hidden src='/inner?hidden'></iframe><script>fetch('/failure?redacted');if(localStorage.result)r.textContent=localStorage.result</script></body>");
                });
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("chromium");
        let epoch = Arc::new(AtomicU64::new(1));
        let mut engine = Engine::launch(&root, "A", epoch.clone()).unwrap();
        assert!(Engine::launch(&root, "A", epoch.clone()).is_err());
        let mut other = Engine::launch(&root, "B", Arc::default()).unwrap();
        engine.input(Input::Navigate(address.clone()), 1).unwrap();
        other.input(Input::Navigate(address.clone()), 0).unwrap();
        wait_for_fixture(&mut engine, None);
        wait_for_fixture(&mut other, None);
        let frame = engine.frame((800, 600)).unwrap();
        assert_eq!(frame.page.address, address);
        assert!(frame.jpeg.starts_with(&[255, 216, 255]));
        assert_eq!(frame.access, None);
        let link = engine.download(&frame.page, (10., 210.), None, 1).unwrap();
        assert!(
            engine
                .download(&frame.page, (10., 210.), Some("other"), 1)
                .is_err()
        );
        assert_eq!(
            engine
                .download(&frame.page, (10., 210.), Some(&link), 1)
                .unwrap(),
            "aGVsbG8="
        );
        assert!(engine.agent(1, "snapshot", Value::Null).is_err());
        engine
            .input(Input::Grant(frame.page.clone(), false), 1)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        let inner = loop {
            let frames = engine.agent(1, "frames", json!({})).unwrap();
            let diagnostics = engine.agent(1, "network_errors", json!({})).unwrap();
            assert!(
                !diagnostics.to_string().contains("redacted")
                    && !diagnostics.to_string().contains("secret")
            );
            if frames["frames"][0]["readable"] == true
                && diagnostics["errors"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["status"] == 403 && e["type"] == "fetch")
            {
                assert_eq!(frames["frames"].as_array().unwrap().len(), 2);
                assert_eq!(frames["frames"][1], json!({"readable":false}));
                assert!(!frames.to_string().contains("redacted"));
                break frames["frames"][0]["ref"].clone();
            }
            assert!(Instant::now() < deadline, "{frames} {diagnostics}");
            thread::sleep(Duration::from_millis(60));
        };
        let text = engine.agent(1, "frame_text", json!({"ref":inner})).unwrap();
        assert!(
            text.to_string().contains("nested visible text")
                && !text.to_string().contains("private")
        );
        engine.agent(1, "frames", json!({})).unwrap();
        assert_eq!(
            engine.agent(1, "frame_text", json!({"ref":inner})).unwrap()["status"],
            "stale_frame"
        );
        let receipt = engine
            .agent(1, "watch", json!({"conditions":["fixture"]}))
            .unwrap();
        engine.frame((800, 600)).unwrap();
        let tasks = engine.agent(1, "tasks", Value::Null).unwrap();
        assert_eq!(tasks["tasks"][0]["task"], receipt["task"]);
        assert_eq!(tasks["tasks"][0]["status"], "completed");
        let watch = engine
            .agent(1, "watch", json!({"conditions":["not there"]}))
            .unwrap();
        let id = serde_json::from_value(watch["task"].clone()).unwrap();
        engine.input(Input::Pause(id), 1).unwrap();
        assert!(engine.background().unwrap()[0].paused());
        engine.input(Input::Pause(id), 1).unwrap();
        let cancelled = engine.agent(1, "cancel", json!({"task":id})).unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        let view = engine.agent(1, "snapshot", Value::Null).unwrap();
        assert!(!view.to_string().contains("private"));
        assert!(
            engine
                .agent(1, "click", json!({"ref":view["elements"][1]["ref"]}))
                .is_err()
        );
        engine
            .input(Input::Grant(frame.page.clone(), true), 1)
            .unwrap();
        let view = engine.agent(1, "snapshot", Value::Null).unwrap();
        assert_eq!(view["elements"].as_array().unwrap().len(), 2, "{view}");
        let fill = json!({"ref":view["elements"][0]["ref"],"text":"sample"});
        assert_eq!(
            engine.agent(1, "fill", fill.clone()).unwrap()["status"],
            "filled"
        );
        assert!(
            engine.agent(1, "snapshot", Value::Null).unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("sample")
        );
        assert_eq!(
            engine.agent(1, "fill", fill.clone()).unwrap()["status"],
            "stale_element"
        );
        let current = engine.agent(1, "snapshot", Value::Null).unwrap();
        let click = json!({"ref":current["elements"][1]["ref"]});
        assert_eq!(
            engine.agent(1, "click", click.clone()).unwrap()["status"],
            "dispatched"
        );
        assert_eq!(
            engine.agent(1, "click", click).unwrap()["status"],
            "stale_element"
        );
        assert!(
            engine.agent(1, "snapshot", Value::Null).unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("clicked")
        );
        assert_eq!(
            engine.agent(1, "scroll", json!({"dy":80})).unwrap()["status"],
            "scrolled"
        );
        let before = other.page().unwrap();
        other.input(Input::Reload, 0).unwrap();
        wait_for_fixture(&mut other, Some(&before));
        let other_page = other.frame((500, 500)).unwrap().page;
        other.input(Input::Grant(other_page, true), 0).unwrap();
        assert!(
            !other.agent(0, "snapshot", Value::Null).unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("clicked")
        );
        assert_eq!(
            other.agent(0, "fill", fill).unwrap()["status"],
            "stale_element"
        );
        let paths: Vec<_> = ["a.pdf", "b.pdf"]
            .iter()
            .map(|name| {
                let f = tmp.path().join(name);
                std::fs::write(&f, b"%PDF-fixture").unwrap();
                f
            })
            .collect();
        engine
            .input(
                Input::Files(
                    frame.page.clone(),
                    super::super::attachments::Selection::open(paths).unwrap(),
                ),
                1,
            )
            .unwrap();
        assert!(
            engine.agent(1, "snapshot", Value::Null).unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("2a.pdf")
        );
        engine
            .input(Input::Watch(frame.page.clone(), vec!["2a.pdf".into()]), 1)
            .unwrap();
        engine.input(Input::Revoke, 1).unwrap();
        let local = engine.background().unwrap();
        assert!(local.iter().any(|job| !job.agent && !job.active()));
        // A batch is a narrower grant than document inspection or interaction.
        let make_batch = || {
            super::super::attachments::Selection::batch(
                vec![tmp.path().join("a.pdf"), tmp.path().join("b.pdf")],
                false,
            )
            .unwrap()
        };
        engine
            .input(Input::Batch(frame.page.clone(), make_batch()), 1)
            .unwrap();
        assert!(engine.agent(1, "snapshot", json!({})).is_err());
        assert_eq!(
            engine.agent(1, "upload_status", json!({})).unwrap()["status"],
            "waiting_for_clear"
        );
        let input = engine.batch.as_ref().unwrap().input.clone();
        let clear = |e: &mut Engine| {
            e.command(
                "Runtime.callFunctionOn",
                json!({"objectId":input,"functionDeclaration":"function(){this.value=''}"}),
            )
            .unwrap();
        };
        clear(&mut engine);
        let first = engine.agent(1, "upload_status", json!({})).unwrap();
        assert_eq!(first["status"], "ready");
        assert!(!first.to_string().contains(".pdf"));
        let next = json!({"ticket":first["ticket"]});
        assert!(other.agent(0, "upload_next", next.clone()).is_err());
        assert_eq!(
            engine.agent(1, "upload_next", next.clone()).unwrap()["attached"],
            1
        );
        assert_eq!(
            engine.agent(1, "upload_next", next.clone()).unwrap()["status"],
            "waiting_for_clear"
        );
        clear(&mut engine);
        assert!(engine.agent(1, "upload_next", next).is_err());
        let second = engine.agent(1, "upload_status", json!({})).unwrap();
        assert_ne!(first["ticket"], second["ticket"]);
        assert_eq!(
            engine
                .agent(
                    1,
                    "upload_next",
                    json!({"ticket":second["ticket"],"limit":8})
                )
                .unwrap()["attached"],
            2
        );
        assert_eq!(
            engine.agent(1, "upload_status", json!({})).unwrap()["status"],
            "attached"
        );
        clear(&mut engine);
        engine
            .input(Input::Batch(frame.page.clone(), make_batch()), 1)
            .unwrap();
        let replay = engine.agent(1, "upload_status", json!({})).unwrap();
        // A new authorization releases the previous remote object, even for the same DOM input.
        assert!(
            engine
                .command(
                    "Runtime.callFunctionOn",
                    json!({"objectId":input,"functionDeclaration":"function(){return true}"})
                )
                .is_err()
        );
        let input = engine.batch.as_ref().unwrap().input.clone();
        engine.command("Runtime.callFunctionOn",json!({"objectId":input,"functionDeclaration":"function(){this.replaceWith(this.cloneNode())}"})).unwrap();
        assert!(
            engine
                .agent(1, "upload_next", json!({"ticket":replay["ticket"]}))
                .is_err()
        );
        assert!(engine.batch.is_none());
        engine
            .input(Input::Batch(frame.page.clone(), make_batch()), 1)
            .unwrap();
        let pending = engine.agent(1, "upload_status", json!({})).unwrap();
        epoch.store(2, Ordering::Release);
        assert!(
            engine
                .agent(1, "upload_next", json!({"ticket":pending["ticket"]}))
                .is_err()
        );
        assert_eq!(
            engine.agent(2, "upload_status", json!({})).unwrap()["status"],
            "not_authorized"
        );
        assert!(engine.agent(1, "snapshot", Value::Null).is_err());
        engine.input(Input::New, 2).unwrap();
        assert_eq!(engine.frame((600, 500)).unwrap().tabs.len(), 2);
        engine
            .input(Input::Switch(frame.page.id.clone()), 2)
            .unwrap();
        engine.input(Input::Reload, 2).unwrap();
        wait_for_fixture(&mut engine, Some(&frame.page));
        assert!(engine.input(Input::Grant(frame.page, true), 2).is_err());
        engine.shutdown();
        other.shutdown();
        drop(engine);
        let mut again = Engine::launch(&root, "A", epoch).unwrap();
        again.input(Input::Navigate(address), 2).unwrap();
        wait_for_fixture(&mut again, None);
        let restored = again.frame((540, 400)).unwrap();
        assert!(restored.access.is_none());
        again.input(Input::Grant(restored.page, false), 2).unwrap();
        assert!(
            again.agent(2, "snapshot", Value::Null).unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("clicked")
        );
        again.shutdown();
    }
}
