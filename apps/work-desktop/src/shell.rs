//! Native workbench layout. The shared view model owns transcript ordering, tool
//! labels, code tokens and metrics.

#[path = "attachment_storage.rs"]
mod attachment_storage;
#[path = "attachments.rs"]
pub(crate) mod attachments;
#[path = "browser.rs"]
mod browser;
#[path = "btw.rs"]
mod btw;
#[path = "changelog.rs"]
mod changelog;
#[path = "chat_integrations.rs"]
mod chat_integrations;
#[path = "codemode_output.rs"]
mod codemode_output;
#[path = "collaboration.rs"]
mod collaboration;
#[path = "composer_commands.rs"]
mod composer_commands;
#[path = "composer_config.rs"]
pub(crate) mod composer_config;
#[path = "composer_error.rs"]
mod composer_error;
#[path = "plugins/mod.rs"]
mod desktop_plugins;
#[path = "desktop_tools.rs"]
mod desktop_tools;
#[path = "draft_storage.rs"]
mod draft_storage;
#[path = "composer.rs"]
pub(crate) mod editor;
#[path = "exit_guard.rs"]
pub(crate) mod exit_guard;
#[path = "feature_entries.rs"]
mod feature_entries;
#[path = "file_format.rs"]
mod file_format;
#[path = "file_reference.rs"]
mod file_reference;
#[path = "git_plugin.rs"]
pub(crate) mod git_plugin;
#[path = "help.rs"]
mod help;
#[path = "mcp_config.rs"]
mod mcp_config;
#[path = "mcp_settings.rs"]
mod mcp_settings;
#[path = "message_actions.rs"]
mod message_actions;
#[path = "message_attachments.rs"]
mod message_attachments;
#[path = "message_queue.rs"]
mod message_queue;
#[path = "navigation.rs"]
mod navigation;
#[path = "node_actions.rs"]
mod node_actions;
#[path = "node_connection.rs"]
mod node_connection;
#[path = "node_share.rs"]
mod node_share;
#[path = "project_files.rs"]
pub(crate) mod project_files;
#[path = "project_management.rs"]
pub(crate) mod project_management;
#[path = "provider_settings.rs"]
mod provider_settings;
#[path = "question.rs"]
mod question;
#[path = "resource_settings.rs"]
mod resource_settings;
#[path = "review.rs"]
mod review;
#[path = "rich_text.rs"]
mod rich_text;
#[path = "rpi_hosts.rs"]
mod rpi_hosts;
#[path = "session_action.rs"]
pub(crate) mod session_action;
#[path = "session_context.rs"]
mod session_context;
#[path = "session_filter.rs"]
mod session_filter;
#[path = "session_fork.rs"]
pub(crate) mod session_fork;
#[path = "session_management.rs"]
pub(crate) mod session_management;
#[path = "session_menu.rs"]
mod session_menu;
#[path = "session_storage.rs"]
mod session_storage;
#[path = "settings.rs"]
mod settings;
#[path = "startup.rs"]
pub(crate) mod startup;
#[path = "static_html.rs"]
mod static_html;
#[path = "target_context.rs"]
mod target_context;
#[path = "text_selection.rs"]
mod text_selection;
#[path = "tool_files.rs"]
mod tool_files;
#[path = "tool_preview.rs"]
mod tool_preview;
#[path = "tool_progress.rs"]
mod tool_progress;
#[path = "tool_result.rs"]
mod tool_result;
#[path = "tool_timing.rs"]
mod tool_timing;
#[path = "transcript.rs"]
mod transcript;
#[path = "transcript_history.rs"]
mod transcript_history;
#[path = "transcript_search.rs"]
mod transcript_search;
#[path = "turn_changes.rs"]
mod turn_changes;
#[path = "turn_timing.rs"]
mod turn_timing;
#[path = "user_history.rs"]
mod user_history;
#[path = "workbench.rs"]
pub(crate) mod workbench;
#[path = "search.rs"]
mod workbench_search;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use desktop_plugins::Input as PluginInput;
use gpui::{
    Animation, AnimationExt, AnyElement, AnyView, ClipboardItem, Context, CursorStyle, Div, Entity,
    FocusHandle, FontWeight, Hsla, MouseButton, MouseMoveEvent, ScrollHandle, SharedString, Task,
    Window, WindowControlArea, div, img, prelude::*, px, relative,
};
use rpi_extcore::reply::ReplyKind;
use serde_json::Value;
use work_client::{ClientError, LocalError, NoticePhase};
use work_core::{
    ConnectionState, MessageBlock, RunPhase, RunProjection, SettlementOutcome, ToolStatus,
};
use work_plugin_api::UiSlot;
use work_viewmodel::conversation::transcript_view::{
    self, ActivityItem, ContentRef, Part, ToolView,
};
use work_viewmodel::conversation::{markdown, tool_display};
use work_viewmodel::observability::metrics::{grouped, percent, tokens};
use work_viewmodel::session_controls::{
    PendingRequests, SessionControls, SessionObservation, UNSETTLED_REASON, controls,
};
use work_viewmodel::session_receipts::{command_admission, interpret_receipt};
use work_viewmodel::transcript::TranscriptOrder;

use crate::data::{Creation, Node, Prompt, SessionFrame, Snapshot};
use crate::icons::icon;
use crate::prompt::Draft;
use crate::theme::Palette;

const NO_DELIVERY_RECEIPT: &str = "暂无可验证的发送回执，草稿已保留";

#[derive(Clone, Copy, PartialEq, Eq)]
enum InstallFeedback {
    Working,
    UpdateAvailable,
    Success,
    Failed,
    Unconfirmed,
}

const PRIMARY_MODIFIER_LABEL: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl"
};

fn primary_modifier(modifiers: gpui::Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.platform && !modifiers.control
    } else {
        modifiers.control && !modifiers.platform
    }
}

const READING_WIDTH: f32 = 720.0;
const READING_INSET: f32 = 24.0;
const CONVERSATION_AVATAR_SIZE: f32 = 26.0;
const CONVERSATION_AVATAR_GAP: f32 = 8.0;
const MESSAGE_ACTION_GROUP: &str = "transcript-message-actions";
const COMPACT_NAVIGATION_WIDTH: f32 = 700.0;
const EXPANDED_NAVIGATION_WIDTH: f32 = 1200.0;
const NAVIGATION_WIDTH: f32 = 275.0;
const MIN_NAVIGATION_WIDTH: f32 = 220.0;
const WORKBENCH_RAIL_WIDTH: f32 = 42.0;
const MIN_DOCKED_CHAT_WIDTH: f32 = 600.0;
const MIN_INSPECTOR_WIDTH: f32 = 320.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavigationLayout {
    Drawer,
    Collapsed,
    Expanded,
}

impl NavigationLayout {
    fn for_width(width: f32) -> Self {
        if width <= COMPACT_NAVIGATION_WIDTH {
            Self::Drawer
        } else if width < EXPANDED_NAVIGATION_WIDTH {
            Self::Collapsed
        } else {
            Self::Expanded
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    Navigation,
    Inspector,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sidebar {
    Navigation,
    Inspector,
    FileTree,
}

#[derive(Clone, Copy)]
struct SidebarResize {
    side: Sidebar,
    pointer_x: f32,
    width: f32,
}

impl SidebarResize {
    fn width_at(self, pointer_x: f32) -> f32 {
        let delta = pointer_x - self.pointer_x;
        (self.width
            + match self.side {
                Sidebar::Navigation | Sidebar::FileTree => delta,
                Sidebar::Inspector => -delta,
            })
        .round()
    }
}

fn navigation_width_limit(window_width: f32, keep_inspector: bool) -> f32 {
    let available = window_width - WORKBENCH_RAIL_WIDTH - MIN_DOCKED_CHAT_WIDTH;
    if keep_inspector && available >= MIN_NAVIGATION_WIDTH + MIN_INSPECTOR_WIDTH {
        available - MIN_INSPECTOR_WIDTH
    } else {
        available.max(NAVIGATION_WIDTH)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DraftKey {
    Session(usize),
    NewConversation(Option<usize>),
}

impl DraftKey {
    fn composer_id(self) -> gpui::ElementId {
        match self {
            Self::Session(index) => ("session-composer", index).into(),
            Self::NewConversation(Some(index)) => ("project-composer", index).into(),
            Self::NewConversation(None) => "welcome-composer".into(),
        }
    }
}

struct WelcomeSend {
    revision: u64,
    message: String,
    last_attachment: Option<u64>,
    attachment_count: usize,
}

impl WelcomeSend {
    fn matches(&self, draft: &Draft) -> bool {
        draft.can_send()
            && draft.input.revision == self.revision
            && draft.message() == self.message
            && draft.last_attachment() == self.last_attachment
            && draft.attachments.len() == self.attachment_count
    }
}

enum SessionCreation {
    New,
    Configure(work_viewmodel::config_requests::ConfigField),
    Send(WelcomeSend),
    Review,
}

enum CreationError {
    HostStartupTimeout,
    HostUnavailable,
    Failed(String),
    Unknown,
}

impl CreationError {
    fn message(&self) -> &str {
        match self {
            Self::HostStartupTimeout => "rpi 宿主启动超时，节点未创建会话。草稿已保留，可以重试。",
            Self::HostUnavailable => "rpi 未能启动新会话。请检查默认模型及供应商凭据，然后重试。",
            Self::Failed(message) => message,
            Self::Unknown => "新建结果未知。重新连接后可查看节点会话列表。",
        }
    }
}

enum Row {
    User {
        key: String,
        durable_key: bool,
        entry_id: Option<String>,
        sent_time: Option<SharedString>,
        text: String,
        view: Rc<markdown::MarkdownView>,
        attachments: Vec<ContentRef>,
    },
    Notice {
        key: String,
        entry_id: Option<String>,
        source: &'static str,
        phase: NoticePhase,
        view: markdown::MarkdownView,
    },
    Assistant {
        key: String,
        durable_key: bool,
        source: String,
        streaming: bool,
        view: Rc<markdown::MarkdownView>,
        attachments: Vec<ContentRef>,
        reply: Option<ReplyActions>,
    },
    Failure {
        key: String,
        detail: String,
    },
    Stopped {
        key: String,
    },
    Activity {
        key: String,
        items: Vec<ActivityItem>,
    },
}

struct ReplyActions {
    entry_id: Option<String>,
    parts: Vec<Rc<markdown::MarkdownView>>,
}

impl ReplyActions {
    fn can_copy(&self) -> bool {
        self.parts
            .iter()
            .any(|part| !part.copy_text.trim().is_empty())
    }
}

impl Row {
    fn key(&self) -> &str {
        match self {
            Self::User { key, .. }
            | Self::Notice { key, .. }
            | Self::Assistant { key, .. }
            | Self::Failure { key, .. }
            | Self::Stopped { key }
            | Self::Activity { key, .. } => key,
        }
    }

    fn has_durable_key(&self) -> bool {
        match self {
            Self::User { durable_key, .. } | Self::Assistant { durable_key, .. } => *durable_key,
            Self::Notice { entry_id, .. } => entry_id.is_some(),
            Self::Failure { .. } | Self::Stopped { .. } => false,
            Self::Activity { items, .. } => items.iter().any(
                |item| matches!(item, ActivityItem::Tool { block, .. } if !block.id.is_empty()),
            ),
        }
    }

    fn starts_turn(&self) -> bool {
        match self {
            Self::User { .. } => true,
            Self::Notice { phase, .. } => phase.starts_turn(),
            _ => false,
        }
    }

    fn is_progress_reply(&self, following: &[Self]) -> bool {
        self.is_short_reply()
            && following
                .iter()
                .find(|row| !row.is_reasoning_only())
                .is_some_and(Self::has_tools)
    }

    fn reply_target(&self) -> Option<(&str, &ReplyActions)> {
        match self {
            Self::Assistant {
                key,
                reply: Some(reply),
                ..
            } => Some((key, reply)),
            _ => None,
        }
    }

    fn is_reasoning_only(&self) -> bool {
        matches!(self, Self::Activity { items, .. } if items.iter().all(|item| matches!(item, ActivityItem::Note { .. })))
    }

    fn has_tools(&self) -> bool {
        matches!(self, Self::Activity { items, .. } if items.iter().any(|item| matches!(item, ActivityItem::Tool { .. })))
    }

    fn is_short_reply(&self) -> bool {
        matches!(self, Self::Assistant { view, attachments, .. } if attachments.is_empty()
            && matches!(view.nodes.as_slice(), [markdown::Node::Element { tag: markdown::Element::P, .. }]))
    }

    fn spacing_before(&self, previous: Option<&Self>, compact: bool) -> f32 {
        let (comfortable, compact_spacing) = match (previous, self) {
            (None, _) => (0.0, 0.0),
            (Some(_), Self::Failure { .. } | Self::Stopped { .. }) => (6.0, 4.0),
            (Some(Self::User { .. }), Self::User { .. }) => (14.0, 10.0),
            (Some(_), Self::User { .. }) => (28.0, 18.0),
            (Some(Self::User { .. }), _) => (18.0, 12.0),
            (Some(Self::Assistant { .. } | Self::Activity { .. }), Self::Activity { .. }) => {
                (8.0, 6.0)
            }
            (Some(Self::Activity { .. }), Self::Assistant { .. }) => (12.0, 8.0),
            _ => (24.0, 14.0),
        };
        if compact {
            compact_spacing
        } else {
            comfortable
        }
    }
}

pub struct Shell {
    snapshot: Snapshot,
    node: Option<Node>,
    startup: Option<startup::Setup>,
    local_recovery: Option<startup::LocalRecovery>,
    desktop_tools: Option<gpui::Task<()>>,
    watcher: Option<(Task<()>, tokio::task::AbortHandle)>,
    frame: Option<SessionFrame>,
    actions: HashMap<usize, session_action::Request>,
    next_action: u64,
    checking_receipts: HashSet<usize>,
    load_error: Option<String>,
    conversation_error_view: Option<composer_error::ErrorView>,
    run_timing: session_context::RunTiming,
    turn_timings: turn_timing::TurnTimings,
    tool_timings: tool_timing::ToolTimings,
    turn_changes: turn_changes::Cache,
    palette: Palette,
    preferences: settings::Preferences,
    settings: settings::Panel,
    changelog: Option<changelog::Dialog>,
    collaboration: collaboration::Panel,
    node_connection: node_connection::Form,
    node_actions: node_actions::Panel,
    node_share: node_share::Share,
    resource_tab: Option<resource_settings::ResourceTab>,
    resource_inspect_focus: FocusHandle,
    resource_settings: resource_settings::Panel,
    provider_settings: provider_settings::Panel,
    chat_integrations: chat_integrations::Panel,
    mcp_settings: mcp_settings::Panel,
    rpi_hosts: rpi_hosts::Panel,
    search: editor::SearchInput,
    resource_search: editor::SearchInput,
    workbench_search: workbench_search::Panel,
    session_context: session_context::Panel,
    finish_notice: Option<(SharedString, Task<()>)>,
    window_active: bool,
    queue: message_queue::Panel,
    dark: bool,
    navigation_layout: NavigationLayout,
    navigation_open: Option<bool>,
    navigation_width: Option<f32>,
    navigation: navigation::Panel,
    overview_open: bool,
    auto_hide_empty_changes: bool,
    immersive: bool,
    immersive_overlay: Option<Overlay>,
    immersive_toggle: FocusHandle,
    inspector_focus: FocusHandle,
    inspector_fullscreen: bool,
    inspector_width: Option<f32>,
    file_tree_width: Option<f32>,
    sidebar_resize: Option<SidebarResize>,
    overlay: Option<Overlay>,
    session_history: Vec<(Option<usize>, Option<usize>)>,
    history_position: usize,
    files: project_files::Panel,
    attachment_panel: message_attachments::AttachmentPanel,
    git_plugin: git_plugin::Plugin,
    comment: Option<review::Comment>,
    project_form: project_management::Form,
    project_menu: Option<navigation::ProjectMenu>,
    session_menu: Option<session_menu::Menu>,
    session_shortcut: Option<(session_menu::Action, Instant)>,
    approvals_focus: FocusHandle,
    welcome_project_picker: bool,
    question: Option<question::Question>,
    settled_question_focus: Option<(usize, FocusHandle)>,
    question_drafts: question::QuestionDrafts,
    session_management: session_management::Panel,
    session_filter: session_filter::Panel,
    session_fork: session_fork::Panel,
    session_catalog_revision: u64,
    browser: browser::Tabs,
    composer_config: composer_config::Panel,
    composer_commands: composer_commands::Menu,
    slash_catalog: composer_commands::SessionCatalog,
    btw: btw::Panel,
    desktop_plugins: desktop_plugins::Catalog,
    plugin_ui: desktop_plugins::State,
    file_references: file_reference::Panel,
    creating_session: Option<Task<()>>,
    review_after_bind: Option<usize>,
    send_after_bind: Option<(usize, WelcomeSend)>,
    creation_error: Option<CreationError>,
    creation_readback: Option<(usize, String)>,
    navigation_revision: u64,
    rows: Vec<Row>,
    transcript_history: Arc<Vec<Value>>,
    earlier_history: transcript_history::History,
    project: Option<usize>,
    session: Option<usize>,
    transcript_session: Option<usize>,
    transcript_scroll: ScrollHandle,
    transcript_focus: FocusHandle,
    transcript_search: transcript_search::Find,
    user_history: user_history::History,
    reading_keyboard_focus: bool,
    reading: transcript::Reading,
    drafts: HashMap<DraftKey, Draft>,
    draft_storage: Option<draft_storage::Storage>,
    composer_repaint: Entity<()>,
    transcript_view: Entity<transcript::View>,
    _draft_observer: gpui::Subscription,
    _save_on_release: gpui::Subscription,
    _save_on_quit: gpui::Subscription,
    selecting_attachments: HashSet<DraftKey>,
    focus: FocusHandle,
    input_layout: Option<editor::Layout>,
    input_caret: Option<editor::CaretBlink>,
    input_dragging: bool,
    order: TranscriptOrder,
    /// One-shot diagnostic so a headless launch can prove the first frame ran.
    traced: bool,
}

impl Shell {
    pub fn new(
        snapshot: Snapshot,
        node: Option<Node>,
        appearance: gpui::WindowAppearance,
        cx: &mut Context<Self>,
    ) -> Self {
        let fixture = node.is_none();
        let load_plugins = !fixture || snapshot.node.is_empty();
        let session = if fixture {
            snapshot
                .sessions
                .iter()
                .position(|session| session.id == "dark")
        } else {
            snapshot
                .sessions
                .iter()
                .enumerate()
                .filter(|(_, session)| !session.archived)
                .max_by_key(|(_, session)| session.updated_at)
                .map(|(index, _)| index)
        };
        let project = match session {
            Some(index) => snapshot
                .projects
                .iter()
                .position(|project| project.id == snapshot.sessions[index].project_id),
            None => (!snapshot.projects.is_empty()).then_some(0),
        };
        let mut order = TranscriptOrder::default();
        let rows = present_rows(
            &mut order,
            "fixture",
            &snapshot.history,
            &snapshot.blocks,
            None,
            PendingRequests::default(),
            &[],
        );
        let (settings, preferences) = settings::Panel::new(cx);
        let navigation = navigation::Panel::new(
            cx,
            project.map(|index| snapshot.projects[index].id.as_str()),
        );
        let mut shell = Self {
            session: session.filter(|_| fixture),
            transcript_session: session.filter(|_| fixture),
            transcript_scroll: ScrollHandle::new(),
            transcript_focus: cx.focus_handle(),
            transcript_search: transcript_search::Find::new(cx),
            user_history: user_history::History::new(cx),
            reading_keyboard_focus: false,
            project,
            transcript_history: snapshot.history.clone(),
            earlier_history: transcript_history::History::default(),
            snapshot,
            node,
            startup: None,
            local_recovery: None,
            desktop_tools: None,
            watcher: None,
            frame: None,
            actions: HashMap::new(),
            next_action: 0,
            checking_receipts: HashSet::new(),
            load_error: None,
            conversation_error_view: None,
            run_timing: session_context::RunTiming::default(),
            turn_timings: turn_timing::TurnTimings::default(),
            tool_timings: tool_timing::ToolTimings::default(),
            turn_changes: turn_changes::Cache::default(),
            palette: Palette::from_theme(
                preferences.theme_definition(),
                false,
                preferences.compact,
            ),
            preferences,
            settings,
            changelog: None,
            collaboration: collaboration::Panel::default(),
            node_connection: node_connection::Form::new(cx),
            node_actions: node_actions::Panel::default(),
            node_share: node_share::Share::new(cx),
            resource_tab: None,
            resource_inspect_focus: cx.focus_handle().tab_stop(true),
            resource_settings: resource_settings::Panel::default(),
            provider_settings: provider_settings::Panel::default(),
            chat_integrations: chat_integrations::Panel::default(),
            mcp_settings: mcp_settings::Panel::default(),
            rpi_hosts: rpi_hosts::Panel::default(),
            search: editor::SearchInput::new(cx),
            resource_search: editor::SearchInput::new(cx),
            workbench_search: workbench_search::Panel::new(cx),
            session_context: session_context::Panel::new(cx),
            finish_notice: None,
            window_active: false,
            queue: message_queue::Panel::default(),
            dark: false,
            navigation_layout: NavigationLayout::Expanded,
            navigation_open: None,
            navigation_width: None,
            navigation,
            overview_open: false,
            auto_hide_empty_changes: true,
            immersive: false,
            immersive_overlay: None,
            immersive_toggle: cx.focus_handle().tab_stop(true),
            inspector_focus: cx.focus_handle(),
            inspector_fullscreen: false,
            inspector_width: None,
            file_tree_width: None,
            sidebar_resize: None,
            overlay: None,
            session_history: vec![(project, session)],
            history_position: 0,
            files: project_files::Panel::default(),
            attachment_panel: Default::default(),
            git_plugin: git_plugin::Plugin::new(cx),
            comment: None,
            project_form: project_management::Form::default(),
            project_menu: None,
            session_menu: None,
            session_shortcut: None,
            approvals_focus: cx.focus_handle(),
            welcome_project_picker: false,
            question: None,
            settled_question_focus: None,
            question_drafts: Default::default(),
            session_management: session_management::Panel::default(),
            session_filter: session_filter::Panel::new(cx),
            session_fork: session_fork::Panel::default(),
            session_catalog_revision: 0,
            browser: browser::Tabs::default(),
            composer_config: composer_config::Panel::default(),
            composer_commands: composer_commands::Menu::default(),
            slash_catalog: composer_commands::SessionCatalog::default(),
            btw: btw::Panel::default(),
            plugin_ui: desktop_plugins::State::default(),
            desktop_plugins: if load_plugins {
                desktop_plugins::Catalog::load_local()
            } else {
                desktop_plugins::Catalog::default()
            },
            file_references: file_reference::Panel::default(),
            creating_session: None,
            review_after_bind: None,
            send_after_bind: None,
            creation_error: None,
            creation_readback: None,
            navigation_revision: 0,
            rows,
            reading: transcript::Reading::default(),
            drafts: HashMap::new(),
            draft_storage: (!fixture).then(draft_storage::Storage::new).flatten(),
            composer_repaint: cx.new(|_| ()),
            transcript_view: {
                let shell = cx.weak_entity();
                cx.new(|_| transcript::View {
                    shell,
                    geometry: (0.0, 0.0),
                })
            },
            _draft_observer: cx.observe_self(|shell, cx| {
                shell.sync_queue_workers(cx);
                shell.persist_drafts(cx.background_executor());
                gpui::App::notify(cx, shell.transcript_view.entity_id());
            }),
            _save_on_release: cx.on_release(|shell, cx| {
                shell.persist_drafts(cx.background_executor());
                shell.save_reading_state(cx.background_executor());
            }),
            _save_on_quit: cx.on_app_quit(|shell, cx| {
                let executor = cx.background_executor();
                shell.persist_drafts(executor);
                shell.save_reading_state(executor);
                let drafts: Vec<_> = shell
                    .draft_storage
                    .iter()
                    .flat_map(|storage| storage.writers())
                    .collect();
                let reading: Vec<_> = shell.reading.writers().collect();
                executor.spawn(async move {
                    for writer in drafts {
                        writer.flush();
                    }
                    for writer in reading {
                        writer.flush();
                    }
                })
            }),
            selecting_attachments: HashSet::new(),
            focus: cx.focus_handle(),
            input_layout: None,
            input_caret: None,
            input_dragging: false,
            order,
            traced: false,
        };
        shell.apply_appearance(appearance, true);
        if load_plugins {
            cx.observe_global::<desktop_plugins::Store>(|shell, cx| {
                shell
                    .desktop_plugins
                    .set_archives(cx.global::<desktop_plugins::Store>().clone());
                cx.notify();
            })
            .detach();
            cx.observe_global::<desktop_plugins::DevicePreferences>(|shell, cx| {
                shell
                    .desktop_plugins
                    .set_preferences(cx.global::<desktop_plugins::DevicePreferences>().0.clone());
                cx.notify();
            })
            .detach();
        }
        if !fixture {
            shell.start_session_catalog(cx);
            shell.start_remote_health(cx);
            shell.change_session(session, cx);
            shell.show_project_tab(project_files::Tab::Changes, cx);
        }
        shell
    }

    pub fn focus_composer(&self, window: &mut Window) {
        self.browser.restore_composer_focus();
        self.focus.focus(window);
    }

    fn draft_key(&self) -> DraftKey {
        self.session
            .map_or(DraftKey::NewConversation(self.project), DraftKey::Session)
    }

    fn select_project(&mut self, index: usize, cx: &mut Context<Self>) {
        self.welcome_project_picker = false;
        self.set_project(Some(index), cx);
        self.navigate_session(None, cx);
    }

    fn set_project(&mut self, project: Option<usize>, cx: &mut Context<Self>) {
        if self.project != project {
            self.cancel_comment();
            if self.session.is_none() {
                if let Some(draft) = self.drafts.get_mut(&self.draft_key()) {
                    draft.input.finish_composition();
                }
                self.input_layout = None;
                self.input_dragging = false;
            }
            self.close_session_filter_menu();
            self.clear_attachment_preview();
            self.project = project;
            self.auto_hide_empty_changes = true;
            self.reset_resource_catalog();
            self.plugin_ui.suspend_scoped_inspector(true);
            self.navigation_revision += 1;
            self.reset_project_files(cx);
        }
    }

    fn select_session(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.snapshot.sessions[index].visible() {
            return;
        }
        self.navigation.selected_in_project = false;
        self.session_menu = None;
        self.project_menu = None;
        self.close_session_filter_menu();
        self.welcome_project_picker = false;
        let project = self
            .snapshot
            .projects
            .iter()
            .position(|project| project.id == self.snapshot.sessions[index].project_id);
        self.set_project(project, cx);
        self.navigate_session(Some(index), cx);
        if self.overlay == Some(Overlay::Navigation) {
            self.overlay = None;
        }
    }

    fn navigate_session(&mut self, session: Option<usize>, cx: &mut Context<Self>) {
        self.close_resource_catalog();
        let target = (self.project, session);
        if self.session_history[self.history_position] != target {
            self.session_history.truncate(self.history_position + 1);
            self.session_history.push(target);
            self.history_position += 1;
        }
        self.change_session(session, cx);
    }

    fn history_target(&self, forward: bool) -> Option<usize> {
        let available = |&index: &usize| {
            let (project, session) = self.session_history[index];
            project.is_none_or(|project| !self.snapshot.projects[project].removed)
                && session.is_none_or(|session| self.snapshot.sessions[session].visible())
        };
        if forward {
            (self.history_position + 1..self.session_history.len()).find(available)
        } else {
            (0..self.history_position).rev().find(available)
        }
    }

    fn step_history(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(position) = self.history_target(forward) else {
            return;
        };
        self.history_position = position;
        let (project, session) = self.session_history[self.history_position];
        self.set_project(project, cx);
        self.change_session(session, cx);
    }

    fn can_create_session(&self) -> bool {
        self.node.is_some()
            && !self.local_node_unavailable()
            && self.project.is_some()
            && !self.project_form.registering()
            && self.creating_session.is_none()
            && self
                .creation_readback
                .as_ref()
                .is_none_or(|(project, _)| self.project == Some(*project))
            && !self.selecting_attachments.contains(&self.draft_key())
            && !self.session_fork.in_flight()
            && !matches!(self.creation_error, Some(CreationError::Unknown))
    }

    fn create_session(&mut self, source: SessionCreation, cx: &mut Context<Self>) {
        let detached_review = matches!(source, SessionCreation::Review);
        if !self.can_create_session() {
            return;
        }
        let (Some(node), Some(project)) = (self.node.as_ref(), self.project) else {
            return;
        };
        if detached_review && self.creation_readback.is_some() {
            return;
        }
        let retry = self.creation_readback.take();
        let (project, id) = retry.map_or((project, None), |(project, id)| (project, Some(id)));
        let work = node.create_session(
            self.snapshot.projects[project].id.clone(),
            id,
            detached_review,
            self.preferences.agent_backend.clone(),
        );
        let revision = self.navigation_revision;
        let welcome = self.session.is_none();
        self.creation_error = None;
        self.creating_session = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                shell.creating_session = None;
                match result {
                    Ok(Creation::Created(session)) => {
                        let existing = shell
                            .snapshot
                            .sessions
                            .iter()
                            .position(|item| item.id == session.id);
                        if detached_review && (existing.is_some() || session.archived) {
                            shell
                                .files
                                .set_review_notice("节点未确认一个新的可用审阅会话。");
                            cx.notify();
                            return;
                        }
                        shell.session_catalog_revision += 1;
                        let index = match existing {
                            Some(index) => {
                                shell.snapshot.sessions[index] = session;
                                index
                            }
                            None => {
                                shell.snapshot.sessions.push(session);
                                shell.snapshot.sessions.len() - 1
                            }
                        };
                        if shell.project == Some(project) && shell.navigation_revision == revision {
                            let welcome_key = DraftKey::NewConversation(Some(project));
                            if welcome
                                && !detached_review
                                && existing.is_none()
                                && !shell.snapshot.sessions[index].archived
                            {
                                shell.move_draft(welcome_key, DraftKey::Session(index), cx);
                            }
                            shell.select_session(index, cx);
                            if !shell.snapshot.sessions[index].archived {
                                match source {
                                    SessionCreation::Configure(field) => {
                                        shell.composer_config.open_after_bind = Some(field);
                                    }
                                    SessionCreation::Send(send) if existing.is_none() => {
                                        shell.send_after_bind = Some((index, send));
                                    }
                                    _ => (),
                                }
                            }
                            if detached_review {
                                shell.review_after_bind = Some(index);
                                shell.files.set_review_notice("正在绑定独立审阅会话…");
                            }
                        }
                    }
                    Ok(Creation::ReadFailed { id, error }) => {
                        shell.creation_readback = Some((project, id));
                        shell.creation_error = Some(CreationError::Failed(format!(
                            "节点已创建会话，读取详情失败：{error}"
                        )));
                        if detached_review && shell.navigation_revision == revision {
                            shell
                                .files
                                .set_review_notice("独立审阅未提交。可从左栏核对已创建的会话。");
                        }
                    }
                    Ok(Creation::WriteFailed(error)) if error.is_host_startup_timeout() => {
                        let failure = CreationError::HostStartupTimeout;
                        if detached_review && shell.navigation_revision == revision {
                            shell.files.set_review_notice(failure.message());
                        }
                        shell.creation_error = Some(failure);
                    }
                    Ok(Creation::WriteFailed(ClientError::Local(LocalError::Service {
                        kind: ReplyKind::HostUnavailable,
                        ..
                    }))) => {
                        shell.creation_error = Some(CreationError::HostUnavailable);
                        if detached_review && shell.navigation_revision == revision {
                            shell
                                .files
                                .set_review_notice(CreationError::HostUnavailable.message());
                        }
                    }
                    Ok(Creation::WriteFailed(error))
                        if rejected(&error)
                            || matches!(
                                error,
                                ClientError::Acp(_)
                                    | ClientError::Process(_)
                                    | ClientError::ChildExited(_)
                                    | ClientError::ProtocolMismatch(_)
                            ) =>
                    {
                        shell.creation_error =
                            Some(CreationError::Failed(format!("新建对话失败：{error}")));
                        if detached_review && shell.navigation_revision == revision {
                            shell
                                .files
                                .set_review_notice(format!("创建独立审阅会话失败：{error}"));
                        }
                    }
                    _ => {
                        shell.creation_error = Some(CreationError::Unknown);
                        if detached_review && shell.navigation_revision == revision {
                            shell
                                .files
                                .set_review_notice("独立审阅未提交。请核对节点会话列表。");
                        }
                    }
                }
                if !detached_review
                    && shell.session.is_some()
                    && shell.navigation_revision == revision
                    && let Some(error) = &shell.creation_error
                {
                    let message = error.message().to_owned();
                    shell.show_workbench_notice(message, Duration::from_secs(6), cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn change_session(&mut self, session: Option<usize>, cx: &mut Context<Self>) {
        if let Some(index) = session {
            self.queue.restore_local(&self.snapshot, index);
            self.visit_session_result(index);
        }
        let changed = self.session != session;
        if !changed && self.load_error.is_none() {
            self.restore_draft(self.draft_key(), cx);
            cx.notify();
            return;
        }
        if changed {
            if self.files.tab == project_files::Tab::Attachment {
                self.show_project_tab(project_files::Tab::Files, cx);
            }
            self.clear_attachment_preview();
            self.navigation.selected_in_project = false;
            self.transcript_search.reset();
            self.earlier_history = transcript_history::History::default();
            self.plugin_ui.close_message_menu();
            self.user_history.reset();
            self.immersive = false;
            self.immersive_overlay = None;
            self.inspector_fullscreen = false;
            self.session_context.reset();
            self.session_fork.invalidate_follow();
            self.suspend_question();
            self.cancel_comment();
            self.close_session_management();
            self.review_after_bind = None;
            self.send_after_bind = None;
            self.composer_config.close_menu();
            self.welcome_project_picker = false;
            self.files.cancel_review_check();
            self.plugin_ui.suspend_scoped_inspector(false);
            self.navigation_revision += 1;
            if let Some(draft) = self.drafts.get_mut(&self.draft_key()) {
                draft.input.finish_composition();
            }
            self.input_layout = None;
            self.input_dragging = false;
            if let Some(index) = session {
                self.load_reading_state(index);
            }
            self.save_reading_state(cx.background_executor());
            self.reading.switch(
                self.session,
                session,
                &self.transcript_scroll,
                self.node.is_some(),
            );
            self.transcript_scroll = ScrollHandle::new();
            if self.node.is_some() {
                self.transcript_session = None;
                self.rows.clear();
                self.transcript_history = Arc::default();
            }
        }
        self.session = session;
        self.restore_draft(self.draft_key(), cx);
        if changed && session.is_none() {
            self.auto_hide_empty_changes = true;
            if self.files.tab == project_files::Tab::Changes && self.files.changes_empty().is_some()
            {
                self.reset_project_files(cx);
            }
        }
        if self.session.is_some() {
            self.read_session_management_capabilities(cx);
        }
        self.rebind_session(cx);
    }

    fn rebind_session(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() {
            self.request_remote_health();
        }
        self.session_shortcut = None;
        self.earlier_history.cancel_read();
        self.slash_catalog = composer_commands::SessionCatalog::default();
        self.btw = btw::Panel::default();
        self.queue.select();
        self.composer_config.reset_session();
        self.frame = None;
        if self.session.is_none() || self.session != self.transcript_session {
            self.run_timing = session_context::RunTiming::default();
        }
        self.turn_timings = turn_timing::TurnTimings::default();
        self.tool_timings = tool_timing::ToolTimings::default();
        self.load_error = None;
        self.conversation_error_view = None;
        self.session_context.clear_observation();
        if let Some((_, request)) = self.watcher.take() {
            request.abort();
        }
        if let Some((node, index)) = self.node.as_ref().zip(self.session) {
            let session_id = self.snapshot.sessions[index].id.clone();
            let (mut updates, cancel) = node.watch(session_id);
            let executor = cx.background_executor().clone();
            let display = cx.spawn(async move |this, cx| {
                let mut pending = None;
                let mut next_stream_frame = Instant::now();
                loop {
                    let result = match pending.take() {
                        Some(result) => result,
                        None => match updates.recv().await {
                            Some(result) => result,
                            None => break,
                        },
                    };
                    let (result, stream_interval) = match result {
                        Ok(frame)
                            if frame.event == "message_update"
                                && frame.thinking_boundary.is_none() =>
                        {
                            let wait = next_stream_frame.saturating_duration_since(Instant::now());
                            let frame = if wait.is_zero() {
                                frame
                            } else {
                                let (frame, boundary) = frame
                                    .coalesce_updates(&mut updates, executor.timer(wait))
                                    .await;
                                pending = boundary;
                                frame
                            };
                            let interval = frame.stream_frame_interval();
                            (Ok(frame), interval)
                        }
                        result => (result, Duration::ZERO),
                    };
                    let stop = this
                        .update(cx, |shell, cx| {
                            if shell.session != Some(index) {
                                return true;
                            }
                            match result {
                                Ok(frame) => shell.apply_frame(index, frame, cx),
                                Err(error) => {
                                    shell.request_remote_health();
                                    shell.frame = None;
                                    shell.slash_catalog =
                                        composer_commands::SessionCatalog::default();
                                    shell.tool_timings = tool_timing::ToolTimings::default();
                                    shell.tool_timings.refresh_elapsed(
                                        shell.run_timing.running_duration().is_some(),
                                        cx,
                                    );
                                    shell.composer_config.close_menu();
                                    shell.composer_config.reset_observation();
                                    shell.session_context.clear_observation();
                                    shell.load_error = Some(error.to_string());
                                    shell.session_fork.invalidate_follow();
                                    shell.send_after_bind = None;
                                    if shell.review_after_bind.take().is_some() {
                                        shell.files.set_review_notice(
                                            "独立审阅会话绑定失败，审阅尚未提交。",
                                        );
                                    }
                                }
                            }
                            cx.notify();
                            shell.load_error.is_some()
                        })
                        .unwrap_or(true);
                    if stop {
                        break;
                    }
                    next_stream_frame = Instant::now() + stream_interval;
                }
            });
            self.watcher = Some((display, cancel));
        }
        cx.notify();
    }

    pub(crate) fn update_window_activity(&mut self, window: &Window) {
        self.window_active = window.is_window_active();
        if !self.window_active {
            self.input_caret = None;
        }
        #[cfg(target_os = "windows")]
        if self.window_active {
            self.update_tray_menu();
        }
    }

    #[cfg(target_os = "windows")]
    fn update_tray_menu(&self) {
        crate::windows_tray::set_menu_labels(
            self.tr("打开 WorkrPi", "Open WorkrPi"),
            self.tr("退出 WorkrPi", "Quit WorkrPi"),
        );
    }

    fn show_finish_notice(&mut self, outcome: &SettlementOutcome, cx: &mut Context<Self>) {
        let Some(result) = session_filter::ResultLabel::from_outcome(outcome) else {
            return;
        };
        let message = self.task_result_message(result);
        self.notify_task_result(message, cx);
        if result != session_filter::ResultLabel::Interrupted {
            self.show_workbench_notice(message, Duration::from_secs(3), cx);
        }
    }

    fn notify_task_result(&self, message: &'static str, cx: &Context<Self>) {
        if self.preferences.notify_finish && !self.window_active {
            crate::notifications::show(message, cx.background_executor());
        }
    }

    fn show_workbench_notice(
        &mut self,
        message: impl Into<SharedString>,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        let timer = cx.background_executor().timer(duration);
        let expiry = cx.spawn(async move |shell, cx| {
            timer.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.finish_notice = None;
                cx.notify();
            });
        });
        self.finish_notice = Some((message.into(), expiry));
        cx.notify();
    }

    fn observe_requests(&mut self, index: usize, frame: &SessionFrame, cx: &mut Context<Self>) {
        if self
            .actions
            .get_mut(&index)
            .is_some_and(|request| request.observe(frame))
        {
            self.actions.remove(&index);
        }

        let draft = self.drafts.entry(DraftKey::Session(index)).or_default();
        if let Some((after, through)) =
            draft.observe(&frame.event, &frame.projection, frame.settlement.as_deref())
            && let Some(node) = &self.node
        {
            let read = node.confirm_prompt_settlement(frame.session_id.clone(), after, through);
            cx.spawn(async move |this, cx| {
                if matches!(read.await, Ok(true)) {
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(draft) = shell.drafts.get_mut(&DraftKey::Session(index)) {
                            draft.confirm_settlement(Some(after));
                            if shell.session == Some(index) {
                                shell.send_deferred_prompt(cx);
                            }
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }

    fn apply_frame(&mut self, index: usize, frame: SessionFrame, cx: &mut Context<Self>) {
        match frame.event.as_str() {
            "" | "connection_online" if frame.projection.connection == ConnectionState::Online => {
                self.observe_remote_health(true, self.remote_health_revision(), cx);
            }
            "connection_offline" | "connection_reconnecting" | "resync_required"
                if self.frame.as_ref().is_none_or(|previous| {
                    previous.projection.connection == ConnectionState::Online
                }) =>
            {
                // A lost session stream can also mean that only its host exited.
                self.request_remote_health();
            }
            _ => {}
        }
        if frame.event == "agent_start" {
            self.conversation_error_view = None;
            if let Some(draft) = self.drafts.get_mut(&DraftKey::Session(index)) {
                draft.rejection = None;
            }
        } else if frame.event == "connection_online" {
            self.clear_offline_error();
        }
        self.run_timing.observe(&frame);
        self.tool_timings.observe(&frame);
        self.tool_timings
            .refresh_elapsed(self.run_timing.running_duration().is_some(), cx);
        if frame.event == "agent_settled"
            && !self
                .frame
                .as_ref()
                .is_some_and(|previous| matches!(previous.projection.phase, RunPhase::Settled(_)))
            && let RunPhase::Settled(outcome) = &frame.projection.phase
        {
            self.request_session_catalog_refresh();
            if self.window_active && self.preferences.notify_finish {
                self.show_finish_notice(outcome, cx);
            }
        }
        if frame.projection.connection != ConnectionState::Online {
            self.session_fork.invalidate_follow();
            self.session_context.clear_observation();
        }
        if frame.projection.connection == ConnectionState::Online {
            self.reconcile_questions(index, &frame.dialogs);
        }
        self.queue.observe(index, &frame);
        self.observe_requests(index, &frame, cx);
        let pending = self.pending_session_requests();
        self.transcript_history = self.earlier_history.merge(&frame, &self.transcript_history);
        let rows = present_rows(
            &mut self.order,
            &frame.session_id,
            &self.transcript_history,
            &frame.projection.blocks,
            Some(&frame.projection),
            pending,
            &self.rows,
        );
        self.rows = rows;
        self.transcript_session = Some(index);
        self.refresh_transcript_search(true);
        if std::env::var_os("RPI_GPUI_TRACE").is_some() {
            if frame.event.is_empty() {
                eprintln!("session loaded: {} transcript rows", self.rows.len());
            } else if matches!(
                frame.event.as_str(),
                "message_update"
                    | "agent_settled"
                    | "agent_start"
                    | "ui_dialog_request"
                    | "ui_dialog_closed"
                    | "connection_reconnecting"
                    | "connection_online"
            ) {
                eprintln!("session event: {}", frame.event);
            }
        }
        let final_access = matches!(frame.event.as_str(), "" | "access" | "connection_online");
        let refresh_queue = final_access
            || matches!(frame.event.as_str(), "agent_start" | "turn_end")
            || (self.queue.has_deferred(index) && frame.event == "agent_settled");
        let refresh_config = final_access;
        let clear_config = frame.access.is_none();
        if matches!(
            frame.event.as_str(),
            "connection_offline" | "connection_reconnecting" | "resync_required"
        ) {
            self.slash_catalog = composer_commands::SessionCatalog::default();
        }
        let refresh_usage = final_access
            || matches!(
                frame.event.as_str(),
                "agent_start" | "message_end" | "turn_end" | "agent_settled"
            )
            || frame.compaction_active == Some(false);
        let refresh_turn_timing = final_access || frame.event == "agent_settled";
        let compaction_finished_while_reconnecting = frame.event == "connection_online"
            && self
                .frame
                .as_ref()
                .is_some_and(|previous| previous.projection.compaction_active == Some(true))
            && frame.projection.compaction_active != Some(true);
        let read_compaction = frame.compaction_active == Some(false)
            || compaction_finished_while_reconnecting
            || (final_access || frame.event == "agent_settled")
                && frame.projection.phase == RunPhase::Settled(SettlementOutcome::Compacted);
        self.frame = Some(frame);
        if read_compaction {
            self.refresh_compaction_details(cx);
        }
        if refresh_turn_timing {
            self.refresh_turn_timings(cx);
        }
        if refresh_usage {
            self.refresh_session_usage(cx);
        }
        if final_access && !clear_config {
            self.observe_slash_commands(cx);
        }
        if refresh_queue {
            self.refresh_queue(cx);
        }
        if self.review_after_bind == Some(index) {
            if self.session_controls().send {
                self.review_after_bind = None;
                self.files.clear_review_notice();
                self.send_prompt(true, cx);
            } else if final_access {
                self.review_after_bind = None;
                self.files
                    .set_review_notice("独立会话未确认可发送，审阅尚未提交。");
            }
        }
        if self
            .send_after_bind
            .as_ref()
            .is_some_and(|(pending, _)| *pending == index)
            && (final_access || self.session_controls().send)
        {
            let send = self.send_after_bind.take();
            if self.session_controls().send
                && send.is_some_and(|(_, send)| {
                    self.drafts
                        .get(&DraftKey::Session(index))
                        .is_some_and(|draft| send.matches(draft))
                })
            {
                self.send_prompt(false, cx);
            }
        }
        if final_access {
            self.complete_session_shortcut(cx);
        }
        if refresh_config {
            self.observe_config(cx);
        } else if clear_config {
            self.composer_config.reset_observation();
        }
        self.send_deferred_prompt(cx);
    }

    fn pending_session_requests(&self) -> PendingRequests {
        self.pending_for(self.session)
    }

    fn pending_for(&self, session: Option<usize>) -> PendingRequests {
        let key = session
            .map(DraftKey::Session)
            .unwrap_or_else(|| self.draft_key());
        let mut pending = self
            .drafts
            .get(&key)
            .map(Draft::pending)
            .unwrap_or_default();
        pending.configuring |= self.provider_settings.reloading();
        pending.submitting |= (session == self.session && self.files.checking_review())
            || self.session_management.blocks_session(session)
            || self.session_fork.blocks_session(session);
        if let Some(index) = session {
            if let Some(request) = self.actions.get(&index) {
                request.apply_pending(&mut pending);
            }
            self.composer_config.pending(index, &mut pending);
            self.queue.pending(index, &mut pending);
        }
        pending
    }

    fn session_controls(&self) -> SessionControls {
        self.controls_for(
            self.session,
            self.frame.as_ref(),
            self.composer_config.observed.as_ref(),
        )
    }

    fn controls_for(
        &self,
        session: Option<usize>,
        frame: Option<&SessionFrame>,
        config: Option<&composer_config::Observed>,
    ) -> SessionControls {
        if self.local_node_unavailable() {
            return SessionControls::default();
        }
        let mut controls = controls(&SessionObservation {
            projection: frame.map(|frame| &frame.projection),
            access: frame.and_then(|frame| frame.access.as_ref()),
            configuration: config.map(|config| &config.schema),
            runtime: config.map(|config| &config.runtime),
            has_dialogs: frame.is_some_and(|frame| !frame.dialogs.is_empty()),
            pending_resume: frame.is_some_and(|frame| frame.pending_resume),
            pending: self.pending_for(session),
        });
        if self.composer_config.has_pending_choices(session) {
            controls.send = false;
            controls.resume_pending = controls.resume_pending.map(|_| false);
        }
        controls
    }

    fn can_start_welcome_session(&self) -> bool {
        self.session.is_none() && self.can_create_session()
    }

    fn welcome_can_send(&self) -> bool {
        self.can_start_welcome_session()
            && self
                .drafts
                .get(&self.draft_key())
                .is_some_and(Draft::can_send)
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.question.is_some() {
            return;
        }
        if let Some(dialog) = self.pending_text_question().cloned() {
            self.open_question(dialog, window, cx);
            return;
        }
        if self.send_slash_command(cx) {
            return;
        }
        if self.welcome_can_send() {
            let draft = &self.drafts[&self.draft_key()];
            self.create_session(
                SessionCreation::Send(WelcomeSend {
                    revision: draft.input.revision,
                    message: draft.message(),
                    last_attachment: draft.last_attachment(),
                    attachment_count: draft.attachments.len(),
                }),
                cx,
            );
        } else if self.can_enqueue(&self.session_controls()) {
            self.enqueue(cx);
        } else {
            self.send_prompt(false, cx);
        }
    }

    fn attachment_prompt(
        &self,
        index: usize,
        message: String,
        items: &[attachments::Attachment],
    ) -> Result<Prompt, String> {
        self.attachment_prompt_for(index, message, items, self.supports_attachments())
    }

    fn attachment_prompt_for(
        &self,
        index: usize,
        message: String,
        items: &[attachments::Attachment],
        supports_attachments: bool,
    ) -> Result<Prompt, String> {
        if items.is_empty() {
            return Ok(Prompt::Text(message));
        }
        if !supports_attachments {
            return Err("当前会话尚未确认支持附件。".into());
        }
        let content = attachments::content_blocks(message, items)?;
        let project_files = if items.iter().any(|file| file.project_bytes() > 0) {
            let project = self
                .snapshot
                .sessions
                .get(index)
                .filter(|_| self.node.as_ref().is_some_and(Node::is_local))
                .and_then(|session| {
                    self.snapshot
                        .projects
                        .iter()
                        .find(|project| project.id == session.project_id)
                })
                .ok_or("二进制附件需要发送到它所属的本机项目。")?;
            Some((project.path.clone().into(), items.to_vec()))
        } else {
            None
        };
        Ok(Prompt::Attachments {
            content,
            project_files,
        })
    }

    fn send_prompt(&mut self, review: bool, cx: &mut Context<Self>) {
        let Some(index) = self.session.filter(|_| self.session_controls().send) else {
            return;
        };
        let key = DraftKey::Session(index);
        let input = if review {
            Prompt::Text(work_viewmodel::diff_view::WORKTREE_REVIEW_PROMPT.into())
        } else {
            if self.queue.blocks_composer_send(index) || self.selecting_attachments.contains(&key) {
                return;
            }
            let Some(draft) = self.drafts.get(&key).filter(|draft| draft.can_send()) else {
                return;
            };
            match self.attachment_prompt(index, draft.message(), &draft.attachments) {
                Ok(input) => input,
                Err(error) => {
                    self.drafts.entry(key).or_default().attachment_notice = Some(error);
                    cx.notify();
                    return;
                }
            }
        };
        self.submit_prompt(index, input, !review, cx);
    }

    fn submit_prompt(
        &mut self,
        index: usize,
        input: Prompt,
        include_draft: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(frame) = self.frame.as_ref().filter(|_| self.session == Some(index)) else {
            return;
        };
        self.dispatch_prompt(
            index,
            input,
            include_draft,
            frame.projection.cursor,
            frame.settlement.clone(),
            cx,
        );
    }

    fn dispatch_prompt(
        &mut self,
        index: usize,
        input: Prompt,
        include_draft: bool,
        cursor: Option<u64>,
        settlement: Option<Arc<work_client::SessionSettlement>>,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.node.as_ref() else {
            return;
        };
        let key = DraftKey::Session(index);
        let draft = self.drafts.entry(key).or_default();
        let id = self.snapshot.sessions[index].id.clone();
        if self
            .actions
            .get(&index)
            .is_some_and(|request| !request.locked())
        {
            self.actions.remove(&index);
        }
        self.queue.clear_notice(index);
        let kind = input.kind();
        if self.session == Some(index) && kind == "prompt" && self.rows.is_empty() {
            self.reading.show_start(&self.transcript_scroll);
        }
        if self.session == Some(index) {
            self.conversation_error_view = None;
        }
        draft.begin(include_draft, kind, cursor, settlement);
        if include_draft && let Some(storage) = &mut self.draft_storage {
            storage.persist(key, &self.drafts, &self.queue);
        }
        let request = node.prompt(id, input);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |shell, cx| {
                let draft = shell.drafts.entry(DraftKey::Session(index)).or_default();
                match result {
                    Ok(Ok(Ok(reply))) => {
                        let output =
                            (kind == "execute_command").then(|| slash_output(reply.data.as_ref()));
                        match command_admission(
                            reply,
                            Some(kind),
                            matches!(kind, "compact" | "invoke_package_command"),
                        ) {
                            Some(Ok(())) => {
                                shell.finish_prompt(index, Ok(()));
                                shell
                                    .drafts
                                    .entry(DraftKey::Session(index))
                                    .or_default()
                                    .notice = output;
                            }
                            Some(Err(reason)) => shell.finish_prompt(index, Err(reason)),
                            None => draft.unknown(None),
                        }
                    }
                    Ok(Ok(Err(ClientError::OperationOutcomeUnknown { operation }))) => {
                        draft.unknown(Some(operation))
                    }
                    Ok(Ok(Err(error))) => match session_action::rejection(&error) {
                        Some(reason) => shell.finish_prompt(index, Err(reason)),
                        None => draft.unknown(None),
                    },
                    Ok(Err(error)) => shell.finish_prompt(index, Err(error)),
                    _ => draft.unknown(None),
                }
                let draft = &shell.drafts[&DraftKey::Session(index)];
                if std::env::var_os("RPI_GPUI_TRACE").is_some() {
                    eprintln!(
                        "prompt acknowledgement: {}",
                        if draft.pending().uncertain {
                            "unknown"
                        } else if draft.rejection.is_some() {
                            "rejected"
                        } else {
                            "accepted"
                        }
                    );
                }
                shell.send_deferred_prompt(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_prompt(&mut self, index: usize, outcome: Result<(), String>) {
        self.queue.finish_deferred(index, outcome.is_ok());
        let draft = self.drafts.entry(DraftKey::Session(index)).or_default();
        match outcome {
            Ok(()) => draft.accept(),
            Err(reason) => draft.reject(reason),
        }
    }

    fn check_receipt(&mut self, cx: &mut Context<Self>) {
        let Some((node, index)) = self.node.as_ref().zip(self.session) else {
            return;
        };
        if !self.session_controls().online || self.checking_receipts.contains(&index) {
            return;
        }
        let Some((operation, kind)) = self
            .drafts
            .get(&DraftKey::Session(index))
            .and_then(|draft| Some((draft.receipt()?.clone(), draft.request_kind()?)))
        else {
            return;
        };
        self.checking_receipts.insert(index);
        let task = node.receipt(operation);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |shell, cx| {
                shell.checking_receipts.remove(&index);
                let draft = shell.drafts.entry(DraftKey::Session(index)).or_default();
                match result.ok().and_then(Result::ok).and_then(|status| {
                    interpret_receipt(
                        status,
                        Some(kind),
                        matches!(kind, "compact" | "invoke_package_command"),
                    )
                }) {
                    Some(Ok(())) => shell.finish_prompt(index, Ok(())),
                    Some(Err(reason)) => shell.finish_prompt(index, Err(reason)),
                    None => draft.notice = Some(NO_DELIVERY_RECEIPT.into()),
                }
                shell.send_deferred_prompt(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ---- render helpers -------------------------------------------------

    fn text(&self, value: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
        div()
            .text_size(px(size))
            .text_color(color)
            .child(value.into())
    }

    fn install_feedback(
        &self,
        id: &'static str,
        message: impl Into<SharedString>,
        feedback: InstallFeedback,
    ) -> Div {
        let palette = self.palette;
        let (shape, color) = match feedback {
            InstallFeedback::Working => ("spinner", palette.info),
            InstallFeedback::UpdateAvailable => ("arrow-up", palette.success),
            InstallFeedback::Success => ("check", palette.success),
            InstallFeedback::Failed => ("x", palette.danger),
            InstallFeedback::Unconfirmed => ("info", palette.warning),
        };
        let mark = icon(shape, 15.0, color);
        let leading = div().absolute().left_0().top(px(2.0));
        let leading = if feedback == InstallFeedback::Working {
            leading.child(mark.with_animation(
                id,
                Animation::new(Duration::from_millis(900)).repeat(),
                |ring, progress| {
                    ring.with_transformation(gpui::Transformation::rotate(gpui::radians(
                        progress * std::f32::consts::TAU,
                    )))
                },
            ))
        } else {
            leading.child(mark)
        };
        div()
            .relative()
            .pl(px(23.0))
            .min_h(px(17.0))
            .child(leading)
            .child(self.text(message, 13.0, color))
    }

    fn bounded_install_error(&self, id: &'static str, message: Div) -> Div {
        div().min_w_0().w_full().child(
            div()
                .id(id)
                .w_full()
                .max_h(px(96.0))
                .overflow_x_hidden()
                .overflow_y_scroll()
                .occlude()
                .child(message.min_w_0().w_full()),
        )
    }

    fn install_progress_bar(&self, percent: u64) -> Div {
        div()
            .h(px(5.0))
            .rounded_full()
            .bg(self.palette.subtle)
            .child(
                div()
                    .h_full()
                    .w(relative(percent.min(100) as f32 / 100.0))
                    .rounded_full()
                    .bg(self.palette.info),
            )
    }

    fn title(&self) -> &str {
        self.session
            .and_then(|index| self.snapshot.sessions.get(index))
            .map(|session| self.session_title(session))
            .or_else(|| {
                self.project
                    .and_then(|index| self.snapshot.projects.get(index))
                    .map(|project| project.name.as_str())
            })
            .unwrap_or(self.tr("工作台", "Workbench"))
    }

    fn button_frame(&self, id: impl Into<gpui::ElementId>) -> gpui::Stateful<Div> {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
    }

    fn button(&self, id: impl Into<gpui::ElementId>, label: &str) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.button_frame(id)
            .hover(move |style| style.bg(palette.hover))
            .when(!label.is_empty(), |button| {
                button.child(self.text(label.to_owned(), 12.0, palette.muted))
            })
    }

    fn icon_button(
        &self,
        id: &'static str,
        shape: &'static str,
        width: f32,
    ) -> gpui::Stateful<Div> {
        self.button(id, "")
            .w(px(width))
            .px_0()
            .child(icon(shape, 16.0, self.palette.muted))
    }

    fn dialog_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &str,
        enabled: bool,
        primary: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.button_frame(id)
            .gap(px(6.0))
            .border_1()
            .border_color(if primary { palette.text } else { palette.line })
            .bg(if primary { palette.text } else { palette.bg })
            .hover(move |button| {
                if !enabled {
                    button
                } else if primary {
                    button.opacity(0.85)
                } else {
                    button.bg(palette.subtle).border_color(palette.strong_line)
                }
            })
            .focus(|button| button.border_color(palette.muted))
            .when(!enabled, |button| button.opacity(0.5).cursor_default())
            .text_size(px(12.0))
            .text_color(if primary { palette.bg } else { palette.text })
            .child(label.to_owned())
    }

    fn sidebar_conversation_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let checking = self.creation_readback.is_some();
        let enabled = self.creating_session.is_none() && (!checking || self.can_create_session());
        let label = if self.creating_session.is_some() {
            self.tr("正在读取…", "Loading…")
        } else if checking {
            self.tr("核对新会话", "Verify New Conversation")
        } else {
            self.tr("新对话", "New Conversation")
        };
        div()
            .flex()
            .justify_end()
            .gap(px(4.0))
            .flex_none()
            .when(self.node.is_some() && self.project.is_some(), |row| {
                let project = self
                    .creation_readback
                    .as_ref()
                    .map(|(index, _)| *index)
                    .or(self.project);
                let hint = project
                    .and_then(|i| self.snapshot.projects.get(i))
                    .map_or_else(
                        || label.to_owned(),
                        |p| format!("{label} · {}", self.project_target_label(&p.id)),
                    );
                row.child(
                    self.navigation_tooltip(
                        self.navigation_control(self.button("new-session", ""), enabled)
                            .flex_1()
                            .min_w(px(0.0))
                            .justify_start()
                            .gap(px(8.0))
                            .h(px(30.0))
                            .child(icon("compose", 15.0, palette.text))
                            .child(
                                self.text(label, 12.0, palette.text)
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .when(enabled, |button| {
                                button.on_click(cx.listener(Self::create_sidebar_conversation))
                            })
                            .when(!enabled, |button| button.opacity(0.6).cursor_default()),
                        hint,
                    ),
                )
            })
            .child(self.sidebar_help_button(cx))
    }

    fn create_sidebar_conversation(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.creation_readback.is_some() {
            self.close_resource_catalog();
            self.dismiss_drawer(window);
            self.focus_composer(window);
        } else {
            self.open_new_conversation(window, cx);
        }
        self.create_session(SessionCreation::New, cx);
    }

    fn sidebar(
        &mut self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let lists = self.navigation_lists(window, cx);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .id("navigation-sidebar")
            .track_focus(&self.navigation.scope)
            .tab_group()
            .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                if shell.close_session_filter_menu() {
                    cx.notify();
                }
            }))
            .w(px(width))
            .h_full()
            .min_h(px(0.0))
            .px(px(9.0))
            .bg(palette.side)
            .border_r_1()
            .border_color(palette.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(46.0))
                    .pl(px(7.0))
                    .flex_none()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(img("branding/rpi-256.png").size(px(24.0)).flex_none())
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .child(
                                        self.text(crate::PRODUCT_NAME, 16.0, palette.text)
                                            .font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .children(self.sidebar_update_button(cx).map(|button| {
                                        button.absolute().left(relative(1.0)).bottom(px(-5.0))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .child(
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.icon_button("workbench-search-button", "search", 25.0),
                                        true,
                                    )
                                    .track_focus(&self.navigation.first)
                                    .h(px(28.0))
                                    .on_click(cx.listener(
                                        |shell, _, window, cx| {
                                            shell.open_workbench_search(window, cx)
                                        },
                                    )),
                                    self.tr("搜索项目和会话", "Search projects and sessions"),
                                ),
                            )
                            .when(self.node.is_some(), |tools| {
                                tools.child(self.session_filter_button(cx))
                            })
                            .child(
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.icon_button("fold-navigation", "panel-left", 25.0),
                                        true,
                                    )
                                    .h(px(28.0))
                                    .on_click(cx.listener(
                                        |shell, _, window, cx| shell.close_navigation(window, cx),
                                    )),
                                    self.tr("收起侧栏", "Hide Sidebar"),
                                ),
                            )
                            .children(
                                self.session_filter_controls(cx)
                                    .map(|menu| gpui::deferred(menu).with_priority(1)),
                            ),
                    ),
            )
            .children(self.plugin_group("plugin-sidebar-entries", UiSlot::SidebarEntries, cx))
            .child(self.sidebar_conversation_actions(cx))
            .child(lists)
            .children(self.quick_session_feedback(cx))
            .when(self.startup.is_some(), |sidebar| {
                sidebar.child(self.runtime_card(cx))
            })
            .when(self.node.is_some(), |sidebar| {
                sidebar.child(self.archives_button(cx))
            })
            .children(self.plugin_group("plugin-sidebar-footer", UiSlot::SidebarFooterActions, cx))
            .when(self.overlay == Some(Overlay::Navigation), |sidebar| {
                sidebar
                    .child(
                        self.navigation_control(self.button("mobile-resources", ""), true)
                            .h(px(36.0))
                            .gap_2()
                            .justify_start()
                            .child(icon("blocks", 16.0, palette.muted))
                            .child(self.text(self.resource_entry_label(), 13.0, palette.text))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.open_resource_downloads(window, cx);
                            })),
                    )
                    .when(
                        self.preferences.entries.shows(feature_entries::Entry::Goal),
                        |sidebar| {
                            sidebar.child(
                                self.navigation_control(self.button("mobile-goal", ""), true)
                                    .h(px(36.0))
                                    .gap_2()
                                    .justify_start()
                                    .child(icon("goal", 16.0, palette.muted))
                                    .child(self.text(
                                        self.tr("目标模式", "Goal Mode"),
                                        13.0,
                                        palette.text,
                                    ))
                                    .on_click(cx.listener(|shell, _, window, cx| {
                                        shell.open_feature_settings(window, cx);
                                    })),
                            )
                        },
                    )
                    .when(
                        self.preferences
                            .entries
                            .shows(feature_entries::Entry::Collaboration),
                        |sidebar| {
                            sidebar.child(
                                self.navigation_control(
                                    self.button("mobile-collaboration", ""),
                                    true,
                                )
                                .h(px(36.0))
                                .gap_2()
                                .justify_start()
                                .child(icon("laptop-phone", 16.0, palette.muted))
                                .child(self.text(
                                    self.tr("工作协同", "Collaboration"),
                                    13.0,
                                    palette.text,
                                ))
                                .on_click(cx.listener(
                                    |shell, _, window, cx| {
                                        shell.dismiss_drawer(window);
                                        shell.open_collaboration_settings(window, cx);
                                    },
                                )),
                            )
                        },
                    )
                    .child(
                        self.navigation_control(self.button("mobile-settings", ""), true)
                            .track_focus(&self.navigation.last)
                            .h(px(36.0))
                            .gap_2()
                            .justify_start()
                            .child(icon("settings", 16.0, palette.muted))
                            .child(self.text(self.tr("设置", "Settings"), 13.0, palette.text))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.overlay = None;
                                shell.open_settings(window, cx);
                            })),
                    )
            })
            .when(self.node.is_none() && self.startup.is_none(), |sidebar| {
                sidebar.child(
                    self.text(self.snapshot.mode.clone(), 11.0, palette.muted)
                        .px(px(10.0))
                        .py(px(12.0)),
                )
            })
    }

    fn session_title<'a>(&self, session: &'a crate::data::SessionItem) -> &'a str {
        if session.title.is_empty() {
            self.tr("未命名会话", "Untitled conversation")
        } else {
            &session.title
        }
    }

    fn session_row(
        &self,
        row: navigation::SessionRow<'_>,
        depth: usize,
        nested: bool,
        selected: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let navigation::SessionRow {
            index,
            session,
            inactive,
        } = row;
        let target = inactive.map_or(self, |view| view.read(cx));
        let palette = self.palette;
        let title = self.session_title(session);
        let unread = target.session_shows_unread_dot(session);
        let activity = target.live_session_activity(index).or(session.activity);
        let running = activity == Some(work_core::api::SessionActivity::Running);
        use session_filter::Attention;
        let attention = target.session_attention(index);
        let show_location = !nested && attention.is_some();
        let status = match attention {
            Some(Attention::Input) => {
                Some((self.tr("待审批或回复", "Input needed"), palette.warning))
            }
            Some(Attention::Approval) => {
                Some((self.tr("待审批", "Approval Required"), palette.danger))
            }
            Some(Attention::Reply) => Some((self.tr("待回复", "Reply needed"), palette.warning)),
            Some(Attention::Failed) => Some((self.tr("执行失败", "Failed"), palette.danger)),
            None if running => None,
            None => target.session_result_label(session),
        };
        let row_key = (index, nested);
        let hovered = inactive.is_none() && self.navigation.hovered_session_row == Some(row_key);
        let menu_open = inactive.is_none()
            && self
                .session_menu
                .as_ref()
                .is_some_and(|menu| menu.matches_row(index, nested));
        let show_actions = hovered
            && self.session_menu.is_none()
            && self.node.is_some()
            && self.navigation_keyboard_enabled();
        let project_name = target
            .snapshot
            .projects
            .iter()
            .find(|project| project.id == session.project_id)
            .map(|project| project.name.as_str());
        let location = show_location.then(|| {
            let node = self.navigation_label_for(target);
            project_name.map_or_else(|| node.clone(), |project| format!("{node} / {project}"))
        });
        let mut tooltip = location.as_deref().or(project_name).map_or_else(
            || title.to_owned(),
            |project| format!("{project} · {title}"),
        );
        if let Some((label, _)) = status
            && show_location
        {
            tooltip.push_str(&format!(" · {label}"));
        }
        if running {
            tooltip.push_str(self.tr(" · 执行中", " · Running"));
        }
        if unread {
            tooltip.push_str(self.tr(" · 未读", " · Unread"));
        }
        let icon_inset = navigation::tree_inset(depth + usize::from(nested));
        let button = self
            .navigation_control(
                self.button_frame((if nested { "project-session" } else { "session" }, index)),
                true,
            )
            .focus(|button| button.border_color(palette.muted))
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(icon_inset)
            .pr(px(4.0))
            .gap_1()
            .justify_start()
            .child(icon(target.session_icon(session), 13.0, palette.muted))
            .child({
                // Keep each line independent so GPUI can remeasure truncated text.
                let title = self
                    .text(title.to_owned(), 13.0, palette.text)
                    .font_weight(if unread {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .min_w_0()
                    .line_clamp(1)
                    .truncate();
                if let Some(location) = location {
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .flex_1()
                        .child(title.line_height(px(18.0)))
                        .child(
                            self.text(location, 11.0, palette.muted)
                                .line_height(px(15.0))
                                .min_w_0()
                                .line_clamp(1)
                                .truncate(),
                        )
                } else {
                    title
                }
            })
            .when_some(
                project_name.filter(|_| {
                    !show_location
                        && self.preferences.navigation.layout == navigation::Layout::Merged
                }),
                |row, project| {
                    row.child(
                        self.text(project.to_owned(), 11.0, palette.muted)
                            .flex_none()
                            .max_w(px(74.0))
                            .truncate(),
                    )
                },
            )
            .on_click(cx.listener({
                let inactive = inactive.map(|view| (view.clone(), session.id.clone()));
                move |shell, event: &gpui::ClickEvent, window, cx| {
                    if let Some((view, id)) = &inactive {
                        let id = id.clone();
                        workbench::Workbench::switch_to(
                            view.clone(),
                            window,
                            cx,
                            move |shell, window, cx| {
                                if shell
                                    .snapshot
                                    .sessions
                                    .get(index)
                                    .is_some_and(|session| session.id == id && session.visible())
                                {
                                    shell.select_session(index, cx);
                                    shell.navigation.selected_in_project = nested;
                                    shell.focus_composer(window);
                                }
                            },
                        );
                    } else {
                        let drawer = shell.overlay == Some(Overlay::Navigation);
                        shell.select_session(index, cx);
                        shell.navigation.selected_in_project = nested;
                        if drawer || event.mouse_position().is_some() {
                            shell.focus_composer(window);
                        }
                    }
                }
            }));
        let row = div()
            .id((
                if nested {
                    "project-session-controls"
                } else {
                    "session-controls"
                },
                index,
            ))
            .flex()
            .items_center()
            .min_w_0()
            .w_full()
            .h(px(if show_location { 44.0 } else { 30.0 }))
            .mb(px(4.0))
            .pr(px(4.0))
            .relative()
            .rounded(px(6.0))
            .border_1()
            .border_color(gpui::transparent_black())
            // Keep the entire row clickable, but align the highlight with its tree level.
            .when(selected || hovered || menu_open, |row| {
                row.child(
                    div()
                        .absolute()
                        .inset_0()
                        .left((icon_inset - px(8.0)).max(px(0.0)))
                        .rounded(px(6.0))
                        .bg(if selected {
                            palette.hover
                        } else {
                            palette.subtle
                        }),
                )
            })
            .when(selected, |row| row.font_weight(FontWeight::MEDIUM))
            .when(inactive.is_none(), |row| {
                row.on_hover(cx.listener(move |shell, hovered: &bool, _, cx| {
                    let current = &mut shell.navigation.hovered_session_row;
                    if *hovered && *current != Some(row_key) {
                        *current = Some(row_key);
                        cx.notify();
                    } else if !*hovered && *current == Some(row_key) {
                        *current = None;
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |shell, event: &gpui::MouseDownEvent, window, cx| {
                        shell.open_session_menu(index, nested, event.position, window, cx);
                        cx.stop_propagation();
                    }),
                )
            })
            .child(if self.session_menu.is_none() {
                navigation::session_tooltip(
                    button,
                    tooltip,
                    session,
                    inactive.map_or_else(|| cx.weak_entity(), |view| view.downgrade()),
                    palette,
                )
            } else {
                button
            })
            .when(
                !nested
                    && !show_location
                    && target.node.as_ref().is_some_and(|node| !node.is_local()),
                |row| {
                    let label = self.navigation_label_for(target);
                    row.child(
                        self.navigation_tooltip(
                            div()
                                .id("session-node")
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(22.0))
                                .h_full()
                                .child(target.navigation_node_icon(13.0)),
                            target.navigation_node_status_tooltip(&label),
                        ),
                    )
                },
            )
            .when(show_actions, |row| {
                row.child(self.session_row_action(index, false, session.pinned, cx))
                    .child(self.session_row_action(index, true, session.pinned, cx))
            })
            .when(!show_actions, |row| {
                row.when_some(status, |row, (label, color)| {
                    row.child(self.text(label, 11.0, color).flex_none())
                })
                .when(
                    (!unread && !show_location)
                        || running
                        || (session.pinned && inactive.is_none()),
                    |row| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(24.0))
                                .flex_none()
                                .when(running, |slot| {
                                    slot.child(icon("spinner", 13.0, palette.muted).with_animation(
                                        "session-spinner",
                                        Animation::new(Duration::from_millis(900)).repeat(),
                                        |ring, progress| {
                                            ring.with_transformation(gpui::Transformation::rotate(
                                                gpui::radians(progress * std::f32::consts::TAU),
                                            ))
                                        },
                                    ))
                                })
                                .when(!running && session.pinned && inactive.is_none(), |slot| {
                                    slot.child(icon("pin", 12.0, palette.muted))
                                }),
                        )
                    },
                )
            });
        if let Some(view) = inactive {
            self.inactive_session_actions(
                row.group(session_menu::INACTIVE_SESSION_GROUP),
                view.clone(),
                index,
                cx,
            )
            .when(unread, |row| row.child(self.session_unread_dot()))
            .into_any_element()
        } else {
            row.when(unread, |row| row.child(self.session_unread_dot()))
                .into_any_element()
        }
    }

    fn session_row_action(
        &self,
        index: usize,
        archive: bool,
        pinned: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let enabled = self.quick_session_edit_available(index, archive);
        let (id, shape, label) = match (archive, pinned) {
            (true, _) => (
                "row-archive",
                "archive-box",
                self.preferences.locale.archive_session_label(),
            ),
            (false, true) => ("row-pin", "pin", self.tr("取消置顶", "Unpin")),
            (false, false) => ("row-pin", "pin", self.tr("置顶会话", "Pin Conversation")),
        };
        self.navigation_tooltip(
            self.navigation_control(self.button(id, ""), enabled)
                .w(px(24.0))
                .h(px(26.0))
                .px_0()
                .child(icon(
                    shape,
                    13.0,
                    if pinned && !archive {
                        palette.text
                    } else {
                        palette.muted
                    },
                ))
                .when(!enabled, |button| button.opacity(0.4).cursor_default())
                .when(enabled, |button| {
                    button.on_click(cx.listener(move |shell, _, _, cx| {
                        shell.quick_session_edit(index, archive, cx);
                    }))
                }),
            label,
        )
    }

    fn desktop_navigation_open(&self) -> bool {
        self.navigation_open
            .unwrap_or(self.navigation_layout == NavigationLayout::Expanded)
    }

    fn docked_navigation_visible(&self, width: f32) -> bool {
        let layout = NavigationLayout::for_width(width);
        layout != NavigationLayout::Drawer
            && !self.immersive
            && self
                .navigation_open
                .unwrap_or(layout == NavigationLayout::Expanded)
    }

    fn docked_navigation_width(&self, width: f32) -> f32 {
        if self.docked_navigation_visible(width) {
            self.navigation_width
                .unwrap_or(NAVIGATION_WIDTH)
                .clamp(MIN_NAVIGATION_WIDTH, navigation_width_limit(width, false))
        } else {
            0.0
        }
    }

    fn inspector_uses_drawer(&self, width: f32) -> bool {
        let rail = if width <= COMPACT_NAVIGATION_WIDTH || self.immersive {
            0.0
        } else {
            WORKBENCH_RAIL_WIDTH
        };
        width - rail - self.docked_navigation_width(width)
            < MIN_DOCKED_CHAT_WIDTH + MIN_INSPECTOR_WIDTH
    }

    fn sync_inspector_layout(&mut self, drawer: bool) {
        if self.immersive {
            return;
        }
        if drawer && self.overlay.is_none() && self.desktop_inspector_open() {
            self.overview_open = false;
            self.overlay = Some(Overlay::Inspector);
        } else if !drawer && self.overlay == Some(Overlay::Inspector) {
            self.overview_open = true;
            self.auto_hide_empty_changes = false;
            self.overlay = None;
        }
    }

    fn close_navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_sidebar_display();
        self.dismiss_session_menu(window);
        self.navigation.clear_project_preview();
        self.project_menu = None;
        self.close_session_filter_menu();
        if self.overlay == Some(Overlay::Navigation) {
            self.overlay = None;
        } else {
            self.navigation_open = Some(false);
        }
        self.navigation.toggle.focus(window);
        cx.notify();
    }

    fn toggle_navigation(&mut self, narrow: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.exit_inspector_fullscreen(window);
        if narrow && self.overlay == Some(Overlay::Navigation)
            || !narrow && self.desktop_navigation_open()
        {
            self.close_navigation(window, cx);
            return;
        }
        self.project_menu = None;
        self.close_session_filter_menu();
        self.navigation.reopen();
        if narrow {
            self.overlay = Some(Overlay::Navigation);
            self.navigation.first.focus(window);
        } else {
            self.navigation_open = Some(true);
        }
        cx.notify();
    }

    fn transcript_find_available(&self, _window: &Window) -> bool {
        self.transcript_search_visible() && !self.user_history.browsing()
    }

    fn handle_workbench_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let stroke = &event.keystroke;
        if !primary_modifier(stroke.modifiers) || stroke.modifiers.alt || stroke.modifiers.function
        {
            return false;
        }
        if stroke.key == "f" && !stroke.modifiers.shift && self.source_find_focused(window, cx) {
            return false;
        }
        let Some(command) = workbench_search::COMMANDS.iter().find(|command| {
            command.shortcut.is_some_and(|(key, shift)| {
                stroke.key.eq_ignore_ascii_case(key) && stroke.modifiers.shift == shift
            })
        }) else {
            return false;
        };
        if !self.navigation_keyboard_enabled()
            || self.focused_input_is_marked(window)
            || !command.available(self, window)
        {
            return false;
        }
        if !event.is_held {
            self.plugin_ui.dismiss_header_menu(window);
            (command.execute)(self, window, cx);
        }
        true
    }

    fn open_new_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.exit_inspector_fullscreen(window);
        self.dismiss_drawer(window);
        if let Some(project) = self.project {
            self.open_project_welcome(project, window, cx);
        } else {
            self.focus_composer(window);
            cx.notify();
        }
    }

    fn dismiss_drawer(&mut self, window: &mut Window) -> bool {
        let width = window.viewport_size().width;
        let visible = match self.overlay {
            Some(Overlay::Navigation) => width <= px(COMPACT_NAVIGATION_WIDTH),
            Some(Overlay::Inspector) => true,
            None => false,
        };
        if visible {
            let navigation = self.overlay == Some(Overlay::Navigation);
            self.overlay = None;
            self.project_menu = None;
            self.close_session_filter_menu();
            if navigation {
                self.close_sidebar_display();
                self.dismiss_navigation_icon_menu(window);
                self.navigation.clear_project_preview();
                self.navigation.toggle.focus(window);
                return true;
            }
            self.inspector_fullscreen = false;
            self.overview_open = false;
            self.plugin_ui.inspector_menu = false;
            self.plugin_ui.suspend_inspector();
            self.focus_composer(window);
        }
        visible
    }

    fn toggle_immersive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector_fullscreen = false;
        if !self.exit_immersive(window) {
            self.immersive_overlay = self.overlay;
            self.dismiss_drawer(window);
            self.dismiss_session_menu(window);
            self.dismiss_project_menu(window);
            self.dismiss_navigation_icon_menu(window);
            self.dismiss_session_filter_menu(window);
            self.close_sidebar_display();
            self.composer_config.close_menu();
            self.browser.restore_composer_focus();
            self.immersive = true;
            self.immersive_toggle.focus(window);
        }
        cx.notify();
    }

    fn exit_immersive(&mut self, window: &mut Window) -> bool {
        if !std::mem::take(&mut self.immersive) {
            return false;
        }
        let width = window.viewport_size().width;
        self.overlay = self
            .immersive_overlay
            .take()
            .filter(|overlay| match overlay {
                Overlay::Navigation => width <= px(COMPACT_NAVIGATION_WIDTH),
                Overlay::Inspector => true,
            });
        let drawer = self.inspector_uses_drawer(f32::from(width));
        self.sync_inspector_layout(drawer);
        match self.overlay {
            Some(Overlay::Navigation) => self.navigation.first.focus(window),
            Some(Overlay::Inspector) => self.inspector_focus.focus(window),
            None if self.immersive_toggle.is_focused(window) => self.focus_composer(window),
            None => {}
        }
        true
    }

    fn desktop_inspector_open(&self) -> bool {
        self.overview_open
            && (self.plugin_ui.inspector.is_some()
                || !(self.auto_hide_empty_changes
                    && self.session.is_none()
                    && self.files.tab == project_files::Tab::Changes
                    && (self.project.is_none() || self.files.changes_empty() == Some(true))))
    }

    fn reveal_inspector(&mut self, window: &mut Window) {
        self.exit_immersive(window);
        let drawer = self.inspector_uses_drawer(f32::from(window.viewport_size().width));
        self.overview_open = !drawer;
        self.overlay = drawer.then_some(Overlay::Inspector);
        self.auto_hide_empty_changes = false;
        self.inspector_focus.focus(window);
    }

    fn toggle_inspector_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.exit_inspector_fullscreen(window) {
            self.close_transcript_search(window, cx);
            self.auto_hide_empty_changes = false;
            self.sidebar_resize = None;
            self.inspector_fullscreen = true;
            self.inspector_focus.focus(window);
        }
        cx.notify();
    }

    fn exit_inspector_fullscreen(&mut self, window: &mut Window) -> bool {
        let was_fullscreen = std::mem::take(&mut self.inspector_fullscreen);
        if was_fullscreen {
            self.inspector_focus.focus(window);
        }
        was_fullscreen
    }

    fn close_inspector_panel(&mut self, window: &mut Window) {
        self.inspector_fullscreen = false;
        self.plugin_ui.inspector_menu = false;
        if self.overlay == Some(Overlay::Inspector) {
            self.dismiss_drawer(window);
        } else {
            self.overview_open = false;
            self.plugin_ui.suspend_inspector();
            self.auto_hide_empty_changes = false;
            self.focus_composer(window);
        }
    }

    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let downloads = self.resource_download_count();
        let rail_button = |id, shape, label, active| {
            self.navigation_tooltip(
                self.navigation_control(self.icon_button(id, shape, 34.0), true)
                    .h(px(34.0))
                    .when(active, |button| button.bg(palette.hover)),
                label,
            )
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .flex_none()
            .w(px(WORKBENCH_RAIL_WIDTH))
            .py(px(8.0))
            .gap(px(5.0))
            .bg(palette.titlebar)
            .child(
                rail_button(
                    "rail-conversation",
                    "terminal",
                    self.tr("对话", "Chat"),
                    false,
                )
                .on_click(cx.listener(|shell, _, window, _| {
                    shell.focus_composer(window);
                })),
            )
            .child(
                rail_button(
                    "rail-resources",
                    "blocks",
                    self.resource_entry_label(),
                    false,
                )
                .relative()
                .when(downloads > 0, |button| {
                    button.child(
                        div()
                            .absolute()
                            .top(px(-4.0))
                            .right(px(-2.0))
                            .h(px(12.0))
                            .min_w(px(12.0))
                            .px(px(3.0))
                            .rounded_full()
                            .bg(palette.info)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                self.text(downloads.to_string(), 10.0, palette.bg)
                                    .line_height(px(12.0)),
                            ),
                    )
                })
                .when(
                    downloads == 0
                        && (self.has_new_resource_result()
                            || self.known_resource_update().is_some()),
                    |button| {
                        button.child(
                            div()
                                .absolute()
                                .top(px(3.0))
                                .right(px(3.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(palette.info),
                        )
                    },
                )
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.open_resource_downloads(window, cx);
                })),
            )
            .when(
                self.preferences.entries.shows(feature_entries::Entry::Goal),
                |rail| {
                    rail.child(
                        rail_button("rail-goal", "goal", self.tr("目标模式", "Goal Mode"), false)
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.open_feature_settings(window, cx)
                            })),
                    )
                },
            )
            .when(
                self.preferences
                    .entries
                    .shows(feature_entries::Entry::Collaboration),
                |rail| {
                    rail.child(
                        rail_button(
                            "rail-collaboration",
                            "laptop-phone",
                            self.tr("工作协同", "Collaboration"),
                            false,
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.open_collaboration_settings(window, cx)
                        })),
                    )
                },
            )
            .children(self.plugin_group("plugin-rail-actions", UiSlot::SidebarRailActions, cx))
            .child(div().flex_1())
            .child(
                rail_button("settings", "settings", self.tr("设置", "Settings"), false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
    }

    fn header(
        &self,
        window: &Window,
        width: f32,
        inspector_visible: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let compact = width <= COMPACT_NAVIGATION_WIDTH;
        let left_inset = if cfg!(target_os = "macos") {
            75.0
        } else {
            12.0
        };
        let focused = self.immersive || self.inspector_fullscreen;
        let title_left = if focused {
            112.0
        } else {
            left_inset + if compact { 44.0 } else { 94.0 }
        };
        let title_left = (width * 0.22).max(title_left);
        let title_right = (width * 0.22).max(200.0);
        let multiple_nodes = workbench::Workbench::from_window(window, cx)
            .is_some_and(|view| view.read(cx).nodes().len() > 1);
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(38.0))
            .bg(palette.titlebar)
            .pr(px(if compact { 5.0 } else { 12.0 }))
            .pl(px(left_inset))
            .child(
                div()
                    .id("header-drag-area")
                    .absolute()
                    .left(px(left_inset))
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .window_control_area(WindowControlArea::Drag)
                    // Windows handles caption double-clicks in the non-client area.
                    .when(!cfg!(target_os = "windows"), |area| {
                        area.on_click(|event, window, _| {
                            if event.click_count() == 2 && !window.is_fullscreen() {
                                window.zoom_window();
                            }
                        })
                    }),
            )
            .child(
                div()
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .children(
                        [
                            (
                                false,
                                "session-back",
                                "history-back",
                                self.history_target(false).is_some(),
                            ),
                            (
                                true,
                                "session-forward",
                                "history-forward",
                                self.history_target(true).is_some(),
                            ),
                        ]
                        .into_iter()
                        .filter(|_| !compact && !focused)
                        .map(|(forward, id, shape, enabled)| {
                            self.navigation_tooltip(
                                self.navigation_control(self.icon_button(id, shape, 26.0), enabled)
                                    .h(px(26.0))
                                    .when(!enabled, |button| button.opacity(0.35).cursor_default())
                                    .when(enabled, |button| {
                                        button.on_click(cx.listener(move |this, _, _, cx| {
                                            this.step_history(forward, cx)
                                        }))
                                    }),
                                if forward {
                                    self.tr("前进", "Forward")
                                } else {
                                    self.tr("后退", "Back")
                                },
                            )
                        }),
                    )
                    .when(!focused, |left| {
                        left.child(
                            self.navigation_tooltip(
                                self.navigation_control(
                                    self.icon_button("navigation", "panel-left", 28.0),
                                    true,
                                )
                                .track_focus(&self.navigation.toggle)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.toggle_navigation(compact, window, cx)
                                    },
                                )),
                                self.tr("切换侧栏", "Toggle Sidebar"),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(title_left))
                    .right(px(title_right))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_w(px(0.0))
                    .gap_1()
                    .when_some(
                        self.session
                            .and_then(|index| self.snapshot.sessions.get(index))
                            .map(|session| self.session_icon(session))
                            .or_else(|| {
                                self.project
                                    .and_then(|index| self.snapshot.projects.get(index))
                                    .map(|project| self.project_icon(project))
                            })
                            .filter(|shape| !matches!(*shape, "folder" | "message-circle")),
                        |title, shape| title.child(icon(shape, 14.0, palette.muted)),
                    )
                    // Reserve room for the icon and conversation/plugin menus.
                    .child(
                        self.header_location(
                            width - title_left - title_right - 90.,
                            multiple_nodes,
                        ),
                    )
                    .when(self.node.is_some() && self.session.is_some(), |header| {
                        header.child(div().occlude().child(self.session_actions_button(cx)))
                    })
                    .children(self.plugin_view_menu(cx)),
            )
            .child({
                let immersive = self.immersive;
                let show_history = self.transcript_search_visible();
                div()
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .when(self.node.is_some(), |actions| {
                        actions.child(
                            self.navigation_tooltip(
                                self.navigation_control(
                                    self.button("header-node", "")
                                        .w(px(28.0))
                                        .px_0()
                                        .child(self.navigation_node_icon(16.0)),
                                    true,
                                )
                                .on_click(cx.listener(
                                    |shell, _, window, cx| {
                                        shell.open_collaboration_settings(window, cx);
                                    },
                                )),
                                self.navigation_node_status_tooltip(&self.navigation_node_label()),
                            ),
                        )
                    })
                    .when(
                        self.session.is_some() && !self.inspector_fullscreen,
                        |actions| {
                            actions.child(
                                self.navigation_tooltip(
                                    self.navigation_control(
                                        self.icon_button(
                                            "header-immersive",
                                            if immersive { "minimize" } else { "maximize" },
                                            28.0,
                                        ),
                                        true,
                                    )
                                    .track_focus(
                                        &self
                                            .immersive_toggle
                                            .clone()
                                            .tab_stop(self.navigation_keyboard_enabled()),
                                    )
                                    .when(immersive, |button| button.bg(palette.subtle))
                                    .on_click(cx.listener(
                                        |shell, _, window, cx| shell.toggle_immersive(window, cx),
                                    )),
                                    if immersive {
                                        self.tr("退出全屏查看", "Exit Full Screen")
                                    } else {
                                        self.tr("全屏查看", "Full Screen")
                                    },
                                ),
                            )
                        },
                    )
                    .when(self.session.is_some() && !focused, |actions| {
                        actions.child(self.message_width_menu(cx))
                    })
                    .when(show_history, |actions| {
                        actions.child(self.user_history_button(cx))
                    })
                    .when(!focused, |actions| {
                        actions.child(
                            self.navigation_tooltip(
                                self.navigation_control(
                                    self.icon_button("header-inspector", "panel-right", 28.0),
                                    true,
                                )
                                .when(inspector_visible, |button| button.bg(palette.subtle))
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        if inspector_visible {
                                            shell.close_inspector_panel(window);
                                        } else {
                                            shell.reveal_inspector(window);
                                        }
                                        cx.notify();
                                    },
                                )),
                                if inspector_visible {
                                    self.tr("关闭右侧边栏", "Close Right Sidebar")
                                } else {
                                    self.tr("打开右侧边栏", "Open Right Sidebar")
                                },
                            ),
                        )
                    })
            })
    }

    fn sidebar_divider(
        &self,
        side: Sidebar,
        edge: f32,
        width: f32,
        limits: std::ops::RangeInclusive<f32>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = match side {
            Sidebar::Navigation => "navigation-divider",
            Sidebar::Inspector => "inspector-divider",
            Sidebar::FileTree => "file-tree-divider",
        };
        let line = self.palette.line.opacity(0.5);
        let (min_width, max_width) = (*limits.start(), *limits.end());
        let dragging = self.sidebar_resize.is_some_and(|drag| drag.side == side);
        let shell = cx.weak_entity();
        div()
            .id(id)
            .absolute()
            .left(px(edge - 4.0))
            .top_0()
            .bottom_0()
            .w(px(8.0))
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |style| style.bg(line))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |shell, event: &gpui::MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        *shell.sidebar_width_override(side) = None;
                        shell.sidebar_resize = None;
                    } else {
                        shell.sidebar_resize = Some(SidebarResize {
                            side,
                            width,
                            pointer_x: f32::from(event.position.x),
                        });
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .when(dragging, |divider| divider.bg(line))
            .child(gpui::canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    if dragging {
                        window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                    }
                    let on_move = shell.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase != gpui::DispatchPhase::Capture {
                            return;
                        }
                        let Some(entity) = on_move.upgrade() else {
                            return;
                        };
                        let Some(drag) = entity
                            .read(cx)
                            .sidebar_resize
                            .filter(|drag| drag.side == side)
                        else {
                            return;
                        };
                        entity.update(cx, |shell, cx| {
                            if !event.dragging() {
                                shell.sidebar_resize = None;
                                cx.notify();
                                return;
                            }
                            let proposed = drag
                                .width_at(f32::from(event.position.x))
                                .clamp(min_width, max_width);
                            let preferred = shell.sidebar_width_override(side);
                            if proposed != preferred.unwrap_or(width).clamp(min_width, max_width) {
                                *preferred = Some(proposed);
                                cx.notify();
                            }
                            cx.stop_propagation();
                        });
                    });
                    window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture
                            && event.button == MouseButton::Left
                            && let Some(entity) = shell.upgrade()
                            && entity
                                .read(cx)
                                .sidebar_resize
                                .is_some_and(|drag| drag.side == side)
                        {
                            entity.update(cx, |shell, cx| {
                                shell.sidebar_resize = None;
                                cx.stop_propagation();
                                cx.notify();
                            });
                        }
                    });
                },
            ))
    }

    fn sidebar_width_override(&mut self, side: Sidebar) -> &mut Option<f32> {
        match side {
            Sidebar::Navigation => &mut self.navigation_width,
            Sidebar::Inspector => &mut self.inspector_width,
            Sidebar::FileTree => &mut self.file_tree_width,
        }
    }

    fn inspector_panel(
        &self,
        width: f32,
        height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        div()
            .id("project-inspector")
            .tab_index(0)
            .tab_stop(false)
            .track_focus(&self.inspector_focus)
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(palette.bg)
            .when(!self.inspector_fullscreen, |panel| {
                panel.border_l_1().border_color(palette.line)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(46.0))
                    .px(px(8.0))
                    .border_b_1()
                    .border_color(palette.line)
                    .child(
                        div()
                            .id("inspector-tab-scroll")
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_x_scroll()
                            .child(self.project_tabs(cx))
                            .children(self.attachment_panel_tab(cx))
                            .child(self.browser_tabs(cx))
                            .children(self.plugin_items(
                                UiSlot::InspectorTabs,
                                PluginInput::default(),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .children(self.plugin_inspector_menu(cx))
                            .children(self.browser_copy_control(cx))
                            .children(self.browser_console_control(cx))
                            .child(
                                self.navigation_tooltip(
                                    self.icon_button(
                                        "inspector-fullscreen",
                                        if self.inspector_fullscreen {
                                            "minimize"
                                        } else {
                                            "maximize"
                                        },
                                        26.0,
                                    ),
                                    match (
                                        self.selected_browser_tab().is_some(),
                                        self.inspector_fullscreen,
                                    ) {
                                        (true, true) => {
                                            self.tr("退出网页全屏", "Exit Webpage Full Screen")
                                        }
                                        (true, false) => {
                                            self.tr("网页全屏", "View Webpage Full Screen")
                                        }
                                        (false, true) => self
                                            .tr("退出右侧栏全屏查看", "Exit Full Screen Sidebar"),
                                        (false, false) => {
                                            self.tr("全屏查看右侧栏", "View Sidebar Full Screen")
                                        }
                                    },
                                )
                                .tab_index(0)
                                .tab_stop(self.project_keyboard_enabled())
                                .focus(|button| button.bg(palette.hover))
                                .on_click(cx.listener(
                                    |shell, _, window, cx| {
                                        shell.toggle_inspector_fullscreen(window, cx);
                                    },
                                )),
                            )
                            .child(
                                self.navigation_tooltip(
                                    self.icon_button("close-inspector", "x", 26.0),
                                    self.tr("关闭项目面板", "Close Project Panel"),
                                )
                                .tab_index(0)
                                .tab_stop(self.project_keyboard_enabled())
                                .focus(|button| button.bg(palette.hover))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.close_inspector_panel(window);
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
            .child(if let Some(plugin) = self.plugin_inspector(window, cx) {
                plugin
            } else if self.files.tab == project_files::Tab::Attachment {
                self.attachment_panel_body(cx)
            } else if let Some(id) = self.files.tab.browser_id() {
                self.browser_contents(id, cx)
            } else {
                self.project_contents(width, height, cx)
            })
    }

    fn reply_progress(&self) -> Option<&'static str> {
        let frame = self.frame.as_ref()?;
        let run = &frame.projection;
        if run.connection != ConnectionState::Online || !frame.dialogs.is_empty() {
            return None;
        }
        let (chinese, english) = match run.phase {
            RunPhase::AwaitingInput | RunPhase::Cancelling => return None,
            RunPhase::Ready | RunPhase::Settled(_) => {
                let pending = self.drafts.get(&self.draft_key())?.pending();
                if !pending.submitting && !pending.awaiting_reply {
                    return None;
                }
                ("等待回复", "Waiting for reply")
            }
            RunPhase::Text => ("正在回复", "Responding"),
            RunPhase::AwaitingSettlement => ("正在收尾", "Finishing"),
            RunPhase::Accepted | RunPhase::Preparing | RunPhase::Tool => {
                ("等待回复", "Waiting for reply")
            }
        };
        Some(self.tr(chinese, english))
    }

    fn reply_wait_indicator(&self, label: &'static str, animate: bool) -> gpui::Stateful<Div> {
        let color = self.palette.muted;
        self.navigation_tooltip(
            div()
                .id("reply-wait")
                .flex()
                .items_center()
                .gap_1()
                .children((0..3_u32).map(|index| {
                    let dot = div().size(px(4.0)).rounded_full().bg(color);
                    if animate {
                        dot.with_animation(
                            ("reply-wait-dot", index),
                            Animation::new(Duration::from_millis(1150)).repeat(),
                            move |dot, progress| {
                                let angle = (progress - index as f32 / 3.0) * std::f32::consts::TAU;
                                dot.opacity(0.55 + 0.45 * angle.cos())
                            },
                        )
                        .into_any_element()
                    } else {
                        dot.into_any_element()
                    }
                })),
            label,
        )
    }

    fn composer_wait_indicator(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let frame = self.frame.as_ref()?;
        if self.session.is_none()
            || self.session != self.transcript_session
            || frame.projection.connection != ConnectionState::Online
        {
            return None;
        }

        let palette = self.palette;
        let badge = div()
            .id("composer-wait")
            .flex()
            .items_center()
            .justify_center()
            .gap_1()
            .ml_1()
            .mb_1()
            .w(px(42.0))
            .h(px(24.0))
            .rounded_full()
            .bg(palette.subtle);
        if !frame.dialogs.is_empty() {
            let label = if self.pending_text_question().is_some() {
                self.tr("等待你的回答", "Waiting for your answer")
            } else {
                self.tr("等待审批回复", "Waiting for approval")
            };
            return Some(
                self.navigation_tooltip(
                    badge
                        .bg(palette.warning.opacity(0.13))
                        .cursor_pointer()
                        .tab_index(0)
                        .tab_stop(self.navigation_keyboard_enabled() && self.overlay.is_none())
                        .focus(|badge| badge.bg(palette.warning.opacity(0.22)))
                        .hover(|badge| badge.bg(palette.warning.opacity(0.22)))
                        .child(icon("bell", 15.0, palette.warning))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            if shell.question.is_some() {
                                return;
                            }
                            if let Some(dialog) = shell.pending_text_question().cloned() {
                                shell.open_question(dialog, window, cx);
                            } else {
                                shell.approvals_focus.focus(window);
                                cx.notify();
                            }
                        })),
                    label,
                ),
            );
        }

        if self.session_is_compacting() {
            return None;
        }
        let label = self.reply_progress()?;
        if frame.projection.phase == RunPhase::Tool
            && let Some((name, output)) =
                frame
                    .projection
                    .blocks
                    .iter()
                    .rev()
                    .find_map(|block| match block {
                        MessageBlock::ToolCall {
                            name,
                            output,
                            status: ToolStatus::Running,
                            ..
                        } => Some((name, output)),
                        _ => None,
                    })
        {
            let state = if output.trim().is_empty() {
                self.tr("等待输出", "Waiting for output")
            } else {
                self.tr("工具运行中", "Tool running")
            };
            return Some(
                self.navigation_tooltip(
                    badge
                        .child(icon(tool_glyph(name), 14.0, palette.muted))
                        .child(icon("spinner", 12.0, palette.info).with_animation(
                            "composer-tool-spinner",
                            Animation::new(Duration::from_millis(800)).repeat(),
                            |ring, progress| {
                                ring.with_transformation(gpui::Transformation::rotate(
                                    gpui::radians(std::f32::consts::TAU * progress),
                                ))
                            },
                        )),
                    format!("{name} · {state}"),
                ),
            );
        }

        Some(badge.child(self.reply_wait_indicator(label, true)))
    }

    fn empty_workbench(&self) -> bool {
        self.node.is_some()
            && self.session.is_none()
            && self.snapshot.registered_projects().next().is_none()
    }

    fn conversation_is_empty(&self) -> bool {
        if self.startup.is_some()
            || self.load_error.is_some()
            || self.local_node_unavailable()
            || self.transcript_search.open
            || self.user_history.browsing()
        {
            return false;
        }
        if self.session.is_none() {
            return self.project.is_some() && !self.empty_workbench();
        }
        self.session == self.transcript_session
            && self.rows.is_empty()
            && self.transcript_history.is_empty()
            && self.send_after_bind.is_none()
            && self.review_after_bind.is_none()
            && self.frame.as_ref().is_some_and(|frame| {
                frame.projection.connection == ConnectionState::Online
                    && frame.projection.phase == RunPhase::Ready
                    && !frame.pending_resume
                    && frame.dialogs.is_empty()
                    && !frame.message_page.has_more
                    && frame.message_page.total == 0
            })
            && !self.session_controls().busy
    }

    fn empty_workbench_view(&self, cx: &Context<Self>) -> Div {
        let available = !self.local_node_unavailable();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_2()
            .px_4()
            .child(
                self.text(
                    self.tr("添加你的第一个项目", "Add your first project"),
                    22.0,
                    self.palette.text,
                )
                .font_weight(FontWeight::SEMIBOLD),
            )
            .child(self.text(
                self.tr(
                    "选择一个已有文件夹，开始对话。",
                    "Choose an existing folder to start a conversation.",
                ),
                13.0,
                self.palette.muted,
            ))
            .child(
                self.dialog_button(
                    "empty-add-project",
                    self.tr("添加项目", "Add Project"),
                    available,
                    true,
                )
                .mt_2()
                .h(px(34.0))
                .tab_index(0)
                .tab_stop(available && self.navigation_keyboard_enabled())
                .when(available, |button| {
                    button.on_click(
                        cx.listener(|shell, _, window, cx| shell.open_add_project(window, cx)),
                    )
                }),
            )
            .children(self.local_node_recovery_status(
                self.navigation_keyboard_enabled() && self.overlay.is_none(),
                cx,
            ))
    }

    fn transcript_element(
        &mut self,
        inset: f32,
        reading_width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Transcript plugin outlets are mounted during the workbench's render pass.
        if self.session.is_none() || self.desktop_plugins.has_transcript_outlets() {
            return self
                .transcript(inset, reading_width, window, cx)
                .into_any_element();
        }
        let geometry = (inset, reading_width);
        if self.transcript_view.read(cx).geometry != geometry {
            self.transcript_view.update(cx, |view, cx| {
                view.geometry = geometry;
                cx.notify();
            });
        }
        let mut bounds = div().flex_1().min_h_0().min_w_0().w_full();
        AnyView::from(self.transcript_view.clone())
            .cached(std::mem::take(bounds.style()))
            .into_any_element()
    }

    fn transcript(
        &mut self,
        inset: f32,
        reading_width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        if self.empty_workbench() {
            return self
                .empty_workbench_view(cx)
                .children(self.plugin_group("plugin-home-cards", UiSlot::HomeCards, cx))
                .into_any_element();
        }
        self.refresh_turn_timings(cx);
        let (history_rail, history_preview) = self
            .user_history_rail(window, cx)
            .map_or((None, None), |(rail, preview)| (Some(rail), preview));
        let left_inset = if history_rail.is_some() { 3.0 } else { inset };
        let rail_width = history_rail
            .as_ref()
            .map_or(0.0, |_| user_history::HISTORY_RAIL_WIDTH);
        let reading_width = (reading_width - (rail_width + left_inset - inset)).max(0.0);
        let browsing = self.user_history.browsing();
        let context = self.user_history.context.as_deref();
        let font_size = self.preferences.font_size();
        let classic = self.preferences.classic;
        let compact = self.preferences.compact;
        let prompt_width = (reading_width * 0.88).min((reading_width * 0.68).max(320.0));
        let show_live = self.session.is_some() && self.session == self.transcript_session;
        let rows = if let Some(page) = context {
            page.rows.as_slice()
        } else if show_live && !browsing {
            let show_current_stop =
                self.frame.as_ref().is_none_or(|frame| {
                    frame.projection.phase == RunPhase::Settled(SettlementOutcome::Interrupted)
                }) && !self.session.is_some_and(|index| self.queue.resuming(index));
            match self.rows.as_slice() {
                [rows @ .., Row::Stopped { .. }] if !show_current_stop => rows,
                rows => rows,
            }
        } else {
            &[]
        };
        let (reading, scroll, history, highlight) = context.map_or(
            (
                &self.reading,
                &self.transcript_scroll,
                &self.transcript_history,
                &self.user_history.live_highlight,
            ),
            |page| (&page.reading, &page.scroll, &page.messages, &page.highlight),
        );
        let fork_messages = self.can_fork() && self.supports_message_fork();
        let edit_messages = self.can_edit_sent_message();
        let keyboard = self.navigation_keyboard_enabled() && self.overlay.is_none();
        let empty_text = if browsing {
            self.tr("本页暂无可显示的消息", "No messages to show on this page")
        } else {
            match (self.watcher.is_some() && self.frame.is_none(), self.session) {
                (true, _) => self.tr("正在读取会话…", "Loading conversation…"),
                (false, Some(_)) => {
                    self.tr("此会话暂无消息", "This conversation has no messages yet")
                }
                (false, None) => {
                    self.tr("从侧栏选择会话", "Select a conversation from the sidebar")
                }
            }
        };
        let run_finished = self.frame.as_ref().is_none_or(|frame| {
            matches!(
                frame.projection.phase,
                RunPhase::Ready | RunPhase::Settled(_)
            )
        }) && self.drafts.get(&self.draft_key()).is_none_or(|draft| {
            let pending = draft.pending();
            !pending.submitting && !pending.awaiting_reply
        });
        let tail_finished = context.map_or(
            run_finished,
            user_history::ContextPage::ends_at_latest_message,
        );
        let project_root = self
            .project
            .and_then(|i| self.snapshot.projects.get(i))
            .map(|project| project.path.as_str())
            .unwrap_or_default();
        let summaries =
            self.turn_changes
                .summaries(rows, history, project_root, tail_finished && run_finished);
        let copies_below_summary: HashSet<_> = summaries
            .values()
            .filter_map(|summary| summary.copy_reply_index)
            .collect();
        let forks_below_summary: HashSet<_> = summaries
            .values()
            .filter_map(|summary| summary.fork_reply_index)
            .collect();
        let can_fork_replies = fork_messages && !browsing;
        let row_keys: Vec<_> = rows
            .iter()
            .map(|row| (row.key().to_owned(), row.has_durable_key()))
            .collect();
        let measurement = (rows.len() >= 32
            && show_live
            && !browsing
            && keyboard
            && !self.transcript_search.open
            && !self.transcript_focus.contains_focused(window, cx)
            && !self.desktop_plugins.has_transcript_outlets()
            && self
                .frame
                .as_ref()
                .is_some_and(|frame| frame.projection.phase == RunPhase::Text))
        .then(|| {
            let collapsed_activity =
                !self.preferences.expand_tool_activity && !reading.any_open_activity(self.session);
            let stable = rows
                .iter()
                .enumerate()
                .map(|(index, row)| match row {
                    _ if summaries.contains_key(&index) => None,
                    Row::User {
                        durable_key: true,
                        attachments,
                        ..
                    } if attachments.is_empty() => Some(transcript::StableRow::User),
                    Row::Assistant {
                        durable_key: true,
                        streaming: false,
                        view,
                        attachments,
                        reply,
                        ..
                    } if attachments.is_empty() => Some(transcript::StableRow::Assistant {
                        view: Rc::downgrade(view),
                        progress: row.is_progress_reply(&rows[index + 1..]),
                        actions: reply.as_ref().is_some_and(|reply| {
                            (can_fork_replies
                                && !forks_below_summary.contains(&index)
                                && reply.entry_id.is_some())
                                || (reply.can_copy() && !copies_below_summary.contains(&index))
                        }),
                    }),
                    // Each closed section is one fixed-height disclosure button.
                    Row::Activity { items, .. } if collapsed_activity => Some(
                        transcript::StableRow::CollapsedActivity(activity_sections(items).count()),
                    ),
                    _ => None,
                })
                .collect();
            Rc::new(transcript::RowMeasurement::new(
                history,
                transcript::RowStyle {
                    width: reading_width,
                    font_size,
                    code_size: self.preferences.code_size(),
                    activity_size: self.preferences.activity_size(),
                    line_height: self.preferences.line_height(),
                    classic,
                    compact,
                    code_numbers: self.preferences.code_numbers,
                    avatars: [
                        self.conversation_avatar_visible(settings::AvatarRole::User),
                        self.conversation_avatar_visible(settings::AvatarRole::Assistant),
                    ],
                    fork_messages,
                    edit_messages,
                },
                stable,
            ))
        });
        let heights = measurement.as_ref().map_or_else(Vec::new, |input| {
            reading.reusable_row_heights(scroll, input, &row_keys)
        });
        let last_placeholder = heights.iter().rposition(Option::is_some);
        let reading_layout = reading.layout(
            scroll.clone(),
            row_keys,
            measurement,
            last_placeholder,
            history_rail.is_some(),
            cx.weak_entity(),
        );
        let scrollbar = reading.scrollbar(scroll, cx);
        let reading_layout = self.transcript_search_layout(reading_layout, cx);
        let active_find_row = self.transcript_search.active_row();
        let has_messages = !rows.is_empty();
        let compacting = !browsing && self.session_is_compacting();
        let compaction_label = self.tr("正在压缩消息…", "Compacting messages…");
        let progress_label = if compacting {
            Some(compaction_label)
        } else {
            (!browsing).then(|| self.reply_progress()).flatten()
        };
        let inline_progress =
            progress_label.filter(|_| !compacting && !self.preferences.expand_tool_activity);
        let rendered_rows = rows.iter().enumerate().map(|(index, row)| {
            let previous = index.checked_sub(1).and_then(|index| rows.get(index));
            let outer = div()
                .id(SharedString::from(row.key().to_owned()))
                .flex_none()
                .min_w_0()
                .mt(px(row.spacing_before(previous, compact)));
            if let Some(height) = heights.get(index).copied().flatten() {
                return outer.h(height);
            }
            let user_avatar = matches!(row, Row::User { .. })
                .then(|| self.conversation_avatar(settings::AvatarRole::User))
                .flatten();
            let message_width = if user_avatar.is_some() {
                (reading_width - CONVERSATION_AVATAR_SIZE - CONVERSATION_AVATAR_GAP).max(0.0)
            } else {
                reading_width
            };
            let prompt_width = prompt_width.min(message_width);
            let content = match row {
                Row::User {
                    key,
                    entry_id,
                    sent_time,
                    text,
                    view,
                    attachments,
                    ..
                } => div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .group(MESSAGE_ACTION_GROUP)
                    .when(!classic, |row| row.items_end())
                    .when(!text.trim().is_empty(), |row| {
                        row.child(
                            div()
                                .min_w_0()
                                .text_size(px(font_size))
                                .text_color(palette.text)
                                .child(self.user_message_text(key, view, keyboard))
                                .line_height(px(self.preferences.line_height()))
                                .when(!classic, |text| {
                                    text.max_w(px(prompt_width))
                                        .px(px(16.0))
                                        .py(px(if compact { 8.0 } else { 11.0 }))
                                        .rounded(px(16.0))
                                        .bg(palette.subtle)
                                })
                                .when(classic, |text| text.font_weight(FontWeight::MEDIUM)),
                        )
                    })
                    .when(!attachments.is_empty(), |row| {
                        row.child(self.attachment_cards(history, attachments, prompt_width))
                    })
                    .children(self.user_message_actions(
                        key,
                        entry_id.as_deref().filter(|_| fork_messages),
                        text,
                        edit_messages,
                        sent_time.as_ref(),
                        cx,
                    ))
                    .into_any_element(),
                Row::Notice {
                    key,
                    source,
                    phase,
                    view,
                    ..
                } => self
                    .transcript_notice(key, source, *phase, view, keyboard, cx)
                    .into_any_element(),
                Row::Assistant {
                    key,
                    view,
                    attachments,
                    reply,
                    ..
                } => {
                    let progress = row.is_progress_reply(&rows[index + 1..]);
                    let body = div()
                        .when_some(
                            self.conversation_avatar(settings::AvatarRole::Assistant),
                            |row, avatar| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(CONVERSATION_AVATAR_GAP))
                                        .mb(px(if compact { 7.0 } else { 10.0 }))
                                        .child(avatar)
                                        .child(
                                            self.text("rpi", 13.0, palette.text)
                                                .font_weight(FontWeight::SEMIBOLD),
                                        ),
                                )
                            },
                        )
                        .when(!view.nodes.is_empty(), |row| {
                            row.child(self.rich_answer(key, view, cx))
                        })
                        .when(!attachments.is_empty(), |row| {
                            row.child(self.attachment_cards(history, attachments, message_width))
                        });
                    let actions = reply.as_ref().and_then(|reply| {
                        let fork = reply
                            .entry_id
                            .as_deref()
                            .filter(|_| can_fork_replies && !forks_below_summary.contains(&index))
                            .map(|entry| (key.as_str(), entry));
                        let copy = (!copies_below_summary.contains(&index) && reply.can_copy())
                            .then_some((key.as_str(), reply));
                        self.reply_actions(fork, copy, progress, cx)
                    });
                    if progress {
                        div()
                            .group(MESSAGE_ACTION_GROUP)
                            .flex()
                            .items_end()
                            .gap_2()
                            .child(body.flex_1().min_w_0())
                            .children(actions)
                            .into_any_element()
                    } else {
                        body.children(
                            actions.map(|row| row.mt(px(if compact { 4.0 } else { 6.0 }))),
                        )
                        .into_any_element()
                    }
                }
                Row::Failure { key, detail } => {
                    self.reply_failure(key, detail, cx).into_any_element()
                }
                Row::Stopped { .. } => div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(palette.warning.opacity(0.32))
                    .bg(palette.warning.opacity(0.1))
                    .px_3()
                    .py_2()
                    .child(icon("square", 16.0, palette.warning).flex_none())
                    .child(
                        self.text(self.tr("运行已停止", "Run stopped"), 13.0, palette.text)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .into_any_element(),
                Row::Activity { key, items } => self.activity_group(
                    key,
                    items,
                    inline_progress,
                    index + 1 == rows.len(),
                    history,
                    cx,
                ),
            };
            // Give wrapped text its final width during height measurement as well as paint.
            let message = div().flex_none().w(px(message_width)).child(content);
            let content = match user_avatar {
                Some(avatar) => div()
                    .flex()
                    .items_start()
                    .gap(px(CONVERSATION_AVATAR_GAP))
                    .when(!classic, |row| row.flex_row_reverse())
                    .child(avatar.mt_1())
                    .child(message),
                None => message,
            };
            outer
                .when(
                    active_find_row == Some(index) || highlight.as_deref() == Some(row.key()),
                    |row| {
                        row.relative()
                            .rounded(px(6.0))
                            .bg(palette.info.opacity(0.12))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(-6.0))
                                    .top_0()
                                    .bottom_0()
                                    .w(px(3.0))
                                    .rounded_full()
                                    .bg(palette.info),
                            )
                    },
                )
                .when_some(
                    self.transcript_search.tool_preview(index),
                    |row, preview| {
                        row.child(
                            self.text(preview.to_owned(), 12.0, palette.text)
                                .px_2()
                                .py_1()
                                .line_clamp(2),
                        )
                    },
                )
                .child(content)
                .when_some(summaries.get(&index), |outer, summary| {
                    let fork = summary
                        .fork_reply_index
                        .filter(|_| can_fork_replies)
                        .and_then(|index| rows[index].reply_target())
                        .and_then(|(key, reply)| {
                            reply.entry_id.as_deref().map(|entry| (key, entry))
                        });
                    let copy = summary
                        .copy_reply_index
                        .and_then(|index| rows[index].reply_target());
                    outer.child(self.turn_changes_panel(summary, cx)).children(
                        self.reply_actions(fork, copy, false, cx)
                            .map(|actions| actions.mt(px(if compact { 4.0 } else { 6.0 }))),
                    )
                })
                .when_some(
                    match row {
                        Row::User { text, .. } => self.plugin_message_menu(row.key(), text, cx),
                        Row::Assistant { source, .. } => {
                            self.plugin_message_menu(row.key(), source, cx)
                        }
                        _ => None,
                    },
                    |row, actions| row.child(actions),
                )
                .when(
                    matches!(row, Row::Assistant { reply: Some(_), .. })
                        && match rows[index + 1..].iter().find(|row| {
                            !matches!(
                                row,
                                Row::Stopped { .. }
                                    | Row::Notice {
                                        phase: NoticePhase::Status,
                                        ..
                                    }
                            )
                        }) {
                            Some(row) => row.starts_turn(),
                            None => tail_finished,
                        },
                    |outer| {
                        outer.children(self.plugin_items(
                            UiSlot::ConversationTurnAfter,
                            PluginInput {
                                instance: Some(row.key()),
                                ..PluginInput::default()
                            },
                            cx,
                        ))
                    },
                )
        });
        let mut transcript =
            div()
                .id("transcript")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .border_1()
                .border_color(gpui::transparent_black())
                .when((has_messages || browsing) && keyboard, |region| {
                    region
                        .track_focus(&self.transcript_focus)
                        .tab_index(0)
                        .when(self.reading_keyboard_focus, |region| {
                            region.focus(|style| style.border_color(palette.info))
                        })
                        .on_key_down(cx.listener(
                            |shell, event: &gpui::KeyDownEvent, window, cx| {
                                if !shell.transcript_focus.is_focused(window) {
                                    return;
                                }
                                let key = &event.keystroke;
                                let modifiers = key.modifiers;
                                if modifiers.control
                                    || modifiers.alt
                                    || modifiers.shift
                                    || modifiers.platform
                                {
                                    return;
                                }
                                let (reading, scroll) =
                                    shell.user_history.context.as_deref().map_or(
                                        (&shell.reading, &shell.transcript_scroll),
                                        |page| (&page.reading, &page.scroll),
                                    );
                                let current = scroll.offset().y;
                                let bottom = -scroll.max_offset().height;
                                let line = px(24.0);
                                let page = (scroll.bounds().size.height - line).max(line);
                                let next = match key.key.as_str() {
                                    "up" => current + line,
                                    "down" => current - line,
                                    "pageup" => current + page,
                                    "pagedown" => current - page,
                                    "home" => px(0.0),
                                    "end" => bottom,
                                    _ => return,
                                };
                                let next = next.clamp(bottom, px(0.0));
                                reading.scroll_to(scroll, next);
                                if matches!(key.key.as_str(), "up" | "pageup" | "home") {
                                    shell.load_earlier_near_top(next, cx);
                                }
                                shell.reading_keyboard_focus = true;
                                window.prevent_default();
                                cx.stop_propagation();
                                cx.notify();
                            },
                        ))
                })
                .overflow_y_scroll()
                .track_scroll(scroll)
                .when(!browsing && has_messages, |region| {
                    region.on_scroll_wheel(cx.listener(
                        move |shell, event: &gpui::ScrollWheelEvent, window, cx| {
                            if event.delta.pixel_delta(window.line_height()).y > px(0.0) {
                                if last_placeholder.is_some() {
                                    cx.notify();
                                }
                                shell.load_earlier_near_top(shell.transcript_scroll.offset().y, cx);
                            }
                        },
                    ))
                })
                .pl(px(left_inset))
                .pr(px(inset))
                .pt(px(if compact { 24.0 } else { 36.0 }))
                .pb(px(if compact { 18.0 } else { 28.0 }))
                .child(
                    div()
                        .on_children_prepainted(reading_layout)
                        .flex()
                        .flex_col()
                        .flex_none()
                        .w(px(reading_width))
                        .mx_auto()
                        .children(rendered_rows)
                        .when(
                            !browsing
                                && self
                                    .load_error
                                    .as_deref()
                                    .is_some_and(|detail| self.load_error_dismissed(detail)),
                            |column| {
                                column.child(
                                    div().flex().child(
                                        self.button(
                                            "retry",
                                            self.tr("重新读取会话", "Reload Conversation"),
                                        )
                                        .tab_stop(keyboard)
                                        .tab_index(0)
                                        .focus(|button| button.bg(palette.hover))
                                        .on_click(
                                            cx.listener(|shell, _, _, cx| {
                                                shell.change_session(shell.session, cx);
                                            }),
                                        ),
                                    ),
                                )
                            },
                        )
                        .when(compacting, |column| {
                            column.child(
                                div()
                                    .id("conversation-loading")
                                    .h(px(28.0))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px(px(4.0))
                                    .child(self.reply_wait_indicator(compaction_label, false))
                                    .child(self.text(
                                        compaction_label,
                                        self.preferences.activity_size(),
                                        palette.muted,
                                    )),
                            )
                        })
                        .when(
                            (context.is_some() || !browsing && self.load_error.is_none())
                                && !has_messages
                                && progress_label.is_none(),
                            |column| column.child(self.text(empty_text, 14.0, palette.muted)),
                        ),
                );
        // Horizontal gestures over Markdown code and tables belong to their own scrollers.
        transcript.style().restrict_scroll_to_axis = Some(true);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(browsing, |region| {
                region.child(self.history_context_bar(cx))
            })
            .when(self.transcript_search.open, |region| {
                region.child(self.transcript_search_bar(cx))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(history_rail)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(transcript)
                            .when(has_messages, |column| column.child(scrollbar))
                            .children(self.earlier_history_status(cx)),
                    ),
            )
            .children(history_preview)
            .when(
                !browsing && has_messages && self.reading.later_content(),
                |region| {
                    region.child(
                        div()
                            .absolute()
                            .bottom(px(8.0))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                self.button("transcript-latest", "")
                                    .h(px(32.0))
                                    .px_3()
                                    .gap(px(5.0))
                                    .rounded_full()
                                    .bg(palette.bg)
                                    .border_1()
                                    .border_color(palette.strong_line)
                                    .shadow_md()
                                    .tab_index(0)
                                    .tab_stop(keyboard)
                                    .focus(|button| {
                                        button.bg(palette.hover).border_color(palette.muted)
                                    })
                                    .child(icon("chevron-down", 14.0, palette.muted))
                                    .child(self.text(
                                        self.tr("回到最新消息", "Jump to Latest Message"),
                                        12.0,
                                        palette.text,
                                    ))
                                    .on_click(cx.listener(
                                        |shell, event: &gpui::ClickEvent, window, cx| {
                                            shell.user_history.live_highlight = None;
                                            let scroll = &shell.transcript_scroll;
                                            shell
                                                .reading
                                                .scroll_to(scroll, -scroll.max_offset().height);
                                            shell.reading_keyboard_focus =
                                                event.mouse_position().is_none();
                                            shell.transcript_focus.focus(window);
                                            cx.notify();
                                        },
                                    )),
                            ),
                    )
                },
            )
            .into_any_element()
    }

    fn message_action(
        &self,
        id: impl Into<gpui::ElementId>,
        reveal_on_interaction: bool,
    ) -> gpui::Stateful<Div> {
        self.button(id, "")
            .w(px(24.0))
            .h(px(25.0))
            .px_0()
            .tab_index(0)
            .tab_stop(self.navigation_keyboard_enabled() && self.overlay.is_none())
            .when(reveal_on_interaction, |button| {
                button
                    .opacity(0.0)
                    .group_hover(MESSAGE_ACTION_GROUP, |style| style.opacity(1.0))
            })
            .focus(|button| button.bg(self.palette.hover).opacity(1.0))
    }

    fn reply_actions(
        &self,
        fork: Option<(&str, &str)>,
        copy: Option<(&str, &ReplyActions)>,
        progress: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        (fork.is_some() || copy.is_some()).then(|| {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .items_center()
                .gap(px(5.0))
                .when_some(fork, |actions, (key, entry)| {
                    actions.child(self.fork_message_button(key, entry, progress, cx))
                })
                .when_some(copy, |actions, (key, reply)| {
                    actions.child(self.copy_reply_button(key, reply.parts.clone(), progress))
                })
        })
    }

    fn copy_reply_button(
        &self,
        key: &str,
        parts: Vec<Rc<markdown::MarkdownView>>,
        progress: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.navigation_tooltip(
            self.message_action(SharedString::from(format!("copy-reply/{key}")), progress)
                .child(icon("copy", 15.0, palette.muted))
                .on_click(move |_, _, cx| {
                    let text = parts
                        .iter()
                        .map(|part| part.copy_text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }),
            self.tr("复制回复", "Copy Reply"),
        )
    }

    fn tool_state_icon(&self, status: &str, animate: bool) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let (shape, color, label) = match status {
            "running" => ("spinner", palette.info, self.tr("运行中", "Running")),
            "completed" => ("check", palette.success, self.tr("已完成", "Completed")),
            "failed" => ("circle-alert", palette.danger, self.tr("失败", "Failed")),
            "cancelled" => ("x", palette.warning, self.tr("已取消", "Cancelled")),
            _ => (
                "info",
                palette.muted,
                self.tr("结果未观察", "Result unavailable"),
            ),
        };
        let mark = icon(shape, 14.0, color);
        let slot = div().id("tool-status").size(px(14.0)).flex_none();
        let slot = if status == "running" && animate {
            slot.child(mark.with_animation(
                "tool-running-spinner",
                Animation::new(Duration::from_millis(800)).repeat(),
                |ring, progress| {
                    ring.with_transformation(gpui::Transformation::rotate(gpui::radians(
                        progress * std::f32::consts::TAU,
                    )))
                },
            ))
        } else {
            slot.child(mark)
        };
        self.navigation_tooltip(slot, label)
    }

    fn activity_progress_dot(&self, label: &'static str) -> gpui::Stateful<Div> {
        let dot = div()
            .size(px(6.0))
            .rounded_full()
            .bg(self.palette.success)
            .with_animation(
                "activity-progress-fade",
                Animation::new(Duration::from_millis(1500)).repeat(),
                |dot, phase| {
                    let pulse = (1.0 - (phase * std::f32::consts::TAU).cos()) * 0.5;
                    dot.opacity(0.35 + 0.65 * pulse)
                },
            );
        self.navigation_tooltip(
            div()
                .id("activity-progress")
                .size(px(12.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(dot),
            label,
        )
    }

    fn live_activity_detail(&self, detail: String) -> Div {
        self.text(
            detail,
            self.preferences.activity_size() - 2.0,
            self.palette.muted,
        )
        .min_w_0()
        .truncate()
    }

    fn activity_disclosure(
        &self,
        id: &'static str,
        key: &str,
        open: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let key = key.to_owned();
        self.button(id, "")
            .max_w_full()
            .min_w_0()
            .h(px((self.preferences.activity_size() + 8.0).max(28.0)))
            .px(px(4.0))
            .justify_start()
            .gap(px(7.0))
            .tab_index(0)
            .tab_stop(self.navigation_keyboard_enabled() && self.overlay.is_none())
            .focus(|button| button.bg(palette.hover))
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.reading.set_open(shell.session, key.clone(), !open);
                shell.schedule_reading_save(cx);
                cx.notify();
            }))
    }

    fn transcript_notice(
        &self,
        key: &str,
        source: &str,
        phase: NoticePhase,
        view: &markdown::MarkdownView,
        keyboard: bool,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let status = match phase {
            NoticePhase::Started => self.tr("开始执行", "Started"),
            NoticePhase::Resumed => self.tr("继续执行", "Continuing"),
            NoticePhase::Continued => self.tr("自动继续", "Auto-continued"),
            NoticePhase::Status => self.tr("状态更新", "Status update"),
        };
        let label = format!("{source} · {status}");
        let open = self
            .reading
            .is_open(self.session, key, !phase.starts_turn());
        let has_details = !view.nodes.is_empty();
        let title = self
            .text(label, 12.0, palette.info)
            .font_weight(FontWeight::MEDIUM);
        let flag = icon("goal", 14.0, palette.info).flex_none();
        div()
            .min_w_0()
            .border_t_1()
            .border_color(palette.line)
            .pt_1()
            .child(if has_details {
                self.activity_disclosure("notice-details", key, open, cx)
                    .px_0()
                    .child(flag)
                    .child(title)
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        10.0,
                        palette.muted,
                    ))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(flag)
                    .child(title)
                    .into_any_element()
            })
            .when(has_details && open, |row| {
                row.child(
                    div()
                        .min_w_0()
                        .pl_5()
                        .pt_1()
                        .child(self.render_markdown(key, view, false, keyboard)),
                )
            })
    }

    fn reply_failure(&self, key: &str, detail: &str, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let muted = palette.muted;
        let label = || {
            self.text(self.tr("回复生成失败", "Reply failed"), 13.0, palette.text)
                .font_weight(FontWeight::MEDIUM)
        };
        let badge = || icon("circle-alert", 15.0, palette.danger).flex_none();
        let open = self.reading.is_open(self.session, key, false);
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.danger.opacity(0.32))
            .bg(palette.danger.opacity(0.08))
            .px_3()
            .py_2()
            .child(if detail.trim().is_empty() {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(badge())
                    .child(label())
                    .into_any_element()
            } else {
                self.activity_disclosure("reply-failure", key, open, cx)
                    .h(px(22.0))
                    .px_0()
                    .gap_2()
                    .child(badge())
                    .child(label())
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        10.0,
                        muted,
                    ))
                    .into_any_element()
            })
            .when(open && !detail.trim().is_empty(), |row| {
                row.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(muted)
                        .child(self.selectable_message(detail)),
                )
            })
    }

    fn activity_group(
        &self,
        key: &str,
        items: &[ActivityItem],
        progress: Option<&'static str>,
        tail: bool,
        history: &[serde_json::Value],
        cx: &Context<Self>,
    ) -> AnyElement {
        let expanded = self.preferences.expand_tool_activity;
        let mut group = div()
            .id(SharedString::from(key.to_owned()))
            .w_full()
            .flex()
            .flex_col()
            .gap_2();
        let now = Instant::now();
        let live = self.user_history.context.is_none();
        let mut sections = activity_sections(items).peekable();
        while let Some(section) = sections.next() {
            let last = sections.peek().is_none() && !expanded;
            let running = section.iter().any(|item| {
                matches!(item, ActivityItem::Tool { block, .. } if block.status == "running")
            });
            let progress = progress.filter(|_| running || (tail && last));
            let elapsed = (!expanded)
                .then(|| {
                    self.tool_timings
                        .group_duration(section, history, live, now)
                })
                .flatten();
            group = match &section[0] {
                ActivityItem::Note { key, .. } => {
                    let key = if expanded {
                        format!("expanded/thinking/{key}")
                    } else {
                        format!("activity/{key}")
                    };
                    let progress = progress.filter(|_| {
                        matches!(section.last(), Some(ActivityItem::Note { key, .. })
                            if self.tool_timings.is_thinking(key))
                    });
                    group.child(self.reasoning_section(&key, section, progress, elapsed, cx))
                }
                ActivityItem::Tool { .. } if expanded => {
                    group.children(section.iter().filter_map(|item| {
                        let ActivityItem::Tool { key, block } = item else {
                            return None;
                        };
                        Some(self.tool_card(None, &format!("expanded/tool/{key}"), block, cx))
                    }))
                }
                ActivityItem::Tool { key, .. } => group.child(self.tool_activity_group(
                    &format!("activity/{key}"),
                    section,
                    progress.filter(|_| running),
                    elapsed,
                    cx,
                )),
            };
        }
        group.into_any_element()
    }

    fn reasoning_section(
        &self,
        key: &str,
        items: &[ActivityItem],
        progress: Option<&'static str>,
        duration: Option<Duration>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let size = self.preferences.activity_size();
        let open = self
            .reading
            .is_open(self.session, key, self.preferences.expand_tool_activity);
        div()
            .id(SharedString::from(key.to_owned()))
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                self.activity_disclosure("thinking-summary", key, open, cx)
                    .child(icon("list-checks", 14.0, palette.muted).flex_none())
                    .child(
                        self.text(self.tr("思考过程", "Reasoning"), size, palette.muted)
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            11.0,
                            palette.muted,
                        )
                        .flex_none(),
                    )
                    .when_some(progress, |button, label| {
                        button.child(self.activity_progress_dot(label))
                    })
                    .children(
                        self.activity_duration(
                            duration
                                .filter(|_| !open)
                                .map(session_context::format_run_duration),
                        ),
                    ),
            )
            .when(open, |group| {
                group.child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .ml(px(10.0))
                        .pl(px(12.0))
                        .border_l_1()
                        .border_color(palette.line)
                        .children(items.iter().filter_map(|item| match item {
                            ActivityItem::Note { key, text, .. } => {
                                Some(self.render_reasoning(key, text))
                            }
                            _ => None,
                        })),
                )
            })
    }

    fn activity_duration(&self, elapsed: Option<String>) -> Option<gpui::Stateful<Div>> {
        let elapsed = elapsed?;
        Some(
            self.navigation_tooltip(
                div()
                    .id("activity-elapsed")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(icon("clock", 13.0, self.palette.muted))
                    .child(self.live_activity_detail(elapsed)),
                self.tr("本组耗时", "Group elapsed time"),
            ),
        )
    }

    fn tool_activity_group(
        &self,
        key: &str,
        items: &[ActivityItem],
        progress: Option<&'static str>,
        duration: Option<Duration>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let tools: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                ActivityItem::Tool { block, .. } => Some(block),
                ActivityItem::Note { .. } => None,
            })
            .collect();
        let history = self
            .user_history
            .context
            .as_deref()
            .map_or(&self.transcript_history, |page| &page.messages);
        let open = self.reading.is_open(
            self.session,
            key,
            tools.iter().any(|tool| {
                tool_result::show_read_preview(tool) || tool_result::has_tool_images(tool, history)
            }),
        );
        let group_meter = if open {
            None
        } else {
            sole_running_tool(&tools).and_then(|tool| {
                let progress = self.delegate_progress(tool)?;
                Some((
                    tool,
                    tool_progress::Progress {
                        compact: true,
                        ..progress
                    },
                ))
            })
        };
        type ToolCategory = (fn(&str) -> bool, &'static str);
        let categories: [ToolCategory; 7] = [
            (
                |name| name.strip_prefix("functions.").unwrap_or(name) == "delegate_task",
                self.tr("委派任务", "Delegate task"),
            ),
            (tool_display::is_shell, self.tr("运行命令", "Run commands")),
            (tool_display::is_search, self.tr("搜索", "Search")),
            (tool_display::is_read, self.tr("读取文件", "Read files")),
            (tool_display::is_list, self.tr("列出文件", "List files")),
            (tool_display::is_write, self.tr("写入文件", "Write files")),
            (
                tool_display::is_file_change,
                self.tr("编辑文件", "Edit files"),
            ),
        ];
        let mut counts = [0; 7];
        for tool in &tools {
            if let Some(index) = categories
                .iter()
                .position(|(matches, _)| matches(&tool.name))
            {
                counts[index] += 1;
            }
        }
        let status =
            if !open && counts[0] > 0 && tools.iter().all(|tool| tool.status == "completed") {
                Some("completed")
            } else {
                ["failed", "cancelled", "unknown"]
                    .into_iter()
                    .find(|status| tools.iter().any(|tool| tool.status == *status))
            };
        let mut ranked: Vec<_> = categories
            .iter()
            .zip(counts)
            .filter_map(|((_, label), count)| (count != 0).then_some((*label, count)))
            .collect();
        ranked.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let times = self.tr("次", "");
        let label = if ranked.is_empty() {
            match tools.len() {
                1 => self.tr("1 次工具调用", "1 tool call").to_owned(),
                count => format!("{count} {}", self.tr("次工具调用", "tool calls")),
            }
        } else {
            let shown = ranked.iter().take(2);
            let remaining = tools.len() - shown.clone().map(|(_, count)| count).sum::<usize>();
            let mut summary = shown
                .map(|(label, count)| {
                    if times.is_empty() {
                        format!("{label} ×{count}")
                    } else {
                        format!("{label} {count} {times}")
                    }
                })
                .collect::<Vec<_>>()
                .join(" · ");
            if remaining != 0 {
                summary.push_str(&format!(" +{remaining}"));
            }
            summary
        };
        div()
            .id(SharedString::from(key.to_owned()))
            .w_full()
            .flex()
            .flex_col()
            .min_w_0()
            .items_start()
            .gap_1()
            .child(
                self.activity_disclosure("activity-summary", key, open, cx)
                    .w_full()
                    .px_2()
                    .child(icon("layers", 14.0, palette.muted).flex_none())
                    .child(
                        self.text(label, self.preferences.activity_size(), palette.muted)
                            .flex_1()
                            .min_w_0()
                            .line_clamp(1)
                            .truncate(),
                    )
                    .when_some(status, |button, status| {
                        button.child(self.tool_state_icon(status, false))
                    })
                    .when_some(group_meter, |button, (tool, meter)| {
                        let instance = format!("{key}/progress/{}", tool.id);
                        button
                            .when(tools.len() > 1, |row| {
                                row.child(self.text(
                                    self.tr("委派", "Delegate"),
                                    self.preferences.activity_size() - 2.0,
                                    palette.muted,
                                ))
                            })
                            .children(self.plugin_tool_message_slot(
                                work_plugin_api::slots::TOOL_MESSAGE_STATUS,
                                PluginInput {
                                    instance: Some(&instance),
                                    tool: Some("delegate_task"),
                                    message: None,
                                },
                                Some(meter),
                                vec![meter.render(self, Default::default()).into_any_element()],
                                cx,
                            ))
                    })
                    .when_some(
                        progress.filter(|_| group_meter.is_none()),
                        |button, label| {
                            let label = if tools.iter().any(|tool| tool.status == "running") {
                                self.tr("工具运行中", "Tool running")
                            } else {
                                label
                            };
                            button.child(self.activity_progress_dot(label))
                        },
                    )
                    .children(self.activity_duration(duration.map(tool_timing::format_elapsed)))
                    .child(
                        icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            11.0,
                            palette.muted,
                        )
                        .flex_none(),
                    ),
            )
            .when(open, |group| {
                group.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .pl_4()
                        .children(items.iter().filter_map(|item| match item {
                            ActivityItem::Tool {
                                key: tool_key,
                                block,
                            } => Some(self.tool_card(Some(key), tool_key, block, cx)),
                            _ => None,
                        })),
                )
            })
    }

    fn tool_card(
        &self,
        group: Option<&str>,
        key: &str,
        block: &ToolView,
        cx: &Context<Self>,
    ) -> AnyElement {
        use tool_files::FileButton;

        let palette = &self.palette;
        let size = self.preferences.activity_size();
        let ToolView {
            name,
            status,
            attachments,
            ..
        } = block;
        let shell_tool = tool_display::is_shell(name);
        let read_tool = tool_display::is_read(name);
        let edit_tool = tool_display::is_edit(name);
        let compact_file = read_tool || edit_tool;
        let context = self.user_history.context.as_deref();
        let history = context.map_or(&self.transcript_history, |page| &page.messages);
        let arguments = block.display_arguments(history);
        let arguments = arguments.as_ref();
        let target = tool_display::target(name, arguments);
        let mut result = tool_result::ToolResult::present(block, history, arguments);
        let file = tool_files::FileLocation::from_call(name, arguments);
        let has_attachments = result.image_result || !attachments.is_empty();
        let captured_text = read_tool.then(|| result.captured_text(block)).flatten();
        let preview_button = file.as_ref().and_then(|file| {
            if let Some(text) = captured_text {
                self.tool_file_button(
                    "tool-read-snapshot",
                    file,
                    FileButton::ReadSnapshot(text),
                    cx,
                )
            } else {
                let diff = result.diff.as_ref().filter(|_| edit_tool)?;
                self.tool_file_button("tool-edit-diff", file, FileButton::EditDiff(diff), cx)
            }
        });
        let project_file_button = file.as_ref().and_then(|file| {
            let action = if preview_button.is_some() {
                FileButton::ProjectIcon
            } else if compact_file {
                FileButton::ProjectFilename
            } else {
                FileButton::ProjectLocation
            };
            self.tool_file_button("tool-file-link", file, action, cx)
        });
        let has_preview_button = preview_button.is_some();
        let has_file_button = has_preview_button || project_file_button.is_some();
        let read_excerpt = file.as_ref().filter(|_| captured_text.is_some());
        let open = self.reading.is_open(
            self.session,
            key,
            tool_result::show_read_preview(block) || group.is_none() || result.prefers_open(),
        );
        let timing = context
            .is_none()
            .then(|| self.tool_timings.get(&block.id))
            .flatten();
        let running = *status == "running";
        let animate = matches!(timing, Some(tool_timing::ToolTiming::Running(_)));
        let has_output =
            !result.text.trim().is_empty() || has_attachments || read_excerpt.is_some();
        let elapsed = timing
            .and_then(|timing| timing.duration(Instant::now()))
            .map(tool_timing::format_elapsed);
        let empty_result = !running && matches!(*status, "completed" | "failed") && !has_output;
        let has_raw_arguments = !matches!(arguments.trim(), "" | "{}");
        let tool_key = name.strip_prefix("functions.").unwrap_or(name);
        let progress = self.delegate_progress(block);
        let progress_input = PluginInput {
            instance: Some(key),
            tool: Some(tool_key),
            message: None,
        };
        let expandable = has_output
            || empty_result
            || result.diff.is_some()
            || result.shell.is_some()
            || has_raw_arguments
            || progress.is_some();
        let live_images = std::mem::take(&mut result.live_images);
        let label = self.navigation_tooltip(
            self.text(tool_key.to_owned(), size, palette.text)
                .id("tool-name")
                .font_family(rich_text::CODE_FONT)
                .line_clamp(1)
                .truncate(),
            name.clone(),
        );
        let mut detail_has_progress = false;
        let detail = (open && expandable).then(|| {
            use tool_result::Tab;

            let raw = result.raw_text(block);
            let has_raw_output = !raw.trim().is_empty();
            let available = Tab::ALL.into_iter().filter(|tab| match tab {
                Tab::Result => true,
                Tab::Arguments => has_raw_arguments,
                Tab::Raw => has_raw_output,
            });
            let active = available
                .clone()
                .rev()
                .find(|tab| self.reading.is_open(self.session, &tab.key(key), false))
                .unwrap_or(Tab::Result);
            let (copy, copy_label) = match active {
                Tab::Arguments => (arguments, self.tr("复制参数", "Copy arguments")),
                _ => (raw, self.tr("复制输出", "Copy output")),
            };
            let toolbar = self.tool_detail_tabs(
                key,
                active,
                available,
                (!copy.trim().is_empty()).then_some((copy, copy_label)),
                cx,
            );
            let code_panel = || {
                div()
                    .min_w_0()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(palette.line)
                    .bg(palette.subtle)
                    .px_2()
                    .py_1()
            };
            let content = match active {
                Tab::Raw => code_panel().child(self.tool_output(
                    "tool-raw-result",
                    raw,
                    rich_text::ToolSyntax::Output,
                    true,
                )),
                Tab::Arguments => {
                    let (primary, other) = tool_detail_arguments(arguments, shell_tool, read_tool);
                    let syntax = if shell_tool {
                        rich_text::ToolSyntax::Shell
                    } else {
                        rich_text::ToolSyntax::Output
                    };
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(primary.as_deref().map(|value| {
                            code_panel().child(self.tool_output(
                                "tool-primary",
                                value,
                                syntax,
                                true,
                            ))
                        }))
                        .children(other.as_deref().map(|value| {
                            code_panel().child(self.tool_output(
                                "tool-arguments",
                                value,
                                rich_text::ToolSyntax::Output,
                                true,
                            ))
                        }))
                }
                Tab::Result => {
                    let structured = result.render_structured(self, block, history, arguments, cx);
                    let progress_items = self.plugin_tool_message_slot(
                        work_plugin_api::slots::TOOL_MESSAGE_PROGRESS,
                        progress_input,
                        progress,
                        progress
                            .into_iter()
                            .map(|progress| {
                                progress.render(self, Default::default()).into_any_element()
                            })
                            .collect(),
                        cx,
                    );
                    detail_has_progress = progress.is_some() && !progress_items.is_empty();
                    let show_empty = !has_output
                        && result.diff.is_none()
                        && progress_items.is_empty()
                        && structured.is_none();
                    let command = shell_tool
                        .then(|| tool_detail_arguments(arguments, true, false).0)
                        .flatten();
                    let output_syntax = if read_tool {
                        rich_text::ToolSyntax::File(
                            file.as_ref().map_or(target.as_str(), |file| &file.path),
                        )
                    } else {
                        rich_text::ToolSyntax::Output
                    };
                    let write_content = file
                        .as_ref()
                        .and_then(|_| tool_result::write_content(block, history, arguments));
                    let output = result.text.as_ref();
                    let shell_output = result.shell.as_ref();
                    let stderr = shell_output
                        .and_then(|output| output.stderr)
                        .filter(|text| !text.trim().is_empty());
                    let stdout = shell_output.and_then(|output| output.stdout);
                    let shell_empty =
                        shell_tool && *status == "completed" && output.trim() == "(no output)";
                    let text = stdout.unwrap_or(output);
                    let show_text = structured.is_none()
                        && read_excerpt.is_none()
                        && !(shell_empty && stdout.is_none())
                        && !text.trim().is_empty()
                        && !(stdout.is_none() && stderr == Some(text))
                        && write_content.as_deref() != Some(text);
                    let section_label = |label, color| {
                        self.text(label, size - 1.0, color)
                            .font_weight(FontWeight::MEDIUM)
                    };
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(progress_items)
                        .when(command.is_some(), |panel| {
                            panel.child(section_label(self.tr("命令", "Command"), palette.muted))
                        })
                        .children(command.as_deref().map(|value| {
                            code_panel()
                                .id("tool-command-panel")
                                .flex()
                                .items_start()
                                .gap_1()
                                .child(div().flex_1().min_w_0().child(self.tool_output(
                                    "tool-command",
                                    value,
                                    rich_text::ToolSyntax::Shell,
                                    true,
                                )))
                                .child(rich_text::CopyCode {
                                    code: SharedString::from(value.to_owned()),
                                    label: self.tr("复制命令", "Copy command"),
                                    icon_only: true,
                                    keyboard: self.navigation_keyboard_enabled()
                                        && self.overlay.is_none(),
                                    palette: *palette,
                                })
                        }))
                        .children(
                            result
                                .diff
                                .as_ref()
                                .map(|diff| self.tool_diff_preview(diff)),
                        )
                        .when(*status == "completed" && structured.is_none(), |panel| {
                            panel.children(self.grep_file_links(name, arguments, output, cx))
                        })
                        .when(has_attachments, |panel| {
                            panel.child(
                                self.tool_attachment_cards(
                                    history,
                                    attachments,
                                    live_images,
                                    read_tool.then(|| {
                                        file.as_ref().map_or(target.as_str(), |file| &file.path)
                                    }),
                                    (read_tool && project_file_button.is_some())
                                        .then(|| self.tr("读取快照", "Read Snapshot")),
                                    READING_WIDTH,
                                ),
                            )
                        })
                        .when_some(read_excerpt, |panel, file| {
                            let first_line = file.line.unwrap_or(1);
                            let (excerpt, note) =
                                result.read_excerpt(block, history, arguments, first_line);
                            panel
                                .when(excerpt.is_empty(), |panel| {
                                    panel.child(code_panel().child(self.text(
                                        self.tr("空文件", "Empty file"),
                                        size,
                                        palette.muted,
                                    )))
                                })
                                .when(!excerpt.is_empty(), |panel| {
                                    panel.child(code_panel().child(self.tool_file_excerpt(
                                        "tool-read-excerpt",
                                        excerpt,
                                        &file.path,
                                        first_line,
                                    )))
                                })
                                .when(!note.is_empty(), |panel| {
                                    panel.child(self.text(
                                        note.to_owned(),
                                        size - 1.0,
                                        palette.muted,
                                    ))
                                })
                        })
                        .when(show_text, |panel| {
                            panel
                                .when(shell_tool, |panel| {
                                    let label = if stdout.is_some() {
                                        self.tr("标准输出", "Standard output")
                                    } else {
                                        self.tr("输出", "Output")
                                    };
                                    panel.child(section_label(label, palette.muted))
                                })
                                .child(code_panel().child(self.tool_output(
                                    "tool-result",
                                    text,
                                    output_syntax,
                                    result.image_result || !read_tool && !shell_tool,
                                )))
                        })
                        .when_some(stderr, |panel, text| {
                            panel
                                .child(section_label(
                                    self.tr("错误输出", "Standard error"),
                                    palette.danger,
                                ))
                                .child(code_panel().child(self.tool_output(
                                    "tool-stderr",
                                    text,
                                    rich_text::ToolSyntax::Output,
                                    false,
                                )))
                        })
                        .when_some(
                            shell_output.and_then(|output| output.exit_code),
                            |panel, code| {
                                let label = self.tr("退出码", "Exit code");
                                panel.child(self.text(
                                    format!("{label} {code}"),
                                    size - 1.0,
                                    if code == 0 {
                                        palette.muted
                                    } else {
                                        palette.danger
                                    },
                                ))
                            },
                        )
                        .when_some(
                            file.as_ref().zip(write_content.as_deref()),
                            |panel, (file, content)| {
                                panel
                                    .child(section_label(
                                        self.tr(
                                            "写入内容（调用参数）",
                                            "Written content (arguments)",
                                        ),
                                        palette.muted,
                                    ))
                                    .child(if content.is_empty() {
                                        code_panel().child(self.text(
                                            self.tr("空文件", "Empty file"),
                                            size,
                                            palette.muted,
                                        ))
                                    } else {
                                        code_panel().child(self.tool_file_excerpt(
                                            "tool-write-content",
                                            content,
                                            &file.path,
                                            1,
                                        ))
                                    })
                            },
                        )
                        .children(structured)
                        .when(
                            !running
                                && (show_empty || shell_empty)
                                && !show_text
                                && stderr.is_none()
                                && write_content.is_none(),
                            |panel| {
                                panel.child(self.text(
                                    self.tr("无输出", "No output"),
                                    size - 2.0,
                                    palette.muted,
                                ))
                            },
                        )
                }
            };
            div()
                .flex()
                .min_w_0()
                .flex_col()
                .gap_2()
                .px_2()
                .pb_2()
                .child(div().id("tool-detail-toolbar").child(toolbar))
                .child(content)
        });
        // Only the Result tab renders a meter. Keep progress visible on the other tabs.
        let status_progress =
            progress
                .filter(|_| running && !detail_has_progress)
                .map(|progress| tool_progress::Progress {
                    compact: true,
                    ..progress
                });
        let status_content = match status_progress {
            Some(meter) => vec![meter.render(self, Default::default()).into_any_element()],
            None if running && detail_has_progress => Vec::new(),
            None => vec![self.tool_state_icon(status, animate).into_any_element()],
        };
        let status_items = self.plugin_tool_message_slot(
            work_plugin_api::slots::TOOL_MESSAGE_STATUS,
            progress_input,
            status_progress,
            status_content,
            cx,
        );
        div()
            .id(SharedString::from(key.to_owned()))
            .w_full()
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.bg)
            .child(
                self.button("tool-summary", "")
                    .w_full()
                    .min_w_0()
                    .justify_start()
                    .h(px((size + 8.0).max(28.0)))
                    .px_2()
                    .gap(px(7.0))
                    .tab_index(0)
                    .tab_stop(
                        expandable && self.navigation_keyboard_enabled() && self.overlay.is_none(),
                    )
                    .when(!expandable, |button| button.cursor_default())
                    .when(open && expandable, |button| {
                        button
                            .rounded_b(px(0.0))
                            .bg(palette.subtle)
                            .border_b_1()
                            .border_color(palette.line)
                    })
                    .focus({
                        let hover = palette.hover;
                        move |button| button.bg(hover)
                    })
                    .child(icon(tool_glyph(name), 14.0, palette.muted).flex_none())
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(if target.is_empty() {
                                        relative(1.0)
                                    } else {
                                        relative(0.6)
                                    })
                                    .child(label),
                            )
                            .children(preview_button.map(|link| link.flex_1()))
                            .children(project_file_button.map(|link| {
                                if has_preview_button {
                                    link.flex_none()
                                } else {
                                    link.flex_1()
                                }
                            }))
                            .when(!has_file_button && !target.is_empty(), |row| {
                                let (label, tooltip) = match file.as_ref().filter(|_| compact_file)
                                {
                                    Some(file) => (file.filename().to_owned(), file.label()),
                                    None => (target.clone(), target),
                                };
                                row.child(
                                    self.navigation_tooltip(
                                        self.text(label, 12.0, palette.muted)
                                            .id("tool-target")
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(rich_text::CODE_FONT)
                                            .line_clamp(1)
                                            .truncate(),
                                        tooltip,
                                    ),
                                )
                            }),
                    )
                    .when_some(
                        result.diff.as_ref().filter(|diff| diff.is_observed()),
                        |row, diff| row.child(self.tool_diff_counts(diff)),
                    )
                    .when(!status_items.is_empty(), |row| {
                        row.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_1()
                                .children(status_items),
                        )
                    })
                    .when_some(elapsed, |row, elapsed| {
                        row.child(
                            self.text(elapsed, size - 2.0, palette.muted)
                                .font_family(rich_text::CODE_FONT)
                                .flex_none(),
                        )
                    })
                    .when(expandable, |row| {
                        row.child(
                            icon(
                                if open {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                11.0,
                                palette.muted,
                            )
                            .flex_none(),
                        )
                    })
                    .when(expandable, |row| {
                        row.on_click(cx.listener({
                            let group = group.map(str::to_owned);
                            let key = key.to_owned();
                            move |shell, _, _, cx| {
                                shell.reading.set_open(shell.session, key.clone(), !open);
                                if !open && let Some(group) = &group {
                                    shell.reading.set_open(shell.session, group.clone(), true);
                                }
                                shell.schedule_reading_save(cx);
                                cx.notify();
                            }
                        }))
                    }),
            )
            .children(detail)
            .when(
                !running && matches!(*status, "completed" | "failed"),
                |card| {
                    card.children(self.plugin_items(
                        UiSlot::ConversationToolResult,
                        PluginInput {
                            instance: Some(key),
                            tool: Some(name),
                            message: None,
                        },
                        cx,
                    ))
                },
            )
            .into_any_element()
    }

    fn tool_detail_tabs(
        &self,
        key: &str,
        active: tool_result::Tab,
        tabs: impl IntoIterator<Item = tool_result::Tab>,
        copy: Option<(&str, &'static str)>,
        cx: &Context<Self>,
    ) -> Div {
        use tool_result::Tab;

        let palette = self.palette;
        let keyboard = self.navigation_keyboard_enabled() && self.overlay.is_none();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .gap_1()
            .border_b_1()
            .border_color(palette.line)
            .children(tabs.into_iter().map(|tab| {
                let label = match tab {
                    Tab::Result => self.tr("结果", "Result"),
                    Tab::Arguments => self.tr("调用参数", "Arguments"),
                    Tab::Raw => self.tr("原始输出", "Raw output"),
                };
                let selected = tab == active;
                let button = self
                    .navigation_control(
                        self.button_frame(SharedString::from(tab.key("tab"))),
                        keyboard,
                    )
                    .rounded_b(px(0.0))
                    .border_0()
                    .border_b_2()
                    .when(selected, |button| button.border_color(palette.text))
                    .hover(move |button| button.bg(palette.hover))
                    .child(self.text(
                        label,
                        12.0,
                        if selected {
                            palette.text
                        } else {
                            palette.muted
                        },
                    ));
                button.on_click(cx.listener({
                    let arguments = Tab::Arguments.key(key);
                    let raw = Tab::Raw.key(key);
                    move |shell, _, _, cx| {
                        if !selected {
                            shell.reading.set_open(
                                shell.session,
                                arguments.clone(),
                                tab == Tab::Arguments,
                            );
                            shell
                                .reading
                                .set_open(shell.session, raw.clone(), tab == Tab::Raw);
                            shell.schedule_reading_save(cx);
                            cx.notify();
                        }
                    }
                }))
            }))
            .child(div().flex_1())
            .children(copy.map(|(text, label)| rich_text::CopyCode {
                code: SharedString::from(text.to_owned()),
                label,
                icon_only: true,
                keyboard,
                palette,
            }))
    }

    fn composer_footer(
        &self,
        width: f32,
        status: Option<(&str, &str)>,
        draft_save_failed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let (context, metrics, source) = self.composer_usage();
        let scope = match source {
            session_context::UsageSource::Runtime
            | session_context::UsageSource::SessionMessages => self.tr("会话累计", "Session total"),
            session_context::UsageSource::LoadedMessages => self.tr(
                "已加载消息的部分统计",
                "Partial totals from loaded messages",
            ),
            session_context::UsageSource::LastRequest => {
                self.tr("最近一次有用量的请求", "Last request reporting usage")
            }
        };
        let input = self.tr("输入", "Input");
        let output = self.tr("输出", "Output");
        let hit = self.tr("缓存命中", "Cache hit");
        let save_error = self.tr("无法保存本机草稿。", "Could not save the local draft.");
        let status = status.or_else(|| draft_save_failed.then_some((save_error, save_error)));
        div()
            .flex()
            .flex_none()
            .w_full()
            .min_h(px(24.0))
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .px(px(4.0))
            .when(self.session.is_some(), |row| {
                row.children(
                    [
                        ("footer-input", "arrow-up", input, metrics.input),
                        ("footer-output", "arrow-down", output, metrics.output),
                    ]
                    .into_iter()
                    .map(|(id, glyph, label, value)| {
                        self.composer_metric(
                            id,
                            glyph,
                            tokens(value),
                            format!("{scope} · {label} {} Token", grouped(value)),
                        )
                    }),
                )
                .child({
                    let value = percent(metrics.cache_percent);
                    let tooltip = format!(
                        "{scope} · {hit} {value}\n{} / {}",
                        self.tr("缓存读取", "Cache reads"),
                        self.tr("含缓存的总输入", "Total input including cache")
                    );
                    self.composer_metric("footer-cache-hit", "cache-read", value, tooltip)
                })
            })
            .when(
                self.session.is_some() && self.preferences.show_context,
                |row| {
                    let usage = context
                        .percent
                        .map_or_else(|| "—".into(), |value| format!("{value:.1}%"));
                    let estimate = if context.estimated && context.tokens.is_some() {
                        "≈"
                    } else {
                        ""
                    };
                    let sizes = format!(
                        "{estimate}{} / {} ({usage})",
                        tokens(context.tokens),
                        tokens(context.window)
                    );
                    let tooltip = format!(
                        "{} {} / {} Token ({usage})",
                        self.current_context_label(&context),
                        grouped(context.tokens),
                        grouped(context.window)
                    );
                    row.child(
                        self.navigation_tooltip(
                            self.button("open-session-context", "")
                                .h(px(24.0))
                                .flex_none()
                                .px(px(4.0))
                                .tab_index(0)
                                .focus(|button| button.bg(palette.hover))
                                .gap_1()
                                .child(icon("gauge", 13.0, palette.muted))
                                .child(self.text(sizes, 11.0, palette.muted))
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    shell.open_session_context(window, cx)
                                })),
                            tooltip,
                        ),
                    )
                },
            )
            .when(
                !self.preferences.show_context
                    && self.session.is_some()
                    && self.has_compaction_details(),
                |row| {
                    row.child(
                        self.navigation_tooltip(
                            self.button("open-compact-session-context", "")
                                .h(px(24.0))
                                .flex_none()
                                .px(px(4.0))
                                .tab_index(0)
                                .tab_stop(
                                    self.navigation_keyboard_enabled() && self.overlay.is_none(),
                                )
                                .focus(|button| button.bg(palette.hover))
                                .child(icon("gauge", 13.0, palette.muted))
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    shell.open_session_context(window, cx)
                                })),
                            self.tr("查看会话上下文", "View Session Context"),
                        ),
                    )
                },
            )
            .when(self.session.is_some(), |row| {
                let (elapsed, detail) = self.turn_duration_metric().unwrap_or_else(|| {
                    (
                        "—".into(),
                        self.tr("暂无本轮计时记录", "No timing for this turn"),
                    )
                });
                let tooltip = format!("{detail} · {elapsed}");
                row.child(self.composer_metric("footer-turn-time", "timer", elapsed, tooltip))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .children(self.plugin_group(
                        "plugin-composer-footer",
                        UiSlot::ComposerFooterItems,
                        cx,
                    )),
            )
            .when_some(status, |row, (label, detail)| {
                let tooltip = if draft_save_failed && detail != save_error {
                    format!("{detail}\n{save_error}")
                } else {
                    detail.to_owned()
                };
                row.child(
                    self.navigation_tooltip(
                        div()
                            .id("composer-operation-status")
                            .max_w(px((width * 0.50).max(0.0)))
                            .min_w_0()
                            .child(
                                self.text(label.to_owned(), 11.0, palette.muted)
                                    .line_clamp(1)
                                    .truncate(),
                            ),
                        tooltip,
                    ),
                )
            })
    }

    fn composer_metric(
        &self,
        id: &'static str,
        glyph: &'static str,
        value: String,
        tooltip: String,
    ) -> gpui::Stateful<Div> {
        self.navigation_tooltip(
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .h(px(24.0))
                .gap_1()
                .child(icon(glyph, 13.0, self.palette.muted))
                .child(self.text(value, 11.0, self.palette.muted)),
            tooltip,
        )
    }

    fn restored_draft_notice(&self, missing: bool, cx: &mut Context<Self>) -> Div {
        let (message, action) = if missing {
            (
                self.tr("草稿附件缓存缺失或损坏。请先移除失效记录，再按需重新添加附件。", "Draft attachments are unavailable. Remove their records, then reattach the files if needed."),
                self.tr("移除失效附件", "Remove unavailable attachments"),
            )
        } else {
            (
                self.tr("上次发送结果未确认。请先检查会话和后续消息。", "The previous send is unconfirmed. Check the conversation for new messages first."),
                self.tr("允许再次发送", "Allow Resending"),
            )
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px(px(4.0))
            .child(self.text(message, 12.0, self.palette.muted))
            .child(
                self.navigation_control(
                    self.button("confirm-restored-draft", action),
                    self.navigation_keyboard_enabled() && self.overlay.is_none(),
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    let key = shell.draft_key();
                    if let Some(draft) = shell.drafts.get_mut(&key) {
                        if missing {
                            draft.missing_attachments = false;
                        } else {
                            draft.confirm_restored_delivery = false;
                        }
                        shell.focus_composer(window);
                        cx.notify();
                    }
                })),
            )
    }

    fn localize_session_reason<'a>(&self, reason: &'a str) -> &'a str {
        let (chinese, english) = match reason {
            "会话尚未同步，请重新核对" => (
                "会话尚未同步，请重新核对",
                "The conversation has not synced yet. Check again.",
            ),
            "会话连接恢复中，当前操作已锁定" => (
                "会话连接恢复中，当前操作已锁定",
                "Reconnecting to the conversation…",
            ),
            "未取得当前会话能力，请重新核对" => (
                "未取得当前会话能力，请重新核对",
                "Could not read the conversation’s capabilities. Check again.",
            ),
            "上次请求结果未知，不能自动重试" => (
                "上次请求结果未知，不能自动重试",
                "The previous request could not be confirmed. Automatic retry is unavailable.",
            ),
            "正在提交并核对会话配置" => (
                "正在提交并核对会话配置",
                "Submitting and verifying conversation settings…",
            ),
            "正在等待节点受理" => (
                "正在等待节点受理",
                "Waiting for the node to accept the request…",
            ),
            "请先回答当前会话的待处理请求" => (
                "请先回答当前会话的待处理请求",
                "Answer the pending requests in this conversation first.",
            ),
            "当前会话未声明发送能力" => (
                "当前会话未声明发送能力",
                "Sending messages is unavailable for this conversation.",
            ),
            _ => return reason,
        };
        self.tr(chinese, english)
    }

    fn composer(&self, inset: f32, reading_width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let key = self.draft_key();
        let draft = self.drafts.get(&key);
        let controls = self.session_controls();
        let welcome = self.node.is_some() && self.project.is_some() && self.session.is_none();
        let loading_attachments = self.selecting_attachments.contains(&key);
        let draft_save_failed = self
            .draft_storage
            .as_ref()
            .is_some_and(|storage| storage.save_failed(key));
        let has_content = draft.is_some_and(Draft::has_content);
        let btw_draft =
            draft.is_some_and(|draft| composer_commands::btw_args(&draft.input.text).is_some());
        let skills_list = draft.is_some_and(|draft| {
            draft.input.is_committed() && composer_commands::is_skills_list(&draft.input.text)
        });
        let pending_text_question = self.pending_text_question().is_some();
        let can_send = if pending_text_question {
            controls.reply && self.action_available()
        } else if skills_list {
            self.session.is_some() || self.can_create_session()
        } else if btw_draft {
            !self.btw_command_pending() && draft.is_some_and(|draft| draft.input.is_committed())
        } else {
            self.welcome_can_send()
                || self.can_enqueue(&controls)
                || controls.send
                    && self
                        .session
                        .is_none_or(|index| !self.queue.blocks_composer_send(index))
                    && !loading_attachments
                    && draft.is_some_and(|draft| {
                        draft.can_send()
                            && (draft.attachments.is_empty() || self.supports_attachments())
                    })
        };
        let checking = self
            .session
            .is_some_and(|index| self.checking_receipts.contains(&index));
        let delivery_banner = self.delivery_banner_visible();
        let can_check = !delivery_banner
            && controls.online
            && !checking
            && draft.and_then(Draft::receipt).is_some();
        let action = self.session.and_then(|index| self.actions.get(&index));
        let notice = action
            .map(session_action::Request::status)
            .or_else(|| {
                draft
                    .filter(|_| !delivery_banner)
                    .and_then(|draft| draft.notice.as_deref())
            })
            .or_else(|| {
                draft.filter(|draft| draft.message_over_limit()).map(|_| {
                    self.tr(
                        "消息、项目文件引用和反馈合计超过长度上限",
                        "The message, file references, and feedback exceed the length limit",
                    )
                })
            })
            .or_else(|| {
                loading_attachments.then_some(self.tr("正在读取附件…", "Loading attachments…"))
            })
            .or_else(|| draft.and_then(|draft| draft.attachment_notice.as_deref()))
            .or_else(|| match welcome {
                true if self.creating_session.is_some() => Some(self.tr(
                    "正在创建并核对新会话…",
                    "Creating and verifying the new conversation…",
                )),
                true => self.creation_error.as_ref().map(CreationError::message),
                false => self.config_notice(),
            });
        let status = if checking {
            Some(self.tr("正在核对发送回执…", "Verifying delivery…"))
        } else {
            notice.or_else(|| {
                if self.startup.is_some() {
                    None
                } else if self.node.is_none() {
                    Some(self.tr(
                        "示例 · 草稿保存在当前窗口",
                        "Demo · Drafts stay in this window",
                    ))
                } else if self.session.is_none()
                    || self.local_node_unavailable()
                    || controls.online
                        && self
                            .frame
                            .as_ref()
                            .is_some_and(|frame| !frame.dialogs.is_empty())
                {
                    None
                } else {
                    let queue_status_visible = controls.online
                        && self
                            .session
                            .is_some_and(|index| self.queue.operation_pending(index));
                    (!queue_status_visible
                        && !controls.reason.is_empty()
                        && controls.reason != UNSETTLED_REASON)
                        .then(|| self.localize_session_reason(&controls.reason))
                }
            })
        };
        let stopping = action.is_some_and(session_action::Request::stopping)
            || (status.is_none()
                && self
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.projection.phase == RunPhase::Cancelling));
        let status = if stopping {
            let label = self.tr("正在停止…", "Stopping…");
            Some((label, status.unwrap_or(label)))
        } else {
            status.map(|detail| (detail.lines().next().unwrap_or(detail), detail))
        };
        div()
            .flex_none()
            .bg(palette.bg)
            .px(px(inset))
            .pt(px(4.0))
            .pb(px(14.0))
            .child(
                div()
                    .id(key.composer_id())
                    .flex()
                    .flex_col()
                    // Give percentage-width children the final width during layout.
                    .w(px(reading_width))
                    .mx_auto()
                    .children(self.fork_status(cx))
                    .children(self.btw_panel(cx))
                    .child(self.approvals(&controls, cx))
                    .children(self.composer_wait_indicator(cx))
                    .child(self.queue_panel(&controls, cx))
                    .children(self.file_reference_menu(cx))
                    .children(self.composer_command_menu(cx))
                    .children(self.composer_error_banner(cx))
                    .child(
                        div()
                            .id("composer")
                            .flex()
                            .flex_col()
                            .w_full()
                            .min_w_0()
                            .bg(palette.bg)
                            .rounded(px(22.0))
                            .border_1()
                            .border_color(palette.strong_line)
                            .when(self.supports_attachments(), |composer| {
                                composer.drag_over::<gpui::ExternalPaths>(move |style, _, _, _| {
                                    style.border_color(palette.info)
                                })
                            })
                            .on_drop(cx.listener(Self::drop_attachments))
                            .px(px(10.0))
                            .pt(px(12.0))
                            .pb(px(9.0))
                            .when_some(draft, |composer, draft| {
                                composer
                                    .child(self.attachment_chips(&draft.attachments, cx))
                                    .children(self.file_reference_chips(&draft.references, cx))
                                    .child(self.feedback_chips(&draft.feedback, cx))
                            })
                            .when(
                                self.comment.is_none()
                                    && !self.project_form.open
                                    && self.project_form.removal.is_none()
                                    && self.question.is_none()
                                    && !self.session_management.open()
                                    && self.startup.is_none(),
                                |composer| composer.child(self.input_element(cx)),
                            )
                            .when(
                                self.comment.is_some()
                                    || self.project_form.open
                                    || self.project_form.removal.is_some()
                                    || self.question.is_some()
                                    || self.session_management.open()
                                    || self.startup.is_some(),
                                |composer| composer.child(div().h(px(47.0))),
                            )
                            .when(
                                draft.is_some_and(|draft| {
                                    draft.confirm_restored_delivery || draft.missing_attachments
                                }),
                                |composer| {
                                    composer.child(self.restored_draft_notice(
                                        draft.is_some_and(|draft| draft.missing_attachments),
                                        cx,
                                    ))
                                },
                            )
                            .when(
                                welcome
                                    && matches!(
                                        self.creation_error,
                                        Some(CreationError::HostUnavailable)
                                    ),
                                |composer| {
                                    composer.child(
                                        div().flex().child(
                                            self.button(
                                                "open-provider-after-create-failure",
                                                self.tr(
                                                    "打开供应商配置",
                                                    "Open Provider Configuration",
                                                ),
                                            )
                                            .on_click(
                                                cx.listener(|shell, _, window, cx| {
                                                    shell.open_provider_settings(window, cx);
                                                }),
                                            ),
                                        ),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .flex_wrap()
                                    .min_h(px(28.0))
                                    .pl(px(4.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(2.0))
                                            .child(self.composer_add_button(cx))
                                            .child(self.config_toolbar(&controls, cx))
                                            .children(self.plugin_group(
                                                "plugin-composer-controls",
                                                UiSlot::ComposerControls,
                                                cx,
                                            ))
                                            .children(self.plugin_group(
                                                "plugin-composer-actions",
                                                UiSlot::ComposerActions,
                                                cx,
                                            )),
                                    )
                                    .when(
                                        welcome
                                            && self.creation_readback.is_some()
                                            && self.can_create_session(),
                                        |toolbar| {
                                            toolbar.child(
                                                self.button(
                                                    "welcome-check-session",
                                                    self.tr(
                                                        "核对新会话",
                                                        "Verify New Conversation",
                                                    ),
                                                )
                                                .on_click(cx.listener(|shell, _, _, cx| {
                                                    shell.create_session(SessionCreation::New, cx)
                                                })),
                                            )
                                        },
                                    )
                                    .when(can_check, |toolbar| {
                                        toolbar.child(
                                            self.button(
                                                "check-receipt",
                                                self.tr("核对回执", "Verify Delivery"),
                                            )
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.check_receipt(cx)
                                                }),
                                            ),
                                        )
                                    })
                                    .when(
                                        action.is_some_and(session_action::Request::can_check)
                                            && controls.online,
                                        |bar| {
                                            bar.child(
                                                self.button(
                                                    "check-control",
                                                    self.tr("核对操作回执", "Verify Action"),
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.check_control(cx)
                                                })),
                                            )
                                        },
                                    )
                                    .child(div().ml_auto().child(self.run_button(
                                        has_content,
                                        can_send,
                                        &controls,
                                        cx,
                                    ))),
                            )
                            .children(
                                self.local_node_recovery_status(
                                    self.navigation_keyboard_enabled() && self.overlay.is_none(),
                                    cx,
                                )
                                .map(|row| row.px(px(4.0))),
                            ),
                    )
                    .child(self.composer_footer(reading_width, status, draft_save_failed, cx)),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.traced {
            self.traced = true;
            if std::env::var_os("RPI_GPUI_TRACE").is_some() {
                let groups = self
                    .rows
                    .iter()
                    .filter(|row| matches!(row, Row::Activity { .. }))
                    .count();
                eprintln!(
                    "first frame: {} rows ({} transcript + {} activity groups), {} projects, {} sessions, metrics input={:?} context={:?}",
                    self.rows.len(),
                    self.rows.len() - groups,
                    groups,
                    self.snapshot.projects.len(),
                    self.snapshot.sessions.len(),
                    self.snapshot.metrics.input,
                    self.snapshot.context.percent,
                );
                for row in self.rows.iter().filter(|_| self.node.is_none()) {
                    eprintln!(
                        "  row {}",
                        match row {
                            Row::User { text, .. } => format!("user {:?}", short(text)),
                            Row::Notice { source, .. } => format!("notice {source}"),
                            Row::Assistant { source, .. } =>
                                format!("assistant {:?}", short(source)),
                            Row::Activity { items, .. } =>
                                format!("activity {} items", items.len()),
                            Row::Failure { .. } => "reply failed".to_owned(),
                            Row::Stopped { .. } => "run stopped".to_owned(),
                        }
                    );
                }
            }
        }
        // Register input-only redraws without invalidating the transcript view.
        self.composer_repaint.read(cx);
        self.reconcile_plugin_surfaces();
        self.desktop_plugins.begin_frame();
        self.apply_appearance(window.appearance(), false);
        use gpui_component::{Theme, ThemeMode};
        if Theme::global(cx).is_dark() != self.dark {
            let mode = if self.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
            Theme::change(mode, None, cx);
        }
        self.sync_source_editor(window, cx);
        self.reveal_source_line(window, cx);
        self.sync_file_preview(cx);
        let width = f32::from(window.viewport_size().width);
        let height = f32::from(window.viewport_size().height);
        let navigation_layout = NavigationLayout::for_width(width);
        if self.navigation_layout != navigation_layout {
            self.navigation_layout = navigation_layout;
            let sidebar_display = self.dismiss_sidebar_display(window);
            self.dismiss_session_menu(window);
            self.dismiss_project_menu(window);
            self.dismiss_session_filter_menu(window);
            self.navigation.reopen();
            if (sidebar_display || self.navigation.scope.contains_focused(window, cx))
                && (navigation_layout == NavigationLayout::Drawer
                    || !self.desktop_navigation_open())
            {
                self.navigation.toggle.focus(window);
            }
            if self.overlay == Some(Overlay::Navigation) {
                self.overlay = None;
            }
        }
        let compact = navigation_layout == NavigationLayout::Drawer;
        let drawer = self.inspector_uses_drawer(width);
        self.sync_inspector_layout(drawer);
        let inspector_open = self.desktop_inspector_open();
        self.inspector_fullscreen &= inspector_open || self.overlay == Some(Overlay::Inspector);
        let inspector_fullscreen = self.inspector_fullscreen;
        let rail = if compact || self.immersive || inspector_fullscreen {
            0.0
        } else {
            WORKBENCH_RAIL_WIDTH
        };
        let docked = inspector_open && !drawer && !self.immersive && !inspector_fullscreen;
        let navigation_limit = navigation_width_limit(width, docked);
        let navigation = if inspector_fullscreen {
            0.0
        } else {
            self.docked_navigation_width(width)
        };
        let remaining = width - rail - navigation;
        self.restore_session_management_focus(window, cx);
        self.sync_question_dialog(window, cx);
        self.sync_composer_commands(window);
        self.sync_file_references(window, cx);
        let default_inspector_width = (width * 0.38)
            .round()
            .max(project_files::SPLIT_VIEW_WIDTH + 30.0);
        let inspector_limit = (remaining - MIN_DOCKED_CHAT_WIDTH).max(MIN_INSPECTOR_WIDTH);
        let dock_width = self
            .inspector_width
            .unwrap_or(default_inspector_width)
            .clamp(MIN_INSPECTOR_WIDTH, inspector_limit);
        let transcript_visible = self.transcript_search_visible();
        self.sync_transcript_search(
            transcript_visible && !self.user_history.browsing(),
            window,
            cx,
        );
        if self.changelog.is_some()
            || self.search_input_open()
            || self.session_context.open
            || self.comment.is_some()
            || self.project_form.open
            || self.project_form.removal.is_some()
            || self.question.is_some()
            || self.session_management.open()
            || self.overlay.is_some()
            || inspector_fullscreen
        {
            self.composer_config.close_menu();
        }
        let inspector_drawer =
            drawer && self.overlay == Some(Overlay::Inspector) && !inspector_fullscreen;
        let inspector_visible = docked || inspector_drawer || inspector_fullscreen;
        let drawer_width = (width - 20.0).min(default_inspector_width);
        let inspector_width = if inspector_fullscreen {
            width
        } else if docked {
            dock_width
        } else {
            drawer_width
        };
        self.sync_plugin_inspector(inspector_visible, self.plugin_panel_visible(window), cx);
        if self.sidebar_resize.is_some_and(|drag| match drag.side {
            Sidebar::Navigation => navigation == 0.0,
            Sidebar::Inspector => !docked,
            Sidebar::FileTree => {
                !inspector_visible
                    || inspector_width < project_files::SPLIT_VIEW_WIDTH
                    || self.files.tab != project_files::Tab::Files
                    || self.plugin_ui.inspector.is_some()
            }
        }) {
            self.sidebar_resize = None;
        }
        #[cfg(target_os = "macos")]
        if !inspector_visible
            || self.files.tab != project_files::Tab::Attachment
            || self.plugin_ui.inspector.is_some()
            || !self.browser_surface_available()
        {
            self.attachment_panel.hide_native();
        }
        self.browser.hide_inactive(
            self.selected_browser_tab()
                .filter(|_| inspector_visible && self.browser_surface_available()),
            window,
            cx,
        );
        let inset = if compact { 14.0 } else { READING_INSET };
        let available = remaining - if docked { dock_width } else { 0.0 } - inset * 2.0;
        let composer_width = self.preferences.message_width(available);
        let reading_width = if self.immersive {
            available.max(0.0)
        } else {
            composer_width
        };
        let palette = self.palette;
        let welcome = self.conversation_is_empty();
        let workbench = div()
            .id("workbench")
            .when(self.transcript_search.open, |body| {
                body.track_focus(&self.transcript_search.workbench_scope)
            })
            .when(
                self.empty_workbench() && self.navigation_keyboard_enabled(),
                |body| body.track_focus(&self.focus),
            )
            .relative()
            .capture_any_mouse_down(cx.listener(|shell, _, _, cx| {
                #[cfg(target_os = "linux")]
                shell.focus_workbench_from_plugin_panel();
                if std::mem::take(&mut shell.reading_keyboard_focus) {
                    cx.notify();
                }
            }))
            .on_key_down(
                cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                    if shell.node_share.is_background() {
                        return;
                    }
                    let key = &event.keystroke.key;
                    let modifiers = event.keystroke.modifiers;
                    if shell.handle_workbench_shortcut(event, window, cx) {
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    if key == "tab"
                        && shell.navigation_keyboard_enabled()
                        && !modifiers.platform
                        && !modifiers.alt
                        && !modifiers.control
                    {
                        if shell.overlay == Some(Overlay::Navigation) {
                            shell.navigation.tab(modifiers.shift, window, cx);
                        } else if modifiers.shift {
                            window.focus_prev();
                        } else {
                            window.focus_next();
                        }
                        shell.reveal_resource_focus(window);
                        if !shell.reading_keyboard_focus {
                            shell.reading_keyboard_focus = true;
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                    if key == "escape"
                        && !event.is_held
                        && !modifiers.modified()
                        && !shell.focused_input_is_marked(window)
                        && (shell.close_node_name(window, cx)
                            || shell.dismiss_node_connection_dialog(window, cx)
                            || shell.dismiss_project_removal(window)
                            || shell.close_project_node_list(window)
                            || shell.plugin_ui.dismiss_header_menu(window)
                            || shell.close_transcript_search(window, cx)
                            || (shell.plugin_ui.close_message_menu() && {
                                shell.transcript_focus.focus(window);
                                true
                            })
                            || (shell.inspector_focus.contains_focused(window, cx)
                                && shell.cancel_git_form(window, cx))
                            || shell.dismiss_project_form()
                            || shell.dismiss_session_management(window, cx)
                            || shell.dismiss_question(window, cx)
                            || shell.cancel_comment()
                            || shell.composer_config.close_menu()
                            || shell.dismiss_session_filter_menu(window)
                            || shell.dismiss_sidebar_display(window)
                            || shell.dismiss_navigation_icon_menu(window)
                            || shell.dismiss_project_menu(window)
                            || shell.dismiss_session_menu(window)
                            || shell.dismiss_focused_history(window, cx)
                            || shell.navigation.clear_project_preview()
                            || std::mem::take(&mut shell.welcome_project_picker)
                            || shell.exit_inspector_fullscreen(window)
                            || shell.dismiss_focused_attachment_preview(window, cx)
                            || shell.dismiss_drawer(window)
                            || shell.exit_immersive(window)
                            || shell.stop_from_escape(window, cx))
                    {
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .flex()
            .flex_col()
            .size(relative(1.0))
            .bg(palette.bg)
            .child(self.header(window, width, inspector_visible, cx))
            .child(
                div()
                    .id("workbench-body")
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .when(rail > 0.0, |body| body.child(self.rail(cx)))
                    .when(navigation > 0.0, |body| {
                        body.child(self.sidebar(navigation, window, cx))
                    })
                    .children((!inspector_fullscreen).then(|| {
                        div()
                            .id("conversation-body")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when(welcome, |area| {
                                area.overflow_y_scroll()
                                    .py_4()
                                    .child(div().flex_1().min_h_0())
                                    .child(self.conversation_welcome(cx))
                                    .when_some(
                                        self.plugin_group(
                                            "plugin-home-cards",
                                            UiSlot::HomeCards,
                                            cx,
                                        ),
                                        |area, cards| {
                                            area.child(
                                                div()
                                                    .flex()
                                                    .flex_none()
                                                    .justify_center()
                                                    .px_4()
                                                    .child(cards),
                                            )
                                        },
                                    )
                            })
                            .when(!welcome, |area| {
                                area.child(self.transcript_element(
                                    inset,
                                    reading_width,
                                    window,
                                    cx,
                                ))
                            })
                            .when(
                                navigation == 0.0
                                    && self.overlay != Some(Overlay::Navigation)
                                    && self.startup.is_some(),
                                |area| {
                                    area.child(
                                        div()
                                            .w_full()
                                            .max_w(px(READING_WIDTH))
                                            .mx_auto()
                                            .px_3()
                                            .child(self.runtime_card(cx)),
                                    )
                                },
                            )
                            .when(!self.empty_workbench(), |area| {
                                area.child(self.composer(inset, composer_width, cx))
                            })
                            .when(welcome, |area| area.child(div().flex_1().min_h_0()))
                    }))
                    .when(docked || inspector_fullscreen, |body| {
                        body.child(
                            div()
                                .relative()
                                .flex_none()
                                .h_full()
                                .child(self.inspector_panel(inspector_width, height, window, cx)),
                        )
                    })
                    .when(navigation > 0.0, |body| {
                        body.child(self.sidebar_divider(
                            Sidebar::Navigation,
                            rail + navigation,
                            navigation,
                            MIN_NAVIGATION_WIDTH..=navigation_limit,
                            cx,
                        ))
                    })
                    .when(docked, |body| {
                        body.child(self.sidebar_divider(
                            Sidebar::Inspector,
                            width - dock_width,
                            dock_width,
                            MIN_INSPECTOR_WIDTH..=inspector_limit,
                            cx,
                        ))
                    })
                    .when(
                        (compact && self.overlay == Some(Overlay::Navigation)) || inspector_drawer,
                        |body| {
                            body.child(
                                div()
                                    .id("workbench-scrim")
                                    .absolute()
                                    .inset_0()
                                    .bg(gpui::rgba(0x00000028))
                                    .occlude()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_session_filter_menu();
                                        this.dismiss_drawer(window);
                                        cx.notify();
                                    })),
                            )
                            .when(self.overlay == Some(Overlay::Navigation), |body| {
                                body.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .occlude()
                                        .child(self.sidebar(NAVIGATION_WIDTH, window, cx)),
                                )
                            })
                            .when(inspector_drawer, |body| {
                                body.child(
                                    div()
                                        .absolute()
                                        .right_0()
                                        .top_0()
                                        .bottom_0()
                                        .occlude()
                                        .child(self.inspector_panel(
                                            drawer_width,
                                            height,
                                            window,
                                            cx,
                                        )),
                                )
                            })
                        },
                    ),
            )
            .when(
                navigation > 0.0 || self.overlay == Some(Overlay::Navigation),
                |body| {
                    body.when_some(self.project_preview_overlay(window, cx), |body, panel| {
                        body.child(gpui::deferred(panel).with_priority(4))
                    })
                    .when_some(self.sidebar_display_overlay(cx), |body, menu| {
                        body.child(gpui::deferred(menu).with_priority(5))
                    })
                },
            )
            .when_some(self.project_menu_overlay(cx), |body, menu| {
                body.child(gpui::deferred(menu).with_priority(5))
            })
            .when_some(self.session_menu_overlay(cx), |body, menu| {
                body.child(gpui::deferred(menu).with_priority(5))
            })
            .when_some(self.navigation_icon_menu(cx), |body, menu| {
                body.child(gpui::deferred(menu).with_priority(5))
            })
            .when(self.runtime_dialog_open(), |body| {
                body.child(gpui::deferred(self.runtime_dialog(width, cx)).with_priority(130))
            })
            .when_some(self.changelog_dialog(height, cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(140))
            })
            .when_some(self.session_management_dialog(cx), |body, dialog| {
                body.child(
                    gpui::deferred(dialog).with_priority(self.session_management.dialog_priority()),
                )
            })
            .when_some(self.comment.as_ref(), |body, comment| {
                body.child(gpui::deferred(self.comment_dialog(comment, cx)).with_priority(100))
            })
            .when(
                self.project_form.open && !self.node_connection_dialog_open(),
                |body| {
                    body.child(
                        gpui::deferred(self.render_project_form(window, cx)).with_priority(100),
                    )
                },
            )
            .when_some(self.project_removal_dialog(cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(100))
            })
            .when_some(self.node_name_dialog(cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(110))
            })
            .when_some(self.node_connection_dialog(cx), |body, dialog| {
                body.child(gpui::deferred(dialog).with_priority(110))
            })
            .when_some(self.question.as_ref(), |body, question| {
                body.child(
                    gpui::deferred(self.question_dialog(question, window, height, cx))
                        .with_priority(100),
                )
            })
            .when(self.settings.open, |body| {
                body.child(
                    gpui::deferred(self.settings_dialog(width, height, window, cx))
                        .with_priority(110),
                )
            })
            .when(self.workbench_search.open, |body| {
                body.child(
                    gpui::deferred(self.workbench_search_dialog(window, cx)).with_priority(110),
                )
            })
            .when(self.session_context.open, |body| {
                body.child(
                    gpui::deferred(self.session_context_dialog(window, cx)).with_priority(110),
                )
            })
            .when_some(self.session_result_alert(cx), |body, alert| {
                body.child(gpui::deferred(alert).with_priority(120))
            })
            .when_some(self.finish_notice.as_ref(), |body, (message, _)| {
                body.child(
                    gpui::deferred(
                        div()
                            .absolute()
                            .bottom(px(25.0))
                            .left(px(14.0))
                            .right(px(14.0))
                            .flex()
                            .justify_center()
                            .child(
                                self.text(message.clone(), 13.0, self.palette.text)
                                    .border_1()
                                    .border_color(self.palette.strong_line)
                                    .bg(self.palette.bg)
                                    .rounded(px(8.0))
                                    .shadow_md()
                                    .px(px(14.0))
                                    .py(px(9.0)),
                            ),
                    )
                    .with_priority(120),
                )
            });
        #[cfg(target_os = "macos")]
        let workbench = workbench.when(self.node_share.is_background(), |body| {
            body.child(gpui::deferred(self.node_share_dialog(width, height, cx)).with_priority(150))
        });
        self.desktop_plugins.end_frame();
        workbench
    }
}

fn slash_output(data: Option<&Value>) -> String {
    let Some(data) = data.filter(|value| !value.is_null()) else {
        return "命令已完成。".into();
    };
    let text = data
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| data.to_string());
    let mut chars = text.chars();
    let mut preview = chars.by_ref().take(400).collect::<String>();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

fn rejected(error: &ClientError) -> bool {
    matches!(error, ClientError::Unsupported { .. })
        || matches!(error, ClientError::Api { status, .. }
            if matches!(status.as_u16(), 400 | 401 | 403 | 404 | 405 | 409 | 422 | 429))
}

fn present_rows(
    order: &mut TranscriptOrder,
    scope: &str,
    history: &[Value],
    blocks: &[MessageBlock],
    projection: Option<&RunProjection>,
    pending: PendingRequests,
    previous: &[Row],
) -> Vec<Row> {
    let ordered = order.update(scope, history, blocks);
    let conversation = transcript_view::present_with_history_refs(
        &ordered,
        history,
        blocks,
        projection.map(|run| &run.phase),
        projection.map(|run| &run.connection),
        pending,
        message_attachments::claims,
    );
    let streaming_key = projection
        .filter(|run| run.phase == RunPhase::Text)
        .and_then(|_| blocks.last())
        .filter(|block| {
            matches!(
                block,
                MessageBlock::Text { .. } | MessageBlock::PublicSummary { .. }
            )
        })
        .map(|block| format!("text/{}", block.id()));
    let previous_markdown: HashMap<_, _> = previous
        .iter()
        .filter_map(|row| match row {
            Row::User {
                key, text, view, ..
            } => Some((key.as_str(), (text, false, view))),
            Row::Assistant {
                key,
                source,
                streaming,
                view,
                ..
            } => Some((key.as_str(), (source, *streaming, view))),
            _ => None,
        })
        .collect();
    let mut rows = Vec::new();
    let mut reply_parts = HashMap::<String, Vec<_>>::new();
    for part in conversation.parts {
        match part {
            Part::Message {
                role: "user",
                key,
                reading_key,
                fork_entry_id,
                sent_at_ms,
                text,
                attachments,
                ..
            } => {
                let durable_key = reading_key.is_some();
                let key = reading_key.unwrap_or(key);
                let view = previous_markdown
                    .get(key.as_str())
                    .filter(|(source, _, _)| *source == &text)
                    .map_or_else(
                        || Rc::new(markdown::present(&text)),
                        |(_, _, view)| Rc::clone(view),
                    );
                rows.push(Row::User {
                    key,
                    durable_key,
                    entry_id: fork_entry_id,
                    sent_time: sent_at_ms
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|utc| {
                            SharedString::from(
                                utc.with_timezone(&chrono::Local)
                                    .format("%H:%M")
                                    .to_string(),
                            )
                        }),
                    text,
                    view,
                    attachments,
                });
            }
            Part::Notice {
                key,
                reading_key,
                entry_id,
                source,
                phase,
                text,
            } => rows.push(Row::Notice {
                key: reading_key.unwrap_or(key),
                entry_id,
                source,
                phase,
                view: markdown::present(&text),
            }),
            Part::Message {
                key,
                reading_key,
                fork_entry_id,
                rating_entry_id: final_reply_entry_id,
                text,
                attachments,
                ..
            } => {
                let durable_key = reading_key.is_some();
                let key = reading_key.unwrap_or(key);
                let streaming = streaming_key.as_deref() == Some(key.as_str());
                let view = previous_markdown
                    .get(key.as_str())
                    .filter(|(source, was_streaming, _)| {
                        *source == &text && *was_streaming == streaming
                    })
                    .map_or_else(
                        || {
                            Rc::new(if streaming {
                                markdown::present_streaming(&text)
                            } else {
                                markdown::present(&text)
                            })
                        },
                        |(_, _, view)| Rc::clone(view),
                    );
                let reply = match fork_entry_id {
                    Some(entry) => {
                        reply_parts.entry(entry).or_default().push(Rc::clone(&view));
                        final_reply_entry_id.and_then(|entry| {
                            let parts = reply_parts.remove(&entry)?;
                            Some(ReplyActions {
                                entry_id: Some(entry),
                                parts,
                            })
                        })
                    }
                    None => Some(ReplyActions {
                        entry_id: None,
                        parts: vec![Rc::clone(&view)],
                    }),
                };
                rows.push(Row::Assistant {
                    key,
                    durable_key,
                    source: text,
                    streaming,
                    view,
                    attachments,
                    reply,
                });
            }
            Part::Failure { key, detail } => rows.push(Row::Failure { key, detail }),
            Part::Activity { key, items, .. } => rows.push(Row::Activity { key, items }),
        }
    }
    if let Some(run) =
        projection.filter(|run| run.phase == RunPhase::Settled(SettlementOutcome::Failed))
        && !pending.submitting
        && !pending.awaiting_reply
        && !rows
            .iter()
            .rev()
            .take_while(|row| !row.starts_turn())
            .any(|row| matches!(row, Row::Failure { .. }))
    {
        rows.push(Row::Failure {
            key: "failure/settlement".into(),
            detail: run.settlement_error.clone().unwrap_or_default(),
        });
    }
    let stopped = projection
        .is_some_and(|run| run.phase == RunPhase::Settled(SettlementOutcome::Interrupted))
        && !pending.submitting
        && !pending.awaiting_reply;
    retain_stop_messages(&mut rows, previous, stopped);
    rows
}

fn retain_stop_messages(rows: &mut Vec<Row>, previous: &[Row], stopped: bool) {
    let previous_stops: HashSet<_> = previous
        .iter()
        .filter_map(|row| match row {
            Row::Stopped { key } => Some(key.as_str()),
            _ => None,
        })
        .collect();
    if !stopped && previous_stops.is_empty() {
        return;
    }
    let mut turn: Option<String> = None;
    let mut inserts = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if row.starts_turn() {
            if let Some(key) = turn.take()
                && previous_stops.contains(key.as_str())
            {
                inserts.push((index, key));
            }
            turn = Some(format!("stopped/{}", row.key()));
        }
    }
    if let Some(key) = turn {
        if stopped || previous_stops.contains(key.as_str()) {
            inserts.push((rows.len(), key));
        }
    } else if stopped {
        inserts.push((rows.len(), "stopped/current".into()));
    }
    for (index, key) in inserts.into_iter().rev() {
        rows.insert(index, Row::Stopped { key });
    }
}

// A group percentage is meaningful only when it refers to one identifiable running call.
fn sole_running_tool<'a>(tools: &[&'a ToolView]) -> Option<&'a ToolView> {
    let mut running = tools
        .iter()
        .copied()
        .filter(|tool| tool.status == "running");
    let only = running.next()?;
    running.next().is_none().then_some(only)
}

fn activity_sections(items: &[ActivityItem]) -> impl Iterator<Item = &[ActivityItem]> {
    items.chunk_by(|a, b| {
        matches!(a, ActivityItem::Note { .. }) == matches!(b, ActivityItem::Note { .. })
    })
}

fn tool_glyph(name: &str) -> &'static str {
    match tool_display::icon(name) {
        "terminal" => "terminal-square",
        "file" => "file-text",
        "edit" if tool_display::is_write(name) => "file-code",
        "edit" => "pencil",
        "search" if tool_display::is_list(name) => "folder",
        "search" => "search",
        "globe" => "globe",
        "ask" => "circle-help",
        "branch" => "git-branch",
        "plan" => "list-checks",
        _ => "settings",
    }
}

fn tool_detail_arguments(
    arguments: &str,
    shell: bool,
    read: bool,
) -> (Option<String>, Option<String>) {
    let arguments = arguments.trim();
    if matches!(arguments, "" | "{}") {
        return (None, None);
    }
    let Ok(mut value) = serde_json::from_str::<Value>(arguments) else {
        return (None, Some(arguments.to_owned()));
    };
    let keys: &[&str] = if shell {
        &["command", "cmd", "script"]
    } else if read {
        &[
            "path",
            "filePath",
            "file_path",
            "file",
            "directory",
            "paths",
        ]
    } else {
        &[]
    };
    let primary = value.as_object_mut().and_then(|object| {
        let key = keys.iter().find(|&&key| {
            object
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })?;
        match object.remove(*key) {
            Some(Value::String(value)) => Some(value),
            _ => None,
        }
    });
    let other = (primary.is_none() || !value.as_object().is_some_and(|object| object.is_empty()))
        .then(|| serde_json::to_string_pretty(&value).unwrap_or_else(|_| arguments.to_owned()));
    (primary, other)
}

fn short(text: &str) -> String {
    let mut value: String = text.chars().take(24).collect();
    if text.chars().count() > 24 {
        value.push('…');
    }
    value
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extension_notices_preserve_goal_turns_and_row_identity() {
        let history = [
            json!({"entryId":"goal-start","role":"custom","content":"Internal instructions",
                "data":{"customType":"goal","display":true,"details":{"iteration":1,"title":"Check layout"}}}),
            json!({"entryId":"reply","role":"assistant","content":"Checking the layout."}),
            json!({"entryId":"goal-paused","role":"custom","content":"Paused",
                "data":{"customType":"goal","display":true,"details":{"status":"paused"}}}),
        ];
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "fixture",
            &history,
            &[],
            None,
            Default::default(),
            &[],
        );
        let [started, Row::Assistant { .. }, paused] = rows.as_slice() else {
            panic!("expected the start, assistant reply and status update");
        };
        let Row::Notice {
            source,
            phase,
            view,
            ..
        } = started
        else {
            panic!("expected a generic notice for the Goal start");
        };
        assert_eq!(*source, "Goal");
        assert_eq!(*phase, NoticePhase::Started);
        assert_eq!(view.copy_text.trim(), "Check layout");
        assert_eq!(started.key(), "goal/goal-start");
        assert!(started.has_durable_key());
        assert!(started.starts_turn());
        assert_eq!(paused.key(), "goal/goal-paused");
        assert!(!paused.starts_turn());
    }

    #[test]
    fn stop_message_appears_at_settlement_and_stays_with_its_turn() {
        let mut order = TranscriptOrder::default();
        let mut run = RunProjection::new("session");
        let mut history = vec![
            json!({"entryId":"first","role":"user","content":"First message"}),
            json!({"entryId":"partial","role":"assistant","content":"Partial reply"}),
        ];
        run.phase = RunPhase::Cancelling;
        let rows = present_rows(
            &mut order,
            "session",
            &history,
            &[],
            Some(&run),
            Default::default(),
            &[],
        );
        assert_eq!(rows.len(), 2);
        run.phase = RunPhase::Settled(SettlementOutcome::Interrupted);
        let stopped = present_rows(
            &mut order,
            "session",
            &history,
            &[],
            Some(&run),
            Default::default(),
            &rows,
        );
        assert!(matches!(
            stopped.as_slice(),
            [Row::User { .. }, Row::Assistant { .. }, Row::Stopped { .. }]
        ));
        let refreshed = present_rows(
            &mut order,
            "session",
            &history,
            &[],
            Some(&run),
            Default::default(),
            &stopped,
        );
        assert_eq!(refreshed.len(), 3);
        history.push(json!({"entryId":"second","role":"user","content":"Next message"}));
        run.phase = RunPhase::Text;
        let next = present_rows(
            &mut order,
            "session",
            &history,
            &[],
            Some(&run),
            Default::default(),
            &refreshed,
        );
        assert!(matches!(
            next.as_slice(),
            [
                Row::User { .. },
                Row::Assistant { .. },
                Row::Stopped { .. },
                Row::User { .. }
            ]
        ));
    }

    #[test]
    fn only_one_active_call_can_own_the_collapsed_groups_percentage() {
        let blocks = [
            ("done", "read", work_core::ToolStatus::Completed),
            (
                "first",
                "functions.delegate_task",
                work_core::ToolStatus::Running,
            ),
            ("second", "bash", work_core::ToolStatus::Running),
        ]
        .map(|(id, name, status)| work_core::MessageBlock::ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: "{}".into(),
            output: String::new(),
            status,
        });
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "sample",
            &[],
            &blocks,
            None,
            Default::default(),
            &[],
        );
        let [Row::Activity { items, .. }] = rows.as_slice() else {
            panic!("expected a single tool group")
        };
        let tools: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                ActivityItem::Tool { block, .. } => Some(block),
                _ => None,
            })
            .collect();
        assert!(sole_running_tool(&tools[..1]).is_none());
        assert_eq!(sole_running_tool(&tools[..2]).unwrap().id, "first");
        assert!(sole_running_tool(&tools).is_none());
    }

    #[test]
    fn sent_user_message_keeps_source_and_reuses_its_markdown_view() {
        let source =
            "First line\nSecond **bold** line\n\n- [Reference](https://example.test/)\n- `code`";
        let history = [json!({"entryId":"person","role":"user","content":source})];
        let mut order = TranscriptOrder::default();
        let present = |order: &mut TranscriptOrder, previous: &[Row]| {
            present_rows(
                order,
                "fixture",
                &history,
                &[],
                None,
                Default::default(),
                previous,
            )
        };
        let rows = present(&mut order, &[]);
        let refreshed = present(&mut order, &rows);
        let ([Row::User { text, view, .. }], [Row::User { view: next, .. }]) =
            (rows.as_slice(), refreshed.as_slice())
        else {
            panic!("expected a user message");
        };
        let [
            markdown::Node::Element {
                tag: markdown::Element::P,
                children,
                ..
            },
            markdown::Node::Element {
                tag: markdown::Element::Ul,
                ..
            },
        ] = view.nodes.as_slice()
        else {
            panic!("expected a paragraph and list");
        };
        assert!(
            children
                .iter()
                .any(|node| matches!(node, markdown::Node::Text { text } if text == "\n"))
        );
        assert!(children.iter().any(|node| matches!(
            node,
            markdown::Node::Element {
                tag: markdown::Element::Strong,
                ..
            }
        )));
        assert_eq!(text, source);
        assert!(Rc::ptr_eq(view, next));
    }

    #[test]
    fn reasoning_stays_before_reply_and_tools_during_live_history_reconciliation() {
        let mut order = TranscriptOrder::default();
        let blocks = [
            MessageBlock::Thinking {
                id: "work-thinking-0".into(),
                text: "plan".into(),
            },
            MessageBlock::Text {
                id: "work-text-1".into(),
                text: "I'll check the startup path.".into(),
            },
            MessageBlock::ToolCall {
                id: "read".into(),
                name: "read".into(),
                arguments: "{}".into(),
                output: String::new(),
                status: work_core::ToolStatus::Running,
            },
        ];
        let before_tool = present_rows(
            &mut order,
            "fixture",
            &[],
            &blocks[..2],
            None,
            Default::default(),
            &[],
        );
        let live = present_rows(
            &mut order,
            "fixture",
            &[],
            &blocks,
            None,
            Default::default(),
            &before_tool,
        );
        let history = [
            json!({"entryId":"work","role":"assistant","content":[
                {"type":"thinking","thinking":"plan"},
                {"type":"text","text":"I'll check the startup path."},
                {"type":"toolCall","id":"read","name":"read","arguments":{}}
            ]}),
            json!({"entryId":"final","role":"assistant","content":[
                {"type":"thinking","thinking":"summarizing"},
                {"type":"text","text":"The service holds the lock."}
            ]}),
        ];
        let saved = present_rows(
            &mut order,
            "fixture",
            &history,
            &blocks,
            None,
            Default::default(),
            &live,
        );
        assert_eq!(saved.len(), 4);
        for rows in [&before_tool[..], &live[..2], &saved[..2]] {
            assert!(matches!(rows, [reasoning, Row::Assistant { source, .. }]
                if reasoning.is_reasoning_only() && source == "I'll check the startup path."));
        }
        assert!(live[2].has_tools());
        let [
            _,
            _,
            Row::Activity { items, .. },
            Row::Assistant {
                reply: Some(reply), ..
            },
        ] = saved.as_slice()
        else {
            panic!("expected tools, then the final answer");
        };
        assert!(
            matches!(items.as_slice(), [ActivityItem::Tool { .. }, ActivityItem::Note { text, .. }] if text == "summarizing")
        );
        assert_eq!(reply.entry_id.as_deref(), Some("final"));
    }

    #[test]
    fn reasoning_splits_tool_groups_in_transcript_order() {
        let history = [json!({"entryId":"reply","role":"assistant","content":[
            {"type":"thinking","thinking":"before tools"},
            {"type":"toolCall","id":"read","name":"read","arguments":{}},
            {"type":"toolCall","id":"list","name":"ls","arguments":{}},
            {"type":"thinking","thinking":"between tools"},
            {"type":"toolCall","id":"search","name":"search","arguments":{}},
            {"type":"text","text":"final answer"}
        ]})];
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "fixture",
            &history,
            &[],
            None,
            PendingRequests::default(),
            &[],
        );
        let [Row::Activity { items, .. }, Row::Assistant { .. }] = rows.as_slice() else {
            panic!("expected activity followed by the reply");
        };
        let sections: Vec<_> = activity_sections(items).collect();
        assert!(matches!(sections.as_slice(), [
            [ActivityItem::Note { text: first, .. }],
            [ActivityItem::Tool { block: read, .. }, ActivityItem::Tool { block: list, .. }],
            [ActivityItem::Note { text: second, .. }],
            [ActivityItem::Tool { block: search, .. }],
        ] if first == "before tools" && read.id == "read" && list.id == "list" && second == "between tools" && search.id == "search"));
    }
}

#[cfg(test)]
mod sidebar_tests {
    use super::*;

    #[test]
    fn sidebars_resize_from_the_pointer_offset_in_opposite_directions() {
        let left = SidebarResize {
            side: Sidebar::Navigation,
            pointer_x: 319.0,
            width: 275.0,
        };
        let right = SidebarResize {
            side: Sidebar::Inspector,
            pointer_x: 1082.0,
            width: 320.0,
        };
        assert_eq!(left.width_at(319.0), 275.0);
        assert_eq!(right.width_at(1082.0), 320.0);
        let file_tree = SidebarResize {
            side: Sidebar::FileTree,
            pointer_x: 960.0,
            width: 152.0,
        };
        assert_eq!(left.width_at(359.0), 315.0);
        assert_eq!(right.width_at(1042.0), 360.0);
        assert_eq!(file_tree.width_at(1000.0), 192.0);
    }

    #[test]
    fn navigation_width_leaves_room_for_the_conversation_and_docked_inspector() {
        let width = 1400.0;
        let limit = navigation_width_limit(width, true);
        assert_eq!(
            width - WORKBENCH_RAIL_WIDTH - limit,
            MIN_DOCKED_CHAT_WIDTH + MIN_INSPECTOR_WIDTH
        );
        let dock_threshold = WORKBENCH_RAIL_WIDTH
            + MIN_NAVIGATION_WIDTH
            + MIN_DOCKED_CHAT_WIDTH
            + MIN_INSPECTOR_WIDTH;
        assert_eq!(
            navigation_width_limit(dock_threshold, true),
            MIN_NAVIGATION_WIDTH
        );
        assert_eq!(
            navigation_width_limit(width, false),
            limit + MIN_INSPECTOR_WIDTH
        );
        assert_eq!(
            navigation_width_limit(COMPACT_NAVIGATION_WIDTH + 1.0, false),
            NAVIGATION_WIDTH
        );
    }
}
