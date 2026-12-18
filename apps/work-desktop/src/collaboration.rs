//! The connected node and credential-free nearby discovery.

use std::{sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt, App, ClipboardItem, Context, CursorStyle, Div, Entity, EntityId,
    FocusHandle, Focusable, FontWeight, SharedString, Stateful, Task, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use work_host::node_client::{self, DiscoveredNode};
use work_viewmodel::connection::normalize_address;

use super::{Shell, node_share::Qr, workbench::Workbench};
use crate::data::{AbortRead, Node};
use crate::icons::{icon, remote_node_icon};
use work_host::setup::WebExtension;

#[path = "collaboration_pages.rs"]
mod pages;
pub(super) use pages::Page;
#[path = "collaboration_signaling.rs"]
mod signaling;

#[derive(Default)]
pub(super) struct Panel {
    page: Page,
    revoke_id: Option<String>,
    password_confirmation: Option<Entity<InputState>>,
    connections: Option<ConnectionList>,
    remote_health: RemoteHealth,
    health_requested: Arc<tokio::sync::Notify>,
    health_poll: Option<Task<()>>,
    discovery: Option<Task<()>>,
    relay_pending: Option<Task<()>>,
    relay_devices: Option<Result<Vec<crate::data::RelayDevice>, String>>,
    stopped: bool,
    nearby: Option<Result<Vec<DiscoveredNode>, String>>,
    web_extension: Option<Result<WebExtension, String>>,
    web_check: Option<Task<()>>,
    web_install: Option<Task<()>>,
    web_install_error: Option<String>,
    web_change: Option<bool>,
    client_check: Option<Task<()>>,
    client_ready: bool,
    client_installed: bool,
    client_install: Option<Task<()>>,
    client_install_error: Option<String>,
    copied: Option<String>,
    local: Option<work_host::http::Sharing>,
    local_pending: Option<Task<()>>,
    setup_pending: Option<Task<()>>,
    setup_result: Option<Result<(), String>>,
    local_error: Option<String>,
    modal: Option<(Modal, FocusHandle)>,
    port_notice: Option<String>,
    sharing_settings_result: Option<Result<&'static str, String>>,
    sharing_settings_notice: Option<&'static str>,
    web_trusted_hosts_input: Option<Entity<InputState>>,
    device_name_input: Option<Entity<InputState>>,
    signaling: Option<signaling::SignalingSettings>,
    signaling_changed: bool,
    login_code_required: Option<bool>,
    rebind_authenticator: bool,
    authenticator_setup: Option<AuthenticatorSetup>,
    enrollment_code: Option<Entity<InputState>>,
    login_code_task: Option<Task<()>>,
    enrollment_expiry: Option<Task<()>>,
}

#[derive(Default)]
struct RemoteHealth {
    online: bool,
    revision: u64,
}

impl RemoteHealth {
    fn observe(&mut self, online: bool, expected: u64) -> bool {
        if self.revision != expected {
            return false;
        }
        self.revision = self.revision.wrapping_add(1);
        std::mem::replace(&mut self.online, online) != online
    }
}

struct AuthenticatorSetup {
    qr: Qr,
    uri: String,
    key: String,
    copied: Option<AuthenticatorField>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthenticatorField {
    Key,
    Uri,
}

impl AuthenticatorSetup {
    fn new(uri: String) -> Result<Self, String> {
        let invalid = "本机节点返回了无效的验证器配置";
        let url = reqwest::Url::parse(&uri).map_err(|_| invalid)?;
        let key = url
            .query_pairs()
            .find(|(name, _)| name == "secret")
            .map(|(_, key)| key.into_owned())
            .filter(|key| {
                !key.is_empty()
                    && key
                        .bytes()
                        .all(|byte| matches!(byte, b'A'..=b'Z' | b'2'..=b'7'))
            })
            .ok_or(invalid)?;
        let qr = Qr::encode(&uri).map_err(|_| "无法生成验证器二维码")?;
        Ok(Self {
            qr,
            uri,
            key,
            copied: None,
        })
    }

    fn value(&self, field: AuthenticatorField) -> &str {
        match field {
            AuthenticatorField::Key => &self.key,
            AuthenticatorField::Uri => &self.uri,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionList {
    Recent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modal {
    DownloadWeb,
    Web,
    SharingPassword,
    TwoFactor,
    TrustedHosts,
    Certificate,
    Revoke,
    Pause,
    StopLocal,
    StopWeb,
    DeviceName,
    Signaling,
}

pub(super) struct OpenNode {
    pub(super) view: Entity<Shell>,
    pub(super) local: bool,
    online: bool,
    pub(super) address: Option<String>,
    identity: Option<String>,
}

fn matches_node(
    address: &str,
    identity: Option<&str>,
    other_address: Option<&str>,
    other_identity: Option<&str>,
) -> bool {
    match (identity, other_identity) {
        (Some(identity), Some(other)) => identity == other,
        _ => other_address == Some(address),
    }
}

fn web_trusted_hosts(value: &str) -> Vec<String> {
    value
        .split([',', '，'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn open_web_session(address: &str, session: &str, cx: &mut App) {
    let Ok(mut url) = reqwest::Url::parse(address) else {
        return;
    };
    url.query_pairs_mut().append_pair("session", session);
    cx.open_url(url.as_ref());
}

fn app_authorization_target(sharing: &work_host::http::Sharing) -> Option<(String, &str)> {
    if !sharing.listening || !sharing.enabled {
        return None;
    }
    let address = normalize_address(&sharing.app_url, true).ok()?;
    let node_id = sharing.node_id.as_str();
    (address.starts_with("https://")
        && !node_id.trim().is_empty()
        && !node_id.chars().any(char::is_control))
    .then_some((address, node_id))
}

pub(super) fn other_nodes(window: &Window, current: Option<EntityId>, cx: &App) -> Vec<OpenNode> {
    let Some(workbench) = Workbench::from_window(window, cx) else {
        return Vec::new();
    };
    let workbench = workbench.read(cx);
    let current = current.unwrap_or_else(|| workbench.active().entity_id());
    let mut nodes = workbench
        .nodes()
        .iter()
        .filter(|view| view.entity_id() != current)
        .filter_map(|view| {
            let shell = view.read(cx);
            let local = shell.node.as_ref()?.is_local();
            Some(OpenNode {
                view: view.clone(),
                local,
                online: shell.remote_online(),
                address: shell.collaboration_address(),
                identity: shell.collaboration_identity().map(str::to_owned),
            })
        })
        .collect::<Vec<_>>();
    nodes.sort_by(|a, b| (!a.local, &a.address).cmp(&(!b.local, &b.address)));
    nodes
}

pub(super) fn find_open_node(
    address: &str,
    identity: Option<&str>,
    window: &Window,
    cx: &Context<Shell>,
) -> Option<Entity<Shell>> {
    other_nodes(window, Some(cx.entity_id()), cx)
        .into_iter()
        .find(|node| {
            matches_node(
                address,
                identity,
                node.address.as_deref(),
                node.identity.as_deref(),
            )
        })
        .map(|node| node.view)
}

impl Shell {
    pub(super) fn start_remote_health(&mut self, cx: &mut Context<Self>) {
        if self.node.as_ref().is_none_or(Node::is_local) {
            return;
        }
        self.collaboration.health_requested = Arc::default();
        self.observe_remote_health(true, self.remote_health_revision(), cx);
        let background = cx.background_executor().clone();
        let requested = Arc::clone(&self.collaboration.health_requested);
        self.collaboration.health_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(interval) = this.read_with(cx, |shell, _| {
                    let seconds = match (shell.remote_online(), shell.runtime.frame.as_ref()) {
                        (false, _) => 2,
                        (true, Some(frame))
                            if frame.projection.connection
                                == work_core::ConnectionState::Online =>
                        {
                            10
                        }
                        (true, _) => 4,
                    };
                    Duration::from_secs(seconds)
                }) else {
                    break;
                };
                futures_util::future::select(
                    background.timer(interval),
                    Box::pin(requested.notified()),
                )
                .await;
                let Ok(Some((read, revision))) = this.update(cx, |shell, _| {
                    let node = shell.node.as_ref().filter(|node| !node.is_local())?;
                    Some((node.read_remote_health(), shell.remote_health_revision()))
                }) else {
                    break;
                };
                let abort = AbortRead(read.abort_handle());
                let online = read.await.unwrap_or(false);
                drop(abort);
                if this
                    .update(cx, |shell, cx| {
                        shell.observe_remote_health(online, revision, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(super) fn remote_online(&self) -> bool {
        self.collaboration.remote_health.online
    }

    pub(super) fn remote_health_revision(&self) -> u64 {
        self.collaboration.remote_health.revision
    }

    pub(super) fn observe_remote_health(
        &mut self,
        online: bool,
        revision: u64,
        cx: &mut Context<Self>,
    ) {
        if self.node.as_ref().is_some_and(|node| !node.is_local())
            && self.collaboration.remote_health.observe(online, revision)
        {
            if !online {
                // Pull a probe forward if the watcher was sleeping at its online interval.
                self.request_remote_health();
            }
            cx.notify();
        }
    }

    pub(super) fn request_remote_health(&self) {
        if self.node.as_ref().is_some_and(|node| !node.is_local()) {
            self.collaboration.health_requested.notify_one();
        }
    }

    pub(super) fn remote_health_label(&self, online: bool) -> &'static str {
        if online {
            self.tr("在线", "Online")
        } else {
            self.tr("离线", "Offline")
        }
    }

    pub(super) fn is_current_node(&self, address: &str, identity: Option<&str>) -> bool {
        self.node.is_some()
            && matches_node(
                address,
                identity,
                self.collaboration_address().as_deref(),
                self.collaboration_identity(),
            )
    }

    pub(crate) fn collaboration_activated(&mut self, cx: &mut Context<Self>) {
        if self.collaboration_settings_open() {
            self.refresh_local_sharing(None, cx);
            self.check_web_extension(cx);
            self.check_node_client(cx);
        }
        self.read_connection_history();
        cx.notify();
    }

    pub(super) fn saved_disconnected_nodes(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<(String, Option<String>)> {
        let nodes = other_nodes(window, Some(cx.entity_id()), cx);
        let history = &self.node_connection.history;
        history
            .recent
            .iter()
            .filter_map(|address| {
                let id = history.identity(address);
                (!self.is_current_node(address, id)
                    && !nodes.iter().any(|node| {
                        matches_node(
                            address,
                            id,
                            node.address.as_deref(),
                            node.identity.as_deref(),
                        )
                    }))
                .then(|| (address.clone(), id.map(str::to_owned)))
            })
            .collect()
    }

    pub(super) fn refresh_local_sharing(
        &mut self,
        change: Option<(&'static str, bool)>,
        cx: &mut Context<Self>,
    ) {
        self.update_local_sharing(change, None, cx);
    }

    fn update_local_sharing(
        &mut self,
        change: Option<(&'static str, bool)>,
        open_web: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.change_local_access(change, open_web, false, cx)
    }

    fn change_local_access(
        &mut self,
        change: Option<(&'static str, bool)>,
        open_web: Option<String>,
        stop: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        if self.local_node_unavailable()
            || self.collaboration.local_pending.is_some()
            || (stop && !self.local_collaboration_enabled())
            || (change.is_some_and(|(capability, _)| capability != "node.web.write")
                && !self.local_collaboration_enabled())
        {
            return;
        }
        self.collaboration.local_error = None;
        self.collaboration.web_change = change
            .filter(|(cap, _)| *cap == "node.web.write")
            .map(|(_, enabled)| enabled);
        let result = if stop {
            node.stop_local_collaboration()
        } else {
            node.local_sharing(change)
        };
        self.collaboration.local_pending = Some(cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |shell, cx| {
                let initialize_port = shell.editing_web_port()
                    && shell
                        .collaboration
                        .local
                        .as_ref()
                        .is_none_or(|sharing| sharing.web_port.is_none());
                let panel = &mut shell.collaboration;
                panel.local_pending = None;
                panel.web_change = None;
                match result {
                    Ok((sharing, error)) => {
                        if initialize_port
                            && let Some(port) = sharing
                                .web_port
                                .as_ref()
                                .and_then(|status| status.configured)
                        {
                            shell.search.buffer.replace(None, &port.to_string());
                        }
                        if stop && error.is_none() {
                            panel.stopped = true;
                        }
                        panel.local = Some(sharing);
                        panel.local_error = error;
                        if let Some(session) = open_web.as_deref()
                            && panel.local_error.is_none()
                            && let Ok(address) = shell.local_web_address()
                        {
                            open_web_session(&address, session, cx);
                        }
                    }
                    Err(error) => panel.local_error = Some(error.to_string()),
                }
                if !shell.relay_available() {
                    shell.collaboration.relay_devices = None;
                } else if shell.collaboration_settings_open()
                    && !matches!(shell.collaboration.modal, Some((Modal::Revoke, _)))
                {
                    shell.update_relay_devices(None, cx);
                }
                shell.background_sharing_loaded(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn collaboration_address(&self) -> Option<String> {
        if self.node.as_ref()?.is_local() {
            let sharing = self
                .collaboration
                .local
                .as_ref()
                .filter(|sharing| sharing.enabled)?;
            normalize_address(&sharing.public_url, true).ok()
        } else {
            normalize_address(&self.snapshot.node, false).ok()
        }
    }

    pub(super) fn roaming_available(&self) -> bool {
        self.preferences.remote_access.allows_roaming()
            && !self.remote_access_restart_required()
            && self.relay_available()
    }

    pub(super) fn relay_available(&self) -> bool {
        self.local_access()
            .is_ok_and(|sharing| sharing.enabled && sharing.relay_available)
    }

    pub(super) fn app_authorization_target(&self) -> Option<(String, &str)> {
        if !self.node.as_ref()?.is_local()
            || !self.local_collaboration_enabled()
            || self.collaboration.local_pending.is_some()
        {
            return None;
        }
        app_authorization_target(self.collaboration.local.as_ref()?)
    }

    pub(super) fn collaboration_identity(&self) -> Option<&str> {
        if self.node.as_ref()?.is_local() {
            let identity = &self.collaboration.local.as_ref()?.node_id;
            (!identity.is_empty() && !identity.chars().any(char::is_control))
                .then_some(identity.as_str())
        } else {
            self.snapshot
                .node_id
                .as_deref()
                .filter(|id| !id.is_empty() && !id.chars().any(char::is_control))
        }
    }

    pub(super) fn stop_nearby_discovery(&mut self) {
        self.collaboration.discovery = None;
        self.collaboration.nearby = None;
    }

    fn local_access(&self) -> Result<&work_host::http::Sharing, &str> {
        if self.local_node_unavailable() {
            return Err(self.tr("重连本机节点后可用。", "Reconnect the local node first."));
        }
        match self.node.as_ref() {
            None => {
                return Err(self.tr("打开本机工作台后可用。", "Open the local workbench first."));
            }
            Some(node) if !node.is_local() => {
                return Err(self.tr(
                    "请在该节点所属的电脑上管理访问权限。",
                    "Manage access on the computer that hosts this node.",
                ));
            }
            Some(_) => (),
        }
        if let Some(sharing) = self.collaboration.local.as_ref() {
            Ok(sharing)
        } else if self.collaboration.local_pending.is_some() {
            Err(self.tr("正在读取本机访问状态…", "Checking local access…"))
        } else {
            Err(self.tr(
                "本机访问状态未知，请刷新状态。",
                "Local access status is unknown. Refresh status to check again.",
            ))
        }
    }

    fn sharing_access(&self) -> Result<bool, &str> {
        if self.collaboration.stopped {
            return Err(self.tr(
                "已关闭本机协同。重启后可重新启用。",
                "Local collaboration is off. Restart to enable it again.",
            ));
        }
        let sharing = self.local_access();
        if self.node.as_ref().is_some_and(Node::is_local)
            && !self.local_node_unavailable()
            && !self.local_collaboration_enabled()
        {
            return Err(self.tr(
                "需要启用本机协同并重启 WorkrPi。",
                "Enable Local Collaboration and restart WorkrPi first.",
            ));
        }
        let sharing = sharing?;
        if sharing.listening {
            Ok(sharing.enabled)
        } else if sharing.status.is_empty() {
            Err(self.tr(
                "本机协同入口未就绪。",
                "The local collaboration endpoint is unavailable.",
            ))
        } else {
            Err(&sharing.status)
        }
    }

    fn web_access(&self) -> Result<bool, &str> {
        let sharing = self.local_access()?;
        if sharing.web_trusted_hosts.is_some() || sharing.web.listening {
            Ok(sharing.web.enabled && sharing.web.listening)
        } else if !sharing.web.status.is_empty() {
            Err(&sharing.web.status)
        } else {
            Err(self.tr(
                "Work 网页入口未就绪。",
                "The Work web endpoint is unavailable.",
            ))
        }
    }

    fn discovery_access(&self) -> Result<bool, &str> {
        if work_host::node_client::strict_security_mode() {
            return Err(self.tr(
                "严格安全模式下，请使用本机授权二维码连接。",
                "Use this computer’s authorization QR code in Strict Security Mode.",
            ));
        }
        if !self.sharing_access()? {
            return Err(self.tr(
                "请先开启「允许 WorkrPi 连接」。",
                "Turn on Allow WorkrPi Connections first.",
            ));
        }
        self.local_access()?.discovery_enabled.ok_or_else(|| {
            self.tr(
                "当前 rpi-node 未提供局域网发现功能。",
                "The current rpi-node does not provide LAN discovery.",
            )
        })
    }

    fn access_switch(
        &self,
        capability: &'static str,
        state: Result<bool, &str>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let switch = self.setting_switch(capability, state == Ok(true));
        match state {
            Ok(enabled) if self.collaboration.local_pending.is_none() => {
                switch.on_click(cx.listener(move |shell, _, window, cx| {
                    if capability == "node.web.write" && enabled {
                        shell.open_collaboration_modal(Modal::StopWeb, window, cx);
                    } else if capability == "node.sharing.write" && enabled {
                        shell.open_collaboration_modal(Modal::Pause, window, cx);
                    } else {
                        shell.refresh_local_sharing(Some((capability, !enabled)), cx)
                    }
                }))
            }
            state => self.unavailable_control(
                switch,
                state
                    .err()
                    .unwrap_or_else(|| self.tr("正在更新本机访问状态…", "Updating local access…")),
            ),
        }
    }

    fn unavailable_control(&self, button: Stateful<Div>, reason: &str) -> Stateful<Div> {
        self.navigation_tooltip(
            button
                .opacity(0.55)
                .tab_stop(false)
                .cursor(CursorStyle::OperationNotAllowed),
            reason.to_owned(),
        )
    }

    fn prepare_local_collaboration(&mut self, cx: &mut Context<Self>) {
        if self.local_collaboration_enabled()
            || self.collaboration.setup_pending.is_some()
            || self.collaboration.client_install.is_some()
        {
            return;
        }
        self.collaboration.setup_result = None;
        let network = self.download_network().clone();
        let task = cx.background_executor().spawn(async move {
            let path = work_host::setup::runtime_executable()?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?;
            runtime.block_on(work_host::setup::prepare_collaboration(&path, &network))
        });
        self.collaboration.setup_pending = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.setup_pending = None;
                shell.collaboration.setup_result = Some(result);
                shell.check_node_client(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn local_collaboration_setup(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let panel = &self.collaboration;
        let pending = panel.setup_pending.is_some();
        let ready = panel.setup_result.as_ref().is_some_and(Result::is_ok);
        let error = match &panel.setup_result {
            Some(Err(error)) => Some(error.clone()),
            None if !pending => self.local_collaboration_error(),
            _ => None,
        };
        let detail = if ready {
            self.tr(
                "rpi-node 已就绪。重启后可在此管理本机共享和 App 授权。",
                "rpi-node is ready. Restart to manage local sharing and App authorization here.",
            )
        } else if pending {
            self.tr(
                "正在检查或安装 rpi-node…",
                "Checking or installing rpi-node…",
            )
        } else {
            self.tr(
                "启用本机协同并重启 WorkrPi 后，可设置哪些设备能连接本机。",
                "Enable local collaboration and restart WorkrPi to manage incoming connections.",
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.text(detail, 13.0, palette.muted))
            .when_some(error, |body, error| {
                body.child(self.bounded_install_error(
                    "collaboration-install-error",
                    self.text(error, 13.0, palette.danger),
                ))
            })
            .when(!pending, |body| {
                let label = if ready {
                    self.tr("重启 WorkrPi", "Restart WorkrPi")
                } else {
                    self.tr("启用本机协同", "Enable Local Collaboration")
                };
                body.child(
                    div().flex().child(
                        self.collaboration_button("enable-local-collaboration", label)
                            .tab_stop(true)
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                if ready {
                                    super::exit_guard::restart(cx);
                                } else {
                                    shell.prepare_local_collaboration(cx);
                                }
                            })),
                    ),
                )
            })
    }

    pub(super) fn local_sharing_settings(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let panel = &self.collaboration;
        let local =
            self.node.as_ref().is_some_and(Node::is_local) && !self.local_node_unavailable();
        let needs_setup = local && !self.local_collaboration_enabled();
        let access = self.sharing_access();
        let refresh = self.collaboration_button(
            "refresh-local-sharing",
            self.tr("刷新状态", "Refresh Status"),
        );
        let refresh = if !local || panel.local_pending.is_some() {
            self.unavailable_control(
                refresh,
                access
                    .err()
                    .unwrap_or_else(|| self.tr("正在刷新状态…", "Refreshing status…")),
            )
        } else {
            refresh.on_click(cx.listener(|shell, _, _, cx| shell.refresh_local_sharing(None, cx)))
        };
        let name = self
            .device_name()
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.navigation_node_label());
        let home = panel.page == Page::Home;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .rounded(px(10.))
                    .p_3()
                    .bg(palette.subtle)
                    .child(icon("laptop", 18., palette.text))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(110.))
                            .child(
                                self.text(name, 14., palette.text)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate(),
                            )
                            .child(self.text(
                                self.tr("允许 WorkrPi 连接", "Allow WorkrPi Connections"),
                                12.,
                                palette.muted,
                            )),
                    )
                    .child(self.access_switch("node.sharing.write", access, cx))
                    .when(home, |row| {
                        row.child(self.page_link(
                            "local-collaboration",
                            self.tr("本机设置", "Local Settings"),
                            Page::Local,
                            cx,
                        ))
                    })
                    .when(!home, |row| row.child(refresh)),
            )
            .when(panel.stopped, |body| {
                body.child(
                    div().flex().child(
                        self.collaboration_button(
                            "restart-after-stop",
                            self.tr("重启 WorkrPi", "Restart WorkrPi"),
                        )
                        .on_click(cx.listener(|_, _, _, cx| super::exit_guard::restart(cx))),
                    ),
                )
            })
            .when(needs_setup, |body| {
                body.child(self.local_collaboration_setup(cx))
            })
            .when_some(
                access.err().or(panel.local_error.as_deref()),
                |body, reason| body.child(self.text(reason.to_owned(), 12., palette.muted)),
            )
            .when_some(
                self.local_access().ok().filter(|s| !s.warning.is_empty()),
                |body, s| body.child(self.text(s.warning.clone(), 12., palette.danger)),
            )
            .when(!home && access == Ok(true), |body| {
                body.when_some(self.collaboration_address(), |body, url| {
                    body.child(self.copyable_node_address("copy-node", &url, cx))
                })
            })
    }

    pub(super) fn refresh_relay_devices(&mut self, cx: &mut Context<Self>) {
        if self.relay_available() {
            self.update_relay_devices(None, cx)
        }
    }

    pub(super) fn remote_access_restart_required(&self) -> bool {
        let settings = &self.preferences.remote_access;
        work_host::active_remote_access().is_some_and(|active| {
            let allowed = settings.allows_roaming();
            active.allows_roaming() != allowed
                || allowed
                    && (active.routes != settings.routes || self.collaboration.signaling_changed)
        })
    }

    pub(super) fn save_roaming_choices(&mut self, enabled: bool, discoverable: bool) -> bool {
        let previous = self.preferences.remote_access.clone();
        self.preferences.remote_access.enabled = enabled;
        self.preferences.remote_access.discoverable = Some(discoverable);
        self.save_device_preferences();
        if self.device_preferences_save_failed() {
            self.preferences.remote_access = previous;
            return false;
        }
        true
    }

    fn remote_access_settings(&self, cx: &Context<Self>) -> Div {
        let settings = &self.preferences.remote_access;
        let allowed = settings.allows_roaming();
        let restart_required = self.remote_access_restart_required();
        let saved = !self.device_preferences_save_failed();
        let palette = self.palette;
        let enable = self
            .setting_switch("remote-access", allowed)
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.save_roaming_choices(!allowed, !allowed);
                cx.notify();
            }));
        self.divided_group()
            .child(div().flex().items_center().justify_between().gap_2()
                .child(self.collaboration_heading(self.tr("允许跨网配对和自动重连", "Allow Remote Pairing and Reconnection")).flex_1().min_w_0())
                .child(enable.flex_none()))
            .child(self.text(self.tr(
                "启用后，本机会连接配对服务。手机可通过移动网络扫码，之后优先直连，必要时自动中继。",
                "This computer connects to the pairing service. Phones can pair over mobile data, then try direct connections before relay.",
            ), 12.0, palette.muted))
            .when(restart_required && saved, |group| {
                group
                    .child(self.text(
                        self.tr("重启 WorkrPi 后生效。", "Restart WorkrPi to apply the change."),
                        12.0,
                        palette.muted,
                    ))
                    .child(div().flex().child(
                        self.collaboration_button("restart-remote-access", self.tr("重启 WorkrPi", "Restart WorkrPi"))
                            .tab_stop(true)
                            .on_click(cx.listener(|shell, _, _, cx| {
                                if !shell.device_preferences_save_failed() {
                                    cx.restart();
                                }
                            })),
                    ))
            })
            .when(allowed && !restart_required, |group| {
                let hint = if !self.local_collaboration_enabled() {
                    Some(self.tr("请先启用本机协同。", "Enable local collaboration first."))
                } else if self.sharing_status_pending() {
                    None
                } else if self.sharing_access() == Ok(false) {
                    Some(self.tr("请先开启「允许 WorkrPi 连接」。", "Turn on Allow WorkrPi Connections first."))
                } else if !self.relay_available() {
                    Some(self.tr(
                        "漫游连接暂未就绪，手机仍可在同一网络下扫码连接。",
                        "Roaming is unavailable. Phones can still pair and connect on the same network.",
                    ))
                } else {
                    None
                };
                group.when_some(hint, |group, hint| group.child(self.text(hint, 12.0, palette.muted)))
            })
    }

    fn update_relay_devices(&mut self, revoke: Option<String>, cx: &mut Context<Self>) {
        if self.collaboration.relay_pending.is_some() || !self.relay_available() {
            return;
        }
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        let request = node.relay_credentials(revoke.clone());
        self.collaboration.relay_pending = Some(cx.spawn(async move |this, cx| {
            let devices = request
                .await
                .unwrap_or_else(|_| Err("无法读取异地设备".into()));
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.relay_pending = None;
                if shell.relay_available() {
                    shell.collaboration.relay_devices = Some(devices.and_then(|devices| {
                        if revoke
                            .as_ref()
                            .is_some_and(|id| devices.iter().any(|device| &device.id == id))
                        {
                            return Err(shell
                                .tr(
                                    "撤销未生效，请刷新后重试。",
                                    "The device is still listed. Refresh and try again.",
                                )
                                .to_owned());
                        }
                        Ok(devices)
                    }));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn relay_device_settings(&self, cx: &Context<Self>) -> Div {
        let busy = self.collaboration.relay_pending.is_some();
        let refresh = if busy {
            self.tr("正在更新…", "Updating…")
        } else {
            self.tr("刷新设备", "Refresh Devices")
        };
        let mut group = self
            .divided_group()
            .child(self.collaboration_heading(self.tr("绑定设备", "Bound Devices")))
            .child(self.text(
                self.tr(
                    "请与手机「连接诊断」中的绑定 ID 核对。",
                    "Match the binding ID in Connection Diagnostics on your phone.",
                ),
                12.,
                self.palette.muted,
            ))
            .child(
                self.dialog_button("easytier-list-devices", refresh, !busy, false)
                    .when(!busy, |button| {
                        button.on_click(
                            cx.listener(|shell, _, _, cx| shell.update_relay_devices(None, cx)),
                        )
                    }),
            );
        if let Some(result) = self.collaboration.relay_devices.as_ref() {
            match result {
                Ok(devices) if devices.is_empty() => {
                    group = group.child(self.text(
                        self.tr("还没有授权异地设备。", "No devices have remote access."),
                        12.0,
                        self.palette.muted,
                    ));
                }
                Ok(devices) => {
                    group = group.children(devices.iter().map(|device| {
                        let id = &device.id;
                        let credential_id = id.clone();
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap_2()
                            .py_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(170.))
                                    .child(self.text(
                                        format!(
                                            "{} · {}",
                                            device.name.as_deref().unwrap_or_else(|| {
                                                self.tr("未命名设备", "Unnamed device")
                                            }),
                                            id.get(..8).unwrap_or(id)
                                        ),
                                        14.,
                                        self.palette.text,
                                    ))
                                    .child(self.text(
                                        format!(
                                            "{}  {}    {}  {}",
                                            self.tr("授权", "Issued"),
                                            device.issued_at.as_deref().unwrap_or_else(|| {
                                                self.tr("未提供", "Unknown")
                                            }),
                                            self.tr("到期", "Expires"),
                                            device.expires_at.as_deref().unwrap_or_else(|| {
                                                self.tr("未提供", "Unknown")
                                            })
                                        ),
                                        12.,
                                        self.palette.muted,
                                    )),
                            )
                            .child(
                                self.dialog_button(
                                    "easytier-revoke-device",
                                    self.tr("撤销异地访问", "Revoke Remote Access"),
                                    !busy,
                                    false,
                                )
                                .id(gpui::SharedString::from(format!("easytier-revoke-{id}")))
                                .when(!busy, |button| {
                                    button.on_click(cx.listener(move |shell, _, window, cx| {
                                        shell.collaboration.revoke_id = Some(credential_id.clone());
                                        shell.open_collaboration_modal(Modal::Revoke, window, cx);
                                    }))
                                }),
                            )
                    }));
                }
                Err(error) => {
                    group = group.child(self.text(error.clone(), 12.0, self.palette.danger));
                }
            }
        }
        group
    }

    fn divided_group(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .border_t_1()
            .border_color(self.palette.line)
            .pt_3()
            .pb_1()
    }

    pub(super) fn local_web_address(&self) -> Result<String, &str> {
        if !self.web_access()? {
            return Err(self.tr("请先开启 Web 访问。", "Turn on Web Access first."));
        }
        normalize_address(&self.local_access()?.web.url, false)
            .map_err(|_| self.tr("尚无可用的网页地址。", "No web address is available yet."))
    }

    pub(super) fn sharing_status_pending(&self) -> bool {
        self.collaboration.local_pending.is_some()
    }

    fn web_entry(&self, cx: &Context<Self>) -> Div {
        let address = self.local_web_address();
        let open = self.collaboration_button(
            "open-web",
            self.tr("在 rpi-web 打开当前会话", "Open Current Session in rpi-web"),
        );
        let session = self
            .session
            .and_then(|index| self.snapshot.sessions.get(index))
            .filter(|session| !session.deleted && !session.project_removed)
            .map(|session| session.id.clone());
        let open = if self.collaboration.local_pending.is_some() {
            self.unavailable_control(open, self.tr("正在准备 rpi-web…", "Preparing rpi-web…"))
        } else if let Some(session) = session {
            open.on_click(cx.listener(move |shell, _, _, cx| {
                if let Ok(address) = shell.local_web_address() {
                    open_web_session(&address, &session, cx);
                } else {
                    shell.update_local_sharing(
                        Some(("node.web.write", true)),
                        Some(session.clone()),
                        cx,
                    );
                }
            }))
        } else {
            self.unavailable_control(
                open,
                self.tr("请先选择一个桌面会话。", "Select a desktop session first."),
            )
        };
        let copy = match address.as_deref() {
            Ok(url) => self.copy_web_address("copy-web", url, false, cx),
            Err(reason) => self.unavailable_control(
                self.collaboration_button("copy-web", self.tr("复制网页地址", "Copy Web Address")),
                reason,
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when_some(address.ok(), |group, address| {
                group
                    .child(div().flex().child(self.node_address(&address).flex_1()))
                    .when(normalize_address(&address, true).is_err(), |group| {
                        group.child(self.text(
                            self.tr(
                                "此网页地址仅供本机访问。",
                                "This web address is only accessible on this computer.",
                            ),
                            12.0,
                            self.palette.muted,
                        ))
                    })
            })
            .child(div().flex().flex_wrap().gap_2().child(copy).child(open))
    }

    fn refresh_nearby_nodes(&mut self, cx: &mut Context<Self>) {
        if self.collaboration.discovery.is_some() {
            return;
        }
        self.collaboration.copied = None;
        let read = cx
            .background_executor()
            .spawn(async { Node::discover_nearby() });
        self.collaboration.discovery = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.discovery = None;
                shell.collaboration.nearby = Some(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn editing_web_port(&self) -> bool {
        self.collaboration
            .modal
            .as_ref()
            .is_some_and(|(modal, _)| *modal == Modal::Web)
    }

    pub(super) fn editing_sharing_password(&self) -> bool {
        self.collaboration
            .modal
            .as_ref()
            .is_some_and(|(modal, _)| *modal == Modal::SharingPassword)
    }

    fn open_collaboration_modal(
        &mut self,
        modal: Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = cx.focus_handle();
        scope.focus(window);
        self.search.clear();
        self.collaboration.port_notice = None;
        self.collaboration.copied = None;
        self.collaboration.modal = Some((modal, scope));
        self.collaboration.sharing_settings_result = None;
        match modal {
            Modal::DownloadWeb
            | Modal::Certificate
            | Modal::Revoke
            | Modal::Pause
            | Modal::StopLocal
            | Modal::StopWeb => {}
            Modal::Signaling => self.open_signaling_settings(window, cx),
            Modal::DeviceName => {
                let current = self.device_name().unwrap_or_default().to_owned();
                let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
                cx.subscribe(&input, |shell, _, event, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { secondary: false } => shell.save_device_name(cx),
                    _ => {}
                })
                .detach();
                input.update(cx, |input, cx| input.focus(window, cx));
                self.collaboration.device_name_input = Some(input);
            }
            Modal::SharingPassword => {
                self.collaboration.sharing_settings_notice = None;
                self.collaboration.password_confirmation =
                    Some(cx.new(|cx| InputState::new(window, cx).masked(true)));
                self.search.focus.focus(window);
            }
            Modal::TwoFactor => {
                self.collaboration.sharing_settings_notice = None;
                self.collaboration.login_code_required = self
                    .collaboration
                    .local
                    .as_ref()
                    .and_then(|sharing| sharing.login_code_required);
            }
            Modal::TrustedHosts => {
                self.collaboration.sharing_settings_notice = None;
                self.collaboration.web_trusted_hosts_input = self
                    .collaboration
                    .local
                    .as_ref()
                    .and_then(|sharing| sharing.web_trusted_hosts.as_ref())
                    .map(|hosts| {
                        let current = hosts.join(", ");
                        cx.new(|cx| {
                            InputState::new(window, cx)
                                .default_value(current)
                                .placeholder("work.example.com, work.example.com:8443")
                        })
                    });
                if let Some(input) = self.collaboration.web_trusted_hosts_input.as_ref() {
                    cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify())
                        .detach();
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
            }
            Modal::Web => {
                if let Some(port) = self
                    .collaboration
                    .local
                    .as_ref()
                    .and_then(|sharing| sharing.web_port.as_ref())
                    .and_then(|port| port.configured)
                {
                    self.search.buffer.replace(None, &port.to_string());
                }
                self.refresh_local_sharing(None, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn reset_collaboration_modal(&mut self) {
        if self.editing_sharing_password() {
            self.search.clear();
        }
        self.collaboration.modal = None;
        self.collaboration.password_confirmation = None;
        self.collaboration.revoke_id = None;
        self.collaboration.web_trusted_hosts_input = None;
        self.collaboration.device_name_input = None;
        self.collaboration.signaling = None;
        self.collaboration.login_code_required = None;
        self.collaboration.rebind_authenticator = false;
        self.collaboration.authenticator_setup = None;
        self.collaboration.enrollment_code = None;
        self.collaboration.login_code_task = None;
        self.collaboration.enrollment_expiry = None;
    }

    pub(super) fn close_collaboration_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.collaboration.modal.is_none() {
            return false;
        }
        if self
            .collaboration
            .signaling
            .as_ref()
            .is_some_and(|settings| settings.saving)
        {
            return true;
        }
        self.reset_collaboration_modal();
        self.search.clear();
        self.focus_settings_title(window);
        cx.notify();
        true
    }

    pub(super) fn collaboration_modal_focus(&self) -> Option<&FocusHandle> {
        self.collaboration.modal.as_ref().map(|(_, scope)| scope)
    }

    fn device_name(&self) -> Result<&str, &str> {
        self.local_access()?.device_name.as_deref().ok_or_else(|| {
            self.tr(
                "本机协同节点未提供设备名称设置。",
                "The local collaboration node does not support device names.",
            )
        })
    }

    pub(super) fn device_name_settings(
        &self,
        label: &str,
        description: &str,
        cx: &Context<Self>,
    ) -> Div {
        let name = self.device_name();
        let palette = self.palette;
        let edit = self.collaboration_button("edit-device-name", self.tr("编辑", "Edit"));
        let edit = match name {
            Ok(_) if !self.sharing_status_pending() => {
                edit.on_click(cx.listener(|shell, _, window, cx| {
                    shell.open_collaboration_modal(Modal::DeviceName, window, cx)
                }))
            }
            state => self.unavailable_control(
                edit,
                state
                    .err()
                    .unwrap_or_else(|| self.tr("正在更新…", "Updating…")),
            ),
        };
        let value = match name {
            Ok("") => self.tr("使用节点地址", "Using node address"),
            Ok(name) => name,
            Err(_) => self.tr("设备名称不可用", "Device name unavailable"),
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .p_4()
            .mb_5()
            .rounded(px(10.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.subtle)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.text(label.to_owned(), 12.0, palette.muted))
                    .child(
                        self.text(value.to_owned(), 19.0, palette.text)
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate(),
                    )
                    .child(
                        self.text(description.to_owned(), 12.0, palette.muted)
                            .mt_1(),
                    ),
            )
            .child(edit)
    }

    fn save_device_name(&mut self, cx: &mut Context<Self>) {
        if self.sharing_status_pending() {
            return;
        }
        let (Some(input), Some(node), Ok(current)) = (
            self.collaboration.device_name_input.as_ref(),
            self.node.as_ref().filter(|node| node.is_local()),
            self.device_name(),
        ) else {
            return;
        };
        let name = input.read(cx).value();
        if name.trim() == current {
            return;
        }
        let read = node.save_device_name(name.to_string());
        let name = name.trim().to_owned();
        self.collaboration.sharing_settings_result = None;
        self.collaboration.local_pending = Some(cx.spawn(async move |this, cx| {
            let result = read.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.local_pending = None;
                shell.collaboration.sharing_settings_result =
                    Some(result.and_then(|sharing| {
                        if sharing.device_name.as_deref() != Some(name.as_str()) {
                            return Err(shell.tr(
                            "节点未能确认设备名称，请刷新后核对。",
                            "The node could not confirm the device name. Refresh to check it.",
                        ).into());
                        }
                        shell.collaboration.local = Some(sharing);
                        Ok(shell.tr("设备名称已保存。", "Device name saved."))
                    }));
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn collaboration_input(
        &self,
        input: &Entity<InputState>,
        disabled: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Input {
        let palette = self.palette;
        let focused = !disabled && input.read(cx).focus_handle(cx).is_focused(window);
        Input::new(input)
            .appearance(false)
            .disabled(disabled)
            .w_full()
            .min_w_0()
            .h(px(34.0))
            .px_2()
            .py_0()
            .rounded(px(7.0))
            .border_1()
            .border_color(if focused { palette.info } else { palette.line })
            .bg(if disabled { palette.subtle } else { palette.bg })
            .text_size(px(13.0))
    }

    fn device_name_body(&self, window: &Window, cx: &Context<Self>) -> Div {
        let panel = &self.collaboration;
        let busy = self.sharing_status_pending();
        let changed = panel
            .device_name_input
            .as_ref()
            .zip(self.device_name().ok())
            .is_some_and(|(input, current)| input.read(cx).value().trim() != current);
        div().w_full().min_w_0().flex().flex_col().gap_3()
            .child(self.text(self.tr(
                "附近设备刷新查找后会显示新名称。留空时显示节点地址。",
                "Nearby devices will see the new name when they search again. Leave it blank to show the node address.",
            ), 13.0, self.palette.muted))
            .when_some(panel.device_name_input.as_ref(), |body, input| {
                body.child(self.collaboration_input(input, busy, window, cx))
            })
            .when_some(panel.sharing_settings_result.as_ref(), |body, result| {
                let (text, color) = match result {
                    Ok(text) => (*text, self.palette.text),
                    Err(error) => (error.as_str(), self.palette.danger),
                };
                body.child(self.text(text.to_owned(), 13.0, color))
            })
            .child(div().flex().justify_end().child(
                self.dialog_button(
                    "save-device-name",
                    if busy { self.tr("正在保存…", "Saving…") } else { self.tr("保存", "Save") },
                    changed && !busy,
                    true,
                ).when(changed && !busy, |button| {
                    button.tab_index(0).on_click(cx.listener(|shell, _, _, cx| shell.save_device_name(cx)))
                }),
            ))
    }

    pub(super) fn discovery_settings_control(&self, cx: &Context<Self>) -> Stateful<Div> {
        self.access_switch("node.discovery.write", self.discovery_access(), cx)
    }

    pub(super) fn web_access_card(
        &self,
        title: &'static str,
        narrow: bool,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let panel = &self.collaboration;
        let access = self.web_access();
        let address = self.local_web_address().ok();
        let ready = self.web_extension_ready();
        let installing = panel.web_install.is_some();
        let (detail, status_color) = if let Err(reason) = access {
            (reason, palette.muted)
        } else if installing {
            (
                self.tr(
                    "正在下载并安装 rpi-web…",
                    "Downloading and installing rpi-web…",
                ),
                palette.info,
            )
        } else if panel.web_change == Some(false) {
            (
                self.tr("正在停止 Web 访问…", "Stopping web access…"),
                palette.muted,
            )
        } else if panel.web_change == Some(true)
            || panel
                .local
                .as_ref()
                .is_some_and(|sharing| sharing.web.starting)
        {
            (
                self.tr("正在启动浏览器入口…", "Starting browser access…"),
                palette.info,
            )
        } else if let Some(url) = &address {
            (
                if normalize_address(url, true).is_ok() {
                    self.tr("浏览器入口已就绪", "Ready for browser access")
                } else {
                    self.tr(
                        "此地址仅供本机访问",
                        "This address works on this computer only",
                    )
                },
                palette.success,
            )
        } else if ready {
            match panel
                .local
                .as_ref()
                .filter(|s| s.web.enabled && !s.web.status.is_empty())
            {
                Some(sharing) => (sharing.web.status.as_str(), palette.warning),
                None => (
                    self.tr(
                        "rpi-web 已就绪。可先设置端口，再启动。",
                        "rpi-web is ready. Configure the port or start web access.",
                    ),
                    palette.muted,
                ),
            }
        } else {
            match &panel.web_extension {
                Some(Ok(WebExtension::NeedsUpdate)) => (
                    self.tr(
                        "当前 rpi-web 需要更新才能连接桌面。",
                        "Update rpi-web to connect to the desktop.",
                    ),
                    palette.muted,
                ),
                Some(Ok(_)) => (
                    self.tr(
                        "开启后可下载 rpi-web，在浏览器中查看本机对话。",
                        "Enable web access to download rpi-web and view local conversations.",
                    ),
                    palette.muted,
                ),
                Some(Err(error)) => (error.as_str(), palette.warning),
                None => (
                    self.tr("正在检查 rpi-web…", "Checking rpi-web…"),
                    palette.muted,
                ),
            }
        };
        let busy = installing
            || panel.local_pending.is_some()
            || (panel.web_check.is_some() && access != Ok(true));
        let running = access == Ok(true);
        let label = if running {
            self.tr("停止", "Stop")
        } else if ready {
            self.tr("启动", "Start")
        } else if matches!(panel.web_extension, Some(Err(_))) {
            self.tr("重新检查", "Check again")
        } else {
            self.tr("开启", "Enable")
        };
        div()
            .mt_3()
            .flex()
            .flex_col()
            .gap_3()
            .rounded(px(10.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.bg)
            .p_4()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .when(narrow, |row| row.flex_col().items_start())
                    .when(!narrow, |row| row.items_center())
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_3()
                            .min_w_0()
                            .when(narrow, |heading| heading.w_full())
                            .when(!narrow, |heading| heading.flex_1())
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(36.0))
                                    .rounded(px(8.0))
                                    .bg(palette.subtle)
                                    .child(icon("globe", 18.0, palette.text)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.collaboration_heading(title))
                                    .child(self.text(detail.to_owned(), 12.0, status_color).mt_1()),
                            ),
                    )
                    .when(access.is_ok() && !installing, |row| {
                        row.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_2()
                                .when(ready, |actions| {
                                    actions.child(
                                        self.setting_choice("web-access-settings", "", false)
                                            .child(icon("settings", 14.0, palette.muted))
                                            .child(self.text(
                                                self.tr("设置", "Settings"),
                                                13.0,
                                                palette.text,
                                            ))
                                            .on_click(cx.listener(|shell, _, window, cx| {
                                                shell.open_collaboration_modal(
                                                    Modal::Web,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                                .child(
                                    self.dialog_button("web-access-action", label, !busy, !running)
                                        .when(!busy, |button| {
                                            button.tab_index(0).on_click(cx.listener(
                                                |shell, _, window, cx| {
                                                    shell.toggle_web_access(window, cx)
                                                },
                                            ))
                                        }),
                                ),
                        )
                    }),
            )
            .when(installing, |card| {
                card.child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(5.))
                        .rounded_full()
                        .bg(palette.subtle)
                        .child(self.status_animation(
                            "web-install-progress",
                            Duration::from_millis(1400),
                            move |t| {
                                div()
                                    .absolute()
                                    .h_full()
                                    .w(gpui::relative(0.28))
                                    .rounded_full()
                                    .bg(palette.info)
                                    .left(gpui::relative(0.72 * (1.0 - (2.0 * t - 1.0).abs())))
                            },
                        )),
                )
            })
            .when_some(panel.web_install_error.as_ref(), |card, error| {
                card.child(self.bounded_install_error(
                    "web-install-error",
                    self.text(error.clone(), 12.0, palette.danger),
                ))
            })
            .when_some(address, |card, address| {
                card.child(self.web_card_address(&address, narrow, cx))
            })
            .when_some(self.collaboration.local_error.as_ref(), |card, error| {
                card.child(self.text(error.clone(), 12.0, palette.danger))
            })
    }

    fn set_web_allow_prompts(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        if self.sharing_status_pending()
            || self.local_access().ok().and_then(|s| s.web_allow_prompts) != Some(!enabled)
        {
            return;
        }
        self.collaboration.local_error = None;
        self.collaboration.sharing_settings_notice = None;
        let save = node.configure_sharing(serde_json::json!({"webAllowPrompts": enabled}));
        self.collaboration.local_pending = Some(cx.spawn(async move |this, cx| {
            let result = save.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.local_pending = None;
                match result {
                    Ok(sharing) => {
                        if sharing.web_allow_prompts != Some(enabled) {
                            shell.collaboration.local_error = Some(shell.tr(
                                "无法确认浏览器发送权限，请刷新后重试。",
                                "Could not verify browser message permissions. Refresh and try again.",
                            ).into());
                        } else if sharing.web.enabled && !sharing.web.listening {
                            shell.collaboration.local_error = Some(sharing.web.status.clone());
                        }
                        shell.collaboration.local = Some(sharing);
                    }
                    Err(error) => shell.collaboration.local_error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_web_access(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(running) = self.web_access() else {
            return;
        };
        if running {
            self.open_collaboration_modal(Modal::StopWeb, window, cx);
        } else if self.web_extension_ready() {
            self.refresh_local_sharing(Some(("node.web.write", true)), cx);
        } else if matches!(self.collaboration.web_extension, Some(Ok(_))) {
            self.open_collaboration_modal(Modal::DownloadWeb, window, cx);
        } else {
            self.check_web_extension(cx);
        }
    }

    fn web_extension_ready(&self) -> bool {
        self.collaboration
            .local
            .as_ref()
            .is_some_and(|s| s.web.listening)
            || matches!(
                self.collaboration.web_extension,
                Some(Ok(WebExtension::Ready))
            )
    }

    pub(super) fn check_web_extension(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        if self.collaboration.web_check.is_some() || self.collaboration.web_install.is_some() {
            return;
        }
        let check = node.check_web_extension();
        self.collaboration.web_check = Some(cx.spawn(async move |this, cx| {
            let result = check.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.web_check = None;
                if matches!(result, Ok(WebExtension::Ready)) {
                    shell.collaboration.web_install_error = None;
                }
                shell.collaboration.web_extension = Some(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn install_web_extension(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_collaboration_modal(window, cx);
        if self.web_access().is_err()
            || self.web_extension_ready()
            || self.collaboration.web_install.is_some()
        {
            return;
        }
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        let install = node.download_web_extension(self.download_network().clone());
        self.collaboration.web_check = None;
        self.collaboration.web_install_error = None;
        self.collaboration.web_install = Some(cx.spawn(async move |this, cx| {
            let result = install.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.web_install = None;
                shell.refresh_local_sharing(None, cx);
                match result {
                    Ok(()) => shell.collaboration.web_extension = Some(Ok(WebExtension::Ready)),
                    Err(error) => {
                        shell.collaboration.web_install_error = Some(error);
                        shell.check_web_extension(cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn web_card_address(&self, address: &str, narrow: bool, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .gap_2()
            .border_t_1()
            .border_color(palette.line)
            .pt_3()
            .when(narrow, |row| row.flex_col().items_start())
            .when(!narrow, |row| row.items_center().justify_between())
            .child(
                self.node_address(address)
                    .id("web-card-url")
                    .cursor_pointer()
                    .tab_index(0)
                    .text_color(palette.info)
                    .underline()
                    .on_click(cx.listener(|shell, _, _, cx| {
                        if let Ok(url) = shell.local_web_address() {
                            cx.open_url(&url);
                        }
                    }))
                    .when(narrow, |url| url.w_full())
                    .when(!narrow, |url| url.flex_1()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(self.copy_web_address("copy-web-card", address, true, cx))
                    .child(
                        self.setting_choice(
                            "open-web-card",
                            self.tr("在浏览器中打开", "Open in Browser"),
                            true,
                        )
                        .child(icon("arrow-up-right", 14.0, palette.text))
                        .on_click(cx.listener(|shell, _, _, cx| {
                            if let Ok(address) = shell.local_web_address() {
                                if let Some(session) = shell
                                    .session
                                    .and_then(|index| shell.snapshot.sessions.get(index))
                                    .filter(|session| !session.deleted && !session.project_removed)
                                {
                                    open_web_session(&address, &session.id, cx);
                                } else {
                                    cx.open_url(&address);
                                }
                            }
                        })),
                    ),
            )
    }

    pub(super) fn save_web_port(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        if self.collaboration.local_pending.is_some() || !self.search.buffer.is_committed() {
            return;
        }
        if self
            .collaboration
            .local
            .as_ref()
            .and_then(|sharing| sharing.web_port.as_ref())
            .is_none_or(|status| status.overridden)
        {
            return;
        }
        let draft = self.search.buffer.text.trim();
        let port = if draft.is_empty() {
            None
        } else if let Ok(port @ 1..=65535) = draft.parse::<u16>() {
            Some(port)
        } else {
            self.collaboration.port_notice = Some(
                self.tr(
                    "请输入 1 到 65535 之间的端口。",
                    "Enter a port between 1 and 65535.",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        self.collaboration.port_notice = None;
        self.collaboration.local_error = None;
        let result = node.configure_web_port(port);
        self.collaboration.local_pending = Some(cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.local_pending = None;
                match result {
                    Ok((sharing, error)) => {
                        shell.collaboration.port_notice = if error.is_none()
                            && sharing
                                .web_port
                                .as_ref()
                                .is_some_and(|status| status.configured == port)
                        {
                            Some(shell.tr("端口设置已保存。", "Port settings saved.").into())
                        } else {
                            error.or_else(|| {
                                Some(
                                    shell
                                        .tr(
                                            "无法确认端口保存结果。",
                                            "Could not verify the saved port.",
                                        )
                                        .into(),
                                )
                            })
                        };
                        shell.collaboration.local = Some(sharing);
                    }
                    Err(error) => shell.collaboration.port_notice = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn save_sharing_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(node), Some((modal, scope))) = (
            self.node.as_ref().filter(|node| node.is_local()),
            self.collaboration.modal.as_ref(),
        ) else {
            return;
        };
        if self.collaboration.local_pending.is_some() || !self.search.buffer.is_committed() {
            return;
        }
        let modal = *modal;
        if !matches!(
            modal,
            Modal::SharingPassword | Modal::TwoFactor | Modal::TrustedHosts
        ) {
            return;
        }
        let scope = scope.clone();
        let password = if modal == Modal::SharingPassword {
            self.search.buffer.text.as_str()
        } else {
            ""
        };
        if modal == Modal::SharingPassword
            && (password.is_empty()
                || self
                    .collaboration
                    .password_confirmation
                    .as_ref()
                    .is_none_or(|input| input.read(cx).value().as_ref() != password))
        {
            self.collaboration.sharing_settings_result = Some(Err(self
                .tr(
                    "请填写两次相同的新密码。",
                    "Enter the same new password twice.",
                )
                .into()));
            cx.notify();
            return;
        }
        if !password.is_empty()
            && (password.trim().is_empty()
                || password.len() > 512
                || password.chars().any(char::is_control))
        {
            self.collaboration.sharing_settings_result = Some(Err(self
                .tr(
                    "请输入不含控制字符的密码，最多 512 字节。",
                    "Enter a password of up to 512 bytes without control characters.",
                )
                .into()));
            cx.notify();
            return;
        }
        let trusted_hosts = self
            .collaboration
            .web_trusted_hosts_input
            .as_ref()
            .filter(|_| modal == Modal::TrustedHosts)
            .zip(
                self.collaboration
                    .local
                    .as_ref()
                    .and_then(|sharing| sharing.web_trusted_hosts.as_ref()),
            )
            .and_then(|(input, saved)| {
                let hosts = web_trusted_hosts(input.read(cx).value().as_ref());
                (&hosts != saved).then_some(hosts)
            });
        let login_code_required = (modal == Modal::TwoFactor)
            .then(|| self.login_code_change())
            .flatten();
        if password.is_empty() && trusted_hosts.is_none() && login_code_required.is_none() {
            return;
        }
        let enrollment_code = self
            .collaboration
            .enrollment_code
            .as_ref()
            .filter(|_| login_code_required == Some(true))
            .map(|input| input.read(cx).value().trim().to_owned());
        if login_code_required == Some(true)
            && !enrollment_code.as_ref().is_some_and(|code| {
                code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            self.collaboration.sharing_settings_result = Some(Err(self
                .tr(
                    "请输入验证器上的 6 位验证码。",
                    "Enter the six-digit code from your authenticator.",
                )
                .into()));
            cx.notify();
            return;
        }
        let password_changed = !password.is_empty();
        let password = password_changed.then(|| std::mem::take(&mut self.search.buffer.text));
        if password_changed {
            self.collaboration.password_confirmation =
                Some(cx.new(|cx| InputState::new(window, cx).masked(true)));
        }
        let read = node.save_sharing_settings(
            password,
            trusted_hosts.clone(),
            login_code_required,
            enrollment_code,
        );
        self.search.clear();
        self.collaboration.sharing_settings_result = None;
        self.collaboration.local_pending = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |shell, cx| {
                    shell.collaboration.local_pending = None;
                    let result = result.and_then(|sharing| {
                        shell.confirm_sharing_settings(
                            sharing,
                            trusted_hosts.is_some(),
                            login_code_required,
                            password_changed,
                        )
                    });
                    if shell.collaboration.modal.as_ref() == Some(&(modal, scope)) {
                        match result {
                            Ok(notice) => {
                                shell.collaboration.sharing_settings_notice = Some(notice);
                                shell.close_collaboration_modal(window, cx);
                            }
                            Err(error) => {
                                shell.collaboration.sharing_settings_result = Some(Err(error));
                            }
                        }
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn confirm_sharing_settings(
        &mut self,
        sharing: work_host::http::Sharing,
        trusted_hosts_changed: bool,
        login_code_required: Option<bool>,
        password_changed: bool,
    ) -> Result<&'static str, String> {
        if login_code_required.is_some() && sharing.login_code_required != login_code_required {
            return Err(self
                .tr(
                    "节点未能确认验证码设置。",
                    "The node could not confirm the verification setting.",
                )
                .into());
        }
        self.collaboration.local = Some(sharing);
        Ok(match (password_changed, trusted_hosts_changed) {
            (true, true) => self.tr(
                "密码和信任域名已保存。",
                "Password and trusted domains saved.",
            ),
            (true, false) => self.tr("新密码已生效。", "The new password is active."),
            (false, true) => self.tr("信任域名已保存。", "Trusted domains saved."),
            (false, false) => self.tr("验证码设置已保存。", "Verification setting saved."),
        })
    }

    fn login_code_change(&self) -> Option<bool> {
        let saved = self
            .collaboration
            .local
            .as_ref()
            .and_then(|sharing| sharing.login_code_required);
        self.collaboration.login_code_required.filter(|required| {
            Some(*required) != saved || (*required && self.collaboration.rebind_authenticator)
        })
    }

    fn begin_two_factor_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        let issue = node.begin_two_factor_setup(self.collaboration.rebind_authenticator);
        self.collaboration.authenticator_setup = None;
        self.collaboration.enrollment_expiry = None;
        let placeholder = self.tr("6 位验证码", "Six-digit code");
        self.collaboration.enrollment_code =
            Some(cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)));
        self.collaboration.sharing_settings_result = None;
        self.collaboration.login_code_task = Some(cx.spawn(async move |this, cx| {
            let result = issue
                .await
                .unwrap_or_else(|_| Err("无法绑定验证器".into()))
                .and_then(AuthenticatorSetup::new);
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.login_code_task = None;
                match result {
                    Ok(setup) => {
                        shell.collaboration.authenticator_setup = Some(setup);
                        let timer = cx.background_executor().timer(Duration::from_secs(300));
                        shell.collaboration.enrollment_expiry =
                            Some(cx.spawn(async move |this, cx| {
                                timer.await;
                                let _ = this.update(cx, |shell, cx| {
                                    shell.collaboration.authenticator_setup = None;
                                    shell.collaboration.enrollment_code = None;
                                    shell.collaboration.sharing_settings_result = Some(Err(shell
                                        .tr(
                                            "绑定码已过期，请重新生成。",
                                            "Setup expired. Generate a new code.",
                                        )
                                        .into()));
                                    cx.notify();
                                });
                            }));
                    }
                    Err(error) => shell.collaboration.sharing_settings_result = Some(Err(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn authenticator_enrollment(
        &self,
        setup: &AuthenticatorSetup,
        code_input: Input,
        cx: &Context<Self>,
    ) -> Div {
        let copy_buttons = [
            (
                AuthenticatorField::Key,
                "copy-authenticator-key",
                self.tr("复制设置密钥", "Copy Setup Key"),
            ),
            (
                AuthenticatorField::Uri,
                "copy-authenticator-uri",
                self.tr("复制配置链接", "Copy Setup URI"),
            ),
        ];
        let controls = copy_buttons.map(|(field, id, label)| {
            let label = if setup.copied == Some(field) {
                self.tr("已复制", "Copied")
            } else {
                label
            };
            self.collaboration_button(id, label)
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if let Some(setup) = shell.collaboration.authenticator_setup.as_mut() {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            setup.value(field).to_owned(),
                        ));
                        setup.copied = Some(field);
                        cx.notify();
                    }
                }))
        });
        let palette = self.palette;
        div().flex().flex_wrap().items_center().justify_center().gap_4().p_3()
            .rounded(px(8.0)).border_1().border_color(palette.line).bg(palette.side)
            .child(div().w(px(256.0)).max_w_full().flex_none().child(setup.qr.element(px(256.0))))
            .child(div().flex().flex_col().flex_1().min_w(px(180.0)).max_w_full().gap_2()
                .child(self.text(self.tr(
                    "在验证器中扫描二维码，或手动粘贴设置密钥。然后输入验证器显示的 6 位验证码并保存。",
                    "Scan the QR code in your authenticator or paste the setup key manually. Then enter the six-digit code and save.",
                ), 12.0, palette.muted))
                .child(div().flex().flex_wrap().gap_2().children(controls))
                .child(code_input))
    }

    fn sharing_password_body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let panel = &self.collaboration;
        let busy = panel.local_pending.is_some();
        let modal = panel.modal.as_ref().map(|(modal, _)| *modal);
        let status = panel
            .local
            .as_ref()
            .and_then(|sharing| sharing.web_trusted_hosts.as_ref());
        let changed = panel
            .web_trusted_hosts_input
            .as_ref()
            .zip(status)
            .is_some_and(|(input, saved)| {
                &web_trusted_hosts(input.read(cx).value().as_ref()) != saved
            });
        let requires_enrollment = self.login_code_change() == Some(true);
        let can_save = !busy
            && match modal {
                Some(Modal::SharingPassword) => !self.search.buffer.text.is_empty(),
                Some(Modal::TwoFactor) => {
                    (!requires_enrollment || panel.authenticator_setup.is_some())
                        && self.login_code_change().is_some()
                }
                Some(Modal::TrustedHosts) => changed,
                _ => false,
            };
        let can_issue = !busy && panel.login_code_task.is_none();
        let save_label = if busy {
            self.tr("正在保存…", "Saving…")
        } else if requires_enrollment {
            self.tr("验证并启用", "Verify and Enable")
        } else if modal == Some(Modal::TwoFactor) {
            self.tr("确认关闭", "Turn Off")
        } else {
            self.tr("保存", "Save")
        };
        let app_login = panel
            .local
            .as_ref()
            .filter(|_| modal == Some(Modal::Certificate))
            .and_then(|sharing| {
                Some((
                    sharing.app_url.as_str(),
                    sharing.app_cert_sha256.as_deref()?,
                ))
            });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(modal==Some(Modal::SharingPassword),|body|body.child(self.text(
                self.tr(
                    "共享密码用于 WorkrPi、手机 App 和浏览器登录。保存后，已有登录会话和未使用的授权码会失效。",
                    "Desktop, mobile and browser sign-ins use this password. Saving it invalidates existing sessions and unused codes.",
                ),
                13.0,
                palette.muted,
            ))
            .child(
                div().flex().flex_col().gap_1().min_w_0()
                    .child(self.text(self.tr("新共享密码", "New shared password"), 13.0, palette.text))
                    .child(
                        div().flex().items_center().min_w_0().h(px(34.0)).px_2()
                            .rounded(px(7.0)).border_1().border_color(palette.line)
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|shell, _, window, _| {
                                shell.search.focus.focus(window);
                            }))
                            .child(self.search_input_element(cx)),
                    ),
            )
            .when_some(panel.password_confirmation.as_ref(),|body,input|body
                .child(self.text(self.tr("确认新密码","Confirm New Password"),13.,palette.text))
                .child(self.collaboration_input(input,busy,window,cx))))
            .when(modal==Some(Modal::Certificate), |body|body
                .when_some(self.collaboration_address(),|body,url|body
                    .child(self.collaboration_heading(self.tr("桌面节点地址","Desktop Address")))
                    .child(self.copyable_node_address("copy-desktop-address",&url,cx)))
                .when(app_login.is_none(),|body|body.child(self.text(self.tr("App HTTPS 地址或证书暂不可用。","App HTTPS address or certificate unavailable."),13.,palette.muted))))
            .when_some(app_login, |body, (address, fingerprint)| {
                let grouped = fingerprint.as_bytes().chunks(8)
                    .filter_map(|group| std::str::from_utf8(group).ok())
                    .collect::<Vec<_>>()
                    .join(" ");
                let copied = panel.copied.as_deref() == Some(fingerprint);
                let fingerprint = fingerprint.to_owned();
                body.child(div().flex().flex_col().gap_1()
                    .child(self.text(self.tr("App 登录 HTTPS 地址", "App Sign-in HTTPS Address"), 13.0, palette.text))
                    .child(self.copyable_node_address("copy-app-login-address", address, cx))
                    .child(self.text(self.tr("App 登录证书指纹", "App Sign-in Certificate Fingerprint"), 13.0, palette.text))
                    .child(self.text(grouped, 12.0, palette.muted))
                    .child(self.collaboration_button("copy-app-login-fingerprint", if copied {
                        self.tr("已复制", "Copied")
                    } else {
                        self.tr("复制证书指纹", "Copy Certificate Fingerprint")
                    }).on_click(cx.listener(move |shell, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(fingerprint.clone()));
                        shell.collaboration.copied = Some(fingerprint.clone());
                        cx.notify();
                    }))))
            })
            .when_some(panel.login_code_required, |body, required| {
                body.child(div().flex().flex_col().gap_2()
                    .child(self.text(if required {
                        self.tr("使用共享密码登录桌面和手机时，需要输入验证器上的 6 位动态码。","Desktop and mobile password sign-ins require a six-digit authenticator code.")
                    }else{
                        self.tr("确认关闭两步验证？保存后，客户端使用共享密码登录时不再需要动态码。","Turn off two-factor authentication? Clients will only need the shared password.")
                    },13.,palette.text))
                    .when(panel.rebind_authenticator, |group| group.child(self.text(self.tr(
                        "新验证码验证成功并保存后，旧验证器失效。",
                        "Your current authenticator works until you verify and save the new one.",
                    ), 12.0, palette.muted)))
                    .when(panel.login_code_task.is_some(),|group|group.child(self.text(self.tr("正在生成绑定二维码…","Generating setup code…"),12.,palette.muted)))
                    .when(requires_enrollment, |group| group
                        .when_some(panel.authenticator_setup.as_ref().zip(panel.enrollment_code.as_ref()), |group, (setup, input)| {
                            group.child(self.authenticator_enrollment(setup, self.collaboration_input(input, busy, window, cx), cx))
                        })
                        .when(panel.authenticator_setup.is_none(), |group| group.child(
                            self.dialog_button("issue-login-code", self.tr("生成绑定二维码", "Generate Setup QR Code"), can_issue, false)
                                .when(can_issue, |button| button.on_click(cx.listener(|shell, _, window, cx| shell.begin_two_factor_setup(window, cx)))))))
                )
            })
            .when_some(panel.web_trusted_hosts_input.as_ref(), |body, input| {
                body.child(div().flex().flex_col().gap_1().min_w_0()
                    .child(self.text(self.tr("信任域名", "Trusted Domains"), 13.0, palette.text))
                    .child(self.collaboration_input(input, busy, window, cx))
                    .child(self.text(self.tr(
                        "用逗号分隔域名，可带端口。留空使用默认本机地址。",
                        "Separate hostnames with commas. Ports are optional. Leave blank for the default local addresses.",
                    ), 12.0, palette.muted)))
            })
            .when_some(panel.sharing_settings_result.as_ref(), |body, result| {
                let (text, color) = match result {
                    Ok(text) => (*text, palette.text),
                    Err(error) => (error.as_str(), palette.danger),
                };
                body.child(self.text(text.to_owned(), 13.0, color))
            })
            .when(modal!=Some(Modal::Certificate),|body|body.child(div().flex().justify_end().child(
                self.dialog_button(
                    "save-sharing-settings",
                    save_label,
                    can_save,
                    true,
                )
                .when(can_save, |button| button.tab_index(0).on_click(cx.listener(|shell, _, window, cx| shell.save_sharing_settings(window, cx))))
            )))
    }

    fn access_confirmation(&self, modal: Modal, cx: &Context<Self>) -> Option<(&'static str, Div)> {
        let (title, text, label) = match modal {
            Modal::Revoke => {
                let id = self.collaboration.revoke_id.as_deref()?;
                let text = format!("{} · {}  {}",self.tr("绑定 ID","Binding ID"),id,
                    self.tr("撤销此设备的配对凭据及关联登录。其他设备不受影响。恢复需要重新扫码。",
                        "Revoke this device’s pairing credentials and associated sessions. Other devices are unaffected. Scan again to restore access."));
                (
                    self.tr("撤销设备配对？", "Revoke Pairing?"),
                    text,
                    self.tr("确认撤销", "Revoke"),
                )
            }
            Modal::Pause => (
                self.tr("暂停 WorkrPi 连接？", "Pause WorkrPi Connections?"),
                self.tr(
                    "其他客户端需要重新登录。本机任务和 Web 访问不受影响。",
                    "Clients must sign in again. Local tasks and Web access are unaffected.",
                )
                .to_owned(),
                self.tr("暂停连接", "Pause"),
            ),
            Modal::StopLocal => (
                self.tr("关闭本机协同？", "Turn Off Local Collaboration?"),
                self.tr("立即停止 WorkrPi 连接并关闭协同自启动。本机任务继续运行，Web 设置保持不变。已绑定设备的异地访问将全部撤销，重新启用后需要重新扫码。",
                    "Stop incoming connections and disable startup. All remote bindings will be revoked. Pair again after re-enabling. Local tasks continue and Web settings are unchanged.").to_owned(),
                self.tr("确认关闭", "Turn Off"),
            ),
            Modal::StopWeb => (
                self.tr("停止浏览器访问？", "Stop Browser Access?"),
                self.tr(
                    "当前 Web 连接将结束。桌面和手机连接不受影响。",
                    "Browser connections will close. Desktop and mobile clients stay connected.",
                )
                .to_owned(),
                self.tr("停止 Web", "Stop Web"),
            ),
            _ => return None,
        };
        let cancel = self
            .collaboration_button("access-cancel", self.tr("取消", "Cancel"))
            .on_click(cx.listener(|shell, _, window, cx| {
                shell.close_collaboration_modal(window, cx);
            }));
        let confirm = self
            .collaboration_button("access-confirm", label)
            .on_click(cx.listener(move |shell, _, window, cx| {
                let id = shell.collaboration.revoke_id.take();
                shell.close_collaboration_modal(window, cx);
                match modal {
                    Modal::Revoke => {
                        if let Some(id) = id {
                            shell.update_relay_devices(Some(id), cx)
                        }
                    }
                    Modal::Pause => {
                        shell.refresh_local_sharing(Some(("node.sharing.write", false)), cx)
                    }
                    Modal::StopLocal => shell.change_local_access(None, None, true, cx),
                    Modal::StopWeb => {
                        shell.refresh_local_sharing(Some(("node.web.write", false)), cx)
                    }
                    _ => {}
                }
            }));
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.text(text, 13., self.palette.text))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(confirm),
            );
        Some((title, body))
    }

    pub(super) fn collaboration_modal(
        &self,
        viewport: (f32, f32),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (modal, scope) = self.collaboration.modal.as_ref()?;
        let (id, title, body) = match modal {
            Modal::Signaling => (
                "collaboration-signaling",
                self.tr("高级设置 · 信令服务器", "Advanced Settings · Signaling Server"),
                self.signaling_body(cx),
            ),
            Modal::DeviceName => (
                "collaboration-device-name",
                self.tr("设备名称", "Device Name"),
                self.device_name_body(window, cx),
            ),
            Modal::SharingPassword | Modal::TwoFactor | Modal::TrustedHosts | Modal::Certificate => (
                "collaboration-security",
                match modal {
                    Modal::SharingPassword => self.tr("共享密码","Shared Password"),
                    Modal::TwoFactor => self.tr("两步验证（2FA）","Two-Factor Authentication"),
                    Modal::TrustedHosts => self.tr("Web 信任域名","Web Trusted Domains"),
                    _ => self.tr("地址与证书","Addresses and Certificate"),
                },
                self.sharing_password_body(window,cx),
            ),
            Modal::Revoke | Modal::Pause | Modal::StopLocal | Modal::StopWeb => {
                let (title,body)=self.access_confirmation(*modal,cx)?;
                ("collaboration-confirm",title,body)
            }
            Modal::DownloadWeb => (
                "collaboration-download-web", self.tr("下载 rpi-web", "Download rpi-web"),
                div().flex().flex_col().gap_4()
                    .child(self.text(self.tr("下载并安装支持桌面连接的 rpi-web？安装后可设置端口，再启动 Web 访问。",
                        "Download and install rpi-web for desktop access? After installation you can configure the port and start the service."), 14.0, self.palette.text))
                    .child(div().flex().justify_end().gap_2()
                        .child(self.dialog_button("web-download-cancel", self.tr("取消", "Cancel"), true, false)
                            .tab_index(0).on_click(cx.listener(|shell, _, window, cx| { shell.close_collaboration_modal(window, cx); })))
                        .child(self.dialog_button("web-download-confirm", self.tr("下载并安装", "Download and Install"), true, true)
                            .tab_index(0).on_click(cx.listener(|shell, _, window, cx| shell.install_web_extension(window, cx))))),
            ),
            Modal::Web => (
                "collaboration-web-access",
                self.tr("Web 访问设置", "Web Access Settings"),
                self.web_settings_body(cx),
            ),
        };
        Some(self.settings_modal(
            (id, title),
            scope,
            viewport,
            body,
            Self::close_collaboration_modal,
            cx,
        ))
    }

    fn web_settings_body(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.collaboration;
        let palette = self.palette;
        let access = self.web_access();
        let sharing = self.local_access().ok();
        let installed = self.web_extension_ready();
        let ready = installed && access.is_ok();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(ready, |body| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(self.collaboration_heading(
                            self.tr("允许浏览器访问", "Allow Browser Access"),
                        ))
                        .child(self.access_switch("node.web.write", access, cx)),
                )
                .child(self.web_entry(cx))
            })
            .when_some(
                sharing
                    .filter(|_| installed)
                    .map(|state| state.web.status.as_str())
                    .filter(|status| !status.is_empty()),
                |body, status| body.child(self.text(status.to_owned(), 13.0, palette.muted)),
            )
            .when_some(panel.local_error.as_ref(), |body, error| {
                body.child(self.text(error.clone(), 12.0, palette.danger))
            })
            .when_some(
                sharing
                    .filter(|_| installed)
                    .and_then(|sharing| sharing.web_port.as_ref()),
                |body, state| {
                    let editable = !state.overridden;
                    body.child(self.text(self.tr("监听端口", "Listening Port"), 14.0, palette.text))
                        .when_some(state.listening, |body, port| {
                            body.child(self.text(
                                format!("{} {port}", self.tr("当前端口", "Current port")),
                                12.0,
                                palette.muted,
                            ))
                        })
                        .when(state.restart_required, |body| {
                            body.child(self.text(
                        self.tr(
                            "端口将在下次启动本机节点时生效。",
                            "The new port takes effect the next time the local node starts.",
                        ),
                        12.0,
                        palette.muted,
                    ))
                        })
                        .when(!editable, |body| {
                            body.child(self.text(
                                self.tr(
                                    "端口由环境变量指定。",
                                    "The port is set by an environment variable.",
                                ),
                                12.0,
                                palette.muted,
                            ))
                        })
                        .when(editable, |body| {
                            body.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(34.0))
                                            .px_2()
                                            .rounded(px(7.0))
                                            .border_1()
                                            .border_color(palette.line)
                                            .child(self.search_input_element(cx)),
                                    )
                                    .child(
                                        self.dialog_button(
                                            "save-web-port",
                                            self.tr("保存端口", "Save Port"),
                                            panel.local_pending.is_none(),
                                            true,
                                        )
                                        .tab_index(0)
                                        .when(
                                            panel.local_pending.is_none(),
                                            |button| {
                                                button.on_click(cx.listener(|shell, _, _, cx| {
                                                    shell.save_web_port(cx)
                                                }))
                                            },
                                        ),
                                    ),
                            )
                        })
                },
            )
            .when_some(panel.port_notice.as_ref(), |body, notice| {
                body.child(self.text(notice.clone(), 12.0, palette.text))
            })
    }

    pub(super) fn collaboration_node_details(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let setup = self.local_node_setup_card(cx);
        let nodes = other_nodes(window, Some(cx.entity_id()), cx);
        let saved = self.saved_disconnected_nodes(window, cx);
        let show_nodes = !nodes.is_empty()
            || !saved.is_empty()
            || (setup.is_none()
                && (self.local_node_unavailable()
                    || !self.node.as_ref().is_some_and(Node::is_local)));
        (setup.is_some() || show_nodes).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(setup)
                .when(show_nodes, |body| {
                    body.child(self.current_node_card(nodes, saved, cx))
                })
        })
    }

    pub(super) fn app_download(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let card = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_4()
            .p_4()
            .rounded(px(10.0))
            .border_1()
            .border_color(palette.line);
        let description = div().flex().flex_col().gap_2().child(
            self.collaboration_heading(self.tr("下载 WorkrPi App", "Download the WorkrPi App")),
        );
        let Ok(url) = work_update::desktop_app_download_url(self.download_network()) else {
            return card.child(description.child(self.text(
                self.tr(
                    "App 下载地址配置无效。",
                    "The App download address is invalid.",
                ),
                13.0,
                palette.danger,
            )));
        };
        let code = Qr::encode(url.as_str()).ok();
        card.child(
            description
                .flex_grow()
                .child(self.text(
                    if code.is_some() {
                        self.tr(
                            "用手机相机扫码下载。",
                            "Scan with your phone camera to download.",
                        )
                    } else {
                        self.tr("通过链接下载。", "Use the link to download.")
                    },
                    13.0,
                    palette.muted,
                ))
                .child(
                    div().flex().child(
                        self.collaboration_button(
                            "app-download-link",
                            self.tr("下载 Android APK", "Download Android APK"),
                        )
                        .child(icon("arrow-up-right", 13.0, palette.muted))
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url.as_str()))),
                    ),
                ),
        )
        .when_some(code, |card, code| {
            let side = code.compact_side();
            card.child(div().w(side).max_w_full().child(code.element(side)))
        })
    }

    fn current_node_card(
        &self,
        nodes: Vec<OpenNode>,
        saved: Vec<(String, Option<String>)>,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let local = self.node.as_ref().is_some_and(Node::is_local);
        let title = if self.node.is_some() {
            self.navigation_node_label()
        } else {
            self.tr("未连接", "Disconnected").into()
        };
        let current_row = div()
            .id("collaboration-current-node")
            .flex()
            .items_center()
            .gap_2()
            .child(self.navigation_tooltip(
                self.navigation_node_icon(18.0).id("current-node-status"),
                self.navigation_node_status_tooltip(&title),
            ))
            .child(self.text(title, 14.0, palette.text).flex_1());
        let current_row = if !local && self.node.is_some() && !self.remote_online() {
            self.collaboration_disconnected_row(current_row, cx.entity(), cx)
        } else {
            current_row.into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded(px(10.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.subtle)
            .child(self.collaboration_heading(self.tr("当前节点", "Current Node")))
            .child(current_row)
            .children(self.local_node_recovery_status(true, cx))
            .when(!local, |body| {
                body.when_some(self.collaboration_address(), |body, address| {
                    body.child(self.copyable_node_address("copy-current", &address, cx))
                })
            })
            .when(!nodes.is_empty() || !saved.is_empty(), |body| {
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .mt_1()
                        .pt_2()
                        .border_t_1()
                        .border_color(palette.line)
                        .child(self.text(self.tr("其他节点", "Other Nodes"), 12.0, palette.muted))
                        .children(nodes.into_iter().enumerate().map(|(index, node)| {
                            let target = node.view;
                            let row = div()
                                .id(("collaboration-other-node", target.entity_id()))
                                .flex()
                                .items_center()
                                .gap_2()
                                .py_1()
                                .child(if node.local {
                                    div()
                                        .child(icon("laptop", 16.0, palette.muted))
                                        .into_any_element()
                                } else {
                                    self.navigation_tooltip(
                                        remote_node_icon(16.0, palette.muted, node.online)
                                            .id(("other-node-status", index)),
                                        self.remote_health_label(node.online),
                                    )
                                    .into_any_element()
                                })
                                .child(
                                    self.text(
                                        self.navigation_label_for(target.read(cx)),
                                        13.0,
                                        palette.text,
                                    )
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                                );
                            if !node.local && !node.online {
                                self.collaboration_disconnected_row(row, target, cx)
                            } else {
                                row.child(
                                    self.collaboration_button(
                                        ("switch-node", index),
                                        self.tr("切换节点", "Switch Node"),
                                    )
                                    .on_click(cx.listener(
                                        move |shell, _, window, cx| {
                                            shell.close_settings(window, cx);
                                            Workbench::switch_to(
                                                target.clone(),
                                                window,
                                                cx,
                                                |_, _, _| {},
                                            );
                                        },
                                    )),
                                )
                                .into_any_element()
                            }
                        }))
                        .children(
                            saved
                                .into_iter()
                                .map(|(address, id)| self.saved_node_row(address, id, px(0.0), cx)),
                        ),
                )
            })
    }

    fn collaboration_disconnected_row(
        &self,
        row: Stateful<Div>,
        target: Entity<Self>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let row = row.child(self.text(self.tr("已断开", "Disconnected"), 12.0, self.palette.muted));
        self.node_row_connect_action(
            ("collaboration-node-connect-menu", target.entity_id()),
            row,
            cx,
            super::node_actions::NodeAction::Remove(target.clone()),
            move |shell, window, cx| shell.open_node_reconnect(target.clone(), window, cx),
        )
    }

    pub(super) fn check_node_client(&mut self, cx: &mut Context<Self>) {
        if self.collaboration.client_check.is_some() || self.collaboration.client_install.is_some()
        {
            return;
        }
        let check = cx.background_executor().spawn(async {
            let installed = node_client::installed();
            let ready = installed
                && work_host::setup::runtime_executable()
                    .ok()
                    .is_some_and(|path| {
                        tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .is_ok_and(|rt| {
                                rt.block_on(work_host::setup::supports_node_client(&path))
                            })
                    });
            (installed, ready)
        });
        self.collaboration.client_check = Some(cx.spawn(async move |this, cx| {
            let (installed, ready) = check.await;
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.client_check = None;
                shell.collaboration.client_ready = ready;
                shell.collaboration.client_installed = installed;
                cx.notify();
            });
        }));
    }

    pub(super) fn node_client_ready(&self) -> bool {
        self.collaboration.client_ready && self.collaboration.client_install.is_none()
    }

    pub(super) fn node_client_install_error(&self) -> Option<Div> {
        self.collaboration
            .client_install_error
            .as_ref()
            .map(|error| {
                self.bounded_install_error(
                    "node-client-install-error",
                    self.text(error.clone(), 13.0, self.palette.danger),
                )
            })
    }

    pub(super) fn node_client_install_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let panel = &self.collaboration;
        let checking = panel.client_check.is_some();
        let installing = panel.client_install.is_some() || panel.setup_pending.is_some();
        let label = if checking {
            self.tr("正在检查 rpi-node…", "Checking rpi-node…")
        } else if installing {
            self.tr("正在安装 rpi-node…", "Installing rpi-node…")
        } else if panel.client_installed {
            self.tr("更新 rpi-node", "Update rpi-node")
        } else {
            self.tr("安装 rpi-node", "Install rpi-node")
        };
        self.dialog_button("install-node-client", label, !checking && !installing, true)
            .when(!checking && !installing, |button| {
                button
                    .tab_index(0)
                    .on_click(cx.listener(|shell, _, _, cx| shell.install_node_client(cx)))
            })
    }

    fn install_node_client(&mut self, cx: &mut Context<Self>) {
        if self.collaboration.client_install.is_some() || self.collaboration.setup_pending.is_some()
        {
            return;
        }
        self.collaboration.client_install_error = None;
        let network = self.download_network().clone();
        let install = cx.background_executor().spawn(async move {
            let path = work_host::setup::runtime_executable()?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?
                .block_on(work_host::setup::prepare_node_client(&path, &network))
        });
        self.collaboration.client_install = Some(cx.spawn(async move |this, cx| {
            let error = install.await.err();
            let _ = this.update(cx, |shell, cx| {
                shell.collaboration.client_install = None;
                shell.collaboration.client_install_error = error;
                shell.check_node_client(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn collaboration_install_card(&self, narrow: bool, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let installed = self.collaboration.client_installed;
        let title = if installed {
            self.tr(
                "更新 rpi-node 以连接其他节点",
                "Update rpi-node to connect to other nodes",
            )
        } else {
            self.tr(
                "节点协同需要 rpi-node",
                "Node collaboration requires rpi-node",
            )
        };
        let description = if installed {
            self.tr(
                "当前版本缺少查找或连接其他节点所需的功能。",
                "This version lacks nearby discovery or outgoing connections.",
            )
        } else {
            self.tr("连接其他节点和允许其他 WorkrPi 设备访问本机，都需要在这台电脑上安装扩展。", "Install the extension on this computer to connect to other nodes or allow other WorkrPi devices to connect here.")
        };

        let header = div()
            .flex()
            .items_start()
            .gap_3()
            .p_4()
            .bg(palette.side)
            .child(
                div()
                    .size(px(36.0))
                    .rounded_full()
                    .bg(palette.subtle)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("laptop-phone", 21.0, palette.muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.collaboration_heading(title))
                    .child(self.text(description, 12.0, palette.muted))
                    .when(narrow, |text| {
                        text.child(
                            div()
                                .flex()
                                .mt_1()
                                .child(self.node_client_install_button(cx)),
                        )
                    }),
            )
            .when(!narrow, |header| {
                header.child(self.node_client_install_button(cx))
            });
        let capability = |shape: &'static str, title: &'static str, detail: &'static str| {
            div()
                .flex()
                .items_start()
                .gap_3()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(palette.line)
                .child(icon(shape, 16.0, palette.muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.collaboration_heading(title))
                        .child(self.text(detail, 12.0, palette.muted)),
                )
        };
        div().rounded(px(10.0)).border_1().border_color(palette.line).overflow_hidden().child(header)
            .children(self.node_client_install_error().map(|error| error.mx_4().my_2()))
            .child(capability("nearby-radar", self.tr("连接其他节点", "Connect to Another Node"),
                self.tr("查找附近节点，也可通过地址或二维码连接。", "Find nearby nodes or connect using an address or QR image.")))
            .when(!installed, |card| card.child(capability("laptop", self.tr("其他设备访问本机", "Access from Other Devices"),
                self.tr("安装后可启用本机协同。重启 WorkrPi，再打开「允许 WorkrPi 连接」。", "After installation, enable local collaboration, restart WorkrPi, then turn on Allow WorkrPi Connections."))))
    }

    pub(super) fn outgoing_connections(&self, narrow: bool, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let methods =
            div()
                .flex()
                .gap_2()
                .justify_center()
                .p_3()
                .bg(palette.side)
                .border_color(palette.line)
                .when(narrow, |buttons| {
                    buttons.flex_wrap().justify_start().border_t_1()
                })
                .when(!narrow, |buttons| {
                    buttons.w(px(194.0)).flex_none().flex_col().border_l_1()
                })
                .child(
                    self.connection_method(
                        "manual-node-address",
                        "keyboard",
                        self.tr("输入地址", "Enter Address"),
                    )
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.show_node_connection(None, window, cx)
                    })),
                )
                .child(
                    self.connection_method(
                        "scan-node-address",
                        "qr-image",
                        self.tr("从二维码图片连接", "Connect from a QR Image"),
                    )
                    .on_click(cx.listener(|shell, _, window, cx| shell.choose_node_qr(window, cx))),
                );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        self.collaboration_heading(
                            self.tr("连接其他节点", "Connect to Another Node"),
                        ),
                    )
                    .child(self.connection_list_button(
                        "recent-connections",
                        self.tr("最近连接", "Recent Connections"),
                        ConnectionList::Recent,
                        cx,
                    )),
            )
            .when(
                self.collaboration.connections == Some(ConnectionList::Recent),
                |body| body.child(self.recent_connections(cx)),
            )
            .child(
                div()
                    .flex()
                    .border_1()
                    .border_color(palette.line)
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .when(narrow, |card| card.flex_col())
                    .child(
                        self.nearby_connections(cx)
                            .min_w_0()
                            .when(!narrow, |near| near.flex_1()),
                    )
                    .child(methods),
            )
            .when_some(self.node_connection_notice(), |body, notice| {
                body.child(self.text(notice.to_owned(), 13.0, palette.muted))
            })
    }

    fn connection_method(
        &self,
        id: &'static str,
        shape: &'static str,
        label: &'static str,
    ) -> Stateful<Div> {
        self.collaboration_button(id, "")
            .gap(px(6.0))
            .child(icon(shape, 14.0, self.palette.muted))
            .child(self.text(label, 12.0, self.palette.text))
    }

    fn connection_list_button(
        &self,
        id: &'static str,
        label: &'static str,
        list: ConnectionList,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let active = self.collaboration.connections == Some(list);
        self.button(id, label)
            .tab_index(0)
            .border_1()
            .border_color(self.palette.bg)
            .focus(|button| button.border_color(self.palette.strong_line))
            .gap_1()
            .when(active, |button| button.bg(self.palette.hover))
            .child(icon(
                if active {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.0,
                self.palette.muted,
            ))
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.collaboration.connections =
                    (shell.collaboration.connections != Some(list)).then_some(list);
                cx.notify();
            }))
    }

    fn nearby_connections(&self, cx: &Context<Self>) -> Div {
        let loading = self.collaboration.discovery.is_some();
        let palette = self.palette;
        let radar = icon("nearby-radar", 25.0, palette.info);
        let mark = div()
            .size(px(36.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(palette.info.opacity(0.06));
        let mark = if loading {
            mark.child(self.status_spinner(
                "nearby-radar-sweep",
                Duration::from_millis(2200),
                radar,
            ))
        } else {
            mark.child(radar)
        };
        let label = if loading {
            self.tr("查找中…", "Searching…")
        } else if self.collaboration.nearby.is_some() {
            self.tr("重新查找", "Search Again")
        } else {
            self.tr("开始查找", "Find Nodes")
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div().flex().items_center().gap_2().child(mark).child(
                            div()
                                .child(
                                    self.collaboration_heading(self.tr("附近节点", "Nearby Nodes")),
                                )
                                .child(self.text(
                                    self.tr(
                                        "查找同一局域网中的其他电脑",
                                        "Find other computers on this network",
                                    ),
                                    12.0,
                                    palette.muted,
                                )),
                        ),
                    )
                    .child(
                        self.dialog_button("nearby-nodes", label, !loading, true)
                            .when(!loading, |button| {
                                button.tab_index(0).on_click(
                                    cx.listener(|shell, _, _, cx| shell.refresh_nearby_nodes(cx)),
                                )
                            }),
                    ),
            )
            .when(self.collaboration.nearby.is_some(), |card| {
                let rows = self.nearby_nodes(cx);
                if loading {
                    return card.child(rows);
                }
                card.child(rows.with_animation(
                    "nearby-results-appear",
                    Animation::new(Duration::from_millis(180)),
                    |rows, progress| rows.opacity(0.65 + 0.35 * progress),
                ))
            })
    }

    fn recent_connections(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let recent = &self.node_connection.history.recent;
        self.divided_group()
            .when(!recent.is_empty(), |body| {
                body.child(
                    div().flex().justify_end().child(
                        self.collaboration_button(
                            "clear-node-history",
                            self.tr("清除记录", "Clear History"),
                        )
                        .on_click(
                            cx.listener(|shell, _, _, cx| shell.clear_connection_history(cx)),
                        ),
                    ),
                )
            })
            .when(recent.is_empty(), |body| {
                body.child(self.text(
                    self.tr("暂无远程连接记录。", "No recent remote connections."),
                    12.0,
                    palette.muted,
                ))
            })
            .children(recent.iter().map(|address| {
                let identity = self.node_connection.history.identity(address);
                let current = self.is_current_node(address, identity) && self.remote_online();
                self.connection_row(
                    address,
                    identity,
                    None,
                    current.then_some(self.tr("当前窗口", "Current Window")),
                    "connect-recent",
                    cx,
                )
            }))
    }

    fn nearby_nodes(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let status = match &self.collaboration.nearby {
            Some(Ok(nodes)) => {
                let mut rows = nodes
                    .iter()
                    .filter_map(|node| {
                        let address = normalize_address(&node.endpoint, false).ok()?;
                        let identity = node.probe.node_id();
                        if self.is_current_node(&address, Some(identity)) {
                            return None;
                        }
                        let detail = if node.probe.auth.required {
                            self.tr("需要节点密码", "Node password required")
                        } else {
                            self.tr("无需登录", "No login required")
                        };
                        Some(self.connection_row(
                            &address,
                            Some(identity),
                            node.probe.device_name.as_deref(),
                            Some(detail),
                            "connect-nearby",
                            cx,
                        ))
                    })
                    .peekable();
                if rows.peek().is_some() {
                    return div().child(
                        div()
                            .id("nearby-results")
                            .max_h(px(240.0))
                            .overflow_y_scroll()
                            .children(rows),
                    );
                }
                self.tr(
                    "未发现其他节点。可以直接输入地址。",
                    "No other nodes found. You can enter an address directly.",
                )
            }
            Some(Err(error)) => {
                return div().child(self.text(error.clone(), 12.0, palette.danger));
            }
            None => return div(),
        };
        div().child(self.text(status, 12.0, palette.muted))
    }

    fn connection_row(
        &self,
        address: &str,
        identity: Option<&str>,
        name: Option<&str>,
        detail: Option<&str>,
        kind: &str,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .items_center()
            .gap_2()
            .py_1()
            .border_t_1()
            .border_color(palette.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when_some(name, |text, name| {
                        text.child(
                            self.text(name.to_owned(), 14.0, palette.text)
                                .font_weight(FontWeight::MEDIUM),
                        )
                    })
                    .child(self.node_address(address))
                    .when_some(detail, |text, detail| {
                        text.child(self.text(detail.to_owned(), 12.0, palette.muted))
                    }),
            )
            .when(
                !self.is_current_node(address, identity) || !self.remote_online(),
                |row| {
                    let target = (address.to_owned(), identity.map(str::to_owned));
                    row.child(
                        self.collaboration_button(
                            SharedString::from(format!("{kind}-{address}")),
                            self.tr("连接", "Connect"),
                        )
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                shell.close_collaboration_modal(window, cx);
                                shell.connect_known_node(
                                    target.0.clone(),
                                    target.1.clone(),
                                    window,
                                    cx,
                                )
                            },
                        )),
                    )
                },
            )
    }

    fn authorization_unavailable(&self) -> Option<&str> {
        match self.sharing_access() {
            Err(reason) => Some(reason),
            Ok(false) => Some(self.tr(
                "请先开启「允许 WorkrPi 连接」。",
                "Turn on Allow WorkrPi Connections first.",
            )),
            Ok(true) if self.collaboration.local_pending.is_some() => {
                Some(self.tr("正在更新本机访问状态…", "Updating local access…"))
            }
            Ok(true) if self.app_authorization_target().is_some() => None,
            Ok(true) => Some(
                self.collaboration
                    .local
                    .as_ref()
                    .map(|sharing| sharing.address_hint.as_str())
                    .filter(|hint| !hint.is_empty())
                    .unwrap_or_else(|| {
                        self.tr(
                            "App HTTPS 入口未就绪。",
                            "The App HTTPS endpoint is unavailable.",
                        )
                    }),
            ),
        }
    }

    fn authorization_button(&self, remote: bool, cx: &Context<Self>) -> Stateful<Div> {
        let authorization = self.collaboration_button(
            "authorize-device",
            self.tr("显示本机二维码", "Show QR Code"),
        );
        if remote && !self.roaming_available() {
            return self.unavailable_control(
                authorization,
                self.tr("本机未启用外网发现。", "Remote discovery is unavailable."),
            );
        }
        if let Some(reason) = self.authorization_unavailable() {
            return self.unavailable_control(authorization, reason);
        }
        authorization
            .track_focus(&self.node_share.trigger.clone().tab_stop(true))
            .on_click(cx.listener(|shell, _, window, cx| shell.show_node_share(window, cx)))
    }

    fn collaboration_heading(&self, title: &'static str) -> Div {
        self.text(title, 14.0, self.palette.text)
            .font_weight(FontWeight::SEMIBOLD)
    }

    pub(in crate::shell) fn collaboration_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &'static str,
    ) -> gpui::Stateful<Div> {
        self.button(id, label)
            .border_1()
            .border_color(self.palette.line)
            .tab_index(0)
            .focus(|button| button.border_color(self.palette.strong_line))
            .flex_none()
    }

    fn node_address(&self, address: &str) -> Div {
        self.text(address.to_owned(), 12.0, self.palette.text)
            .font_family("Menlo")
            .min_w_0()
            .truncate()
    }

    fn copyable_node_address(&self, id: &'static str, address: &str, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let key = format!("{id}/{address}");
        let copied = self.collaboration.copied.as_deref() == Some(key.as_str());
        let label = if copied {
            self.tr("已复制", "Copied")
        } else {
            self.tr("复制节点地址", "Copy Node Address")
        };
        let button = self
            .button_frame(id)
            .size(px(26.0))
            .px_0()
            .tab_index(0)
            .hover(move |button| button.bg(palette.hover))
            .focus(move |button| button.bg(palette.hover))
            .child(icon(
                if copied { "check" } else { "copy" },
                14.0,
                if copied {
                    palette.success
                } else {
                    palette.muted
                },
            ))
            .on_click(cx.listener({
                let address = address.to_owned();
                move |shell, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                    shell.collaboration.copied = Some(key.clone());
                    cx.notify();
                }
            }));
        div()
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .child(self.node_address(address))
            .child(self.navigation_tooltip(button, label))
    }

    fn copy_web_address(
        &self,
        id: &'static str,
        address: &str,
        on_card: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let key = format!("{id}/{address}");
        let copied = self.collaboration.copied.as_deref() == Some(key.as_str());
        let address = address.to_owned();
        let label = if copied {
            self.tr("已复制", "Copied")
        } else {
            self.tr("复制网页地址", "Copy Web Address")
        };
        let button = if on_card {
            self.setting_choice(id, label, false).flex_none()
        } else {
            self.collaboration_button(id, label)
        };
        button.on_click(cx.listener(move |shell, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
            shell.collaboration.copied = Some(key.clone());
            cx.notify();
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AuthenticatorField, AuthenticatorSetup, RemoteHealth, app_authorization_target,
        matches_node, web_trusted_hosts,
    };

    #[test]
    fn stale_health_probe_cannot_override_new_connection_evidence() {
        let mut health = RemoteHealth::default();
        assert!(health.observe(true, 0));
        assert!(!health.observe(true, 1));
        assert!(!health.observe(false, 1));
        assert!(health.online);
        assert!(health.observe(false, 2));
        assert!(!health.observe(true, 2));
        assert!(!health.online);
        assert!(health.observe(true, 3));
    }

    #[test]
    fn manual_authenticator_setup_accepts_standard_and_older_uris() {
        let key = "A".repeat(32);
        for params in ["", "&algorithm=SHA1&digits=6&period=30"] {
            let uri = format!(
                "otpauth://totp/WorkrPi:Device%20login?secret={key}&issuer=WorkrPi{params}"
            );
            let setup = AuthenticatorSetup::new(uri.clone()).unwrap();
            assert_eq!(setup.value(AuthenticatorField::Key), key);
            assert_eq!(setup.value(AuthenticatorField::Uri), uri);
        }
        assert!(AuthenticatorSetup::new("otpauth://totp/WorkrPi?issuer=WorkrPi".into()).is_err());
    }

    #[test]
    fn trusted_domain_field_accepts_multiple_hosts_and_an_empty_list() {
        assert_eq!(
            web_trusted_hosts(" work.example.com,work.example.com:8443，local.test "),
            ["work.example.com", "work.example.com:8443", "local.test"]
        );
        assert!(web_trusted_hosts(" ").is_empty());
    }

    #[test]
    fn app_authorization_requires_enabled_sharing_and_its_own_https_origin() {
        let mut sharing = work_host::http::Sharing {
            listening: true,
            enabled: true,
            public_url: "http://computer:13031".into(),
            node_id: "node-a".into(),
            ..Default::default()
        };
        assert!(app_authorization_target(&sharing).is_none());
        sharing.app_url = sharing.public_url.clone();
        assert!(app_authorization_target(&sharing).is_none());
        sharing.app_url = "https://computer:13032/".into();
        assert_eq!(
            app_authorization_target(&sharing),
            Some(("https://computer:13032".into(), "node-a"))
        );
        sharing.enabled = false;
        assert!(app_authorization_target(&sharing).is_none());
    }

    #[test]
    fn verified_identity_joins_aliases_and_distinguishes_reassigned_addresses() {
        let address = "http://computer:13031";
        assert!(matches_node(
            address,
            Some("a"),
            Some("https://proxy"),
            Some("a")
        ));
        assert!(!matches_node(address, Some("a"), Some(address), Some("b")));
        assert!(matches_node(address, None, Some(address), Some("a")));
        assert!(!matches_node(
            address,
            None,
            Some("https://proxy"),
            Some("a")
        ));
    }
}
