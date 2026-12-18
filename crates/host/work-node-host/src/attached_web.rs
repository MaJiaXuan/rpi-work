//! Owns the installed browser process and its private connection to the desktop workspace.
use std::{
    io::{self, BufRead, BufReader, Read},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use work_http_component::WebAccess;
use work_node_service::{HttpServer, ServerConfig};

const POLL: Duration = Duration::from_millis(50);
const READY_TIMEOUT: Duration = Duration::from_secs(8);
const INSTALL: &str = "请在当前 rpi 中安装或更新支持桌面连接的 rpi-web 扩展，然后重试。";

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub bind: IpAddr,
    pub port: Result<u16, String>,
    pub password_digest: Option<[u8; 32]>,
    pub trusted_hosts: Vec<String>,
    pub allow_prompts: bool,
}

impl Settings {
    pub fn prompts_enabled(&self) -> bool {
        self.allow_prompts && self.password_digest.is_some()
    }

    fn listener(&self) -> Result<SocketAddr, String> {
        let bind = match self.bind {
            ip if self.password_digest.is_some() || ip.is_loopback() => ip,
            IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        };
        Ok(SocketAddr::new(bind, self.port.clone()?))
    }
}

#[derive(Default)]
struct Report {
    revision: u64,
    access: WebAccess,
    port: Option<u16>,
}

type Desired = Option<Result<Settings, String>>;

pub(crate) struct Supervisor {
    requests: mpsc::Sender<(u64, Desired)>,
    worker: JoinHandle<Option<HttpServer>>,
    report: Arc<Mutex<Report>>,
    desired: Desired,
}

impl Supervisor {
    pub fn new(workspace: crate::NodeConnection, node_id: String) -> Result<Self, String> {
        let (requests, receiver) = mpsc::channel();
        let report = Arc::new(Mutex::new(Report::default()));
        let worker_report = Arc::clone(&report);
        let worker = thread::Builder::new()
            .name("work-attached-web".into())
            .spawn(move || supervise(&workspace, &node_id, &receiver, &worker_report))
            .map_err(|_| "无法启动 Web 进程管理器。")?;
        Ok(Self {
            requests,
            worker,
            report,
            desired: None,
        })
    }

    pub fn set(&mut self, enabled: bool, settings: Result<Settings, String>) {
        let desired = enabled.then_some(settings);
        let mut report = self
            .report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if desired == self.desired
            && (report.access.starting || report.access.listening || !enabled)
        {
            return;
        }
        self.desired.clone_from(&desired);
        let revision = report.revision.wrapping_add(1);
        *report = Report {
            revision,
            access: WebAccess {
                enabled,
                starting: enabled,
                status: if enabled {
                    "正在启动 rpi-web…".into()
                } else {
                    String::new()
                },
                ..WebAccess::default()
            },
            port: None,
        };
        if self.requests.send((revision, desired)).is_err() {
            report.access.starting = false;
            report.access.status = "Web 进程管理器已停止，请重启桌面应用。".into();
        }
    }

    pub fn snapshot(&self) -> (WebAccess, Option<u16>) {
        let report = self
            .report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (report.access.clone(), report.port)
    }

    pub fn shutdown(self) -> Result<Option<HttpServer>, String> {
        drop(self.requests);
        self.worker
            .join()
            .map_err(|_| "Web 进程管理器意外停止。".into())
    }
}

fn supervise(
    workspace: &crate::NodeConnection,
    node_id: &str,
    requests: &mpsc::Receiver<(u64, Desired)>,
    report: &Mutex<Report>,
) -> Option<HttpServer> {
    // Keep the control executor through child restarts. LocalGuard drains it
    // before workspace shutdown, including operations accepted by a prior child.
    let mut control = None;
    let mut process: Option<Process> = None;
    let mut revision = 0;
    loop {
        // Configuration changes wake recv immediately in every state. Only
        // startup needs a fast ready probe. No process means no polling.
        let request = match &process {
            None => requests
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            Some(child) if child.ready.is_some() => requests.recv_timeout(POLL),
            Some(_) => requests.recv_timeout(Duration::from_secs(1)),
        };
        match request {
            Ok((mut next_revision, mut desired)) => {
                // Close the old child's stdin and reap it before reusing its port.
                process = None;
                loop {
                    match requests.try_recv() {
                        Ok((r, d)) => (next_revision, desired) = (r, d),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            return control.map(|(server, _)| server);
                        }
                    }
                }
                revision = next_revision;
                if let Some(settings) = desired {
                    match settings.and_then(|settings| {
                        let listener = settings.listener()?;
                        let (server, token) = match &mut control {
                            Some(control) => control,
                            slot @ None => slot.insert(start_control(workspace, node_id)?),
                        };
                        Process::spawn(workspace, server, token, &settings, listener)
                    }) {
                        Ok(child) => process = Some(child),
                        Err(status) => publish(report, revision, Err(status)),
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(child) = &mut process {
            match child.poll() {
                Ok(Some(ready)) => publish(report, revision, Ok(ready)),
                Ok(None) => {}
                Err(status) => {
                    publish(report, revision, Err(status));
                    process = None;
                }
            }
        }
    }
    drop(process);
    control.map(|(server, _)| server)
}

fn start_control(
    workspace: &crate::NodeConnection,
    node_id: &str,
) -> Result<(HttpServer, String), String> {
    let failure = "无法启动 rpi-web 的本机控制入口，请重试。";
    let token = work_node_service::random_secret().map_err(|_| failure)?;
    let config = ServerConfig {
        bind: (Ipv4Addr::LOCALHOST, 0).into(),
        password: token.clone(),
        allowed_hosts: Vec::new(),
        node_id: node_id.into(),
        assets: None,
        web_proxy: false,
        allow_sharing: false,
    };
    let server = HttpServer::start_observer_control(workspace.clone(), config, token.clone())
        .map_err(|_| failure)?;
    Ok((server, token))
}

fn publish(report: &Mutex<Report>, revision: u64, result: Result<(SocketAddr, String), String>) {
    let mut report = report
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if report.revision != revision {
        return;
    }
    report.access.starting = false;
    match result {
        Ok((browser, status)) => {
            report.access.listening = true;
            report.access.url = format!("http://{browser}/");
            report.access.status = status;
            report.port = Some(browser.port());
        }
        Err(status) => {
            report.access.listening = false;
            report.access.url.clear();
            report.access.status = status;
            report.port = None;
        }
    }
}

/// Probe the same global extension environment used by the attached server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebExtension {
    Missing,
    NeedsUpdate,
    Ready,
}

pub async fn check_web_extension(runtime: &std::path::Path) -> Result<WebExtension, String> {
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut command = tokio::process::Command::from(web_command(runtime, directory.path()));
    command
        .arg("--webserver=help")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(12), command.output())
        .await
        .map_err(|_| "检查 rpi-web 超时，请重试。")?
        .map_err(|error| format!("无法运行 rpi 检查 Web 扩展：{error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if output.status.success() {
        return Ok(web_extension_from_help(&stdout));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("missing, disabled, or failed to load")
        || stderr.contains("unknown option") && stderr.contains("--webserver")
    {
        return Ok(WebExtension::Missing);
    }
    Err(format!("无法检查 rpi-web（{}），请重试。", output.status))
}

fn web_extension_from_help(help: &str) -> WebExtension {
    match help.lines().find_map(|line| {
        line.strip_prefix("rpi --webserver[=")
            .and_then(|modes| modes.strip_suffix(']'))
    }) {
        Some(modes) if modes.split('|').any(|mode| mode == "desktop") => WebExtension::Ready,
        Some(_) => WebExtension::NeedsUpdate,
        None => WebExtension::Missing,
    }
}

fn web_command(runtime: &std::path::Path, directory: &std::path::Path) -> Command {
    let mut command = Command::new(runtime);
    // The native CLI resolves a model before dispatching SessionStart.
    // This child only serves Web, with no persisted session or model calls.
    command
        .current_dir(directory)
        .args([
            "--offline",
            "--no-session",
            "--no-tools",
            "--no-context-files",
            "--provider",
            "anthropic",
            "--model",
            "claude-sonnet-4-5",
            "--api-key",
            "unused-desktop-web",
        ])
        .env("RPI_DISABLE_UPDATE_CHECK", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

struct Process {
    _directory: tempfile::TempDir,
    child: Child,
    ready: Option<mpsc::Receiver<Option<SocketAddr>>>,
    deadline: Instant,
    listener: SocketAddr,
    local_only: bool,
}

impl Process {
    fn spawn(
        workspace: &crate::NodeConnection,
        control: &HttpServer,
        token: &str,
        settings: &Settings,
        listener: SocketAddr,
    ) -> Result<Self, String> {
        let directory = tempfile::tempdir().map_err(|_| "无法创建 Web 工作目录。")?;
        let mut command = web_command(workspace.runtime_executable(), directory.path());
        command
            .arg("--webserver=desktop")
            .arg("--bind")
            .arg(listener.ip().to_string())
            .arg("--port")
            .arg(listener.port().to_string())
            .env(
                "RPI_WEB_DESKTOP_ORIGIN",
                format!("http://{}", control.address()),
            )
            .env("RPI_WEB_DESKTOP_TOKEN", token)
            .env_remove("RPI_WEB_DESKTOP_PASSWORD_DIGEST")
            .env_remove("RPI_WEB_DESKTOP_ALLOW_PROMPTS")
            .env("RPI_WEB_ALLOWED_HOSTS", settings.trusted_hosts.join(","))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(digest) = &settings.password_digest {
            command.env("RPI_WEB_DESKTOP_PASSWORD_DIGEST", hex_digest(digest));
            if settings.prompts_enabled() {
                command.env("RPI_WEB_DESKTOP_ALLOW_PROMPTS", "1");
            }
        }
        Self::launch(
            &mut command,
            listener,
            settings.bind != listener.ip(),
            directory,
        )
    }

    fn launch(
        command: &mut Command,
        listener: SocketAddr,
        local_only: bool,
        directory: tempfile::TempDir,
    ) -> Result<Self, String> {
        let child = command
            .spawn()
            .map_err(|_| format!("无法启动 rpi-web。{INSTALL}"))?;
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut process = Self {
            child,
            ready: Some(receiver),
            deadline: Instant::now() + READY_TIMEOUT,
            listener,
            local_only,
            _directory: directory,
        };
        let stdout = process
            .child
            .stdout
            .take()
            .ok_or("rpi-web 缺少就绪管道。")?;
        thread::Builder::new()
            .name("work-web-ready".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let _ = sender.send(read_ready(&mut reader).ok().flatten());
                // Drain output without forwarding any child diagnostics or credentials.
                let _ = io::copy(&mut reader, &mut io::sink());
            })
            .map_err(|_| "无法监听 rpi-web 就绪管道。")?;
        Ok(process)
    }

    fn poll(&mut self) -> Result<Option<(SocketAddr, String)>, String> {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return Err(if self.ready.is_some() {
                format!("rpi-web 未能启动。{INSTALL} 如仍失败，请检查 Web 端口是否被占用。")
            } else {
                "rpi-web 已退出，请重新开启 Web 访问。".into()
            });
        }
        let Some(ready) = &self.ready else {
            return Ok(None);
        };
        match ready.try_recv() {
            Ok(Some(address)) => {
                let browser = checked_address(self.listener, address)
                    .filter(|address| {
                        TcpStream::connect_timeout(address, Duration::from_millis(200)).is_ok()
                    })
                    .ok_or_else(|| format!("rpi-web 返回了无效的就绪地址。{INSTALL}"))?;
                self.ready = None;
                let status = if self.local_only {
                    "Web 仅可从本机访问。保存共享密码后可按监听设置开放。".into()
                } else {
                    String::new()
                };
                Ok(Some((browser, status)))
            }
            Err(mpsc::TryRecvError::Empty) if Instant::now() < self.deadline => Ok(None),
            _ => Err(format!(
                "rpi-web 未报告就绪。{INSTALL} 如仍失败，请检查 Web 端口。"
            )),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_millis(600);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn read_ready(reader: &mut impl BufRead) -> io::Result<Option<SocketAddr>> {
    let mut line = Vec::new();
    loop {
        line.clear();
        reader.take(4097).read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') || line.len() > 4096 {
            return Ok(None);
        }
        if let Some(address) = line.strip_prefix(b"RPI_WEB_ATTACHED_READY ") {
            let address = std::str::from_utf8(address)
                .ok()
                .and_then(|text| text.trim_end_matches(['\r', '\n']).parse().ok());
            return Ok(address);
        }
    }
}

fn checked_address(requested: SocketAddr, actual: SocketAddr) -> Option<SocketAddr> {
    if actual.port() == 0
        || (requested.port() != 0 && requested.port() != actual.port())
        || requested.ip() != actual.ip()
    {
        return None;
    }
    Some(SocketAddr::new(browser_ip(actual.ip()), actual.port()))
}

fn browser_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(ip) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    }
}

fn hex_digest(digest: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_support_requires_the_loaded_extensions_desktop_mode() {
        assert_eq!(web_extension_from_help(""), WebExtension::Missing);
        assert_eq!(
            web_extension_from_help("rpi --webserver[=CONFIG|init|help]"),
            WebExtension::NeedsUpdate
        );
        assert_eq!(
            web_extension_from_help("rpi --webserver[=CONFIG|desktop|init|help]"),
            WebExtension::Ready
        );
    }
}
