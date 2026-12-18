//! Workbench data from an authenticated Work node or the layout sample.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{AbortHandle, JoinHandle};
use work_client::{
    ClientError, MessagePage, MessagePageInfo, MessageSummaryPage, MessageSummaryQuery,
    MessageWindowPage, MessageWindowQuery, Project, ProjectFolders, SessionAccess,
    SessionConnection, SessionEvent, WorkspaceClient, canonical_entry_id,
};
use work_core::api::realtime::{OperationRef, OperationStatus};
use work_core::api::{
    HostResponse, NativeCatalog, PackageAppearance, PendingDialog, PortalInstallReceipt,
    ProviderCatalog, ProviderMutation, ProviderReceipt, SessionActivity, SessionSlashCommands,
    SessionSummary,
};
use work_core::{ApplyResult, MessageBlock, RunProjection, ToolStatus};
use work_viewmodel::observability::metrics::{Context, MessageUsage, Metrics};

#[cfg(feature = "agent-flow-preview")]
pub(crate) mod agent_flow;
pub(crate) mod goal;
pub(crate) mod plugin_project;
pub(crate) mod project_session;
mod project_task;
#[path = "resource_skill_files.rs"]
mod resource_skill_files;
#[cfg(unix)]
mod session_preview;
mod session_trace;
pub(crate) mod sharing_invitations;
use resource_skill_files::read_skill_import;

type ExtensionRemovalResults = Vec<(String, Result<(), String>)>;

type PortalInstallResult = (
    Result<Option<PortalInstallReceipt>, ClientError>,
    Option<NativeCatalog>,
);

// Dropping a Tokio JoinHandle alone detaches the read.
pub(super) struct AbortRead(pub(super) AbortHandle);

impl Drop for AbortRead {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone)]
pub(super) enum HistoryQuery {
    Summaries(MessageSummaryQuery),
    Earlier(String),
    Window(MessageWindowQuery),
}

pub(super) enum HistoryPage {
    Summaries(MessageSummaryPage),
    Earlier(MessagePage),
    Window(MessageWindowPage),
}

pub(super) struct ConversationPreviewPage {
    pub(super) messages: Vec<Value>,
    pub(super) before: Option<String>,
}

#[derive(Clone)]
pub struct ProjectItem {
    pub(super) package_appearance: Option<PackageAppearance>,
    pub id: String,
    pub name: String,
    pub path: String,
    // Keep the index stable for drafts, history, and in-flight callbacks.
    pub(super) removed: bool,
}

impl From<Project> for ProjectItem {
    fn from(project: Project) -> Self {
        Self {
            package_appearance: project.package_appearance,
            id: project.id,
            name: project.name,
            path: project.path,
            removed: false,
        }
    }
}

async fn read_sharing_after_web_start() -> work_host::http::Sharing {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(12);
    loop {
        let sharing = work_host::http::sharing().await;
        if !sharing.web.starting || tokio::time::Instant::now() >= deadline {
            return sharing;
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
}

#[derive(Clone)]
pub struct SessionItem {
    pub(super) package_appearance: Option<PackageAppearance>,
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub last_user_message_at: Option<u64>,
    pub archived: bool,
    // Keep the slot stable for drafts, navigation history and in-flight callbacks.
    pub(super) deleted: bool,
    pub(super) project_removed: bool,
    pub pinned: bool,
    pub activity: Option<SessionActivity>,
    pub(super) catalog_run: CatalogRun,
}

#[derive(Clone, Default)]
pub(super) struct CatalogRun {
    pub(super) cursor: u64,
    pub(super) settlement: Option<Value>,
}

pub(super) struct SettlementReplay {
    pub(super) session_id: String,
    pub(super) after: u64,
    pub(super) through: u64,
    pub(super) settlement: Value,
}

impl SessionItem {
    pub(super) fn last_sent_at(&self) -> u64 {
        self.last_user_message_at.unwrap_or(self.created_at)
    }

    pub(super) fn visible(&self) -> bool {
        !self.archived && !self.deleted && !self.project_removed
    }
}

impl From<SessionSummary> for SessionItem {
    fn from(session: SessionSummary) -> Self {
        Self {
            package_appearance: session.package_appearance,
            id: session.session_id,
            project_id: session.project_id.unwrap_or_default(),
            title: session.title.unwrap_or_default(),
            created_at: session.created_at,
            updated_at: session.updated_at,
            last_user_message_at: session.last_user_message_at,
            archived: session.archived,
            deleted: false,
            project_removed: false,
            pinned: session.pinned,
            activity: session.activity,
            catalog_run: CatalogRun {
                cursor: session.last_seq,
                settlement: session.latest_settlement,
            },
        }
    }
}

pub(crate) struct ProviderWrite {
    pub receipt: Option<ProviderReceipt>,
    pub observed: Option<ProviderCatalog>,
}

pub enum Creation {
    Created(SessionItem),
    WriteFailed(ClientError),
    ReadFailed { id: String, error: ClientError },
}

/// Initial project and session list. Sample conversations are supplied only in sample mode.
pub struct Snapshot {
    pub node: String,
    pub node_id: Option<String>,
    pub device_name: Option<String>,
    pub mode: String,
    pub projects: Vec<ProjectItem>,
    pub sessions: Vec<SessionItem>,
    /// Canonical history messages (the `Value` shape the client already uses).
    pub history: Arc<Vec<Value>>,
    /// Append-only run projection blocks for the selected session.
    pub blocks: Vec<MessageBlock>,
    pub metrics: Metrics,
    pub context: Context,
}

impl Snapshot {
    pub(super) fn column_catalog(&self) -> Self {
        Self {
            node: self.node.clone(),
            node_id: self.node_id.clone(),
            device_name: self.device_name.clone(),
            mode: self.mode.clone(),
            projects: self.projects.clone(),
            sessions: self.sessions.clone(),
            history: Arc::default(),
            blocks: Vec::new(),
            metrics: Metrics::default(),
            context: Context::default(),
        }
    }

    pub(super) fn registered_projects(&self) -> impl Iterator<Item = (usize, &ProjectItem)> {
        self.projects
            .iter()
            .enumerate()
            .filter(|(_, project)| !project.removed)
    }

    fn connected(
        origin: String,
        node_id: Option<String>,
        device_name: Option<String>,
        projects: Vec<Project>,
        sessions: Vec<SessionSummary>,
    ) -> Self {
        Self {
            node: origin,
            node_id,
            device_name,
            mode: "已连接节点".into(),
            projects: projects.into_iter().map(ProjectItem::from).collect(),
            sessions: sessions.into_iter().map(SessionItem::from).collect(),
            history: Arc::default(),
            blocks: Vec::new(),
            metrics: Metrics::default(),
            context: Context::default(),
        }
    }

    pub(super) fn disconnected() -> Self {
        let mut snapshot = Self::connected(String::new(), None, None, Vec::new(), Vec::new());
        snapshot.mode = "未连接".into();
        snapshot
    }

    /// Offline desktop layout sample with a file read, command and an in-progress delegated layout review.
    pub fn fixture() -> Self {
        let read_output = "pub fn theme() { /* test fixture */ }";
        Self {
            node: "fixture-node".into(),
            node_id: None,
            device_name: None,
            mode: "示例 · 未连接".into(),
            projects: vec![
                ProjectItem {
                    package_appearance: None,
                    id: "rpi-work".into(),
                    name: "rpi-work".into(),
                    path: String::new(),
                    removed: false,
                },
                ProjectItem {
                    package_appearance: None,
                    id: "pi-rust".into(),
                    name: "pi-rust".into(),
                    path: String::new(),
                    removed: false,
                },
            ],
            sessions: vec![
                SessionItem {
                    package_appearance: None,
                    id: "dark".into(),
                    project_id: "rpi-work".into(),
                    title: "为工作台添加深色模式".into(),
                    created_at: 1_792_910_000_000,
                    updated_at: 1_792_910_000_000,
                    last_user_message_at: None,
                    archived: false,
                    deleted: false,
                    project_removed: false,
                    pinned: false,
                    activity: Some(SessionActivity::Running),
                    catalog_run: CatalogRun::default(),
                },
                SessionItem {
                    package_appearance: None,
                    id: "architecture".into(),
                    project_id: "rpi-work".into(),
                    title: "梳理 Agent 架构".into(),
                    created_at: 1_792_900_000_000,
                    updated_at: 1_792_900_000_000,
                    last_user_message_at: None,
                    archived: false,
                    deleted: false,
                    project_removed: false,
                    pinned: false,
                    activity: Some(SessionActivity::Inactive),
                    catalog_run: CatalogRun::default(),
                },
                SessionItem {
                    package_appearance: None,
                    id: "mobile".into(),
                    project_id: "rpi-work".into(),
                    title: "检查手机端布局".into(),
                    created_at: 1_792_890_000_000,
                    updated_at: 1_792_890_000_000,
                    last_user_message_at: None,
                    archived: false,
                    deleted: false,
                    project_removed: false,
                    pinned: false,
                    activity: Some(SessionActivity::Inactive),
                    catalog_run: CatalogRun::default(),
                },
                SessionItem {
                    package_appearance: None,
                    id: "rpc".into(),
                    project_id: "pi-rust".into(),
                    title: "验证 RPC 事件协议".into(),
                    created_at: 1_792_880_000_000,
                    updated_at: 1_792_880_000_000,
                    last_user_message_at: None,
                    archived: false,
                    deleted: false,
                    project_removed: false,
                    pinned: false,
                    activity: Some(SessionActivity::Inactive),
                    catalog_run: CatalogRun::default(),
                },
            ],
            history: Arc::new(vec![json!({
                "id": "user-dark",
                "timestamp": 1_792_910_000_000_u64,
                "role": "user",
                "content": "帮我为工作台增加一个深色主题，并保持手机端可用。",
            })]),
            blocks: vec![
                MessageBlock::Text {
                    id: "answer".into(),
                    text: "主题样式已更新，组件测试已通过。正在复查窄窗口下的布局。".into(),
                },
                MessageBlock::ToolCall {
                    id: "read-1".into(),
                    name: "read".into(),
                    arguments: json!({ "path": "src/theme.rs" }).to_string(),
                    output: read_output.into(),
                    status: ToolStatus::Completed,
                },
                MessageBlock::ToolCall {
                    id: "shell-1".into(),
                    name: "bash".into(),
                    arguments:
                        json!({ "command": "cargo test --manifest-path apps/work-desktop/Cargo.toml" })
                            .to_string(),
                    output: "12 passed; 0 failed (test fixture)".into(),
                    status: ToolStatus::Completed,
                },
                MessageBlock::ToolCall {
                    id: "delegate-1".into(),
                    name: "delegate_task".into(),
                    arguments: json!({"task": "复查深色主题和窄窗口布局"}).to_string(),
                    output: json!({"progressPercent": 50}).to_string(),
                    status: ToolStatus::Running,
                },
            ],
            metrics: Metrics::session(Some(&json!({
                "uncachedTokens": 8000,
                "cacheReadTokens": 24000,
                "cacheWriteTokens": 4800,
                "outputTokens": 4800,
                "costTotal": 0.0184,
                "requests": 3,
            }))),
            context: Context::reported(Some(&json!({
                "tokens": 38000,
                "window": 100000,
                "percent": 38,
                "threshold": 84000,
            }))),
        }
    }
}

pub(super) struct ResourceManagement {
    pub receipt: Result<work_core::api::NativeReceipt, ClientError>,
    pub observed: Option<work_core::api::NativeCatalog>,
}

pub(super) struct SessionResourceWrite {
    pub receipt: Result<work_core::api::NativeOperation, ClientError>,
    pub observed: Option<work_core::api::NativeSessionResources>,
}

pub(super) struct ProjectResourceWrite {
    pub receipt: Result<work_core::api::NativeOperation, ClientError>,
    pub observed: Option<work_core::api::NativeProjectResources>,
}

pub(super) struct RelayDevice {
    pub id: String,
    pub name: Option<String>,
    pub issued_at: Option<String>,
    pub expires_at: Option<String>,
}

impl RelayDevice {
    fn parse(value: &Value) -> Result<Self, String> {
        let id = value["id"]
            .as_str()
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 128
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            .ok_or("本机节点返回了无效的 EasyTier 设备标识")?;
        let date = |field: &str| {
            chrono::DateTime::from_timestamp(value[field].as_i64()?, 0).map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
        };
        Ok(Self {
            id: id.to_owned(),
            name: value["deviceName"]
                .as_str()
                .map(str::trim)
                .filter(|name| {
                    !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
                })
                .map(str::to_owned),
            issued_at: date("issuedAt"),
            expires_at: date("expiresAt"),
        })
    }
}

#[test]
fn relay_device_details_require_explicit_metadata() {
    let device = RelayDevice::parse(&json!({"id":"abc-123"})).unwrap();
    assert!(device.name.is_none() && device.issued_at.is_none() && device.expires_at.is_none());
    let device = RelayDevice::parse(&json!({"id":"abc-123","deviceName":"My phone","issuedAt":1700000000,"expiresAt":1702592000})).unwrap();
    assert_eq!(device.name.as_deref(), Some("My phone"));
    assert!(device.issued_at.is_some() && device.expires_at.is_some());
    assert!(RelayDevice::parse(&json!({"id":""})).is_err());
}

pub(crate) struct NodeAuthorization {
    pub(crate) ticket: String,
    pub(crate) node_id: String,
    pub(crate) expires_at: u64,
    pub(crate) certificate_pin: Option<String>,
}

#[derive(Clone)]
pub enum Prompt {
    Text(String),
    Command {
        kind: &'static str,
        payload: Value,
    },
    Attachments {
        content: rpi_extcore::prompt::PromptContent,
        project_files: Option<(
            crate::shell::attachments::AttachmentDirectory,
            Vec<crate::shell::attachments::Attachment>,
        )>,
    },
}

impl Prompt {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text(_) | Self::Attachments { .. } => "prompt",
            Self::Command { kind, .. } => kind,
        }
    }
}

pub(super) enum NodeOpenError {
    VerificationCodeRequired,
    Other(String),
}

impl From<String> for NodeOpenError {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

#[derive(Clone)]
pub struct Node {
    #[cfg(feature = "agent-flow-preview")]
    flows: agent_flow::Registry,
    client: WorkspaceClient,
    _connection: Option<Arc<work_host::node_client::Connection>>,
    pub(super) certificate_pin: Option<String>,
    runtime: Arc<tokio::runtime::Runtime>,
}

impl Node {
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn column_test_node() -> Self {
        Self {
            client: WorkspaceClient::new("http://127.0.0.1:0").unwrap(),
            #[cfg(feature = "agent-flow-preview")]
            flows: Default::default(),
            _connection: None,
            certificate_pin: None,
            runtime: Arc::new(Self::runtime().unwrap()),
        }
    }

    pub(super) fn same_connection(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.runtime, &other.runtime)
    }

    pub fn connect(origin: &str, password: Option<&str>) -> Result<(Snapshot, Self), String> {
        let runtime = Self::runtime()?;
        let certificate_pin = std::env::var("RPI_WORK_NODE_CERT_SHA256").ok();
        let (client, connection) = runtime.block_on(work_host::node_client::connect(
            origin,
            certificate_pin.as_deref(),
        ))?;
        let client = WorkspaceClient::Remote(client);
        let snapshot = runtime.block_on(async {
            let auth = client
                .auth()
                .await
                .map_err(|error| format!("读取认证状态失败：{error}"))?;
            if auth.required && !auth.authenticated {
                let password = password.ok_or("节点需要密码：设置 RPI_WORK_PASSWORD 后重试")?;
                client
                    .login_with_code(
                        password,
                        std::env::var("RPI_WORK_VERIFICATION_CODE").ok().as_deref(),
                    )
                    .await
                    .map_err(|error| format!("登录失败：{error}"))?;
            }
            let projects = client
                .projects()
                .await
                .map_err(|error| format!("项目读取失败：{error}"))?;
            let sessions = client
                .sessions()
                .await
                .map_err(|error| format!("会话读取失败：{error}"))?;
            let (node_id, device_name) = work_viewmodel::config_requests::bounded(
                "读取节点身份",
                client.node_identity_with_name(),
            )
            .await
            .ok()
            .unzip();
            Ok::<_, String>(Snapshot::connected(
                origin.to_owned(),
                node_id,
                device_name.flatten(),
                projects,
                sessions,
            ))
        })?;
        Ok((
            snapshot,
            Self {
                client,
                runtime: Arc::new(runtime),
                #[cfg(feature = "agent-flow-preview")]
                flows: Default::default(),
                _connection: Some(Arc::new(connection)),
                certificate_pin,
            },
        ))
    }

    pub(super) fn local() -> Result<(Snapshot, Self), String> {
        let client = work_host::client().ok_or("本机工作区尚未就绪。")?;
        let runtime = Self::runtime()?;
        let mut snapshot = runtime
            .block_on(async {
                use work_viewmodel::config_requests::bounded;

                let (projects, sessions) = tokio::join!(
                    bounded("读取本机项目", client.projects()),
                    bounded("读取本机会话", client.sessions()),
                );
                Ok::<_, ClientError>(Snapshot::connected(
                    "rpi-work://local".into(),
                    None,
                    None,
                    projects?,
                    sessions?,
                ))
            })
            .map_err(|error| error.to_string())?;
        snapshot.mode = "此电脑".into();
        Ok((
            snapshot,
            Self {
                client,
                runtime: Arc::new(runtime),
                #[cfg(feature = "agent-flow-preview")]
                flows: Default::default(),
                _connection: None,
                certificate_pin: None,
            },
        ))
    }

    fn runtime() -> Result<tokio::runtime::Runtime, String> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|error| format!("无法创建运行时：{error}"))
    }

    pub(super) fn open(
        origin: String,
        expected: Option<String>,
        credential: Option<String>,
        verification_code: Option<String>,
        authorization: Option<NodeAuthorization>,
        certificate_pin: Option<String>,
    ) -> Result<Option<(Snapshot, Self)>, NodeOpenError> {
        use work_viewmodel::connection::{ConnectionOutcome, open_with_code, with_timeout};

        let runtime = Self::runtime()?;
        let pin = authorization
            .as_ref()
            .and_then(|code| code.certificate_pin.clone())
            .or(certificate_pin);
        let (client, connection) =
            runtime.block_on(work_host::node_client::connect(&origin, pin.as_deref()))?;
        let client = WorkspaceClient::Remote(client);
        let using_authorization = authorization.is_some();
        let expected = authorization
            .as_ref()
            .map(|code| code.node_id.clone())
            .or(expected);
        let opened = runtime.block_on(async {
            if let Some(code) = authorization {
                let expired = || {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(true, |elapsed| code.expires_at <= elapsed.as_secs())
                };
                if expired() {
                    return Err("授权已过期，请重新扫码。".into());
                }
                let authorized = with_timeout(async {
                    if client.qr_authorization_node().await?.as_deref() != Some(&code.node_id)
                        || expired()
                    {
                        return Ok(false);
                    }
                    client
                        .redeem_qr_authorization(&code.ticket)
                        .await
                        .map(|auth| auth.authenticated)
                })
                .await;
                if !matches!(authorized, Ok(Ok(true))) {
                    return Err("授权失败，请生成新的二维码后重试。".into());
                }
            } else if let Some(expected) = expected.as_deref() {
                let observed = with_timeout(client.node_identity()).await?.ok();
                if observed.as_deref() != Some(expected) {
                    return Err("发现的节点身份已变化，请刷新附近节点。".into());
                }
            }
            open_with_code(client.clone(), credential, verification_code).await
        })?;
        match opened {
            ConnectionOutcome::PasswordRequired(_) if using_authorization => Err(
                NodeOpenError::Other("节点未确认授权，请生成新的二维码后重试。".into()),
            ),
            ConnectionOutcome::PasswordRequired(_) => Ok(None),
            ConnectionOutcome::VerificationCodeRequired => {
                Err(NodeOpenError::VerificationCodeRequired)
            }
            ConnectionOutcome::Ready(workspace) => {
                if expected.is_some() && expected != workspace.node_id {
                    return Err(NodeOpenError::Other(
                        "发现的节点身份已变化，请刷新附近节点。".into(),
                    ));
                }
                let snapshot = Snapshot::connected(
                    origin,
                    workspace.node_id,
                    workspace.device_name,
                    workspace.projects,
                    workspace.sessions,
                );
                Ok(Some((
                    snapshot,
                    Self {
                        client,
                        runtime: Arc::new(runtime),
                        #[cfg(feature = "agent-flow-preview")]
                        flows: Default::default(),
                        _connection: Some(Arc::new(connection)),
                        certificate_pin: pin,
                    },
                )))
            }
        }
    }

    pub(super) fn read_remote_health(&self) -> JoinHandle<bool> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            tokio::time::timeout(Duration::from_secs(3), async {
                let (health, auth) = tokio::join!(client.health(), client.auth());
                health.is_ok_and(|health| health.ok)
                    && auth.is_ok_and(|auth| !auth.required || auth.authenticated)
            })
            .await
            .unwrap_or(false)
        })
    }

    pub(super) fn plugin_capability(
        &self,
        capability: String,
        arguments: serde_json::Value,
    ) -> JoinHandle<Result<serde_json::Value, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "Invoke inspector capability",
                client.component_capability_bound(&capability, arguments),
            )
            .await
            .map_err(|error| error.to_string())
        })
    }

    pub(super) fn plugin_usage_query(
        &self,
        client: WorkspaceClient,
        query: work_core::api::usage::UsageBatchQuery,
    ) -> JoinHandle<Result<Value, String>> {
        self.runtime.spawn(async move {
            let expected = query.ranges.len();
            let mut report = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                client.usage_batch(query),
            )
            .await
            .map_err(|_| "The usage query timed out".to_owned())?
            .map_err(|_| "Usage reporting is unavailable on this node".to_owned())?;
            if report.buckets.len() != expected {
                return Err("This node does not support usage ranges".into());
            }
            let mut bytes = serde_json::to_vec(&report.buckets)
                .map_err(|error| error.to_string())?
                .len();
            for (index, row) in report.sessions.iter().enumerate() {
                bytes += serde_json::to_vec(row)
                    .map_err(|error| error.to_string())?
                    .len()
                    + 1;
                if bytes > 60 * 1024 {
                    report.sessions.truncate(index);
                    report.truncated = true;
                    break;
                }
            }
            serde_json::to_value(report).map_err(|error| error.to_string())
        })
    }

    pub(super) fn plugin_usage_entries(
        &self,
        client: WorkspaceClient,
        node_id: String,
        query: work_core::api::usage::UsageEntriesQuery,
    ) -> JoinHandle<Result<Value, String>> {
        self.runtime.spawn(async move {
            let changes = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                client.usage_entries(query),
            )
            .await
            .map_err(|_| "The usage sync timed out".to_owned())?
            .map_err(|_| {
                "Usage sync unavailable. Check the cursor range and node version.".to_owned()
            })?;
            let mut value = serde_json::to_value(changes).map_err(|error| error.to_string())?;
            value["nodeId"] = Value::String(node_id);
            Ok(value)
        })
    }

    pub(super) fn check_web_extension(
        &self,
    ) -> JoinHandle<Result<work_host::setup::WebExtension, String>> {
        self.runtime.spawn(async {
            let runtime = work_host::setup::runtime_executable()?;
            work_host::setup::check_web_extension(&runtime).await
        })
    }

    pub(super) fn download_web_extension(
        &self,
        network: work_update::native::gpui::NetworkSettings,
    ) -> JoinHandle<Result<(), String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let runtime = work_host::setup::runtime_executable()?;
            // Clear a previous failed start so saving settings after the download
            // cannot implicitly start the service before the user chooses Start.
            let web = work_host::http::sharing().await.web;
            if web.enabled && !web.listening && !web.starting {
                work_viewmodel::config_requests::bounded(
                    "重置 Web 启动状态",
                    client.component_capability(
                        "node.web.write",
                        serde_json::json!({"enabled": false}),
                    ),
                )
                .await
                .map_err(|error| error.to_string())?;
            }
            work_host::setup::install_web_extension(&runtime, &network).await
        })
    }

    pub(super) fn local_sharing(
        &self,
        change: Option<(&'static str, bool)>,
    ) -> JoinHandle<(work_host::http::Sharing, Option<String>)> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let error = if let Some((capability, enabled)) = change {
                work_viewmodel::config_requests::bounded(
                    "更新本机协同权限",
                    client
                        .component_capability(capability, serde_json::json!({"enabled": enabled})),
                )
                .await
                .err()
                .map(|error| error.to_string())
            } else {
                None
            };
            let sharing = read_sharing_after_web_start().await;
            (sharing, error)
        })
    }

    pub(super) fn stop_local_collaboration(
        &self,
    ) -> JoinHandle<(work_host::http::Sharing, Option<String>)> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let mut error = work_viewmodel::config_requests::bounded(
                "关闭并撤销本机协同授权",
                client.component_capability(
                    "node.sharing.write",
                    json!({"enabled":false,"revokeAll":true}),
                ),
            )
            .await
            .err()
            .map(|e| e.to_string());
            let sharing = read_sharing_after_web_start().await;
            if error.is_none() {
                error = if sharing.enabled {
                    Some("本机仍允许连接，请刷新后重试。".into())
                } else {
                    work_host::setup::disable_collaboration_startup().err()
                };
            }
            (sharing, error)
        })
    }

    pub(super) fn save_sharing_settings(
        &self,
        password: Option<String>,
        web_trusted_hosts: Option<Vec<String>>,
        login_code_required: Option<bool>,
        enrollment_code: Option<String>,
    ) -> JoinHandle<Result<work_host::http::Sharing, String>> {
        let mut args = serde_json::json!({});
        if let Some(password) = password {
            args["newPassword"] = password.into();
        }
        if let Some(hosts) = web_trusted_hosts {
            args["webTrustedHosts"] = hosts.into();
        }
        if let Some(required) = login_code_required {
            args["loginCodeRequired"] = required.into();
        }
        if let Some(code) = enrollment_code {
            args["enrollmentCode"] = code.into();
        }
        self.configure_sharing(args)
    }

    pub(super) fn save_device_name(
        &self,
        name: String,
    ) -> JoinHandle<Result<work_host::http::Sharing, String>> {
        self.configure_sharing(serde_json::json!({"deviceName": name}))
    }

    pub(super) fn configure_sharing(
        &self,
        args: serde_json::Value,
    ) -> JoinHandle<Result<work_host::http::Sharing, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "保存共享设置",
                client.component_capability("node.sharing.configure", args),
            )
            .await
            .map_err(|error| error.to_string())?;
            Ok(read_sharing_after_web_start().await)
        })
    }

    pub(super) fn begin_two_factor_setup(
        &self,
        replace: bool,
    ) -> JoinHandle<Result<String, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let response = work_viewmodel::config_requests::bounded(
                "绑定验证器",
                client.component_capability(
                    "node.sharing.two-factor-setup",
                    if replace {
                        serde_json::json!({"replace": true})
                    } else {
                        serde_json::json!({})
                    },
                ),
            )
            .await
            .map_err(|error| error.to_string())?;
            response
                .as_str()
                .filter(|uri| uri.starts_with("otpauth://totp/") && uri.len() <= 512)
                .map(str::to_owned)
                .ok_or_else(|| "本机节点返回了无效的验证器配置".into())
        })
    }

    pub(super) fn configure_web_port(
        &self,
        port: Option<u16>,
    ) -> JoinHandle<(work_host::http::Sharing, Option<String>)> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let error = work_viewmodel::config_requests::bounded(
                "保存本机 Web 端口",
                client.component_capability("node.web.port", serde_json::json!({"port": port})),
            )
            .await
            .err()
            .map(|error| error.to_string());
            (read_sharing_after_web_start().await, error)
        })
    }

    pub(super) fn relay_credentials(
        &self,
        revoke: Option<String>,
    ) -> JoinHandle<Result<Vec<RelayDevice>, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let result = work_viewmodel::config_requests::bounded(
                "管理 EasyTier 异地设备",
                client.component_capability(
                    "node.easytier.credentials",
                    serde_json::json!({"revoke": revoke}),
                ),
            )
            .await
            .map_err(|error| match error {
                ClientError::Unsupported { .. } => "本机节点需要更新后才能管理漫游设备。".into(),
                error => error.to_string(),
            })?;
            let devices = result
                .as_array()
                .ok_or("本机节点返回了无效的 EasyTier 设备列表")?;
            devices.iter().map(RelayDevice::parse).collect()
        })
    }

    pub(super) fn discover_nearby() -> Result<Vec<work_host::node_client::DiscoveredNode>, String> {
        Self::runtime()?.block_on(work_host::node_client::discover())
    }

    pub(super) fn qr_receipt(&self, id: String) -> JoinHandle<Result<Value, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "查询扫码结果",
                client.component_capability("node.sharing.receipt", json!({"id":id})),
            )
            .await
            .map_err(|e| e.to_string())
        })
    }

    pub(super) fn issue_mobile_authorization(
        &self,
        address: String,
        allow_relay: bool,
    ) -> JoinHandle<Result<work_host::http::MobileAuthorization, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            if !client.is_local() {
                return Err("请在所属电脑签发授权。".into());
            }
            let result = work_viewmodel::config_requests::bounded(
                "签发本机 App 授权",
                client.component_capability(
                    "node.sharing.authorize-app",
                    if allow_relay {
                        serde_json::json!({ "address": address, "allowRelay": true })
                    } else {
                        serde_json::json!({ "address": address })
                    },
                ),
            )
            .await
            .map_err(|error| error.to_string())?;
            serde_json::from_value(result).map_err(|_| "本机节点返回了无效的 App 授权。".into())
        })
    }

    pub(super) fn provider_request_runtime(&self) -> &tokio::runtime::Runtime {
        &self.runtime
    }

    pub(super) fn read_provider_catalog(
        &self,
    ) -> JoinHandle<Result<work_core::api::ProviderCatalog, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取模型供应商", client.provider_catalog())
                .await
        })
    }

    pub(super) fn release_idle_session_hosts(
        &self,
    ) -> JoinHandle<Result<work_core::api::NativeReleaseReport, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "重启空闲会话宿主",
                client.provider_release_hosts(),
            )
            .await
        })
    }

    pub(super) fn mutate_provider(&self, request: ProviderMutation) -> JoinHandle<ProviderWrite> {
        use work_viewmodel::config_requests::bounded;

        let client = self.client.clone();
        self.runtime.spawn(async move {
            let receipt = bounded("保存模型供应商配置", client.provider_mutate(request))
                .await
                .ok();
            let observed = bounded("回读模型供应商配置", client.provider_catalog())
                .await
                .ok();
            ProviderWrite { receipt, observed }
        })
    }

    pub(super) fn resource_client(&self) -> WorkspaceClient {
        self.client.clone()
    }

    pub(super) fn read_install_projects(
        &self,
        client: WorkspaceClient,
    ) -> JoinHandle<Result<Vec<Project>, ClientError>> {
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取安装目标项目", client.projects()).await
        })
    }

    pub(super) fn read_native_catalog(
        &self,
        project: Option<String>,
    ) -> JoinHandle<Result<work_core::api::NativeCatalog, ClientError>> {
        let client = self.resource_client();
        match project {
            Some(project) => self.read_install_catalog(client, project),
            None => self.read_global_install_catalog(client),
        }
    }

    pub(super) fn read_install_catalog(
        &self,
        client: WorkspaceClient,
        project: String,
    ) -> JoinHandle<Result<work_core::api::NativeCatalog, ClientError>> {
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "读取资源目录",
                client.native_catalog(&project),
            )
            .await
        })
    }

    pub(super) fn read_global_install_catalog(
        &self,
        client: WorkspaceClient,
    ) -> JoinHandle<Result<work_core::api::NativeCatalog, ClientError>> {
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "读取节点全局资源目录",
                client.native_global_catalog(),
            )
            .await
        })
    }

    pub(super) fn read_portal_catalog(
        &self,
        query: work_core::api::PortalQuery,
    ) -> JoinHandle<Result<work_core::api::PortalCatalog, ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { client.portal_packages(query).await })
    }

    pub(super) fn read_resource_offers(
        &self,
        kinds: Vec<&'static str>,
    ) -> JoinHandle<Result<Vec<work_core::api::PortalPackage>, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取资源发行版本", async {
                let mut offers = Vec::new();
                for kind in kinds {
                    let mut query = work_core::api::PortalQuery {
                        kind: kind.into(),
                        per_page: 100,
                        ..Default::default()
                    };
                    loop {
                        let catalog = client.portal_packages(query.clone()).await?;
                        let pages = catalog
                            .meta
                            .total
                            .div_ceil(u64::from(catalog.meta.per_page.max(1)));
                        let empty = catalog.items.is_empty();
                        offers.extend(catalog.items);
                        if empty || u64::from(query.page) >= pages || query.page == 10_000 {
                            break;
                        }
                        query.page += 1;
                    }
                }
                Ok(offers)
            })
            .await
        })
    }

    pub(super) fn install_portal_resource(
        &self,
        client: WorkspaceClient,
        project: Option<String>,
        request: work_core::api::PortalInstall,
        download: String,
        progress: watch::Sender<Option<work_core::api::PortalDownloadProgress>>,
    ) -> JoinHandle<PortalInstallResult> {
        self.runtime.spawn(async move {
            // The write is authoritative. Polling is best effort, including when
            // connected to an older node without the progress route.
            let observe = async {
                let delay = if client.is_local() { 150 } else { 750 };
                loop {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    match client.portal_download_progress(&download).await {
                        Ok(Some(phase)) => {
                            progress.send_if_modified(|previous| {
                                if *previous == Some(phase) {
                                    return false;
                                }
                                *previous = Some(phase);
                                true
                            });
                        }
                        Err(ClientError::Api { status, .. }) if status.as_u16() == 404 => break,
                        _ => {}
                    }
                }
            };
            let write = client.portal_install_cancellable(project.as_deref(), request, &download);
            tokio::pin!(write);
            let receipt = tokio::select! {
                biased;
                result = &mut write => result,
                () = observe => write.await,
            };
            if matches!(receipt, Ok(None)) {
                return (receipt, None);
            }
            let _ = progress.send(None);
            drop(progress);
            let observed = work_viewmodel::config_requests::bounded("回读资源目录", async {
                match project.as_deref() {
                    Some(project) => client.native_catalog(project).await,
                    None => client.native_global_catalog().await,
                }
            })
            .await
            .ok();
            (receipt, observed)
        })
    }

    pub(super) fn cancel_portal_download(
        &self,
        client: WorkspaceClient,
        download: String,
    ) -> JoinHandle<Result<work_core::api::PortalDownloadCancel, ClientError>> {
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "取消资源下载",
                client.cancel_portal_download(&download),
            )
            .await
        })
    }

    pub(super) fn read_native_resource_references(
        &self,
        project: Option<String>,
        reference: String,
    ) -> JoinHandle<Result<work_core::api::NativeResourceReferences, ClientError>> {
        let client = self.resource_client();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("检查资源引用", async {
                match project {
                    Some(project) => {
                        client
                            .native_resource_references(&project, &reference)
                            .await
                    }
                    None => client.native_global_resource_references(&reference).await,
                }
            })
            .await
        })
    }

    pub(super) fn manage_native_resource(
        &self,
        client: WorkspaceClient,
        project: Option<String>,
        request: work_core::api::NativeManagement,
        checking: oneshot::Sender<()>,
    ) -> JoinHandle<ResourceManagement> {
        use work_viewmodel::config_requests::bounded;
        self.runtime.spawn(async move {
            // Resource writes can wait behind another mutation on the node.
            let receipt = client.native_manage_at(project.as_deref(), request).await;
            let _ = checking.send(());
            let observed = bounded("回读资源目录", client.native_catalog_at(project.as_deref()))
                .await
                .ok();
            ResourceManagement { receipt, observed }
        })
    }

    pub(super) fn install_plugin_resources(
        client: WorkspaceClient,
        bytes: Vec<u8>,
        host_version: &str,
        changes: work_plugin_api::ExtensionChanges,
    ) -> Result<Vec<work_plugin_api::PluginResourceResult>, String> {
        Self::runtime()?
            .block_on(client.install_local_plugin_with_changes(bytes, host_version, changes))
            .map_err(|error| error.to_string())
    }

    pub(super) fn remove_plugin_extensions(
        client: &WorkspaceClient,
        identities: &std::collections::BTreeMap<String, String>,
    ) -> Result<ExtensionRemovalResults, String> {
        use work_core::api::{NativeKind, NativeManagement, NativeScope};
        if !client.is_local() {
            return Err("Local node required".into());
        }
        Self::runtime()?.block_on(async {
            let catalog = client
                .native_global_catalog()
                .await
                .map_err(|e| e.to_string())?;
            let mut results = Vec::new();
            for (name, expected) in identities {
                let mut entries = catalog.resources.iter().filter(|r| {
                    r.scope == NativeScope::Global
                        && r.kind == NativeKind::Extension
                        && r.name.eq_ignore_ascii_case(name)
                });
                let Some(entry) = entries.next() else {
                    continue;
                };
                let result = if entries.next().is_some()
                    || entry.name != *name
                    || !work_host::plugins::Store::matches_installed_extension(
                        &entry.facts,
                        expected,
                    ) {
                    Err("Installed extension changed or belongs to a different source".into())
                } else {
                    let request = NativeManagement::Remove {
                        reference: entry.reference.clone(),
                    };
                    match client.native_manage_at(None, request).await {
                        Ok(receipt)
                            if receipt.success
                                && receipt.observation["data"]["outcome"] == "removed" =>
                        {
                            Ok(())
                        }
                        Ok(receipt) => Err(receipt.observation["error"]
                            .as_str()
                            .unwrap_or("Removal unconfirmed")
                            .to_owned()),
                        Err(error) => Err(error.to_string()),
                    }
                };
                results.push((name.clone(), result));
            }
            Ok(results)
        })
    }

    pub(super) fn import_native_skill(
        &self,
        project: String,
        path: std::path::PathBuf,
    ) -> JoinHandle<Result<ResourceManagement, String>> {
        use work_viewmodel::config_requests::bounded;
        let client = self.resource_client();
        self.runtime.spawn(async move {
            let request = tokio::task::spawn_blocking(move || read_skill_import(&path))
                .await
                .map_err(|error| error.to_string())??;
            let receipt = bounded("导入项目技能", client.native_manage(&project, request)).await;
            let observed = bounded("回读资源目录", client.native_catalog(&project))
                .await
                .ok();
            Ok(ResourceManagement { receipt, observed })
        })
    }

    pub(super) fn read_project_resources(
        &self,
        project: String,
    ) -> JoinHandle<Result<work_core::api::NativeProjectResources, ClientError>> {
        let client = self.resource_client();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "读取项目默认资源",
                client.native_project_resources(&project),
            )
            .await
        })
    }

    pub(super) fn write_project_resources(
        &self,
        project: String,
        request: work_core::api::NativeApply,
    ) -> JoinHandle<ProjectResourceWrite> {
        use work_viewmodel::config_requests::bounded;
        let client = self.resource_client();
        self.runtime.spawn(async move {
            let receipt = bounded(
                "保存项目默认资源",
                client.native_apply_project(&project, request),
            )
            .await;
            let observed = bounded(
                "回读项目默认资源",
                client.native_project_resources(&project),
            )
            .await
            .ok();
            ProjectResourceWrite { receipt, observed }
        })
    }

    pub(super) fn read_session_resources(
        &self,
        session: String,
    ) -> JoinHandle<Result<work_core::api::NativeSessionResources, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "读取会话资源配置",
                client.native_session_resources(&session),
            )
            .await
        })
    }

    pub(super) fn open_resource_session(
        &self,
        session: String,
    ) -> JoinHandle<Result<SessionSummary, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("打开原会话", client.open_session(&session))
                .await
        })
    }

    pub(super) fn write_session_resources(
        &self,
        session: String,
        request: work_core::api::NativeApply,
    ) -> JoinHandle<SessionResourceWrite> {
        use work_viewmodel::config_requests::bounded;
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let receipt = bounded("保存会话资源配置", client.native_apply(&session, request)).await;
            let observed = bounded(
                "回读会话资源配置",
                client.native_session_resources(&session),
            )
            .await
            .ok();
            SessionResourceWrite { receipt, observed }
        })
    }

    pub(super) fn inspect_native_resource(
        &self,
        project: Option<String>,
        reference: String,
    ) -> JoinHandle<Result<work_core::api::NativeReceipt, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let request = work_core::api::NativeManagement::Inspect { reference };
            work_viewmodel::config_requests::bounded(
                "检查已安装资源",
                client.native_manage_at(project.as_deref(), request),
            )
            .await
        })
    }

    pub fn is_local(&self) -> bool {
        self.client.is_local()
    }

    pub(super) fn close_agent(&self, id: String) -> JoinHandle<Result<(), ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { client.close_idle_session(&id).await })
    }
    pub(super) fn saved_conversations(
        &self,
        project: String,
    ) -> JoinHandle<Result<Vec<work_core::api::SavedConversation>, ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { client.saved_conversations(&project).await })
    }
    pub(super) fn continue_saved_conversation(
        &self,
        project: String,
        id: String,
    ) -> JoinHandle<Result<SessionItem, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            client
                .continue_saved_conversation(&project, &id)
                .await
                .map(Into::into)
        })
    }
    pub(super) fn preview_saved_conversation(
        &self,
        project: String,
        id: String,
    ) -> JoinHandle<Result<ConversationPreviewPage, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let messages = client.preview_saved_conversation(&project, &id).await?;
            Ok(ConversationPreviewPage {
                messages,
                before: None,
            })
        })
    }

    pub(super) fn sessions(&self) -> JoinHandle<Result<Vec<SessionItem>, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取会话状态", client.sessions())
                .await
                .map(|sessions| sessions.into_iter().map(SessionItem::from).collect())
        })
    }

    pub(super) fn replay_session_settlements(
        &self,
        requests: Vec<SettlementReplay>,
    ) -> JoinHandle<Vec<(String, Option<bool>)>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            let mut requests = requests.into_iter();
            let mut results = Vec::new();
            loop {
                while tasks.len() < 4 {
                    let Some(request) = requests.next() else {
                        break;
                    };
                    let client = client.clone();
                    tasks.spawn(async move {
                        let result = tokio::time::timeout(
                            std::time::Duration::from_secs(2),
                            replay_settlement(
                                &client,
                                &request.session_id,
                                request.after,
                                request.through,
                                Some(&request.settlement),
                            ),
                        )
                        .await
                        .ok()
                        .and_then(Result::ok);
                        (request.session_id, result)
                    });
                }
                match tasks.join_next().await {
                    Some(Ok(result)) => results.push(result),
                    Some(Err(_)) => continue,
                    None => return results,
                }
            }
        })
    }

    pub(super) fn confirm_prompt_settlement(
        &self,
        session: String,
        after: u64,
        through: u64,
    ) -> JoinHandle<bool> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            matches!(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    replay_settlement(&client, &session, after, through, None)
                )
                .await,
                Ok(Ok(true))
            )
        })
    }

    pub(super) fn read_turn_timings(
        &self,
        session: String,
        entries: Vec<String>,
    ) -> JoinHandle<Result<Vec<work_client::RunTiming>, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "读取回复耗时",
                client.run_timings(&session, &entries),
            )
            .await
        })
    }

    pub(super) fn read_session_status(
        &self,
        id: String,
    ) -> JoinHandle<Result<SessionSummary, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取会话状态", client.get_session(&id)).await
        })
    }

    pub(super) fn fork_session(
        &self,
        request: crate::shell::session_fork::Request,
        readback: Option<String>,
    ) -> JoinHandle<(
        crate::shell::session_fork::Request,
        crate::shell::session_fork::Outcome,
    )> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let outcome = request.run(&client, readback).await;
            (request, outcome)
        })
    }

    pub fn watch(
        &self,
        id: String,
    ) -> (
        mpsc::Receiver<Result<SessionFrame, ClientError>>,
        AbortHandle,
    ) {
        let client = self.client.clone();
        let (output, rx) = mpsc::channel(4);
        let task = self.runtime.spawn(async move {
            if let Err(error) = watch_session(&client, &id, &output).await {
                let _ = output.send(Err(error)).await;
            }
        });
        (rx, task.abort_handle())
    }

    pub(super) fn read_agent_backends(
        &self,
    ) -> JoinHandle<Result<Vec<work_core::api::AgentBackendOption>, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取节点执行后端", client.agent_backends())
                .await
        })
    }

    pub fn create_session(
        &self,
        project_id: String,
        known_id: Option<String>,
        verify_listing: bool,
        backend: String,
    ) -> JoinHandle<Creation> {
        use work_viewmodel::config_requests::bounded;

        let client = self.client.clone();
        self.runtime.spawn(async move {
            let id = match known_id {
                Some(id) => id,
                // Native startup has its own ready deadline and child cleanup.
                // Give the node time to return the confirmed creation outcome.
                None => match tokio::time::timeout(
                    Duration::from_secs(45),
                    client.create_session_with_backend(Some(&project_id), &backend),
                )
                .await
                .unwrap_or_else(|_| Err(ClientError::RequestTimeout("新建对话".into())))
                {
                    Ok(id) if !id.trim().is_empty() => id,
                    Ok(_) => {
                        return Creation::WriteFailed(ClientError::Protocol(
                            "节点未返回会话标识".into(),
                        ));
                    }
                    Err(error) => return Creation::WriteFailed(error),
                },
            };
            if backend != "rpi" {
                match bounded("核对会话 Agent", client.session_agent_binding(&id)).await {
                    Ok(binding) if binding.backend == backend => (),
                    Ok(_) => {
                        return Creation::ReadFailed {
                            id,
                            error: ClientError::Protocol(
                                "实际 Agent 与所选 Agent 不一致，已阻止发送。".into(),
                            ),
                        };
                    }
                    Err(error) => return Creation::ReadFailed { id, error },
                }
            }
            let summary = bounded("核对新会话", client.get_session(&id))
                .await
                .and_then(|summary| {
                    if summary.session_id == id
                        && summary.project_id.as_deref() == Some(project_id.as_str())
                    {
                        Ok(summary)
                    } else {
                        Err(ClientError::Protocol("新会话身份与请求不一致".into()))
                    }
                });
            let summary = match summary {
                Ok(summary) if verify_listing => bounded("核对独立审阅会话列表", client.sessions())
                    .await
                    .and_then(|listed| {
                        listed
                            .into_iter()
                            .find(|item| {
                                item.session_id == summary.session_id
                                    && !item.archived
                                    && item.project_id == summary.project_id
                            })
                            .ok_or_else(|| {
                                ClientError::Protocol("会话列表尚未确认新的独立审阅会话".into())
                            })
                    }),
                other => other,
            };
            match summary {
                Ok(summary) => Creation::Created(summary.into()),
                Err(error) => Creation::ReadFailed { id, error },
            }
        })
    }

    pub(crate) fn read_capabilities(
        &self,
    ) -> JoinHandle<Result<work_core::api::Capabilities, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取节点操作能力", client.capabilities())
                .await
        })
    }

    pub(crate) fn edit_session(
        &self,
        request: crate::shell::session_management::Request,
        verify_only: bool,
    ) -> JoinHandle<crate::shell::session_management::Outcome> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { request.run(&client, verify_only).await })
    }

    pub fn observe_config(
        &self,
        id: String,
    ) -> JoinHandle<Result<crate::shell::composer_config::Observed, ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { crate::shell::composer_config::observe(&client, &id).await })
    }

    pub fn config_choices(
        &self,
        id: String,
        field: work_viewmodel::config_requests::ConfigField,
    ) -> JoinHandle<crate::shell::composer_config::CatalogResult> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { crate::shell::composer_config::choices(&client, &id, field).await })
    }

    pub fn update_config(
        &self,
        id: String,
        choice: crate::shell::composer_config::Choice,
        evidence: Option<crate::shell::composer_config::Evidence>,
    ) -> JoinHandle<crate::shell::composer_config::ResultState> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            crate::shell::composer_config::update(&client, &id, &choice, evidence).await
        })
    }

    pub fn project_folders(&self, path: String) -> JoinHandle<Result<ProjectFolders, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取节点目录", client.project_folders(&path))
                .await
        })
    }

    pub fn register_project(
        &self,
        request: crate::shell::project_management::Registration,
    ) -> JoinHandle<crate::shell::project_management::ResultState> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { request.run(&client).await })
    }

    pub fn remove_project(&self, id: String) -> JoinHandle<Result<(), ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let result =
                work_viewmodel::config_requests::bounded("移除项目", client.remove_project(&id))
                    .await;
            if result.is_err()
                && work_viewmodel::config_requests::bounded("核对项目列表", client.projects())
                    .await
                    .is_ok_and(|projects| projects.iter().all(|project| project.id != id))
            {
                return Ok(());
            }
            result
        })
    }

    pub fn rename_project(&self, id: String, name: String) -> JoinHandle<Result<Project, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            crate::shell::project_management::rename(&client, &id, &name).await
        })
    }

    pub(super) fn project_git(
        &self,
        id: String,
        request: crate::shell::git_plugin::Request,
    ) -> JoinHandle<Result<crate::shell::git_plugin::Response, ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { request.run(&client, &id).await })
    }

    pub(crate) fn observe_project_changes(
        &self,
        project: String,
        route: Option<crate::shell::project_files::Route>,
        include_git: bool,
    ) -> JoinHandle<Result<crate::shell::project_files::Observation, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "刷新工作树",
                crate::shell::project_files::Observation::read(
                    &client,
                    &project,
                    route.as_ref(),
                    include_git,
                ),
            )
            .await
        })
    }

    pub(super) fn read_checkout(
        &self,
        id: String,
        path: String,
    ) -> JoinHandle<Result<crate::shell::project_files::Contents, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            crate::shell::project_files::read_source(&client, &id, path, true).await
        })
    }

    pub fn read_project(
        &self,
        id: String,
        route: crate::shell::project_files::Route,
    ) -> JoinHandle<Result<crate::shell::project_files::Contents, ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { route.read(&client, &id).await })
    }

    pub(super) fn save_project_file(
        &self,
        project: String,
        request: work_core::api::ProjectFileSave,
    ) -> JoinHandle<Result<(), ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "保存项目文件",
                client.save_project_file(&project, request),
            )
            .await
        })
    }

    pub(super) fn mutate_project_file(
        &self,
        project: String,
        request: work_core::api::ProjectFileMutation,
    ) -> JoinHandle<Result<(), ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { client.mutate_project_file(&project, request).await })
    }

    pub(super) fn project_file_revision(
        &self,
        project: String,
        path: String,
    ) -> JoinHandle<Result<String, ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { client.project_file_revision(&project, &path).await })
    }

    pub(crate) fn project_line_counts(
        &self,
        project: String,
        files: Vec<work_core::api::ChangedFile>,
    ) -> (
        mpsc::Receiver<(String, Option<work_viewmodel::diff_view::LineCounts>)>,
        AbortHandle,
    ) {
        let client = self.client.clone();
        let (output, receiver) = mpsc::channel(4);
        let task = self.runtime.spawn(async move {
            crate::shell::project_files::read_line_counts(&client, &project, files, output).await;
        });
        (receiver, task.abort_handle())
    }

    pub(super) fn read_slash_commands(
        &self,
        session: String,
    ) -> JoinHandle<Result<SessionSlashCommands, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "读取斜杠命令",
                client.session_slash_commands(&session),
            )
            .await
        })
    }

    pub(super) fn btw(&self, id: String, args: String) -> JoinHandle<Result<String, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let reply: HostResponse<Value> = work_viewmodel::config_requests::bounded(
                "执行旁问命令",
                client.command(
                    &id,
                    json!({"type":"execute_command", "command":"btw", "args":args}),
                ),
            )
            .await
            .map_err(|error| error.to_string())?;
            if reply.response_type != "response" || reply.command != "execute_command" {
                return Err("无法核对旁问命令的回执。".into());
            }
            if !reply.success {
                return Err(reply.error.unwrap_or_else(|| "旁问命令执行失败。".into()));
            }
            let data = reply.data.ok_or("节点没有返回旁问内容。")?;
            let text = data["text"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .ok_or("节点没有返回旁问内容。")?;
            if text.starts_with("Unable to run /btw:") {
                return Err(text.to_owned());
            }
            Ok(text.to_owned())
        })
    }

    pub fn prompt(
        &self,
        id: String,
        input: Prompt,
    ) -> JoinHandle<Result<Result<HostResponse<Value>, ClientError>, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            Ok(match input {
                Prompt::Text(text) => client.prompt(&id, &text).await,
                Prompt::Command { kind, payload } => {
                    client
                        .command(&id, work_core::api::payload_with_type(kind, payload))
                        .await
                }
                Prompt::Attachments {
                    content,
                    project_files,
                } => {
                    let content = tokio::task::spawn_blocking(move || {
                        crate::shell::attachments::prepare_attachment_submission(
                            content,
                            project_files
                                .as_ref()
                                .map(|(directory, items)| (directory, items.as_slice())),
                        )
                    })
                    .await
                    .map_err(|_| "准备附件失败。".to_owned())??;
                    client.prompt_content(&id, &content).await
                }
            })
        })
    }

    pub(super) fn read_message_history(
        &self,
        id: String,
        query: HistoryQuery,
    ) -> JoinHandle<Result<HistoryPage, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取历史消息", async {
                match query {
                    HistoryQuery::Summaries(query) => client
                        .message_summaries(&id, &query)
                        .await
                        .map(HistoryPage::Summaries),
                    HistoryQuery::Earlier(before_id) => client
                        .message_page(&id, work_client::MESSAGE_PAGE_SIZE, &before_id)
                        .await
                        .map(HistoryPage::Earlier),
                    HistoryQuery::Window(query) => client
                        .message_window(&id, &query)
                        .await
                        .map(HistoryPage::Window),
                }
            })
            .await
        })
    }

    pub(super) fn read_conversation_preview(
        &self,
        id: String,
        before: Option<String>,
    ) -> JoinHandle<Result<ConversationPreviewPage, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取会话预览", async {
                if let Some(cursor) = before {
                    let page = client
                        .message_page(&id, work_client::MESSAGE_PAGE_SIZE, &cursor)
                        .await?;
                    page.validate_before(&cursor)?;
                    return Ok(ConversationPreviewPage {
                        messages: page.messages,
                        before: page.first_id.filter(|_| page.has_more),
                    });
                }
                let snapshot = client
                    .snapshot_with_limit(&id, work_client::MESSAGE_PAGE_SIZE)
                    .await?;
                if snapshot.session_id != id {
                    return Err(ClientError::Protocol(
                        "preview session does not match request".into(),
                    ));
                }
                let page = work_client::MessagePageInfo::from_snapshot(&snapshot);
                Ok(ConversationPreviewPage {
                    messages: snapshot.messages,
                    before: page.first_id.filter(|_| page.has_more),
                })
            })
            .await
        })
    }

    pub(super) fn read_latest_compaction(
        &self,
        id: String,
        previous: Option<CompactionDetails>,
    ) -> JoinHandle<Option<CompactionDetails>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            // The progress event may precede the write of the native compaction entry.
            for wait in [250, 750] {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let snapshot = work_viewmodel::config_requests::bounded(
                    "读取压缩记录",
                    client.snapshot_with_limit(&id, 12),
                )
                .await
                .ok()?;
                let details = CompactionDetails::from_snapshot(snapshot);
                if details.is_some() && details != previous {
                    return details;
                }
            }
            None
        })
    }

    pub(super) fn read_runtime_state(
        &self,
        id: String,
        has_state: bool,
        has_stats: bool,
    ) -> JoinHandle<Result<work_client::RuntimeState, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let mut state = if has_state {
                work_viewmodel::config_requests::bounded(
                    "读取会话上下文",
                    client.runtime_state(&id),
                )
                .await?
            } else {
                work_client::RuntimeState::default()
            };
            let counters = Metrics::session(state.stats.as_ref());
            if has_stats
                && counters.input.is_none()
                && counters.output.is_none()
                && counters.total.is_none()
            {
                let stats = work_viewmodel::config_requests::bounded(
                    "读取会话用量",
                    client.command_data::<Value>(&id, "get_stats", Value::Null),
                )
                .await;
                match stats {
                    Ok(value) if !value.is_null() => {
                        state.stats = Some(value.get("stats").cloned().unwrap_or(value));
                    }
                    Err(error) if !has_state => return Err(error),
                    _ => {}
                }
            }
            Ok(state)
        })
    }

    pub(super) fn read_model_context_window(
        &self,
        id: String,
        provider: String,
        model_id: String,
    ) -> JoinHandle<Result<Option<u64>, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取模型上下文窗口", async {
                Ok(client.models(&id).await?.into_iter().find_map(|model| {
                    (model.id == model_id && model.provider == provider)
                        .then_some(model.context_window.filter(|window| *window > 0))
                        .flatten()
                }))
            })
            .await
        })
    }

    pub(super) fn read_usage_prefix(
        &self,
        id: String,
        before: String,
    ) -> (watch::Receiver<UsagePrefix>, AbortRead) {
        let (sender, receiver) = watch::channel(UsagePrefix::default());
        let client = self.client.clone();
        let task = self.runtime.spawn(async move {
            let _ = read_message_usage(
                before,
                async |cursor| {
                    work_viewmodel::config_requests::bounded(
                        "读取历史 Token 用量",
                        client.message_page(&id, work_client::MESSAGE_PAGE_SIZE, &cursor),
                    )
                    .await
                },
                |progress| sender.send(progress).is_ok(),
            )
            .await;
        });
        (receiver, AbortRead(task.abort_handle()))
    }

    pub fn read_queue(
        &self,
        id: String,
    ) -> JoinHandle<Result<work_client::QueueSnapshot, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded("读取消息队列", client.queue(&id, false)).await
        })
    }

    pub(super) fn send_now(
        &self,
        session: String,
        message: String,
    ) -> JoinHandle<Result<work_core::api::QueueMutation, ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { client.queue_message(&session, &message, "steer").await })
    }

    pub fn queue_command(
        &self,
        id: String,
        command: Value,
    ) -> JoinHandle<Result<HostResponse<Value>, ClientError>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { client.command(&id, command).await })
    }

    pub fn control(
        &self,
        id: String,
        action: crate::shell::session_action::Action,
    ) -> JoinHandle<Result<crate::shell::session_action::ControlAdmission, ClientError>> {
        use crate::shell::session_action::{Action, abort_admission, dialog_admission};

        let client = self.client.clone();
        self.runtime.spawn(async move {
            match action {
                Action::Abort => client.abort(&id).await.map(abort_admission),
                Action::Reply { request_id, answer } => {
                    let reply = match answer {
                        Some(answer) => {
                            client
                                .dialog_response(&id, &request_id, answer.payload())
                                .await?
                        }
                        None => client.cancel_dialog(&id, &request_id).await?,
                    };
                    Ok(dialog_admission(&reply).map(|result| result.map(|()| None)))
                }
            }
        })
    }

    pub fn receipt(
        &self,
        operation: OperationRef,
    ) -> JoinHandle<Result<OperationStatus, ClientError>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            work_viewmodel::config_requests::bounded(
                "读取操作回执",
                client.operation_status(&operation),
            )
            .await
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct UsagePrefix {
    pub(super) usage: MessageUsage,
    pub(super) entries: usize,
    pub(super) complete: bool,
}

async fn read_message_usage<F>(
    mut before: String,
    mut fetch: impl FnMut(String) -> F,
    mut publish: impl FnMut(UsagePrefix) -> bool,
) -> Result<(), ClientError>
where
    F: std::future::Future<Output = Result<MessagePage, ClientError>>,
{
    let mut progress = UsagePrefix::default();
    let mut seen = std::collections::HashSet::from([before.clone()]);
    // The initial page's total also bounds the immutable prefix before the cursor.
    let mut scan_limit = None;
    let mut pages = 0;
    loop {
        let page = fetch(before).await?;
        let limit = *scan_limit.get_or_insert(page.total);
        if (pages > 0 && page.messages.is_empty())
            || page.messages.iter().any(|message| {
                message["entryId"]
                    .as_str()
                    .is_none_or(|id| !seen.insert(id.to_owned()))
            })
            || seen.len() as u64 > limit
        {
            return Err(ClientError::Protocol("历史 Token 分页不连续".into()));
        }
        progress.usage.extend(&page.messages);
        progress.entries += page.messages.len();
        progress.complete = !page.has_more;
        pages += 1;
        if (progress.complete || pages % 8 == 1) && !publish(progress.clone()) {
            return Ok(());
        }
        if progress.complete {
            return Ok(());
        }
        let Some(first) = page.first_id.filter(|_| !page.messages.is_empty()) else {
            return Err(ClientError::Protocol("历史 Token 分页缺少游标".into()));
        };
        before = first;
    }
}

// Read only the newly observed cursor range, without loading a transcript.
async fn replay_settlement(
    client: &WorkspaceClient,
    session: &str,
    after: u64,
    through: u64,
    expected: Option<&Value>,
) -> Result<bool, ClientError> {
    replay_range(after, through, expected, |cursor| {
        client.subscribe(session, cursor)
    })
    .await
}

async fn replay_range<F>(
    after: u64,
    through: u64,
    expected: Option<&Value>,
    mut subscribe: impl FnMut(u64) -> F,
) -> Result<bool, ClientError>
where
    F: std::future::Future<Output = Result<work_client::EventStream, ClientError>>,
{
    // A long reply can evict the start of this turn from the host's journal.
    // Read the tail first so the settlement also fits a bounded WS queue. A
    // gap alone never proves completion. Check the older range if necessary.
    let tail = after.max(through.saturating_sub(32));
    for (start, end) in [(tail, through), (after, tail)] {
        if start >= end {
            continue;
        }
        let mut stream = subscribe(start).await?;
        loop {
            let event = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx))
                .await
                .ok_or_else(|| ClientError::Protocol("会话事件流已结束".into()))??;
            if event.event_type == "resync_required" {
                return Ok(false);
            }
            let Some(seq) = event.seq else { continue };
            if seq > start
                && seq <= end
                && event.event_type == "agent_settled"
                && event.data.get("lane").is_none_or(|lane| lane == "main")
                && expected.is_none_or(|value| *value == event.data)
            {
                return Ok(true);
            }
            if seq >= end {
                break;
            }
        }
    }
    Ok(false)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CompactionDetails {
    entry: Option<String>,
    pub(super) summary: Option<String>,
    pub(super) tokens_before: Option<u64>,
    pub(super) tokens_after: Option<u64>,
    pub(super) retained_messages: Option<u64>,
}

impl CompactionDetails {
    fn read(value: &serde_json::Value, entry: Option<&str>) -> Self {
        Self {
            entry: entry.filter(|id| !id.is_empty()).map(str::to_owned),
            summary: value["summary"]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned),
            tokens_before: value["tokensBefore"].as_u64(),
            tokens_after: value["tokensAfter"].as_u64(),
            retained_messages: value["retainedMessages"].as_u64(),
        }
    }

    pub(super) fn latest_message(messages: &[serde_json::Value]) -> Option<&serde_json::Value> {
        messages.iter().rev().find(|message| {
            matches!(
                message["role"].as_str(),
                Some("compaction" | "compactionSummary")
            )
        })
    }

    pub(super) fn latest(messages: &[serde_json::Value]) -> Option<Self> {
        let message = Self::latest_message(messages)?;
        Some(Self::read(message, canonical_entry_id(message)))
    }

    pub(super) fn has_details(&self) -> bool {
        self.summary.is_some()
            || self.tokens_before.is_some()
            || self.tokens_after.is_some()
            || self.retained_messages.is_some()
    }

    fn from_snapshot(snapshot: work_client::Snapshot) -> Option<Self> {
        let mut record = Self::latest(&snapshot.messages);
        if let Some(settlement) = snapshot
            .latest_settlement
            .filter(|value| value["outcome"] == "compacted")
        {
            let settled = Self::read(&settlement, settlement["leafId"].as_str());
            match record.as_mut() {
                None => return Some(settled),
                Some(record) if record.entry == settled.entry && settled.entry.is_some() => {
                    record.summary = record.summary.take().or(settled.summary);
                    record.tokens_before = record.tokens_before.or(settled.tokens_before);
                    record.tokens_after = record.tokens_after.or(settled.tokens_after);
                    record.retained_messages =
                        record.retained_messages.or(settled.retained_messages);
                }
                _ => (),
            }
        }
        record
    }
}

pub(super) enum ThinkingBoundary {
    Started(String),
    Finished(String),
    MessageFinished,
}

impl ThinkingBoundary {
    pub(super) fn from_event(event: &str, data: &Value) -> Option<Self> {
        match event {
            "message_update" => Self::from_update(data),
            "message_end" => {
                let message = &data["message"];
                (message["role"]
                    .as_str()
                    .or_else(|| message["kind"].as_str())
                    == Some("assistant"))
                .then_some(Self::MessageFinished)
            }
            _ => None,
        }
    }

    fn from_update(data: &Value) -> Option<Self> {
        let kind = work_core::api::events::message_update_kind(data)?;
        if !matches!(kind, "thinking_start" | "thinking_end") {
            return None;
        }
        let id = canonical_entry_id(&data["message"])
            .or_else(|| data["messageId"].as_str())
            .or_else(|| data["entryId"].as_str())?;
        let index = data["contentIndex"]
            .as_u64()
            .or_else(|| data["assistantMessageEvent"]["contentIndex"].as_u64())?;
        let key = format!("{id}-thinking-{index}");
        Some(if kind == "thinking_start" {
            Self::Started(key)
        } else {
            Self::Finished(key)
        })
    }
}

pub struct SessionFrame {
    pub session_id: String,
    pub history: Arc<Vec<Value>>,
    pub message_page: MessagePageInfo,
    pub projection: RunProjection,
    pub(super) settlement: Option<Arc<work_client::SessionSettlement>>,
    pub access: Option<SessionAccess>,
    pub dialogs: Vec<PendingDialog>,
    pub pending_resume: bool,
    pub event: String,
    pub tool_call_id: Option<String>,
    pub(super) thinking_boundary: Option<ThinkingBoundary>,
    pub compaction_active: Option<bool>,
    pub observed_at: Instant,
}

// Pace projection copies as well as paints. A backed-up consumer gets fewer
// intermediate frames, never fewer events. Control events end the batch early.
fn stream_interval(blocks: &[MessageBlock], queued: bool) -> Duration {
    let large =
        matches!(blocks.last(), Some(MessageBlock::Text { text, .. }) if text.len() >= 32 * 1024);
    Duration::from_millis(if large {
        100
    } else if queued {
        66
    } else {
        33
    })
}

impl SessionFrame {
    pub(super) fn stream_frame_interval(&self) -> Duration {
        stream_interval(&self.projection.blocks, false)
    }

    // Connection has already applied every event. Consecutive text snapshots can
    // share one render, while phase boundaries and control events keep their order.
    pub(super) async fn coalesce_updates(
        mut self,
        updates: &mut mpsc::Receiver<Result<Self, ClientError>>,
        deadline: impl std::future::Future<Output = ()>,
    ) -> (Self, Option<Result<Self, ClientError>>) {
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                biased;
                _ = &mut deadline => return (self, None),
                next = updates.recv() => match next {
                    Some(Ok(frame)) if frame.event == "message_update"
                        && frame.thinking_boundary.is_none()
                        && frame.projection.connection == self.projection.connection
                        && frame.projection.phase == self.projection.phase
                        && frame.pending_resume == self.pending_resume => self = frame,
                    boundary => return (self, boundary),
                },
            }
        }
    }

    fn capture(
        connection: &SessionConnection,
        access: Option<&SessionAccess>,
        event: String,
    ) -> Self {
        Self {
            observed_at: Instant::now(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            session_id: connection.session_id().into(),
            history: connection.shared_messages(),
            message_page: connection.message_page_info().clone(),
            projection: connection.projection().display_snapshot(),
            settlement: connection.latest_settlement(),
            access: access.cloned(),
            dialogs: connection.pending_dialogs().to_vec(),
            pending_resume: connection.pending_resume(),
            event,
        }
    }
}

async fn watch_session(
    client: &WorkspaceClient,
    id: &str,
    output: &mpsc::Sender<Result<SessionFrame, ClientError>>,
) -> Result<(), ClientError> {
    use work_viewmodel::config_requests::bounded;
    let mut connection = if client.is_local() {
        // Explicit open precedes capability reads for an agent released to the CLI.
        client.connect_session(id).await?
    } else {
        let access = bounded("读取会话能力", client.session_access(id)).await?;
        client.connect_session_with_access(id, &access).await?
    };
    let initial_access = connection.subscription_access().clone();
    let mut access = AccessObservation {
        current: Some(initial_access),
        refresh: None,
    };
    if output
        .send(Ok(SessionFrame::capture(
            &connection,
            access.current.as_ref(),
            String::new(),
        )))
        .await
        .is_err()
    {
        return Ok(());
    }
    let mut next_text_snapshot = tokio::time::Instant::now();
    loop {
        if access.refreshed_before(connection.wait_for_event()).await {
            let frame =
                SessionFrame::capture(&connection, access.current.as_ref(), "access".into());
            if output.send(Ok(frame)).await.is_err() {
                return Ok(());
            }
            continue;
        }
        let Some(mut event) = connection.next().await? else {
            break;
        };
        if matches!(
            event.applied,
            ApplyResult::IgnoredStale | ApplyResult::IgnoredDuplicate
        ) {
            continue;
        }
        let streaming =
            event.is_text_delta() && connection.projection().phase == work_core::RunPhase::Text;
        let batch_error = if streaming {
            coalesce_text_deltas(&mut connection, &mut event, next_text_snapshot)
                .await
                .err()
        } else {
            None
        };
        let kind = event.wire.event_type;
        access.observe(&kind, connection.subscription_access(), || {
            refresh_session_access(|| bounded("读取会话能力", client.session_access(id)))
        });
        let mut frame = SessionFrame::capture(&connection, access.current.as_ref(), kind);
        frame.thinking_boundary = ThinkingBoundary::from_event(&frame.event, &event.wire.data);
        if frame.event == "compaction_progress" {
            frame.compaction_active =
                work_core::api::events::main_compaction_progress(&event.wire.data);
        }
        if matches!(
            frame.event.as_str(),
            "tool_execution_start" | "tool_execution_end"
        ) {
            frame.tool_call_id = event.wire.data["toolCallId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
        }
        if output.send(Ok(frame)).await.is_err() {
            return Ok(());
        }
        if let Some(error) = batch_error {
            return Err(error);
        }
        if streaming {
            next_text_snapshot = tokio::time::Instant::now()
                + stream_interval(
                    &connection.projection().blocks,
                    output.capacity() + 1 < output.max_capacity(),
                );
        } else {
            next_text_snapshot = tokio::time::Instant::now();
        }
    }
    Err(ClientError::Protocol("会话事件流已结束".into()))
}

struct AccessObservation<'a> {
    current: Option<SessionAccess>,
    refresh: Option<futures_util::future::BoxFuture<'a, SessionAccess>>,
}

impl<'a> AccessObservation<'a> {
    fn observe<F>(&mut self, event: &str, subscription: &SessionAccess, refresh: impl FnOnce() -> F)
    where
        F: std::future::Future<Output = SessionAccess> + Send + 'a,
    {
        match event {
            "connection_online" => {
                self.current = Some(subscription.clone());
                self.refresh = None;
            }
            "agent_settled" => {
                self.current = None;
                self.refresh = Some(Box::pin(refresh()));
            }
            "connection_offline" | "connection_reconnecting" | "resync_required" => {
                self.current = None;
                self.refresh = None;
            }
            _ => {}
        }
    }

    async fn refreshed_before(
        &mut self,
        event_ready: impl std::future::Future<Output = ()>,
    ) -> bool {
        let Some(read) = self.refresh.as_mut() else {
            return false;
        };
        // A buffered disconnect invalidates its generation's pending access read.
        // Only race readiness: SessionConnection::next can consume an event
        // before awaiting the corresponding history snapshot.
        tokio::select! {
            biased;
            _ = event_ready => false,
            access = read => {
                self.current = Some(access);
                self.refresh = None;
                true
            }
        }
    }
}

async fn refresh_session_access<F>(mut read: impl FnMut() -> F) -> SessionAccess
where
    F: std::future::Future<Output = Result<SessionAccess, ClientError>>,
{
    let mut delay = Duration::from_millis(500);
    loop {
        if let Ok(access) = read().await {
            return access;
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(8));
    }
}

// Apply every delta on the connection before cloning the latest projection.
// A control event remains queued for watch_session to deliver in order.
async fn coalesce_text_deltas(
    connection: &mut SessionConnection,
    last: &mut SessionEvent,
    deadline: tokio::time::Instant,
) -> Result<(), ClientError> {
    if tokio::time::Instant::now() >= deadline {
        return Ok(());
    }
    let timer = tokio::time::sleep_until(deadline);
    tokio::pin!(timer);
    loop {
        tokio::select! {
            biased;
            _ = &mut timer => return Ok(()),
            next = connection.next_text_delta() => {
                let Some(event) = next? else { return Ok(()); };
                if event.applied == ApplyResult::Applied {
                    *last = event;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settlement_replay_recovers_a_long_turn_without_accepting_gaps_or_other_lanes() {
        use std::future::ready;
        let wire = |seq, kind: &str, lane: &str| {
            Ok(work_client::WireEvent {
                id: None,
                seq: Some(seq),
                event_type: kind.into(),
                data: json!({"type":kind,"lane":lane}),
            })
        };
        let feed = |events| {
            ready(Ok(
                Box::pin(futures_util::stream::iter(events)) as work_client::EventStream
            ))
        };
        Node::runtime().unwrap().block_on(async {
            let mut reads = Vec::new();
            let confirmed = replay_range(16, 700, None, |after| {
                reads.push(after);
                if after < 188 {
                    feed(vec![wire(0, "resync_required", "main")])
                } else {
                    feed(vec![
                        wire(699, "agent_settled", "main"),
                        wire(700, "ready", "main"),
                    ])
                }
            })
            .await
            .unwrap();
            assert!(confirmed);
            assert_eq!(reads, [668]);
            for event in [
                wire(51, "agent_settled", "main"),
                wire(60, "agent_settled", "worker"),
                wire(72, "agent_settled", "main"),
                wire(61, "resync_required", "main"),
                wire(61, "agent_end", "main"),
            ] {
                let mut events = Some(vec![event, wire(71, "ready", "main")]);
                assert!(
                    !replay_range(51, 71, None, |_| feed(events.take().unwrap()))
                        .await
                        .unwrap()
                );
            }
            assert!(
                replay_range(16, 100, None, |after| if after == 16 {
                    feed(vec![wire(50, "agent_settled", "main")])
                } else {
                    feed(vec![wire(100, "ready", "main")])
                })
                .await
                .unwrap()
            );
        });
    }

    #[test]
    fn settlement_refresh_recovers_after_a_failed_read_and_yields_to_session_events() {
        use std::future::{pending, ready};
        use work_core::{AgentDescriptor, CapabilitySet, TransportIdentity};

        Node::runtime().unwrap().block_on(async {
            let access = |command: &str| SessionAccess {
                descriptor: AgentDescriptor {
                    identity: TransportIdentity::new("rpi", None, "rpc"),
                    capabilities: CapabilitySet::http_default(),
                },
                supported_commands: vec![command.into()],
                snapshot_limit: true,
                dialog_reply: false,
                prompt_content: None,
            };
            let initial = access("abort");
            let mut observed = AccessObservation {
                current: Some(initial.clone()),
                refresh: None,
            };
            let (attempt, first_failure) = oneshot::channel();
            let mut attempt = Some(attempt);

            observed.observe("agent_settled", &initial, || {
                refresh_session_access(move || {
                    ready(if let Some(signal) = attempt.take() {
                        signal.send(()).unwrap();
                        Err(ClientError::RequestTimeout("读取会话能力".into()))
                    } else {
                        Ok(access("prompt"))
                    })
                })
            });
            // Another stream event arrives while the failed read is backing off.
            assert!(
                !observed
                    .refreshed_before(async { first_failure.await.unwrap() })
                    .await
            );
            assert!(observed.current.is_none());
            assert!(
                tokio::time::timeout(Duration::from_secs(5), observed.refreshed_before(pending()))
                    .await
                    .unwrap()
            );
            assert!(
                observed
                    .current
                    .as_ref()
                    .unwrap()
                    .supports_command("prompt")
            );

            // A buffered disconnect wins even if an earlier read is ready.
            observed.observe("agent_settled", &initial, || ready(access("prompt")));
            assert!(!observed.refreshed_before(ready(())).await);
            observed.observe("connection_offline", &initial, pending);
            assert!(observed.current.is_none());
            assert!(!observed.refreshed_before(pending()).await);
            observed.observe("connection_online", &initial, pending);
            assert!(
                !observed
                    .current
                    .as_ref()
                    .unwrap()
                    .supports_command("prompt")
            );
        });
    }

    #[test]
    fn compaction_details_use_public_history_and_only_merge_matching_settlements() {
        let snapshot = |settlement| {
            serde_json::from_value(json!({
            "sessionId": "session",
            "messages": [
                {"role": "compaction", "entryId": "old", "tokensBefore": 20000},
                {"role": "compaction", "entryId": "new", "tokensBefore": 18000, "retainedMessages": 0,
                 "retainedTail": [{"role": "assistant", "content": "private"}]},
                {"role": "assistant", "entryId": "reply", "summary": "unrelated"}
            ],
            "latestSettlement": settlement,
        })).unwrap()
        };
        let details = CompactionDetails::from_snapshot(snapshot(json!({
            "outcome": "compacted", "leafId": "new", "summary": "Public summary", "tokensAfter": 1200,
        }))).unwrap();
        assert_eq!(details.entry.as_deref(), Some("new"));
        assert_eq!(details.tokens_before, Some(18000));
        assert_eq!(details.tokens_after, Some(1200));
        assert_eq!(details.retained_messages, Some(0));
        assert_eq!(details.summary.as_deref(), Some("Public summary"));
        let details = CompactionDetails::from_snapshot(snapshot(json!({
            "outcome": "compacted", "leafId": "old", "summary": "Previous summary",
        })))
        .unwrap();
        assert_eq!(details.summary, None);
        assert_eq!(details.tokens_after, None);
        assert!(
            CompactionDetails::from_snapshot(
                serde_json::from_value(json!({
                    "sessionId": "session", "latestSettlement": {"outcome": "declined"},
                }))
                .unwrap()
            )
            .is_none()
        );
    }

    fn frame(event: &str, sequence: u64) -> SessionFrame {
        let mut projection = RunProjection::new("session");
        projection.cursor = Some(sequence);
        SessionFrame {
            session_id: "session".into(),
            history: Default::default(),
            message_page: Default::default(),
            settlement: None,
            projection,
            access: None,
            dialogs: Vec::new(),
            pending_resume: false,
            event: event.into(),
            tool_call_id: None,
            thinking_boundary: None,
            compaction_active: None,
            observed_at: Instant::now(),
        }
    }

    #[test]
    fn message_usage_walks_back_from_the_loaded_window_and_rejects_overlap() {
        fn page(before: &str, id: &str, tokens: u64, has_more: bool) -> MessagePage {
            let page = MessagePage {
                messages: vec![json!({
                    "entryId": id, "role": "assistant", "usage": {"totalTokens": tokens}
                })],
                total: 4,
                first_id: Some(id.into()),
                last_id: Some(id.into()),
                before_id: Some(before.into()),
                has_more,
            };
            page.validate_before(before).unwrap();
            page
        }

        Node::runtime().unwrap().block_on(async {
            let mut prefix = UsagePrefix::default();
            read_message_usage(
                "tail".into(),
                async |cursor| {
                    Ok(match cursor.as_str() {
                        "tail" => page(&cursor, "middle", 20, true),
                        "middle" => page(&cursor, "first", 10, false),
                        _ => panic!("unexpected cursor {cursor}"),
                    })
                },
                |update| {
                    prefix = update;
                    true
                },
            )
            .await
            .unwrap();
            assert!(prefix.complete);
            prefix.usage.extend(&[json!({
                "entryId": "tail", "role": "assistant", "usage": {"totalTokens": 30}
            })]);
            assert_eq!(prefix.usage.into_metrics().total, Some(60.0));

            let overlap = read_message_usage(
                "tail".into(),
                async |cursor| {
                    Ok(match cursor.as_str() {
                        "tail" => page(&cursor, "middle", 20, true),
                        "middle" => page(&cursor, "tail", 30, false),
                        _ => panic!("unexpected cursor {cursor}"),
                    })
                },
                |update| {
                    assert!(!update.complete);
                    true
                },
            )
            .await;
            assert!(overlap.is_err());
        });
    }

    #[test]
    fn message_usage_keeps_scanning_after_sixteen_pages() {
        Node::runtime().unwrap().block_on(async {
            let mut updates = Vec::new();
            read_message_usage(
                "240".into(),
                async |cursor| {
                    let index = cursor.parse::<u64>().unwrap() - 1;
                    let entry_id = index.to_string();
                    let page = MessagePage {
                        messages: vec![json!({
                            "entryId": entry_id, "role": "assistant", "usage": {
                                "input": 2, "cacheRead": 8, "cacheWrite": 0, "output": 1,
                            },
                        })],
                        total: 241,
                        first_id: Some(entry_id.clone()),
                        last_id: Some(entry_id),
                        before_id: Some(cursor.clone()),
                        has_more: index > 0,
                    };
                    page.validate_before(&cursor)?;
                    Ok(page)
                },
                |update| {
                    updates.push(update);
                    true
                },
            )
            .await
            .unwrap();
            assert!(
                updates
                    .iter()
                    .any(|update| !update.complete && update.entries > 16)
            );
            let result = updates.pop().unwrap();
            assert!(result.complete);
            assert_eq!(result.entries, 240);
            let counts = result.usage.into_metrics();
            assert_eq!(counts.input, Some(2400.0));
            assert_eq!(counts.output, Some(240.0));
            assert_eq!(counts.cached, Some(1920.0));
        });
    }

    #[test]
    fn streaming_batch_keeps_latest_text_and_delivers_control_events_in_order() {
        Node::runtime().unwrap().block_on(async {
            let (sender, mut receiver) = mpsc::channel(4);
            for (event, sequence) in [
                ("message_update", 2),
                ("tool_execution_start", 3),
                ("message_update", 4),
            ] {
                assert!(sender.try_send(Ok(frame(event, sequence))).is_ok());
            }
            let (update, boundary) = frame("message_update", 1)
                .coalesce_updates(&mut receiver, std::future::pending())
                .await;
            assert_eq!(update.projection.cursor, Some(2));
            assert_eq!(boundary.unwrap().unwrap().event, "tool_execution_start");
            assert_eq!(
                receiver.recv().await.unwrap().unwrap().projection.cursor,
                Some(4)
            );
        });
    }

    #[test]
    fn streaming_batch_publishes_the_last_text_when_the_deadline_is_ready() {
        Node::runtime().unwrap().block_on(async {
            let (_sender, mut receiver) = mpsc::channel(1);
            let (update, boundary) = frame("message_update", 1)
                .coalesce_updates(&mut receiver, std::future::ready(()))
                .await;
            assert_eq!(update.projection.cursor, Some(1));
            assert!(boundary.is_none());
        });
    }

    #[test]
    fn streaming_interval_only_slows_for_a_large_tail() {
        let mut frame = frame("message_update", 1);
        frame.projection.blocks.push(MessageBlock::Text {
            id: "older".into(),
            text: "x".repeat(40 * 1024),
        });
        frame.projection.blocks.push(MessageBlock::Text {
            id: "streaming".into(),
            text: "short".into(),
        });
        assert_eq!(frame.stream_frame_interval(), Duration::from_millis(33));
        assert_eq!(
            stream_interval(&frame.projection.blocks, true),
            Duration::from_millis(66)
        );
        let Some(MessageBlock::Text { text, .. }) = frame.projection.blocks.last_mut() else {
            panic!("missing streaming block");
        };
        text.push_str(&"流".repeat(12 * 1024));
        assert_eq!(frame.stream_frame_interval(), Duration::from_millis(100));
    }
}
