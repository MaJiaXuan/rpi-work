//! Native workbench coordinator. Each render reconciles plugin surfaces and
//! delegates the window to `workbench_layout`. Session selection and stream
//! updates live in `session_runtime` and `session_updates`. The transcript
//! owns its rows and reading position independently of the current subscription.
//! The shared view model supplies ordering, tool labels, code tokens and metrics.

#[path = "attachment_storage.rs"]
mod attachment_storage;
#[path = "attachments.rs"]
pub(crate) mod attachments;
#[path = "browser.rs"]
mod browser;
#[path = "btw.rs"]
mod btw;
#[path = "change_location.rs"]
mod change_location;
#[path = "changelog.rs"]
mod changelog;
#[path = "chat_integrations.rs"]
mod chat_integrations;
#[path = "layout/chrome.rs"]
mod chrome;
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
#[path = "composer/progress.rs"]
mod composer_progress;
#[path = "composer/view.rs"]
mod composer_view;
#[path = "conversation_preview.rs"]
mod conversation_preview;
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
#[path = "composer/goal.rs"]
mod goal;
#[path = "help.rs"]
mod help;
#[path = "layout/mod.rs"]
mod layout;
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
#[path = "prompt_delivery.rs"]
mod prompt_delivery;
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
#[path = "saved_conversations.rs"]
mod saved_conversations;
#[path = "session_action.rs"]
pub(crate) mod session_action;
#[path = "session_context.rs"]
mod session_context;
#[path = "session_creation.rs"]
mod session_creation;
#[path = "session_filter.rs"]
mod session_filter;
#[path = "session_fork.rs"]
pub(crate) mod session_fork;
#[path = "session_management.rs"]
pub(crate) mod session_management;
#[path = "session_menu.rs"]
mod session_menu;
#[path = "session_runtime/mod.rs"]
mod session_runtime;
#[path = "session_storage.rs"]
mod session_storage;
#[path = "session_tabs.rs"]
mod session_tabs;
#[path = "session_runtime/updates.rs"]
mod session_updates;
#[path = "settings.rs"]
mod settings;
#[path = "sidebar/mod.rs"]
mod sidebar;
#[path = "startup.rs"]
pub(crate) mod startup;
#[path = "static_html.rs"]
mod static_html;
#[path = "status_animation.rs"]
mod status_animation;
#[path = "target_context.rs"]
mod target_context;
#[path = "text_selection.rs"]
mod text_selection;
#[path = "tool_activity/mod.rs"]
mod tool_activity;
#[path = "tool_activity/card.rs"]
mod tool_card;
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
#[path = "transcript/list.rs"]
mod transcript_list;
#[path = "transcript/messages.rs"]
mod transcript_messages;
#[path = "transcript/rows.rs"]
mod transcript_rows;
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
#[path = "layout/workbench.rs"]
mod workbench_layout;
#[path = "search.rs"]
mod workbench_search;

use std::time::Duration;

use draft_storage::DraftKey;
use gpui::{
    Context, Div, FocusHandle, Hsla, SharedString, Task, Window, div, prelude::*, px, relative,
};
use session_creation::{CreationError, SessionCreation};
use work_client::ClientError;
use work_viewmodel::conversation::transcript_view::{ActivityItem, ToolView};
use work_viewmodel::observability::metrics::{percent, tokens};

use crate::data::{Node, Snapshot};
use crate::icons::icon;
use crate::theme::Palette;

use layout::{
    COMPACT_NAVIGATION_WIDTH, MIN_DOCKED_CHAT_WIDTH, MIN_INSPECTOR_WIDTH, MIN_NAVIGATION_WIDTH,
    NAVIGATION_WIDTH, NavigationLayout, Overlay, Sidebar, WORKBENCH_RAIL_WIDTH,
    navigation_width_limit,
};
use transcript_rows::{ReplyActions, Row, present_rows};

#[derive(Clone, Copy, PartialEq, Eq)]
enum InstallFeedback {
    Working,
    UpdateAvailable,
    Success,
    Failed,
    Unconfirmed,
    Cancelled,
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

struct InitialColumn {
    project: Option<usize>,
    session: Option<usize>,
    workbench: gpui::WeakEntity<workbench::Workbench>,
}

/// Workbench coordinator. Each panel owns the state that survives a render.
pub struct Shell {
    workbench: Option<gpui::WeakEntity<workbench::Workbench>>,
    column_focus: FocusHandle,
    layout: layout::State,
    transcript: transcript::State,
    runtime: session_runtime::State,
    composer: composer_view::State,
    status_clock: gpui::Entity<status_animation::Clock>,
    sidebar_cache: sidebar::list::Cache,
    snapshot: Snapshot,
    node: Option<Node>,
    directory_pending: bool,
    startup: Option<startup::Setup>,
    local_recovery: Option<startup::LocalRecovery>,
    desktop_tools: Option<gpui::Task<()>>,
    agent_navigation: Option<desktop_tools::AgentNavigation>,
    delivery: prompt_delivery::Delivery,
    palette: Palette,
    preferences: settings::Preferences,
    settings: settings::Panel,
    changelog: Option<changelog::Dialog>,
    collaboration: collaboration::Panel,
    node_connection: node_connection::Form,
    node_actions: node_actions::Panel,
    node_share: node_share::Share,
    resource_tab: Option<resource_settings::ResourceTab>,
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
    navigation: navigation::Panel,
    history: session_runtime::History,
    files: project_files::Panel,
    attachment_panel: message_attachments::AttachmentPanel,
    conversation_preview: conversation_preview::Panel,
    git_plugin: git_plugin::Plugin,
    comment: Option<review::Comment>,
    project_form: project_management::Form,
    approvals_focus: FocusHandle,
    question: Option<question::Question>,
    settled_question_focus: Option<(usize, FocusHandle)>,
    question_drafts: question::QuestionDrafts,
    saved_conversations: Option<saved_conversations::Panel>,
    closing_agent: Option<String>,
    session_management: session_management::Panel,
    session_filter: session_filter::Panel,
    session_tabs: session_tabs::Tabs,
    session_fork: session_fork::Panel,
    session_catalog_revision: u64,
    browser: browser::Tabs,
    desktop_plugins: desktop_plugins::Catalog,
    plugin_ui: desktop_plugins::State,
    creation: session_creation::State,
    navigation_revision: u64,
    project: Option<usize>,
    session: Option<usize>,
    drafts: draft_storage::Drafts,
    _persistence: Persistence,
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
        Self::with_selection(snapshot, node, None, appearance, cx)
    }

    fn with_selection(
        snapshot: Snapshot,
        node: Option<Node>,
        column: Option<InitialColumn>,
        appearance: gpui::WindowAppearance,
        cx: &mut Context<Self>,
    ) -> Self {
        let fixture = node.is_none();
        let load_plugins = !fixture || snapshot.node.is_empty();
        let (project, session) = if let Some(column) = &column {
            (column.project, column.session)
        } else {
            initial_selection(&snapshot, fixture)
        };
        let (settings, preferences) = settings::Panel::new(cx);
        let navigation = navigation::Panel::new(
            cx,
            project.map(|index| snapshot.projects[index].id.as_str()),
        );
        let mut shell = Self {
            workbench: column.map(|column| column.workbench),
            column_focus: cx.focus_handle(),
            transcript: transcript::State::new(&snapshot, session.filter(|_| fixture), cx),
            layout: layout::State::new(cx),
            runtime: session_runtime::State::default(),
            composer: composer_view::State::new(cx),
            status_clock: cx.new(|_| status_animation::Clock::default()),
            sidebar_cache: sidebar::list::Cache::new(cx),
            session: session.filter(|_| fixture),
            project,
            snapshot,
            node,
            directory_pending: false,
            startup: None,
            local_recovery: None,
            desktop_tools: None,
            agent_navigation: None,
            delivery: prompt_delivery::Delivery::default(),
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
            navigation,
            history: session_runtime::History::new(project, session),
            files: project_files::Panel::default(),
            attachment_panel: Default::default(),
            conversation_preview: Default::default(),
            git_plugin: git_plugin::Plugin::new(cx),
            comment: None,
            project_form: project_management::Form::default(),
            approvals_focus: cx.focus_handle(),
            question: None,
            settled_question_focus: None,
            question_drafts: Default::default(),
            saved_conversations: None,
            closing_agent: None,
            session_management: session_management::Panel::default(),
            session_filter: session_filter::Panel::new(cx),
            session_tabs: session_tabs::Tabs::default(),
            session_fork: session_fork::Panel::default(),
            session_catalog_revision: 0,
            browser: browser::Tabs::default(),
            plugin_ui: desktop_plugins::State::default(),
            desktop_plugins: if load_plugins {
                desktop_plugins::Catalog::load_local()
            } else {
                desktop_plugins::Catalog::default()
            },
            creation: session_creation::State::default(),
            navigation_revision: 0,
            drafts: draft_storage::Drafts::new(!fixture),
            _persistence: Persistence::observe(cx),
            traced: false,
        };
        shell.apply_appearance(appearance, true);
        if load_plugins {
            Self::observe_plugins(cx);
        }
        if !fixture {
            shell.start_session_catalog(cx);
            shell.start_remote_health(cx);
            shell.change_session(session, cx);
            shell.show_project_tab(project_files::Tab::Changes, cx);
        }
        shell
    }

    fn observe_plugins(cx: &mut Context<Self>) {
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

    pub fn focus_composer(&self, window: &mut Window) {
        self.browser.restore_composer_focus();
        self.composer.inputs.focus.focus(window);
    }

    fn draft_key(&self) -> DraftKey {
        self.session
            .map_or(DraftKey::NewConversation(self.project), DraftKey::Session)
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
            InstallFeedback::Cancelled => ("info", palette.muted),
        };
        let mark = icon(shape, 15.0, color);
        let leading = div().absolute().left_0().top(px(2.0));
        let leading = if feedback == InstallFeedback::Working {
            leading.child(self.status_spinner(id, Duration::from_millis(900), mark))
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

    fn pending_download_bar(&self, id: impl Into<gpui::ElementId>) -> Div {
        let color = self.palette.info;
        div()
            .h(px(5.0))
            .w_full()
            .flex_none()
            .rounded_full()
            .bg(self.palette.subtle)
            .child(
                self.status_animation(id, Duration::from_millis(1600), move |phase| {
                    let offset = 0.35 * (1.0 - (phase * std::f32::consts::TAU).cos());
                    div()
                        .relative()
                        .left(relative(offset))
                        .w(relative(0.30))
                        .h_full()
                        .rounded_full()
                        .bg(color)
                }),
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

    const FORM_ACTION_HEIGHT: gpui::Pixels = px(32.);
    const COMPACT_ICON_SIZE: gpui::Pixels = px(28.);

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
}

struct Persistence {
    _draft_observer: gpui::Subscription,
    _save_on_release: gpui::Subscription,
    _save_on_quit: gpui::Subscription,
}

impl Persistence {
    fn observe(cx: &mut Context<Shell>) -> Self {
        Self {
            _draft_observer: cx.observe_self(|shell, cx| {
                shell.sync_queue_workers(cx);
                shell.persist_drafts(cx.background_executor());
                gpui::App::notify(cx, shell.transcript.view.entity_id());
            }),
            _save_on_release: cx.on_release(|shell, cx| {
                shell.persist_drafts(cx.background_executor());
                shell.save_reading_state(cx.background_executor());
            }),
            _save_on_quit: cx.on_app_quit(|shell, cx| {
                let executor = cx.background_executor();
                shell.persist_drafts(executor);
                shell.save_reading_state(executor);
                let drafts: Vec<_> = shell.drafts.writers().collect();
                let reading: Vec<_> = shell.transcript.reading.writers().collect();
                executor.spawn(async move {
                    for writer in drafts {
                        writer.flush();
                    }
                    for writer in reading {
                        writer.flush();
                    }
                })
            }),
        }
    }
}

fn initial_selection(snapshot: &Snapshot, fixture: bool) -> (Option<usize>, Option<usize>) {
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
            .max_by_key(|(_, session)| session.last_sent_at())
            .map(|(index, _)| index)
    };
    let project = match session {
        Some(index) => snapshot
            .projects
            .iter()
            .position(|project| project.id == snapshot.sessions[index].project_id),
        None => (!snapshot.projects.is_empty()).then_some(0),
    };
    (project, session)
}

impl Shell {
    fn trace_first_frame(&mut self) {
        if !self.traced {
            self.traced = true;
            if std::env::var_os("RPI_GPUI_TRACE").is_some() {
                let groups = self
                    .transcript
                    .rows
                    .iter()
                    .filter(|row| matches!(row, Row::Activity { .. }))
                    .count();
                eprintln!(
                    "first frame: {} rows ({} transcript + {} activity groups), {} projects, {} sessions, metrics input={:?} context={:?}",
                    self.transcript.rows.len(),
                    self.transcript.rows.len() - groups,
                    groups,
                    self.snapshot.projects.len(),
                    self.snapshot.sessions.len(),
                    self.snapshot.metrics.input,
                    self.snapshot.context.percent,
                );
                for row in self.transcript.rows.iter().filter(|_| self.node.is_none()) {
                    eprintln!(
                        "  row {}",
                        match row {
                            Row::User { text, .. } => format!("user {:?}", short(text)),
                            Row::Notice { source, .. } => format!("notice {source}"),
                            Row::TurnBoundary { .. } => "turn boundary".to_owned(),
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
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.trace_first_frame();
        // Register input-only redraws without invalidating the transcript view.
        self.composer.inputs.repaint.read(cx);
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
        self.reveal_source_editor(window, cx);
        self.sync_file_preview(cx);
        let workbench = self.workbench_view(window, cx);
        self.desktop_plugins.end_frame();
        workbench
    }
}

fn rejected(error: &ClientError) -> bool {
    matches!(error, ClientError::Unsupported { .. })
        || matches!(error, ClientError::Api { status, .. }
            if matches!(status.as_u16(), 400 | 401 | 403 | 404 | 405 | 409 | 422 | 429))
}

fn short(text: &str) -> String {
    let mut value: String = text.chars().take(24).collect();
    if text.chars().count() > 24 {
        value.push('…');
    }
    value
}
