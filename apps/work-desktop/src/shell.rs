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

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use draft_storage::DraftKey;
use gpui::{
    Animation, AnimationExt, Context, Div, Entity, FocusHandle, Hsla, ScrollHandle, SharedString,
    Task, Window, div, prelude::*, px, relative,
};
use serde_json::Value;
use session_creation::{CreationError, SessionCreation};
use work_client::ClientError;
use work_plugin_api::UiSlot;
use work_viewmodel::conversation::transcript_view::{ActivityItem, ToolView};
use work_viewmodel::observability::metrics::{percent, tokens};
use work_viewmodel::session_controls::PendingRequests;
use work_viewmodel::transcript::TranscriptOrder;

use crate::data::{Node, SessionFrame, Snapshot};
use crate::icons::icon;
use crate::theme::Palette;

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
#[path = "layout/chrome.rs"]
mod chrome;
#[path = "composer/progress.rs"]
mod composer_progress;
#[path = "composer/view.rs"]
mod composer_view;
#[path = "layout/mod.rs"]
mod layout;
#[path = "session_runtime/mod.rs"]
mod session_runtime;
#[path = "session_runtime/updates.rs"]
mod session_updates;
#[path = "sidebar/mod.rs"]
mod sidebar;
#[path = "tool_activity/mod.rs"]
mod tool_activity;
#[path = "tool_activity/card.rs"]
mod tool_card;
#[path = "transcript/list.rs"]
mod transcript_list;
#[path = "transcript/messages.rs"]
mod transcript_messages;
#[path = "transcript/rows.rs"]
mod transcript_rows;

use layout::{
    COMPACT_NAVIGATION_WIDTH, MIN_DOCKED_CHAT_WIDTH, MIN_INSPECTOR_WIDTH, MIN_NAVIGATION_WIDTH,
    NAVIGATION_WIDTH, NavigationLayout, Overlay, Sidebar, SidebarResize, WORKBENCH_RAIL_WIDTH,
    navigation_width_limit,
};
use transcript_rows::{ReplyActions, Row, present_rows};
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
    delivery: prompt_delivery::Delivery,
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
    creation: session_creation::State,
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
    drafts: draft_storage::Drafts,
    inputs: editor::Inputs,
    transcript_view: Entity<transcript::View>,
    _draft_observer: gpui::Subscription,
    _save_on_release: gpui::Subscription,
    _save_on_quit: gpui::Subscription,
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
            delivery: prompt_delivery::Delivery::default(),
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
            creation: session_creation::State::default(),
            navigation_revision: 0,
            rows,
            reading: transcript::Reading::default(),
            drafts: draft_storage::Drafts::new(!fixture),
            inputs: editor::Inputs::new(cx),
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
                let drafts: Vec<_> = shell.drafts.writers().collect();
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
        self.inputs.focus.focus(window);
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
        self.inputs.repaint.read(cx);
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
                |body| body.track_focus(&self.inputs.focus),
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
