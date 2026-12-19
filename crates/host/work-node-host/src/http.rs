//! Configuration for the HTTP entrance to the existing desktop owner.
use crate::attached_web;
#[path = "mobile_pairing.rs"]
mod mobile_pairing;
use mobile_pairing::MobilePairing;
use std::{
    io::Write,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use work_node_runtime::workspace::LocalWorkspace;
type NodeConnection = Arc<LocalWorkspace>;
use work_node_service::{
    HttpServer, MobileTlsIdentity, PasswordVerifier, ServerConfig, SharingControl, Totp,
};
#[path = "local_http_address.rs"]
mod address;
#[path = "http_configuration.rs"]
mod configuration;
#[path = "mdns.rs"]
mod mdns;
use mdns::MdnsState;
#[path = "sharing_preference.rs"]
mod preference;
use work_http_component::{Configuration, Configure};
pub use work_http_component::{WebAccess, WebPort, WebPublicUrl};

/// Extension startup overrides; never serialize or log the password.
#[derive(Default)]
pub struct LaunchOverrides {
    pub bind: Option<IpAddr>,
    pub port: Option<u16>,
    pub assets: Option<PathBuf>,
    pub password: Option<String>,
    pub private_pairing: Option<Result<PrivatePairingServer, String>>,
    pub strict_security_mode: bool,
}

/// Desktop-selected signaling endpoint and its access key.
pub struct PrivatePairingServer {
    endpoint: String,
    key: String,
}

impl PrivatePairingServer {
    /// Accepts a domain or a complete WSS address with an optional path.
    ///
    /// # Errors
    /// Rejects invalid endpoints and invalid access keys.
    pub fn new(address: &str, key: &str) -> Result<Self, &'static str> {
        let address = address.trim();
        let invalid = "invalid WSS signaling address";
        if address.is_empty()
            || address.len() > 2048
            || address.contains('\\')
            || address.chars().any(char::is_whitespace)
        {
            return Err(invalid);
        }
        let endpoint = if address.contains("://") {
            address.to_owned()
        } else {
            format!("wss://{address}")
        };
        let mut parsed = url::Url::parse(&endpoint).map_err(|_| invalid)?;
        if parsed.scheme() != "wss" || work_pair_bridge::validate_endpoint(&endpoint).is_err() {
            return Err(invalid);
        }
        if matches!(parsed.path(), "" | "/") {
            parsed.set_path(work_pair_bridge::DEFAULT_PATH);
        }
        let key = key.trim();
        if !key.is_empty()
            && (key.len() != 64 || !key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        {
            return Err("invalid bridge access key");
        }
        Ok(Self {
            endpoint: parsed.to_string(),
            key: key.to_owned(),
        })
    }

    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    #[must_use]
    pub fn access_key(&self) -> &str {
        &self.key
    }
}

#[derive(Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The snapshot exposes independent listener, sharing and relay status flags"
)]
pub struct Sharing {
    pub listening: bool,
    pub enabled: bool,
    pub status: String,
    pub warning: String,
    pub public_url: String,
    /// Advertised HTTPS origin of the dedicated App listener.
    pub app_url: String,
    /// SHA-256 fingerprint shown locally for manual App sign-in.
    pub app_cert_sha256: Option<String>,
    pub address_hint: String,
    pub password: String,
    pub password_configured: Option<bool>,
    /// Actual bound HTTP origin (including the OS-selected port), not a QR suggestion.
    pub address: String,
    /// Persistent identity from the owner's data directory.
    pub node_id: String,
    /// This node supports launching Web or has an explicitly configured legacy entrance.
    pub web_hosted: bool,
    pub web: WebAccess,
    pub discovery_enabled: Option<bool>,
    /// A supported but unconfigured name is represented by an empty string.
    pub device_name: Option<String>,
    pub login_code_required: Option<bool>,
    pub relay_available: bool,
    pub web_port: Option<WebPort>,
    pub web_public_url: Option<WebPublicUrl>,
    pub web_trusted_hosts: Option<Vec<String>>,
    pub web_allow_prompts: Option<bool>,
}
type QrIssuer = Arc<dyn Fn() -> Result<work_node_service::QrAuthorization, String> + Send + Sync>;
pub use work_http_component::MobileAuthorization;

type QrReceipts = Arc<dyn Fn(&str) -> Result<serde_json::Value, String> + Send + Sync>;
type ManageInvitations = Arc<
    dyn Fn(work_node_service::InvitationRequest) -> Result<serde_json::Value, String> + Send + Sync,
>;
struct MobileIssuer {
    receipts: QrReceipts,
    invitations: Option<ManageInvitations>,
    issue: QrIssuer,
    issue_relay: Option<QrIssuer>,
    cert_sha256: String,
    tunnel: Option<Arc<crate::easytier::Tunnel>>,
    pairing: Option<MobilePairing>,
}

struct PreparedSharing {
    discovery: Option<MdnsState>,
    servers: Vec<HttpServer>,
    info: Sharing,
    mobile_issuer: Result<MobileIssuer, String>,
    preference: PathBuf,
    configuration: Configuration,
    attached_settings: Option<attached_web::Settings>,
}

struct OwnedSharing {
    data: PathBuf,
    closed: bool,
    info: Sharing,
    issuer: Option<QrIssuer>,
    mobile_issuer: Result<MobileIssuer, String>,
    control: Option<SharingControl>,
    web_control: Option<SharingControl>,
    attached_web: Option<attached_web::Supervisor>,
    attached_settings: Option<attached_web::Settings>,
    password_verifiers: Vec<PasswordVerifier>,
    discovery: Option<MdnsState>,
    web_preference: PathBuf,
    web_port_file: PathBuf,
    discovery_preference: PathBuf,
    startup_web_port: Result<Option<u16>, String>,
    startup_http_port: u16,
    startup_web_public_url: String,
    preference: Option<PathBuf>,
    configuration_file: PathBuf,
    configuration: Configuration,
    restart_required: bool,
    pending_totp: Option<(Totp, Instant, bool)>,
}
impl OwnedSharing {
    fn update_web_public_url(&mut self, configured: String) {
        let restart_required =
            self.web_control.is_some() && configured != self.startup_web_public_url;
        if let Some(status) = self.info.web_public_url.as_mut() {
            status.configured = configured;
            status.restart_required = restart_required;
        }
    }

    fn snapshot(&self) -> Sharing {
        let mut info = self.info.clone();
        if info.enabled && !info.app_url.is_empty() {
            info.app_cert_sha256 = self
                .mobile_issuer
                .as_ref()
                .ok()
                .map(|issuer| issuer.cert_sha256.clone());
        }
        if let Some(supervisor) = &self.attached_web {
            let (access, port) = supervisor.snapshot();
            info.web = access;
            info.web_allow_prompts = self
                .attached_settings
                .as_ref()
                .map(attached_web::Settings::prompts_enabled);
            if let Some(status) = &mut info.web_port {
                status.listening = port;
            }
        }
        info
    }

    fn reconcile_web(&mut self, enabled: bool) {
        if let (Some(supervisor), Some(settings)) =
            (&mut self.attached_web, &self.attached_settings)
        {
            supervisor.set(enabled, Ok(settings.clone()));
        }
    }
}

static SHARING: OnceLock<Mutex<OwnedSharing>> = OnceLock::new();
pub fn sharing() -> Sharing {
    SHARING
        .get()
        .and_then(|s| s.lock().ok())
        .map(|s| s.snapshot())
        .unwrap_or_default()
}
pub fn configuration() -> (Option<Configuration>, bool) {
    SHARING
        .get()
        .and_then(|s| s.lock().ok())
        .map_or((None, false), |s| {
            (Some(s.configuration.clone()), s.restart_required)
        })
}
#[allow(
    clippy::too_many_lines,
    reason = "Keep sharing validation and persisted state updates under one lock"
)]
pub fn configure(request: Configure) -> Result<(), String> {
    let mut state = SHARING
        .get()
        .ok_or("节点尚未准备好")?
        .lock()
        .map_err(|_| "共享状态不可用")?;
    let password_changed = request.new_password.is_some();
    let configuration_changed = request.configuration.is_some();
    let web_public_url_changed = request.web_public_url.is_some();
    let web_trusted_hosts_changed = request.web_trusted_hosts.is_some();
    let web_allow_prompts = request.web_allow_prompts;
    if let Some(enabled) = web_allow_prompts {
        let settings = state
            .attached_settings
            .as_ref()
            .filter(|_| state.attached_web.is_some())
            .ok_or("当前 Web 入口不支持从浏览器发送消息。")?;
        if enabled && settings.password_digest.is_none() && !password_changed {
            return Err("请先保存共享密码，再允许浏览器发送消息。".into());
        }
    }
    let login_code_changed = request.login_code_required.is_some();
    let device_name_changed = request.device_name.is_some();
    if device_name_changed && state.info.device_name.is_none() {
        return Err("本机节点目前无法设置设备名称。".into());
    }
    if login_code_changed && state.control.is_none() {
        return Err("请先启动本机协同节点".into());
    }
    if web_public_url_changed
        && state
            .info
            .web_public_url
            .as_ref()
            .is_none_or(|status| status.overridden)
    {
        return Err("Web 公网地址由 RPI_WORK_WEB_PUBLIC_URL 指定或当前不可配置。".into());
    }
    let enrollment = if request.login_code_required == Some(true) {
        let totp = state
            .pending_totp
            .as_ref()
            .filter(|(_, expires, replace)| {
                Instant::now() < *expires && state.info.login_code_required == Some(*replace)
            })
            .map(|(totp, _, _)| totp)
            .ok_or("请重新生成验证器绑定二维码")?;
        let code = request
            .enrollment_code
            .as_deref()
            .ok_or("请输入验证器上的 6 位验证码")?;
        let step = totp.verify(code).ok_or("验证码无效或已过期，请重试")?;
        Some((totp.secret(), step))
    } else {
        None
    };
    let saved = configuration::save_with_totp(
        &state.configuration_file,
        request,
        enrollment.map(|pair| pair.0),
    )?;
    if device_name_changed {
        state.info.device_name = Some(saved.device_name.unwrap_or_default());
        if let Some(discovery) = &state.discovery {
            discovery.publish_name(&state.info);
        }
    }
    if web_public_url_changed {
        state.update_web_public_url(saved.web_public_url.unwrap_or_default());
    }
    if web_trusted_hosts_changed {
        let trusted_hosts = &mut state.info.web_trusted_hosts;
        trusted_hosts.clone_from(&saved.web_trusted_hosts);
        if let Some(settings) = &mut state.attached_settings {
            settings.trusted_hosts = saved.web_trusted_hosts.unwrap_or_default();
        }
    }
    if let Some(digest) = saved.password_digest.filter(|_| password_changed) {
        if let Some(settings) = &mut state.attached_settings {
            settings.password_digest = Some(digest);
        }
        for verifier in &state.password_verifiers {
            verifier.replace(digest);
        }
        // The regular and App TLS listeners share one access epoch. The Web
        // listener owns a separate epoch. Both also fence prior QR tickets.
        for control in state.control.iter().chain(&state.web_control) {
            control.revoke_access();
        }
        state.info.password.clear();
        state.info.password_configured = Some(true);
    }
    if let Some(enabled) = web_allow_prompts
        && let Some(settings) = &mut state.attached_settings
    {
        settings.allow_prompts = enabled;
    }
    if password_changed || web_trusted_hosts_changed || web_allow_prompts.is_some() {
        let enabled = state.snapshot().web.enabled;
        state.reconcile_web(enabled);
    }
    if login_code_changed && let Some(control) = &state.control {
        let totp = enrollment.map(|(secret, step)| {
            let mut totp = Totp::new(secret);
            totp.consume(step);
            totp
        });
        control.set_totp(totp);
        state.pending_totp = None;
        state.info.login_code_required = Some(saved.totp_secret.is_some());
    }
    if let Some(saved) = saved.configuration.filter(|_| configuration_changed) {
        state.restart_required |= saved != state.configuration;
        state.configuration = saved;
    }
    Ok(())
}
pub(crate) fn begin_two_factor_setup(replace: bool) -> Result<String, String> {
    let mut state = SHARING
        .get()
        .ok_or("节点尚未准备好")?
        .lock()
        .map_err(|_| "共享状态不可用")?;
    if state.control.is_none() || state.info.login_code_required != Some(replace) {
        return Err("两步验证状态已变化，请刷新后重试".into());
    }
    let totp = Totp::generate()?;
    let uri = totp.provisioning_uri();
    state.pending_totp = Some((totp, Instant::now() + Duration::from_secs(300), replace));
    Ok(uri)
}

/// The owner-only action. Remote/Web clients cannot change this policy.
pub fn set_shared(enabled: bool) -> Result<Sharing, String> {
    change_sharing(enabled, false)
}

pub(crate) fn close_collaboration() -> Result<(), String> {
    change_sharing(false, true).map(|_| ())
}

fn change_sharing(enabled: bool, retire: bool) -> Result<Sharing, String> {
    let mut state = SHARING
        .get()
        .ok_or("桌面 HTTP 尚未准备好")?
        .lock()
        .map_err(|_| "共享状态不可用")?;
    let control = state
        .control
        .clone()
        .ok_or("桌面 HTTP 入口不可用，请检查监听配置")?;
    if enabled && state.closed {
        return Err("本机协同已关闭，重启后可重新启用。".into());
    }
    let path = state.preference.as_ref().ok_or("共享设置不可用")?;
    preference::save(path, enabled)?;
    control.set_enabled(enabled);
    state.info.enabled = control.enabled();
    update_discovery(&mut state);
    update_mobile_tunnel(&mut state.mobile_issuer, enabled);
    if retire {
        // set_enabled holds the same epoch barrier as ticket redemption.
        // No in-flight issuer can populate the replacement private network.
        state.closed = true;
        if let Ok(issuer) = &state.mobile_issuer
            && let Some(pairing) = &issuer.pairing
        {
            pairing.registry.revoke_all()?;
        }
        crate::easytier::retire_network(&state.data)
            .map_err(|e| format!("连接已暂停，永久撤销未完成。请重试。{e}"))?;
    }
    Ok(state.info.clone())
}
fn update_discovery(state: &mut OwnedSharing) {
    state.info.warning.clear();
    if let Some(discovery) = state.discovery.as_mut() {
        discovery.publish_name(&state.info);
        if let Err(error) =
            discovery.set_enabled(state.info.enabled && state.info.discovery_enabled == Some(true))
        {
            state.info.warning = format!("局域网节点发现不可用：{error}");
        }
    }
}
pub fn set_discovery_enabled(enabled: bool) -> Result<(), String> {
    let mut state = SHARING
        .get()
        .ok_or("节点尚未准备好")?
        .lock()
        .map_err(|_| "共享状态不可用")?;
    preference::save(&state.discovery_preference, enabled)?;
    state.info.discovery_enabled = Some(enabled);
    update_discovery(&mut state);
    Ok(())
}
pub fn set_web_port(port: Option<u16>) -> Result<(), String> {
    let mut state = SHARING
        .get()
        .ok_or("节点尚未准备好")?
        .lock()
        .map_err(|_| "Web 状态不可用")?;
    let status = state.info.web_port.as_ref().ok_or("Web 端口不可配置")?;
    if status.overridden {
        return Err("Web 端口由 RPI_WORK_WEB_LISTEN_PORT 指定。".into());
    }
    if port == Some(0) {
        return Err("请输入 1 到 65535 之间的端口。".into());
    }
    save_web_port(&state.web_port_file, port)?;
    let restart_required =
        state.attached_settings.is_none() && state.startup_web_port.as_ref() != Ok(&port);
    let main_port = state.startup_http_port;
    if let Some(settings) = &mut state.attached_settings {
        settings.port = web_listen_port(main_port, Ok(port));
        let enabled = state.snapshot().web.enabled;
        state.reconcile_web(enabled);
    }
    if let Some(status) = state.info.web_port.as_mut() {
        status.configured = port;
        status.restart_required = restart_required;
    }
    Ok(())
}

pub fn set_web_enabled(enabled: bool) -> Result<Sharing, String> {
    let mut state = SHARING
        .get()
        .ok_or("节点尚未准备好")?
        .lock()
        .map_err(|_| "Web 状态不可用")?;
    if state.attached_web.is_some() {
        preference::save(&state.web_preference, enabled)?;
        state.reconcile_web(enabled);
        return Ok(state.snapshot());
    }
    let control = state
        .web_control
        .clone()
        .ok_or_else(|| format!("Web 入口不可用。{}", state.info.web.status))?;
    preference::save(&state.web_preference, enabled)?;
    control.set_enabled(enabled);
    state.info.web.enabled = control.enabled();
    Ok(state.info.clone())
}

/// Explicit desktop-owner delegation; never exported as an HTTP policy handle.
pub fn issue_qr_authorization() -> Result<work_node_service::QrAuthorization, String> {
    let state = SHARING
        .get()
        .ok_or("桌面 HTTP 尚未准备好")?
        .lock()
        .map_err(|_| "共享状态不可用")?;
    if !state.info.listening || !state.info.enabled {
        return Err("请先开启这台电脑的共享".into());
    }
    state.issuer.as_ref().ok_or("桌面授权入口不可用")?()
}

/// Issue a ticket for the configured App HTTPS origin from the in-process owner.
pub fn issue_mobile_authorization(address: &str) -> Result<MobileAuthorization, String> {
    issue_mobile_authorization_with_relay(address, false)
}

pub fn issue_mobile_authorization_with_relay(
    address: &str,
    allow_relay: bool,
) -> Result<MobileAuthorization, String> {
    let state = SHARING
        .get()
        .ok_or("App TLS 入口不可用：本机节点尚未准备好")?
        .lock()
        .map_err(|_| "共享状态不可用")?;
    state.mobile_issuer.as_ref().map_err(Clone::clone)?;
    if state.info.app_url.is_empty() {
        return Err(state.info.address_hint.clone());
    }
    if address::mobile_https_origin(address)?.0 != state.info.app_url {
        return Err("App 授权地址必须与本机配置的 App HTTPS 地址一致".into());
    }
    if !state.info.enabled {
        return Err("请先开启这台电脑的共享".into());
    }
    let issuer = state.mobile_issuer.as_ref().map_err(Clone::clone)?;
    let issue = if allow_relay {
        issuer
            .issue_relay
            .as_ref()
            .ok_or("本机未启用 EasyTier 异地连接")?
    } else {
        &issuer.issue
    };
    let grant = issue()?;
    Ok(MobileAuthorization {
        ticket: grant.ticket,
        expires_at: grant.expires_at,
        node_id: grant.node_id,
        cert_sha256: issuer.cert_sha256.clone(),
        allow_relay,
        bridge: issuer
            .pairing
            .as_ref()
            .filter(|_| allow_relay)
            .map(|pairing| pairing.route.clone()),
    })
}

pub(crate) fn qr_receipt(id: &str) -> Result<serde_json::Value, String> {
    let receipts = SHARING
        .get()
        .and_then(|s| s.lock().ok())
        .and_then(|s| Some(s.mobile_issuer.as_ref().ok()?.receipts.clone()))
        .ok_or("App TLS 未就绪")?;
    receipts(id)
}

pub(crate) fn manage_invitations(args: serde_json::Value) -> Result<serde_json::Value, String> {
    let request = serde_json::from_value(args).map_err(|_| "无效的分享邀请操作")?;
    let manage = SHARING
        .get()
        .and_then(|state| state.lock().ok())
        .and_then(|state| state.mobile_issuer.as_ref().ok()?.invitations.clone())
        .ok_or("请先在电脑上配置跨网配对")?;
    manage(request)
}

pub(crate) fn relay_credentials(revoke: Option<&str>) -> Result<serde_json::Value, String> {
    let (registry, tunnel) = SHARING
        .get()
        .and_then(|s| s.lock().ok())
        .and_then(|state| {
            let issuer = state.mobile_issuer.as_ref().ok()?;
            Some((
                issuer.pairing.as_ref().map(|p| p.registry.clone()),
                issuer.tunnel.clone(),
            ))
        })
        .ok_or("App TLS 未就绪")?;
    mobile_pairing::devices(registry.as_deref(), tunnel.as_deref(), revoke)
}

fn update_mobile_tunnel(issuer: &mut Result<MobileIssuer, String>, enabled: bool) {
    let Ok(issuer) = issuer else { return };
    if let Some(pairing) = &mut issuer.pairing {
        pairing.set_enabled(enabled);
    }
    if let Some(tunnel) = &issuer.tunnel {
        if enabled {
            if let Err(error) = tunnel.start() {
                eprintln!("{error}");
            }
        } else {
            tunnel.stop();
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep startup state and its failure fallback initialized together"
)]
pub(crate) fn start(
    client: &NodeConnection,
    data: &Path,
    options: &LaunchOverrides,
    collaboration: bool,
    desktop: bool,
) -> Vec<HttpServer> {
    let web_port_file = data.join("web-port.json");
    let discovery_preference = data.join("discovery-sharing.json");
    let startup_web_port = read_web_port(&web_port_file);
    let mut web_port = WebPort {
        configured: startup_web_port.as_ref().copied().unwrap_or_default(),
        overridden: std::env::var_os("RPI_WORK_WEB_LISTEN_PORT").is_some(),
        ..WebPort::default()
    };
    let result = prepare(
        client,
        data,
        options,
        startup_web_port.clone(),
        collaboration,
        desktop,
    );
    match result {
        Ok(PreparedSharing {
            mut discovery,
            servers,
            mut info,
            mut mobile_issuer,
            preference,
            configuration,
            attached_settings,
        }) => {
            update_mobile_tunnel(&mut mobile_issuer, info.enabled);
            info.relay_available = mobile_issuer
                .as_ref()
                .is_ok_and(|issuer| issuer.issue_relay.is_some());
            let control = sharing_control(servers.first(), info.listening);
            let web_control = sharing_control(servers.last(), info.web.listening);
            if collaboration && !options.strict_security_mode {
                start_saved_discovery(discovery.as_mut(), &mut info, &discovery_preference);
            }
            web_port.listening = servers
                .last()
                .filter(|_| info.web.listening)
                .map(|server| server.address().port());
            info.web_port = Some(web_port);
            let web_preference = data.join("web-sharing.json");
            let (attached_web, web_enabled) = if attached_settings.is_some() {
                match attached_web::Supervisor::new(client.clone(), info.node_id.clone()) {
                    Ok(supervisor) => {
                        let enabled = match preference::load(&web_preference) {
                            Ok(enabled) => enabled,
                            Err(error) => {
                                info.web.status = error;
                                false
                            }
                        };
                        (Some(supervisor), enabled)
                    }
                    Err(error) => {
                        info.web.status = error;
                        (None, false)
                    }
                }
            } else {
                (None, false)
            };
            let state = OwnedSharing {
                data: data.to_owned(),
                closed: false,
                issuer: servers
                    .first()
                    .filter(|_| info.listening && !options.strict_security_mode)
                    .map(HttpServer::qr_authorization_issuer),
                mobile_issuer,
                startup_web_public_url: info
                    .web_public_url
                    .as_ref()
                    .map(|status| status.configured.clone())
                    .unwrap_or_default(),
                info,
                control,
                web_control,
                attached_web,
                attached_settings,
                password_verifiers: servers
                    .iter()
                    .filter_map(HttpServer::password_verifier)
                    .collect(),
                discovery,
                web_preference,
                web_port_file,
                discovery_preference,
                startup_web_port,
                preference: Some(preference),
                configuration_file: data.join("http-component.json"),
                startup_http_port: configuration.port,
                configuration,
                restart_required: false,
                pending_totp: None,
            };
            let _ = SHARING.set(Mutex::new(state));
            if web_enabled
                && let Some(state) = SHARING.get()
                && let Ok(mut state) = state.lock()
            {
                state.reconcile_web(true);
            }
            servers
        }
        Err(error) => {
            let mobile_error = format!("App TLS 入口不可用：{error}");
            let _ = SHARING.set(Mutex::new(OwnedSharing {
                data: data.to_owned(),
                closed: false,
                info: Sharing {
                    status: error.clone(),
                    address_hint: mobile_error.clone(),
                    web: work_http_component::WebAccess {
                        status: error,
                        ..Default::default()
                    },
                    ..Sharing::default()
                },
                control: None,
                web_control: None,
                attached_web: None,
                attached_settings: None,
                startup_http_port: 0,
                password_verifiers: Vec::new(),
                discovery: None,
                web_preference: data.join("web-sharing.json"),
                web_port_file,
                discovery_preference,
                startup_web_port,
                startup_web_public_url: String::new(),
                issuer: None,
                mobile_issuer: Err(mobile_error),
                preference: None,
                configuration_file: data.join("http-component.json"),
                configuration: load_sharing_configuration(data),
                restart_required: false,
                pending_totp: None,
            }));
            Vec::new()
        }
    }
}

fn sharing_control(server: Option<&HttpServer>, listening: bool) -> Option<SharingControl> {
    server
        .filter(|_| listening)
        .map(HttpServer::sharing_control)
}

fn start_saved_discovery(discovery: Option<&mut MdnsState>, info: &mut Sharing, path: &Path) {
    let preference = match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        _ => preference::load(path),
    };
    let enabled = preference == Ok(true);
    info.discovery_enabled = Some(enabled);
    if let Some(discovery) = discovery {
        discovery.publish_name(info);
        if let Err(error) = discovery.set_enabled(info.enabled && enabled) {
            info.warning = format!("局域网节点发现不可用：{error}");
        }
    }
    if let Err(error) = preference {
        info.warning = error;
    }
}

fn load_sharing_configuration(data: &Path) -> Configuration {
    configuration::load(&data.join("http-component.json"))
        .ok()
        .flatten()
        .and_then(|saved| saved.configuration)
        .unwrap_or_default()
}

pub(crate) fn node_identity(data: &Path) -> Result<String, String> {
    let identity = data.join("node-id");
    if identity.exists() {
        return std::fs::read_to_string(&identity)
            .map(|id| id.trim().to_owned())
            .map_err(|_| "cannot read node identity".into());
    }
    let id = work_node_service::random_secret()?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&identity)
        .map_err(|_| "cannot create node identity")?;
    file.write_all(id.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| "cannot save node identity")?;
    Ok(id)
}

#[allow(clippy::too_many_lines)] // Validate configuration before publishing a single owner listener.
fn prepare(
    client: &NodeConnection,
    data: &Path,
    options: &LaunchOverrides,
    saved_web_port: Result<Option<u16>, String>,
    collaboration: bool,
    desktop: bool,
) -> Result<PreparedSharing, String> {
    let workspace = client;
    let saved = configuration::load(&data.join("http-component.json"))?;
    let saved_configuration = saved
        .as_ref()
        .and_then(|saved| saved.configuration.as_ref());
    let bind = options
        .bind
        .map(|v| v.to_string())
        .or_else(|| saved_configuration.map(|config| config.bind.clone()))
        .or_else(|| std::env::var("RPI_WORK_HTTP_BIND").ok())
        .unwrap_or_else(|| address::DEFAULT_BIND.to_string())
        .parse::<IpAddr>()
        .map_err(|_| "RPI_WORK_HTTP_BIND must be an IP address")?;
    let port = options
        .port
        .map(|v| v.to_string())
        .or_else(|| saved_configuration.map(|config| config.port.to_string()))
        .or_else(|| std::env::var("RPI_WORK_HTTP_PORT").ok())
        .unwrap_or_else(|| "13031".into())
        .parse::<u16>()
        .map_err(|_| "invalid RPI_WORK_HTTP_PORT")?;
    let (password, explicit_password) = match options
        .password
        .clone()
        .ok_or(std::env::VarError::NotPresent)
        .or_else(|_| std::env::var("RPI_WORK_HTTP_PASSWORD"))
        .or_else(|_| std::env::var("RPI_HTTP_PASSWORD"))
    {
        Ok(value) if value.is_empty() => return Err("HTTP password must not be empty".into()),
        Ok(value) => (value, true),
        Err(_) => (work_node_service::random_secret()?, false),
    };
    let mut allowed_hosts: Vec<String> = std::env::var("RPI_WORK_HTTP_ALLOWED_HOSTS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let public_override = if collaboration && !options.strict_security_mode {
        match saved_configuration {
            Some(config) => (!config.public_url.is_empty()).then(|| config.public_url.clone()),
            None => std::env::var("RPI_WORK_HTTP_PUBLIC_URL").ok(),
        }
    } else {
        None
    };
    let public_url = match public_override {
        Some(value) => {
            let (url, authority) = work_node_service::public_address(&value)?;
            if bind.is_loopback()
                && std::env::var("RPI_WORK_HTTP_ALLOWED_HOSTS")
                    .unwrap_or_default()
                    .is_empty()
            {
                return Err("局域网分享需显式配置监听地址，或为同源反向代理配置 RPI_WORK_HTTP_ALLOWED_HOSTS".into());
            }
            allowed_hosts.push(authority);
            url
        }
        None => String::new(),
    };
    let node_id = node_identity(data)?;
    let preference_file = data.join("sharing.json");
    let (enabled, preference_warning) = if collaboration {
        match preference::load(&preference_file) {
            Ok(enabled) => (enabled, String::new()),
            Err(warning) => (false, warning),
        }
    } else {
        (false, String::new())
    };
    let selected_assets = options
        .assets
        .clone()
        .or_else(|| std::env::var_os("RPI_WORK_HTTP_ASSETS").map(PathBuf::from));
    let assets = selected_assets;
    let web_port = match std::env::var("RPI_WORK_HTTP_WEB_PORT") {
        Ok(value) if !value.trim().is_empty() => Some(
            value
                .parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .ok_or("RPI_WORK_HTTP_WEB_PORT must be a nonzero port")?,
        ),
        _ => None,
    };
    let routed_ip = address::routed_lan_ipv4();
    let legacy_address = address::suggest_remote(
        (!public_url.is_empty()).then_some(public_url.as_str()),
        SocketAddr::new(bind, port),
        None,
        routed_ip,
    )?;
    if let Some(host) = &legacy_address.direct_host {
        allowed_hosts.push(host.clone());
    }
    if bind.is_unspecified() && bind.is_ipv4() {
        // Preserve the same-origin dev proxy and local diagnostics when the
        // default listener expands from loopback to LAN. No wildcard Hosts.
        allowed_hosts.push(format!("127.0.0.1:{port}"));
        allowed_hosts.push(format!("localhost:{port}"));
    }
    let legacy_web = assets.is_some() || web_port.is_some();
    let web_config = ServerConfig {
        bind: SocketAddr::new(bind, port),
        password: password.clone(),
        allowed_hosts,
        node_id: node_id.clone(),
        assets: assets.clone(),
        web_proxy: web_port.is_some(),
        allow_sharing: enabled,
    };
    let mut config = web_config.clone();
    config.assets = None;
    config.web_proxy = false;
    if desktop && collaboration && saved_configuration.is_some() && !public_url.is_empty() {
        mdns::allow_direct_lan(&mut config, &public_url, routed_ip);
    }
    let password_digest = saved
        .as_ref()
        .and_then(|s| s.password_digest)
        .filter(|_| options.password.is_none());
    let totp_secret = saved.as_ref().and_then(|saved| saved.totp_secret);
    let login_code_required = totp_secret.is_some();
    let sharing = SharingControl::new(enabled);
    sharing.set_totp(totp_secret.map(Totp::new));
    let remote = (collaboration && !options.strict_security_mode).then(|| {
        HttpServer::start_collaboration(
            workspace.clone(),
            config.clone(),
            password_digest,
            sharing.clone(),
            allow_project_file_writes(),
        )
    });
    let legacy_address = if let Some(Ok(server)) = &remote
        && port == 0
    {
        address::suggest_remote(
            (!public_url.is_empty()).then_some(public_url.as_str()),
            SocketAddr::new(bind, server.address().port()),
            None,
            routed_ip,
        )?
    } else {
        legacy_address
    };
    let (mut status, mut bound_address) = match &remote {
        Some(Ok(server)) => (
            format!(
                "桌面 HTTP · {} · 与本机 RPC 共用会话和运行任务",
                server.address()
            ),
            format!("http://{}/", server.address()),
        ),
        Some(Err(error)) => (error.clone(), String::new()),
        None => (String::new(), String::new()),
    };
    let web_override = std::env::var("RPI_WORK_WEB_PUBLIC_URL").ok();
    let configured_web_url = web_override.as_deref().or_else(|| {
        saved
            .as_ref()
            .and_then(|saved| saved.web_public_url.as_deref())
    });
    let attached_settings = (desktop && !legacy_web).then(|| attached_web::Settings {
        bind,
        port: web_listen_port(port, saved_web_port.clone()),
        password_digest,
        allow_prompts: saved
            .as_ref()
            .and_then(|saved| saved.web_allow_prompts)
            .unwrap_or_else(|| std::env::var("RPI_WORK_WEB_ALLOW_PROMPTS").as_deref() == Ok("1")),
        trusted_hosts: saved
            .as_ref()
            .and_then(|saved| saved.web_trusted_hosts.clone())
            .unwrap_or_default(),
    });
    // Bind explicit legacy Web first so the default App port cannot displace it.
    let web_result = legacy_web.then(|| {
        prepare_web(
            client,
            data,
            web_config,
            password_digest,
            web_port,
            saved_web_port,
            configured_web_url,
        )
    });
    let discovery = remote
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(|server| {
            MdnsState::new(
                client.remote_operations().owner_epoch().to_owned(),
                server,
                &config,
                routed_ip,
            )
        });
    let mobile_result = collaboration.then(|| {
        if let Some(Err(error)) = &remote {
            return Err(error.clone());
        }
        prepare_mobile(
            client,
            data,
            config,
            password_digest,
            sharing,
            routed_ip,
            options.private_pairing.as_ref(),
        )
    });
    let listening = if options.strict_security_mode {
        match &mobile_result {
            Some(Ok((server, ..))) => {
                status = format!("协同 HTTPS · {} · 严格安全模式", server.address());
                bound_address = format!("https://{}/", server.address());
                true
            }
            Some(Err(error)) => {
                status = format!("协同 HTTPS 入口不可用：{error}");
                false
            }
            None => false,
        }
    } else {
        matches!(&remote, Some(Ok(_)))
    };
    let mut servers: Vec<_> = remote.and_then(Result::ok).into_iter().collect();
    let (app_url, address_hint, mobile_issuer) = match mobile_result {
        Some(Ok((server, url, issuer))) => {
            servers.push(server);
            let hint = if url.is_empty() {
                "未找到可用于 App TLS 的局域网地址，请配置 RPI_WORK_APP_TLS_PUBLIC_URL。"
            } else {
                "App 授权使用独立的 HTTPS 入口，请确认手机可以访问该地址。"
            };
            (url, hint.into(), Ok(issuer))
        }
        Some(Err(error)) => {
            let error = format!("App TLS 入口不可用：{error}");
            (String::new(), error.clone(), Err(error))
        }
        None => (String::new(), String::new(), Err("请先启用本机协同".into())),
    };
    let web = match web_result {
        Some(Ok((server, web))) => {
            servers.push(server);
            web
        }
        Some(Err(status)) => WebAccess {
            status,
            ..WebAccess::default()
        },
        None => WebAccess::default(),
    };
    Ok(PreparedSharing {
        discovery,
        servers,
        info: Sharing {
            listening,
            enabled: listening && enabled,
            login_code_required: listening.then_some(login_code_required),
            device_name: collaboration.then(|| {
                saved
                    .as_ref()
                    .and_then(|saved| saved.device_name.clone())
                    .unwrap_or_default()
            }),
            status,
            warning: preference_warning,
            public_url: if options.strict_security_mode {
                app_url.clone()
            } else if collaboration {
                legacy_address.url
            } else {
                String::new()
            },
            app_url,
            address_hint,
            password,
            password_configured: Some(explicit_password || password_digest.is_some()),
            address: bound_address,
            node_id,
            web_hosted: legacy_web || attached_settings.is_some(),
            web,
            web_trusted_hosts: desktop.then(|| {
                saved
                    .as_ref()
                    .and_then(|saved| saved.web_trusted_hosts.clone())
                    .unwrap_or_default()
            }),
            web_public_url: Some(WebPublicUrl {
                configured: configured_web_url.unwrap_or_default().to_owned(),
                overridden: web_override.is_some(),
                restart_required: false,
            }),
            ..Sharing::default()
        },
        mobile_issuer,
        attached_settings,
        preference: preference_file,
        configuration: Configuration {
            bind: bind.to_string(),
            port,
            public_url,
        },
    })
}

fn allow_project_file_writes() -> bool {
    std::env::var("RPI_WORK_REMOTE_PROJECT_FILE_WRITES").as_deref() == Ok("1")
}

fn prepare_mobile(
    client: &NodeConnection,
    data: &Path,
    mut config: ServerConfig,
    digest: Option<[u8; 32]>,
    sharing: SharingControl,
    routed_ip: Option<std::net::Ipv4Addr>,
    private_pairing: Option<&Result<PrivatePairingServer, String>>,
) -> Result<(HttpServer, String, MobileIssuer), String> {
    let port = match std::env::var("RPI_WORK_APP_TLS_PORT") {
        Err(std::env::VarError::NotPresent) => 13033,
        value => value
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|port| *port != 0)
            .ok_or("RPI_WORK_APP_TLS_PORT must be a nonzero port")?,
    };
    config.bind.set_port(port);
    let public_url = match std::env::var("RPI_WORK_APP_TLS_PUBLIC_URL") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("RPI_WORK_APP_TLS_PUBLIC_URL must be an HTTPS origin".into());
        }
    };
    let tunnel = if config.bind.ip().is_unspecified() || config.bind.ip().is_loopback() {
        match crate::easytier::Tunnel::configured(data, port) {
            Ok(tunnel) => tunnel,
            Err(error) => {
                eprintln!("{error}");
                None
            }
        }
    } else {
        None
    };
    let origin = address::suggest_mobile_tls(public_url.as_deref(), config.bind, routed_ip)?;
    let mut pairing = match MobilePairing::configured(data, config.bind, private_pairing) {
        Ok(pairing) => pairing,
        Err(error) => {
            eprintln!("跨网配对不可用：{error}");
            None
        }
    };
    let origin = origin.or_else(|| {
        pairing.as_ref().map(|_| {
            let authority = format!("workrpi.invalid:{port}");
            (format!("https://{authority}"), authority)
        })
    });
    let (url, allowed_hosts) = origin.map_or_else(
        || (String::new(), Vec::new()),
        |(url, authority)| (url, vec![authority]),
    );
    config.allowed_hosts = allowed_hosts;
    let identity = MobileTlsIdentity::load_or_create(data)?;
    let cert_sha256 = identity.certificate_sha256().to_owned();
    let server = HttpServer::start_collaboration_tls(
        client.clone(),
        config,
        digest,
        sharing,
        identity,
        allow_project_file_writes(),
    )?;
    let invitations: Option<ManageInvitations> = pairing.as_mut().map(|pairing| {
        pairing.set_target(server.address());
        server.set_device_registry(pairing.registry.clone());
        Arc::new(
            server.configure_invitations(work_node_service::InvitationEndpoint {
                address: url.clone(),
                certificate_sha256: cert_sha256.clone(),
                bridge: work_node_service::InvitationBridge {
                    url: pairing.route.url.clone(),
                    channel: pairing.route.channel.clone(),
                },
            }),
        ) as ManageInvitations
    });
    let tunnel = tunnel.map(Arc::new);
    if let Some(tunnel) = &tunnel {
        let issuer = tunnel.clone();
        let lookup = tunnel.clone();
        server.set_device_callbacks(
            Arc::new(move |model| issuer.issue(model).ok()),
            Arc::new(move |id| lookup.status(id)),
        );
    }
    let issuer = MobileIssuer {
        receipts: Arc::new(server.qr_receipts()),
        invitations,
        issue: server.qr_authorization_issuer(),
        issue_relay: (pairing.is_some() || tunnel.is_some())
            .then(|| server.qr_authorization_issuer_with_relay(true)),
        pairing,
        cert_sha256,
        tunnel,
    };
    Ok((server, url, issuer))
}

fn read_web_port(path: &Path) -> Result<Option<u16>, String> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(metadata) if metadata.is_file() && metadata.len() <= 64 => {}
        _ => return Err("无法读取 Web 端口设置".into()),
    }
    let bytes = std::fs::read(path).map_err(|_| "无法读取 Web 端口设置")?;
    serde_json::from_slice::<Option<u16>>(&bytes)
        .ok()
        .filter(|port| *port != Some(0))
        .ok_or_else(|| "Web 端口设置无效，请重新保存。".into())
}

fn save_web_port(path: &Path, port: Option<u16>) -> Result<(), String> {
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().ok_or("Web 设置目录不可用")?)
        .map_err(|_| "无法保存 Web 端口")?;
    temporary
        .write_all(
            port.map_or_else(|| "null".into(), |port| port.to_string())
                .as_bytes(),
        )
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|_| "无法保存 Web 端口")?;
    temporary.persist(path).map_err(|_| "无法更新 Web 端口")?;
    Ok(())
}

fn web_listen_port(main_port: u16, saved_port: Result<Option<u16>, String>) -> Result<u16, String> {
    match std::env::var("RPI_WORK_WEB_LISTEN_PORT") {
        Ok(port) => port
            .parse::<u16>()
            .map_err(|_| "RPI_WORK_WEB_LISTEN_PORT 无效".into()),
        Err(std::env::VarError::NotUnicode(_)) => Err("RPI_WORK_WEB_LISTEN_PORT 无效".into()),
        Err(std::env::VarError::NotPresent) => match saved_port? {
            Some(port) => Ok(port),
            None if main_port == 0 => Ok(0),
            None => main_port
                .checked_add(1)
                .ok_or_else(|| "Web 端口超出范围，请配置 RPI_WORK_WEB_LISTEN_PORT".into()),
        },
    }
}

fn prepare_web(
    client: &NodeConnection,
    data: &Path,
    mut config: ServerConfig,
    digest: Option<[u8; 32]>,
    proxy_port: Option<u16>,
    saved_port: Result<Option<u16>, String>,
    public_url: Option<&str>,
) -> Result<(HttpServer, work_http_component::WebAccess), String> {
    let port = web_listen_port(config.bind.port(), saved_port)?;
    config.bind.set_port(port);
    // Each entrance has its own origin allowlist and authentication epoch.
    config.allowed_hosts = vec![format!("localhost:{port}"), format!("127.0.0.1:{port}")];
    let suggestion = address::suggest(
        public_url,
        config.bind,
        config.assets.is_some(),
        proxy_port,
        address::routed_lan_ipv4(),
    )?;
    if let Some(host) = &suggestion.direct_host {
        config.allowed_hosts.push(host.clone());
    }
    if let Some(url) = public_url {
        config
            .allowed_hosts
            .push(work_node_service::public_address(url)?.1);
    }
    let (enabled, warning) = match preference::load(&data.join("web-sharing.json")) {
        Ok(value) => (value, String::new()),
        Err(error) => (false, error),
    };
    config.allow_sharing = enabled;
    let bind = config.bind;
    let server = HttpServer::start_web(client.clone(), config, digest)?;
    let url = if proxy_port.is_some() || public_url.is_some() {
        suggestion.url
    } else if bind.ip().is_loopback() {
        format!("http://{}/", server.address())
    } else if port == 0 {
        address::suggest(
            None,
            server.address(),
            true,
            None,
            address::routed_lan_ipv4(),
        )?
        .url
    } else {
        suggestion.url
    };
    Ok((
        server,
        work_http_component::WebAccess {
            listening: true,
            enabled,
            starting: false,
            url,
            status: warning,
        },
    ))
}

/// Stop the child first and hand its control executor back to `LocalGuard` to drain.
pub(crate) fn stop_attached_web() -> Result<Option<HttpServer>, String> {
    let Some(state) = SHARING.get() else {
        return Ok(None);
    };
    let supervisor = {
        let mut state = state.lock().map_err(|_| "Web 状态不可用")?;
        state.attached_settings = None;
        state.attached_web.take()
    };
    supervisor.map_or(Ok(None), attached_web::Supervisor::shutdown)
}

/// Clear published liveness only after the executor and workspace stopped.
pub(crate) fn mark_stopped() {
    if let Some(state) = SHARING.get() {
        if let Ok(mut state) = state.lock() {
            state.discovery = None;
            state.info.listening = false;
            state.info.enabled = false;
            state.info.web.enabled = false;
            state.info.web.listening = false;
            if let Some(port) = state.info.web_port.as_mut() {
                port.listening = None;
            }
            state.info.status = "HTTP and workspace stopped".into();
            state.control = None;
            state.web_control = None;
            state.issuer = None;
            state.info.app_url.clear();
            state.info.relay_available = false;
            update_mobile_tunnel(&mut state.mobile_issuer, false);
            state.info.address_hint = "App TLS 入口已停止".into();
            state.mobile_issuer = Err(state.info.address_hint.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_port_preferences_can_restore_the_default_and_repair_an_invalid_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("web-port.json");
        assert_eq!(read_web_port(&path).unwrap(), None);
        std::fs::write(&path, "0").unwrap();
        assert!(read_web_port(&path).is_err());
        save_web_port(&path, Some(23841)).unwrap();
        assert_eq!(read_web_port(&path).unwrap(), Some(23841));
        save_web_port(&path, None).unwrap();
        assert_eq!(read_web_port(&path).unwrap(), None);
    }

    #[test]
    fn node_identity_is_persisted_without_an_agent_or_global_environment() {
        let root = tempfile::tempdir().unwrap();
        let first = node_identity(root.path()).unwrap();
        assert_ne!(first, "");
        assert_eq!(node_identity(root.path()).unwrap(), first);
        assert_eq!(
            std::fs::read_to_string(root.path().join("node-id")).unwrap(),
            first
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn stored_node_identity_is_reused_and_unreadable_identity_is_not_replaced() {
        let root = tempfile::tempdir().unwrap();
        let identity = root.path().join("node-id");
        std::fs::write(&identity, "existing-id\n").unwrap();
        assert_eq!(node_identity(root.path()).unwrap(), "existing-id");
        assert_eq!(std::fs::read_to_string(&identity).unwrap(), "existing-id\n");
        std::fs::remove_file(&identity).unwrap();
        std::fs::create_dir(&identity).unwrap();
        assert!(node_identity(root.path()).is_err());
        assert!(identity.is_dir());
    }
}
