//! Device preferences and the workbench settings dialog.

#[path = "settings/agent_cli.rs"]
mod agent_cli;
pub(super) use agent_cli::{agent_name, local_agents};
#[path = "settings/avatars.rs"]
mod avatars;
#[path = "settings/file.rs"]
mod file;
#[path = "settings/git_draft.rs"]
mod git_draft;
#[path = "settings/host_path.rs"]
mod host_path;
#[path = "settings/integrations.rs"]
mod integrations;
pub(super) use integrations::Integration;
#[path = "settings/download_security.rs"]
mod download_security;
#[path = "settings/theme_files.rs"]
mod theme_files;
#[path = "settings/desktop_tools.rs"]
mod tool_controls;
#[path = "settings/version_controls.rs"]
mod version_controls;
pub(super) use version_controls::network_fields;

use std::{io, path::PathBuf, time::Duration};

use gpui::{
    AnyElement, App, ClipboardItem, Context, Corner, Div, ElementId, FocusHandle, FontWeight,
    KeyBinding, ScrollHandle, Task, Window, WindowAppearance, WindowControlArea, div, img, point,
    prelude::*, px,
};
use gpui_component::{
    IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
use serde_json::{Value, json};
use work_core::api::{AgentBackendOption, NativeKind};
use work_update::native::gpui::NetworkSettings;
use work_viewmodel::theme::theme_contract::Theme;

pub(super) use self::avatars::AvatarRole;
use self::{
    avatars::{AvatarPicker, Avatars},
    file::SettingsFile,
    theme_files::ThemeFiles,
};
use super::project_management::cycle_dialog_focus;
use super::{
    InstallFeedback, Shell,
    editor::{Buffer, Layout},
    feature_entries::{Entry, Visibility},
};
use crate::{
    icons::icon,
    notifications::{self, Delivery},
    theme::{self, CustomThemes, Palette},
    updates::{HostStatus, Status as UpdateStatus, Updates, VERSION},
};

const ABOUT_LINKS: [(&str, &str, &str, &str); 5] = [
    (
        "work-repo",
        "WorkrPi 仓库",
        "WorkrPi Repository",
        "RPI_WORK_PROJECT_PAGE_URL",
    ),
    (
        "host-repo",
        "RPI 宿主",
        "RPI Host",
        "RPI_WORK_HOST_PAGE_URL",
    ),
    (
        "extensions-repo",
        "RPI 扩展",
        "RPI Extensions",
        "RPI_WORK_EXTENSIONS_PAGE_URL",
    ),
    (
        "release-page",
        "发布页",
        "Releases",
        "RPI_WORK_RELEASE_PAGE_URL",
    ),
    (
        "open-donation-page",
        "捐赠",
        "Donate",
        "RPI_WORK_DONATION_URL",
    ),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ColorMode {
    System,
    #[default]
    Light,
    Dark,
}

impl ColorMode {
    const fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn from_id(id: &str) -> Self {
        match id {
            "system" => Self::System,
            "dark" => Self::Dark,
            _ => Self::Light,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Locale {
    #[default]
    ZhCn,
    EnUs,
}

impl Locale {
    const OPTIONS: [Self; 2] = [Self::ZhCn, Self::EnUs];

    const fn id(self) -> &'static str {
        self.text("zh-CN", "en-US")
    }

    const fn name(self) -> &'static str {
        self.text("简体中文", "English")
    }

    pub(super) const fn text(self, chinese: &'static str, english: &'static str) -> &'static str {
        match self {
            Self::ZhCn => chinese,
            Self::EnUs => english,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MessageWidth {
    Narrow,
    #[default]
    Standard,
    Wide,
    Full,
}

impl MessageWidth {
    const OPTIONS: [Self; 4] = [Self::Narrow, Self::Standard, Self::Wide, Self::Full];

    const fn id(self) -> &'static str {
        match self {
            Self::Narrow => "narrow",
            Self::Standard => "standard",
            Self::Wide => "wide",
            Self::Full => "full",
        }
    }

    fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Narrow => locale.text("窄", "Narrow"),
            Self::Standard => locale.text("标准", "Standard"),
            Self::Wide => locale.text("宽", "Wide"),
            Self::Full => locale.text("铺满", "Full Width"),
        }
    }

    fn fit(self, available: f32) -> f32 {
        let available = available.max(0.0);
        match self {
            Self::Narrow => available.min(560.0),
            Self::Standard => available.min(super::READING_WIDTH),
            Self::Wide => available.min(960.0),
            Self::Full => available,
        }
    }
}

const DEFAULT_AGENT_BACKEND: &str = "rpi";

pub(super) struct GitPanelPreferences {
    pub(super) tree_view: bool,
    pub(super) show_directory: bool,
    pub(super) commit_instructions: String,
    pub(super) commit_model: Option<(String, String)>,
}

pub(super) struct Preferences {
    pub(super) locale: Locale,
    pub(super) agent_backend: String,
    agent_cli_paths: std::collections::BTreeMap<String, String>,
    pub(super) favorite_models: std::collections::BTreeSet<(String, String, String)>,
    pub(super) recent_models: Vec<(String, String, String)>,
    pub(super) forget_closed_webpages: bool,
    pub(super) disabled_desktop_actions: std::collections::BTreeSet<String>,
    color: ColorMode,
    theme: String,
    custom_themes: CustomThemes,
    avatars: Avatars,
    pub(super) classic: bool,
    message_width: MessageWidth,
    large_text: bool,
    pub(super) compact: bool,
    pub(super) expand_tool_activity: bool,
    pub(super) code_numbers: bool,
    pub(super) wrap_code: bool,
    pub(super) show_context: bool,
    pub(super) open_sessions_in_new_tabs: bool,
    pub(super) scratch_project_directory: Option<String>,
    pub(super) close_to_tray: bool,
    pub(super) follow_source_in_tree: bool,
    pub(super) git_panel: GitPanelPreferences,
    automatic_updates: bool,
    show_update_notices: bool,
    update_network: NetworkSettings,
    pub(super) detached_review: bool,
    pub(super) notify_finish: bool,
    pub(super) strict_collaboration_security: bool,
    pub(super) remote_access: work_host::remote_access::Settings,
    pub(super) navigation: super::navigation::Preferences,
    pub(super) entries: Visibility,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            locale: Locale::default(),
            agent_backend: DEFAULT_AGENT_BACKEND.into(),
            agent_cli_paths: Default::default(),
            favorite_models: Default::default(),
            recent_models: Default::default(),
            forget_closed_webpages: false,
            disabled_desktop_actions: Default::default(),
            color: ColorMode::default(),
            theme: "codex".into(),
            custom_themes: CustomThemes::default(),
            avatars: Avatars::default(),
            classic: false,
            message_width: MessageWidth::default(),
            large_text: false,
            compact: false,
            expand_tool_activity: false,
            code_numbers: true,
            wrap_code: true,
            show_context: true,
            open_sessions_in_new_tabs: false,
            scratch_project_directory: None,
            close_to_tray: !cfg!(target_os = "linux"),
            follow_source_in_tree: true,
            git_panel: GitPanelPreferences {
                tree_view: false,
                show_directory: true,
                commit_instructions: String::new(),
                commit_model: None,
            },
            automatic_updates: true,
            show_update_notices: true,
            update_network: NetworkSettings::default(),
            detached_review: false,
            notify_finish: false,
            strict_collaboration_security: false,
            remote_access: work_host::remote_access::Settings::default(),
            navigation: super::navigation::Preferences::default(),
            entries: Visibility::default(),
        }
    }
}

impl Preferences {
    fn path() -> Option<PathBuf> {
        work_host::desktop_settings_path()
    }

    fn from_value(value: &Value) -> Self {
        let default = Self::default();
        Self {
            locale: Locale::OPTIONS
                .into_iter()
                .find(|locale| value["locale"].as_str() == Some(locale.id()))
                .unwrap_or_default(),
            agent_backend: value["agentBackend"]
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .unwrap_or(DEFAULT_AGENT_BACKEND)
                .into(),
            favorite_models: serde_json::from_value(value["favoriteModels"].clone())
                .unwrap_or_default(),
            recent_models: serde_json::from_value(value["recentModels"].clone())
                .unwrap_or_default(),
            forget_closed_webpages: value["forgetClosedWebpages"].as_bool().unwrap_or_default(),
            disabled_desktop_actions: serde_json::from_value(
                value["disabledDesktopActions"].clone(),
            )
            .unwrap_or_default(),
            agent_cli_paths: serde_json::from_value(value["agentCliPaths"].clone())
                .unwrap_or_default(),
            color: value["color"]
                .as_str()
                .map(ColorMode::from_id)
                .unwrap_or_default(),
            theme: value["theme"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or(default.theme),
            custom_themes: CustomThemes::parse(value.get("customThemes")).unwrap_or_default(),
            avatars: Avatars::parse(value.get("avatars")).unwrap_or_default(),
            classic: value["classic"].as_bool().unwrap_or(default.classic),
            message_width: MessageWidth::OPTIONS
                .into_iter()
                .find(|width| value["messageWidth"].as_str() == Some(width.id()))
                .unwrap_or_default(),
            large_text: value["largeText"].as_bool().unwrap_or(default.large_text),
            compact: value["compact"].as_bool().unwrap_or(default.compact),
            expand_tool_activity: value["expandToolActivity"].as_bool().unwrap_or_default(),
            code_numbers: value["codeNumbers"]
                .as_bool()
                .unwrap_or(default.code_numbers),
            wrap_code: value["wrapCode"].as_bool().unwrap_or(default.wrap_code),
            follow_source_in_tree: value["followSourceInTree"]
                .as_bool()
                .unwrap_or(default.follow_source_in_tree),
            git_panel: GitPanelPreferences {
                tree_view: value["gitPanel"]["treeView"]
                    .as_bool()
                    .unwrap_or(default.git_panel.tree_view),
                show_directory: value["gitPanel"]["showDirectory"]
                    .as_bool()
                    .unwrap_or(default.git_panel.show_directory),
                commit_instructions: value["gitPanel"]["commitInstructions"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                commit_model: file::read_commit_model(value["gitPanel"].get("commitModel"))
                    .unwrap_or_default(),
            },
            open_sessions_in_new_tabs: value["openSessionsInNewTabs"].as_bool().unwrap_or_default(),
            scratch_project_directory: value["scratchProjectDirectory"].as_str().map(str::to_owned),
            close_to_tray: value["closeToTray"]
                .as_bool()
                .unwrap_or(default.close_to_tray),
            show_context: value["showContext"]
                .as_bool()
                .unwrap_or(default.show_context),
            automatic_updates: value["automaticUpdates"]
                .as_bool()
                .unwrap_or(default.automatic_updates),
            show_update_notices: value["showUpdateNotices"]
                .as_bool()
                .unwrap_or(default.show_update_notices),
            update_network: file::read_update_network(value.get("updateNetwork"))
                .unwrap_or_default(),
            detached_review: value["detachedReview"]
                .as_bool()
                .unwrap_or(default.detached_review),
            notify_finish: value["notifyFinish"].as_bool().unwrap_or_default(),
            strict_collaboration_security: value["strictCollaborationSecurity"]
                .as_bool()
                .unwrap_or_default(),
            remote_access: work_host::remote_access::Settings::from_json(value.get("remoteAccess"))
                .unwrap_or_default(),
            navigation: super::navigation::Preferences::load(&value["navigation"]),
            entries: Visibility::load(&value["featureEntries"]),
        }
    }

    fn value(&self) -> Value {
        json!({
            "locale": self.locale.id(),
            "agentBackend": self.agent_backend,
            "agentCliPaths": self.agent_cli_paths,
            "favoriteModels": self.favorite_models,
            "recentModels": self.recent_models,
            "forgetClosedWebpages": self.forget_closed_webpages,
            "disabledDesktopActions": self.disabled_desktop_actions,
            "color": self.color.id(),
            "theme": self.theme,
            "customThemes": self.custom_themes.value(),
            "avatars": self.avatars.value(),
            "classic": self.classic,
            "messageWidth": self.message_width.id(),
            "largeText": self.large_text,
            "compact": self.compact,
            "expandToolActivity": self.expand_tool_activity,
            "codeNumbers": self.code_numbers,
            "wrapCode": self.wrap_code,
            "showContext": self.show_context,
            "openSessionsInNewTabs": self.open_sessions_in_new_tabs,
            "scratchProjectDirectory": self.scratch_project_directory,
            "closeToTray": self.close_to_tray,
            "followSourceInTree": self.follow_source_in_tree,
            "gitPanel": {
                "treeView": self.git_panel.tree_view,
                "showDirectory": self.git_panel.show_directory,
                "commitInstructions": self.git_panel.commit_instructions,
                "commitModel": self.git_panel.commit_model.as_ref().map(|(provider, id)| json!({"provider": provider, "id": id})),
            },
            "automaticUpdates": self.automatic_updates,
            "showUpdateNotices": self.show_update_notices,
            "updateNetwork": {
                "strictSecurityMode": self.update_network.strict_security_mode(),
                "caBundleFile": self.update_network.ca_bundle_file(),
                "proxy": self.update_network.proxy().unwrap_or_default(),
                "cdn": self.update_network.cdn().unwrap_or_default(),
                "githubPrefix": self.update_network.github_prefix().unwrap_or_default(),
                "urls": self.update_network.urls().iter().map(|(key, url)| (key, url.as_str())).collect::<std::collections::BTreeMap<_, _>>(),
            },
            "detachedReview": self.detached_review,
            "notifyFinish": self.notify_finish,
            "strictCollaborationSecurity": self.strict_collaboration_security,
            "remoteAccess": self.remote_access,
            "navigation": self.navigation.value(),
            "featureEntries": self.entries.value(),
        })
    }

    pub(super) fn theme_definition(&self) -> &Theme {
        theme::preset(&self.theme)
            .or_else(|| self.custom_themes.get(&self.theme))
            .unwrap_or_else(|| theme::preset("codex").expect("default theme"))
    }

    pub(super) fn message_width(&self, available: f32) -> f32 {
        self.message_width.fit(available)
    }

    pub(super) fn font_size(&self) -> f32 {
        let base = self
            .theme_definition()
            .design
            .as_ref()
            .map_or(16.0, |design| {
                let size = design.typography.message_size - u16::from(self.compact);
                f32::from(size) * design.typography.scale as f32
            });
        base + if self.large_text { 2.0 } else { 0.0 }
    }

    pub(super) fn activity_size(&self) -> f32 {
        self.font_size() - 1.0
    }

    pub(super) fn line_height(&self) -> f32 {
        let ratio = self
            .theme_definition()
            .design
            .as_ref()
            .map_or(if self.compact { 1.55 } else { 1.65 }, |design| {
                design.typography.message_line_height as f32
            });
        self.font_size() * ratio
    }

    pub(super) fn code_size(&self) -> f32 {
        self.theme_definition().design.as_ref().map_or_else(
            || self.font_size() - 3.0,
            |design| f32::from(design.typography.code_size) * design.typography.scale as f32,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    Appearance,
    Notifications,
    Configuration,
    Agents,
    Shortcuts,
    Archives,
    Skills,
    ResourceCatalog,
    PluginManagement,
    ResourceConfiguration,
    DesktopTools,
    ChatIntegrations,
    Collaboration,
    DownloadNetwork,
    About,
}

struct SectionLink {
    section: Section,
    id: &'static str,
    glyph: &'static str,
    labels: (&'static str, &'static str),
    terms: &'static str,
}
type SectionGroup = ((&'static str, &'static str), &'static [SectionLink]);

impl Section {
    const NAVIGATION: [SectionGroup; 3] = [
        (
            ("应用", "App"),
            &[
                SectionLink {
                    section: Self::General,
                    id: "settings-general",
                    glyph: "settings",
                    labels: ("常规", "General"),
                    terms: "general",
                },
                SectionLink {
                    section: Self::Appearance,
                    id: "settings-appearance",
                    glyph: "appearance",
                    labels: ("外观", "Appearance"),
                    terms: "appearance",
                },
                SectionLink {
                    section: Self::Notifications,
                    id: "settings-notifications",
                    glyph: "bell",
                    labels: ("通知", "Notifications"),
                    terms: "notification",
                },
                SectionLink {
                    section: Self::Configuration,
                    id: "settings-configuration",
                    glyph: "code-xml",
                    labels: ("模型", "Models"),
                    terms: "配置 configuration 供应商管理 服务商管理 模型 默认 全局 API 密钥 Base URL provider management key model default",
                },
                SectionLink {
                    section: Self::Agents,
                    id: "settings-agents",
                    glyph: "sparkles",
                    labels: ("智能体", "Agents"),
                    terms: "扩展功能入口 Extension Feature Visibility agent 设置",
                },
                SectionLink {
                    section: Self::Shortcuts,
                    id: "settings-shortcuts",
                    glyph: "keyboard",
                    labels: ("键盘快捷键", "Keyboard Shortcuts"),
                    terms: "快捷键 shortcut keyboard",
                },
                SectionLink {
                    section: Self::Collaboration,
                    id: "settings-collaboration",
                    glyph: "laptop-phone",
                    labels: ("工作协同", "Collaboration"),
                    terms: "节点 地址 局域网 连接 分享 二维码 下载 App Android APK node connection download",
                },
                SectionLink {
                    section: Self::DownloadNetwork,
                    id: "settings-download-network",
                    glyph: "globe",
                    labels: ("下载网络", "Download Network"),
                    terms: "代理 CDN 加速源 镜像 下载网络 gh-proxy GitHub proxy CDN mirror accelerator",
                },
            ],
        ),
        (
            ("数据与隐私", "Data & Privacy"),
            &[SectionLink {
                section: Self::Archives,
                id: "settings-archives",
                glyph: "archive-box",
                labels: ("已归档的聊天", "Archived Chats"),
                terms: "归档 恢复 archive",
            }],
        ),
        (
            ("集成", "Integrations"),
            &[
                SectionLink {
                    section: Self::Skills,
                    id: "settings-skills",
                    glyph: "list-checks",
                    labels: ("技能", "Skills"),
                    terms: "skill",
                },
                SectionLink {
                    section: Self::ResourceCatalog,
                    id: "settings-resource-catalog",
                    glyph: "blocks",
                    labels: ("资源目录", "Resource Catalog"),
                    terms: "技能 扩展 插件 软件包 skill extension package packages plugin",
                },
                SectionLink {
                    section: Self::PluginManagement,
                    id: "settings-plugin-management",
                    glyph: "plug",
                    labels: ("插件管理", "Plugin Management"),
                    terms: "桌面插件 插件设置 显示插件 隐藏插件 卸载插件 desktop plugins settings show hide uninstall",
                },
                SectionLink {
                    section: Self::ResourceConfiguration,
                    id: "settings-conversation-resources",
                    glyph: "folder",
                    labels: ("资源配置", "Resource Configuration"),
                    terms: "项目资源配置 会话资源配置 当前会话能力 管理能力 恢复项目默认 扩展 导入技能 主包 project resource configuration conversation resources capabilities package packages extension import skill",
                },
                SectionLink {
                    section: Self::DesktopTools,
                    id: "settings-desktop-tools",
                    glyph: "terminal-square",
                    labels: ("工具与 MCP", "Tools & MCP"),
                    terms: "桌面工具 Desktop Tools desktop-tools 桌面内置 工具启用 停用 内置动作 workbench actions",
                },
                SectionLink {
                    section: Self::ChatIntegrations,
                    id: "settings-chat-integrations",
                    glyph: "message-circle",
                    labels: ("聊天机器人", "Chatbots"),
                    terms: "接入聊天软件 Chat Integrations 飞书 企业微信 机器人 feishu lark wecom rpi-im-message",
                },
                SectionLink {
                    section: Self::About,
                    id: "settings-about",
                    glyph: "info",
                    labels: ("关于", "About"),
                    terms: "WorkrPi 仓库 捐赠 赞助 支持项目 repositories donate donation sponsor rpi 宿主 路径 可执行文件 host runtime executable path",
                },
            ],
        ),
    ];

    fn label(self, locale: Locale) -> &'static str {
        let entry = Self::NAVIGATION
            .iter()
            .flat_map(|(_, links)| *links)
            .find(|entry| entry.section == self)
            .expect("every settings section has a navigation entry");
        locale.text(entry.labels.0, entry.labels.1)
    }

    fn visible(self) -> bool {
        self != Self::Skills
    }

    fn resource_kinds(self) -> &'static [NativeKind] {
        match self {
            Self::Skills => &[NativeKind::Skill],
            _ => &[],
        }
    }
}

struct FieldDetails {
    section: Section,
    labels: (&'static str, &'static str),
    description: (&'static str, &'static str),
    terms: &'static str,
}

macro_rules! settings_fields {
    ($(
        $(#[$attr:meta])*
        $field:ident {
            section: $section:ident,
            labels: $labels:expr,
            description: $description:expr,
            terms: $terms:expr,
            control: $control:expr $(,)?
        }
    ),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Field {
            $($(#[$attr])* $field),+
        }

        impl Field {
            const ALL: &'static [Self] = &[$($(#[$attr])* Self::$field),+];

            fn details(self) -> &'static FieldDetails {
                match self {
                    $(
                        $(#[$attr])*
                        Self::$field => const {
                            &FieldDetails {
                                section: Section::$section,
                                labels: $labels,
                                description: $description,
                                terms: $terms,
                            }
                        },
                    )+
                }
            }

            fn first_control(self) -> ElementId {
                match self {
                    $($(#[$attr])* Self::$field => ($control).into()),+
                }
            }
        }
    };
}

settings_fields! {
    Language {
        section: General,
        labels: ("界面语言", "Display language"),
        description: (
            "选择桌面工作台的显示语言。",
            "Choose the display language for the desktop workbench.",
        ),
        terms: "语言 多语言 language locale 简体中文 English zh-CN en-US",
        control: ("settings-locale", 0usize),
    },
    AgentBackend {
        section: Agents,
        labels: ("默认智能体", "Default agent"),
        description: (
            "仅影响新对话，已有对话继续使用原智能体。点击路径可更换本机 CLI。",
            "Existing chats keep their agent. Click a path to change the local CLI for new chats.",
        ),
        terms: "默认执行后端 Default agent backend 登录 安装 连接测试 login install test ACP CLI 可执行文件 路径 executable path RPI Claude Codex OpenCode Pi",
        control: ("settings-agent-backend", 0usize),
    },
    Context {
        section: General,
        labels: ("显示上下文窗口使用情况", "Show context window usage"),
        description: (
            "在输入框下方显示当前会话的上下文用量。",
            "Show context usage for the current session below the message composer.",
        ),
        terms: "上下文 context",
        control: "settings-context",
    },
    SessionTabs {
        section: General,
        labels: ("在新标签中打开会话", "Open conversations in new tabs"),
        description: (
            "切换会话时保留当前标签。已打开的会话会直接切换到对应标签。",
            "Keep the current tab when opening another conversation. If it’s already open, switch to its tab.",
        ),
        terms: "会话标签 新标签页 切换会话 conversation session tabs",
        control: "settings-session-tabs",
    },
    ScratchDirectory {
        section: General,
        labels: ("临时对话目录", "Scratch Conversation Directory"),
        description: (
            "本机新对话和使用帮助时建议使用的临时项目目录。已有会话继续使用原目录。",
            "Default scratch project folder for new local conversations and Help. Existing conversations keep their original folder.",
        ),
        terms: "临时目录 临时项目 会话存储 scratch temporary folder storage directory",
        control: "settings-scratch-directory",
    },
    ProjectGrouping {
        section: General,
        labels: ("项目列表显示", "Project list layout"),
        description: (
            "调整侧栏项目列表的排列方式。",
            "Choose how projects are arranged in the sidebar.",
        ),
        terms: "项目 分组 平铺 project",
        control: "settings-projects-grouped",
    },
    CloseToTray {
        section: General,
        labels: if cfg!(target_os = "linux") {
            ("关闭窗口时最小化", "Minimize on close")
        } else {
            ("关闭窗口时最小化到托盘", "Minimize to tray on close")
        },
        description: if cfg!(target_os = "macos") {
            ("关闭窗口后继续在后台运行，可从菜单栏恢复窗口或退出。", "Keep running in the background. Restore the window or quit from the menu bar.")
        } else if cfg!(target_os = "linux") {
            ("关闭窗口后继续在后台运行，可从任务栏或窗口切换器恢复。", "Keep running in the background. Restore the window from the taskbar or window switcher.")
        } else {
            ("关闭窗口后继续在后台运行，可从托盘恢复窗口或退出。", "Keep running in the background. Restore the window or quit from the system tray.")
        },
        terms: "关闭窗口 最小化 系统托盘 关闭到托盘 close to tray minimize on close system tray",
        control: "settings-close-to-tray",
    },
    BackgroundMode {
        section: General,
        labels: ("后台模式", "Background Mode"),
        description: (
            "用手机或浏览器连接本机。隐藏桌面窗口后，当前任务继续运行。",
            "Connect from your phone or browser. Current tasks continue after the desktop is hidden.",
        ),
        terms: "后台模式 无头 菜单栏 系统托盘 扫码 background headless menu bar system tray",
        control: "settings-background-mode",
    },
    Color {
        section: Appearance,
        labels: ("颜色模式", "Color mode"),
        description: (
            "跟随系统时，工作台会随系统外观自动切换。",
            "Follow the system appearance or select a fixed color mode.",
        ),
        terms: "跟随系统 浅色 深色 暗色 黑暗 夜间 dark light system",
        control: "settings-system",
    },
    Theme {
        section: Appearance,
        labels: ("主题方案", "Theme"),
        description: (
            "主题会立即应用。可将当前主题导出为 JSON，也可导入自己的主题。",
            "Themes apply immediately. Import a theme or export the current one as JSON.",
        ),
        terms: "配色 色板 导入主题 导出主题 theme color import export",
        control: ("settings-preset", 0usize),
    },
    UserAvatar {
        section: Appearance,
        labels: ("用户头像", "User avatar"),
        description: (
            "在你发送的消息旁显示。",
            "Show next to messages you send.",
        ),
        terms: "头像 我的 自定义 avatar user profile picture",
        control: AvatarRole::User.switch_id(),
    },
    AssistantAvatar {
        section: Appearance,
        labels: ("RPI 回复头像", "RPI reply avatar"),
        description: (
            "在 RPI 的回复旁显示。",
            "Show next to replies from RPI.",
        ),
        terms: "头像 助手 回复 AI 自定义 avatar assistant profile picture",
        control: AvatarRole::Assistant.switch_id(),
    },
    RpiHost {
        section: Agents,
        labels: ("Host 模式", "Host Mode"),
        description: ("管理 RPI 会话宿主。", "Manage the RPI session host."),
        terms: "RPI 宿主 域名称 最大会话数 闲置超时 area native-host",
        control: ("agent-install-guide", 0usize),
    },
    McpServers {
        section: DesktopTools,
        labels: ("MCP 服务器", "MCP Servers"),
        description: ("配置本机 MCP 服务器。", "Configure local MCP servers."),
        terms: "Streamable HTTP URL rpi-mcp-adapter mcp.json",
        control: "tools-mcp",
    },
    GoalShortcut {
        section: General,
        labels: (Entry::Goal.label(Locale::ZhCn), Entry::Goal.label(Locale::EnUs)),
        description: ("在侧栏显示目标模式的安装和使用指引。", "Show Goal Mode setup and usage in the sidebar."),
        terms: "快捷入口 功能开关 侧栏 Quick Access rpi-goal shortcut sidebar",
        control: Entry::Goal.key(),
    },
    GitShortcut {
        section: General,
        labels: (Entry::Git.label(Locale::ZhCn), Entry::Git.label(Locale::EnUs)),
        description: ("在本机项目的变更面板中显示 Git 快捷操作。", "Show Git actions in the Changes panel of local projects."),
        terms: "快捷入口 功能开关 Quick Access git shortcut",
        control: Entry::Git.key(),
    },
    CollaborationShortcut {
        section: General,
        labels: (Entry::Collaboration.label(Locale::ZhCn), Entry::Collaboration.label(Locale::EnUs)),
        description: (
            "在桌面侧栏和窄窗导航中显示工作协同快捷入口。",
            "Show the Collaboration shortcut in the sidebar and compact navigation.",
        ),
        terms: "侧栏 工作协作 Quick Access shortcut sidebar",
        control: Entry::Collaboration.key(),
    },
    DeviceName {
        section: Collaboration,
        labels: ("设备名称", "Device Name"),
        description: (
            "附近设备查找本机时显示的名称。留空时显示节点地址。",
            "The name shown when nearby devices find this computer. Leave it blank to show the node address.",
        ),
        terms: "设备别名 节点名称 附近节点 device alias hostname nearby",
        control: "edit-device-name",
    },
    LocalSharing {
        section: Collaboration,
        labels: ("本机共享设置", "Local Sharing Settings"),
        description: ("管理其他设备对本机的访问。", "Manage access to this computer from other devices."),
        terms: "共享 节点访问 sharing access",
        control: "refresh-local-sharing",
    },
    QuickPhoneLogin {
        section: Collaboration,
        labels: ("显示本机二维码", "Show QR Code"),
        description: ("用手机 WorkrPi 扫码登录本机。", "Scan with WorkrPi on your phone to sign in."),
        terms: "手机扫码登录 扫码授权 二维码 手机连接 phone show login qr code",
        control: "show-local-qr",
    },
    NearbyDiscovery {
        section: Collaboration,
        labels: ("允许在局域网被发现", "Allow Discovery on Local Network"),
        description: (
            "开启「允许 WorkrPi 连接」后，同一局域网中的设备才能发现本机。",
            "Devices on the local network can discover this computer when WorkrPi connections are allowed.",
        ),
        terms: "发现附近节点 附近节点 局域网发现 nearby discovery",
        control: "node.discovery.write",
    },
    RemoteDiscovery {
        section: Collaboration,
        labels: ("外网发现", "Remote Discovery"),
        description: ("管理手机跨网配对和自动重连。", "Manage remote pairing and automatic reconnection for phones."),
        terms: "外网发现 跨网配对 自动重连 异地发现 绑定设备 远程连接 EasyTier Android iOS bind device",
        control: "remote-discovery",
    },
    StrictSecurityMode {
        section: Collaboration,
        labels: ("严格安全模式", "Strict Security Mode"),
        description: (
            "本机下载只信任指定 CA。证书校验失败时拒绝连接。",
            "Local downloads trust only the selected CA. Certificate failures block the connection.",
        ),
        terms: "证书 CA PEM TLS HTTPS 拦截 中间人 certificate interception",
        control: "strict-security-mode",
    },
    SharingSecurity {
        section: Collaboration,
        labels: ("登录与安全", "Sign-in and Security"),
        description: ("共享密码、两步验证和证书指纹。", "Shared password, two-factor authentication and certificate fingerprint."),
        terms: "2fa totp 验证器 共享密码 登录 验证码 证书指纹 password authenticator certificate",
        control: "set-sharing-password",
    },
    WebEntry {
        section: Collaboration,
        labels: ("Web 访问", "Web Access"),
        description: (
            "通过浏览器访问工作台。",
            "Access the workbench from a browser.",
        ),
        terms: "外部访问入口 浏览器访问 信任域名 监听端口 external access browser trusted domains port",
        control: "web-access-settings",
    },
    Layout {
        section: Appearance,
        labels: ("消息布局", "Message layout"),
        description: (
            "在适合长文阅读的布局与经典聊天布局间切换。",
            "Switch between a reading layout and a classic chat layout.",
        ),
        terms: "经典 阅读 layout",
        control: ("settings-layout", 0usize),
    },
    MessageWidth {
        section: Appearance,
        labels: ("消息区域宽度", "Message width"),
        description: (
            "调整对话中消息和输入框的宽度。",
            "Adjust the width of messages and the composer.",
        ),
        terms: "消息宽度 聊天宽度 对话宽度 chat conversation width",
        control: ("settings-message-width", 0usize),
    },
    FontSize {
        section: Appearance,
        labels: ("消息字号", "Message font size"),
        description: (
            "调整聊天正文、思考过程和工具输出的字号。",
            "Adjust the font size of messages, reasoning, and tool output.",
        ),
        terms: "字体 文字 大小 font size",
        control: ("settings-font-size", 0usize),
    },
    Density {
        section: Appearance,
        labels: ("阅读密度", "Reading density"),
        description: (
            "调整消息的行距。",
            "Adjust the line spacing of messages.",
        ),
        terms: "行距 舒适 紧凑 density",
        control: ("settings-density", 0usize),
    },
    ToolActivity {
        section: Appearance,
        labels: ("工具活动展示", "Tool activity"),
        description: (
            "「分组摘要」默认收起思考过程和工具活动。点击各自的标题可单独展开或收起。",
            "Grouped mode collapses reasoning and tool activity by default. Click either heading to expand or collapse it independently.",
        ),
        terms: "思考 工具调用 分组摘要 全部展开 tool activity",
        control: ("settings-tool-activity", 0usize),
    },
    GitTreeView {
        section: Appearance,
        labels: ("使用树形视图", "Use tree view"),
        description: (
            "在 Git 面板中按目录展开更改的文件。关闭后显示平铺列表。",
            "Group changed files by directory in the Git panel. Turn off for a flat list.",
        ),
        terms: "Git 更改 文件树 git panel tree view flat list",
        control: "settings-git-tree-view",
    },
    GitShowDirectory {
        section: Appearance,
        labels: ("在平铺列表中显示目录", "Show directories in the flat list"),
        description: (
            "在 Git 面板的平铺列表中，在文件名旁显示目录路径。",
            "Show the directory path beside each filename in the Git panel’s flat list.",
        ),
        terms: "Git 更改 目录路径 git panel show directory path",
        control: "settings-git-show-directory",
    },
    GitCommitInstructions {
        section: Appearance,
        labels: ("提交草稿指令", "Commit draft instructions"),
        description: ("为生成的提交信息指定语言、格式或写作要求。", "Set the language, format, or style for generated commit messages."),
        terms: "Git 面板 提示词 提交信息 自定义 git panel commit message prompt instructions",
        control: "settings-git-instructions",
    },
    GitCommitModel {
        section: Appearance,
        labels: ("提交草稿模型", "Commit draft model"),
        description: ("跟随会话模型，或为提交草稿指定模型。会话没有模型时使用默认模型。", "Follow the session model or choose a model for commit drafts. With no session model, Follow uses the default."),
        terms: "Git 面板 拟稿模型 提交信息 git panel commit message draft model",
        control: "settings-git-model",
    },
    CodeNumbers {
        section: Appearance,
        labels: ("代码行号", "Code line numbers"),
        description: (
            "在聊天的代码块中显示行号。",
            "Show line numbers in chat code blocks.",
        ),
        terms: "代码块 line numbers",
        control: "settings-code-numbers",
    },
    WrapCode {
        section: Appearance,
        labels: ("代码块自动换行", "Wrap code blocks"),
        description: (
            "让消息代码块和工具输出中的长行自动换行。关闭后可以横向滚动。",
            "Wrap long lines in message code blocks and tool output. Turn off to scroll horizontally.",
        ),
        terms: "代码块 自动换行 横向滚动 code wrap horizontal scroll",
        control: "settings-wrap-code",
    },
    NotifyFinish {
        section: Notifications,
        labels: ("会话完成与审批通知", "Session completion and approval notifications"),
        description: (
            "会话完成、失败或等待你处理时，在工作台内显示提示。切到后台后发送系统通知。",
            "Show alerts in the workbench when a session finishes, fails or needs your input. Send a system notification in the background.",
        ),
        terms: "会话完成通知 完成提醒 任务结果与审批提醒 失败 停止 问题 回复 task and approval alerts finish question reply",
        control: "settings-notify-finish",
    },
    TestNotification {
        section: Notifications,
        labels: ("测试系统通知", "Test system notifications"),
        description: (
            "发送一条测试通知，不会改变提醒开关。若未看到通知，请检查系统通知权限和勿扰模式。",
            "Send a test without changing your alert preferences. If it doesn't appear, check notification permissions and Do Not Disturb.",
        ),
        terms: "通知 权限 测试 notification permission test",
        control: "settings-test-notification",
    },
    UpdateNotices {
        section: Notifications,
        labels: ("显示更新提示", "Show update notices"),
        description: (
            "有应用或 rpi 宿主更新时，在侧栏的 WorkrPi 名称旁显示提示。",
            "Show an arrow beside WorkrPi in the sidebar when the app or rpi host has an update.",
        ),
        terms: "更新提醒 桌面更新通知 update alert notification",
        control: "settings-show-update-notices",
    },
    SettingsFile {
        section: General,
        labels: ("高级编辑", "Advanced Edit"),
        description: (
            "在工作台内编辑本机设置，保存后立即生效。",
            "Edit local settings in the workbench. Changes apply when saved.",
        ),
        terms: "高级设置 设置文件 自定义编辑配置文件 编辑设置 JSON settings file settings.json",
        control: "settings-advanced-edit",
    },
    AppUpdate {
        section: About,
        labels: ("应用更新", "App updates"),
        description: (
            "后台检查并下载稳定版更新，重启前由你确认。",
            "Check for and download stable updates. Confirm before restarting.",
        ),
        terms: "自动更新 更新日志 检查 下载 安装 重启 版本 update version changelog",
        control: "settings-changelog",
    },
    HostUpdate {
        section: About,
        labels: ("宿主更新", "Host updates"),
        description: (
            "检查本机 rpi 宿主更新。新会话自动使用已安装的版本。",
            "Check for local rpi host updates. New conversations use the installed version.",
        ),
        terms: "rpi 宿主 路径 rpi host runtime path",
        control: "settings-install-host-update",
    },
}

impl Field {
    fn label(self, locale: Locale) -> &'static str {
        let (chinese, english) = self.details().labels;
        locale.text(chinese, english)
    }

    fn description(self, locale: Locale) -> &'static str {
        let (chinese, english) = self.details().description;
        locale.text(chinese, english)
    }
}

#[derive(Clone, Copy)]
struct Destination {
    section: Section,
    field: Option<Field>,
}

fn search_destinations(query: &str) -> Vec<Destination> {
    let query = query.to_lowercase();
    let matches = |labels: [&str; 2], terms: &str| {
        let [chinese, english] = labels.map(str::to_lowercase);
        let terms = terms.to_lowercase();
        query
            .split_whitespace()
            .all(|word| chinese.contains(word) || english.contains(word) || terms.contains(word))
    };
    let mut results = Vec::new();
    for entry in Section::NAVIGATION.iter().flat_map(|(_, links)| *links) {
        let section = entry.section;
        if matches([entry.labels.0, entry.labels.1], entry.terms) {
            results.push(Destination {
                section,
                field: None,
            });
        }
        results.extend(Field::ALL.iter().copied().filter_map(|field| {
            let details = field.details();
            (details.section == section
                && (matches([details.labels.0, details.labels.1], details.terms)
                    || (field == Field::Theme
                        && theme::presets()
                            .iter()
                            .any(|theme| matches([&theme.name, ""], &theme.id)))))
            .then_some(Destination {
                section,
                field: Some(field),
            })
        }));
    }
    let exact = |labels: [&str; 2]| labels.iter().any(|label| label.to_lowercase() == query);
    results.sort_by_key(|destination| match destination.field {
        Some(field) if exact(Locale::OPTIONS.map(|locale| field.label(locale))) => 0,
        None if exact(Locale::OPTIONS.map(|locale| destination.section.label(locale))) => 0,
        Some(_) => 1,
        None => 2,
    });
    results
}

struct SettingsRow(Option<Field>, AnyElement);

#[derive(Default)]
enum SaveStatus {
    #[default]
    Idle,
    Saved,
    Reloaded,
    Failed,
}

struct JsonDraft {
    original: String,
    status: Option<io::Result<()>>,
}

pub(super) struct Panel {
    pub(super) open: bool,
    pub(super) json_open: bool,
    pub(super) json_focus: FocusHandle,
    pub(super) json_input: Buffer,
    pub(super) json_layout: Option<Layout>,
    json_draft: Option<JsonDraft>,
    section: Section,
    dialog_focus: FocusHandle,
    end_focus: FocusHandle,
    close_focus: FocusHandle,
    compact: bool,
    form_open: bool,
    browse: bool,
    browse_focus: FocusHandle,
    navigation_focus: Vec<(Section, usize, FocusHandle)>,
    navigation_container: FocusHandle,
    navigation_scroll: ScrollHandle,
    search_focus: Vec<FocusHandle>,
    search_results: Vec<Destination>,
    search_scroll: ScrollHandle,
    last_query: String,
    install_for: Option<Integration>,
    title_focus: FocusHandle,
    content_focus: FocusHandle,
    row_focus: Vec<(Field, FocusHandle)>,
    focus_rows: Vec<(usize, FocusHandle)>,
    target: Option<Field>,
    target_focus: FocusHandle,
    reveal: bool,
    pub(super) content_scroll: ScrollHandle,
    selected_desktop_actions: std::collections::BTreeSet<&'static str>,
    save_status: SaveStatus,
    notification_check: Option<Task<()>>,
    notification_status: Option<Delivery>,
    scratch_directory_picker: Option<Task<()>>,
    git_draft: git_draft::Controls,
    agent_backends: Result<Vec<AgentBackendOption>, String>,
    agent_backends_request: Option<Task<()>>,
    choosing_agent_cli: Option<&'static str>,
    agent_install_guide: Option<&'static str>,
    agent_install: Option<(&'static str, agent_cli::InstallStatus)>,
    agent_cli_error: Option<String>,
    setup: agent_cli::Setup,
    download_security: download_security::Controls,
    pub(super) update_network_form: Option<version_controls::NetworkForm>,
    file: SettingsFile,
    _file_watcher: Option<Task<()>>,
    file_open_error: Option<String>,
    appearance_dirty: bool,
    theme_files: ThemeFiles,
    avatar_picker: AvatarPicker,
}

impl Panel {
    pub(super) fn new(cx: &Context<Shell>) -> (Self, Preferences) {
        let (file, preferences) = SettingsFile::load(Preferences::path());
        let watcher = file.path.clone().map(|path| {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |shell, cx| {
                loop {
                    executor.timer(Duration::from_secs(1)).await;
                    let Ok(revision) = shell.update(cx, |shell, _| shell.settings.file.revision)
                    else {
                        break;
                    };
                    let path = path.clone();
                    let read = executor
                        .spawn(async move { SettingsFile::read(&path) })
                        .await;
                    if shell
                        .update(cx, |shell, cx| {
                            if shell.settings.file.revision == revision {
                                shell.reload_settings_file(read, cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        let panel = Self {
            open: false,
            json_open: false,
            json_focus: cx.focus_handle(),
            json_input: Buffer::default(),
            json_layout: None,
            json_draft: None,
            section: Section::General,
            dialog_focus: cx.focus_handle(),
            end_focus: cx.focus_handle(),
            close_focus: cx.focus_handle().tab_stop(true),
            compact: false,
            form_open: false,
            browse: false,
            browse_focus: cx.focus_handle().tab_stop(true),
            navigation_focus: Section::NAVIGATION
                .into_iter()
                .flat_map(|(_, links)| std::iter::once(None).chain(links.iter().map(Some)))
                .enumerate()
                .filter_map(|(index, link)| {
                    link.map(|entry| (entry.section, index, cx.focus_handle().tab_stop(true)))
                })
                .collect(),
            navigation_container: cx.focus_handle(),
            navigation_scroll: ScrollHandle::new(),
            search_focus: Vec::new(),
            search_results: Vec::new(),
            search_scroll: ScrollHandle::new(),
            last_query: String::new(),
            install_for: None,
            title_focus: cx.focus_handle(),
            content_focus: cx.focus_handle(),
            row_focus: Field::ALL
                .iter()
                .map(|&field| (field, cx.focus_handle()))
                .collect(),
            focus_rows: Vec::new(),
            target: None,
            target_focus: cx.focus_handle().tab_stop(true),
            reveal: false,
            content_scroll: ScrollHandle::new(),
            selected_desktop_actions: Default::default(),
            save_status: SaveStatus::Idle,
            notification_check: None,
            notification_status: None,
            scratch_directory_picker: None,
            git_draft: Default::default(),
            agent_backends: Ok(Vec::new()),
            agent_backends_request: None,
            choosing_agent_cli: None,
            agent_install_guide: None,
            agent_install: None,
            agent_cli_error: None,
            setup: Default::default(),
            download_security: Default::default(),
            update_network_form: None,
            file,
            _file_watcher: watcher,
            file_open_error: None,
            appearance_dirty: false,
            theme_files: ThemeFiles::default(),
            avatar_picker: AvatarPicker::default(),
        };
        (panel, preferences)
    }

    fn update_search(&mut self, query: &str, plugin_matches: usize, cx: &Context<Shell>) {
        if self.last_query != query {
            self.last_query = query.to_owned();
            self.search_results = if query.is_empty() {
                Vec::new()
            } else {
                search_destinations(query)
                    .into_iter()
                    .filter(|result| result.section.visible())
                    .collect()
            };
            self.search_scroll.set_offset(point(px(0.0), px(0.0)));
        }
        self.search_focus
            .resize_with(self.search_results.len() + plugin_matches, || {
                cx.focus_handle().tab_stop(true)
            });
    }

    fn reveal_section(&self) {
        if let Some((_, index, _)) = self
            .navigation_focus
            .iter()
            .find(|(section, _, _)| *section == self.section)
        {
            self.navigation_scroll.scroll_to_item(*index);
        }
    }

    fn tab(&self, backwards: bool, window: &mut Window, cx: &Context<Shell>) {
        if backwards {
            window.focus_prev();
        } else {
            window.focus_next();
        }
        if !self.dialog_focus.contains_focused(window, cx) {
            if backwards {
                // Start just after the dialog's last visible control.
                self.end_focus.focus(window);
                window.focus_prev();
            } else if self.dialog_focus.contains(&self.browse_focus, window) {
                self.browse_focus.focus(window);
            } else {
                self.close_focus.focus(window);
            }
        }
        self.reveal_focus(window, cx);
    }

    fn reveal_focus(&self, window: &Window, cx: &Context<Shell>) {
        if let Some(index) = self
            .search_focus
            .iter()
            .position(|focus| focus.is_focused(window))
        {
            self.search_scroll.scroll_to_item(index);
        } else if let Some((_, index, _)) = self
            .navigation_focus
            .iter()
            .find(|(_, _, focus)| focus.is_focused(window))
        {
            self.navigation_scroll.scroll_to_item(*index);
        } else if let Some((index, _)) = self
            .focus_rows
            .iter()
            .find(|(_, focus)| focus.contains_focused(window, cx))
        {
            self.content_scroll.scroll_to_item(*index);
        }
    }
}

const SETTINGS_CONTEXT: &str = "WorkrPiSettings";
gpui::actions!(workbench, [NextSettingsControl, PreviousSettingsControl]);

impl Shell {
    pub(crate) fn bind_settings_keys(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("tab", NextSettingsControl, Some(SETTINGS_CONTEXT)),
            KeyBinding::new("shift-tab", PreviousSettingsControl, Some(SETTINGS_CONTEXT)),
        ]);
    }

    fn move_settings_focus(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(scope) = self.active_settings_modal_focus() {
            cycle_dialog_focus(scope, backwards, window, cx);
        } else {
            self.settings.tab(backwards, window, cx);
            self.reveal_resource_focus(window);
        }
        self.provider_settings.reveal_focus.set(true);
        cx.notify();
    }

    pub(crate) fn automatic_updates(&self) -> bool {
        self.preferences.automatic_updates
    }

    pub(super) fn configured_link(&self, key: &str) -> Option<String> {
        self.download_network()
            .url(key)
            .ok()
            .flatten()
            .map(|url| url.into())
    }

    pub(super) fn configured_link_action(
        &self,
        key: &str,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let url = self.configured_link(key);
        move |_, _, cx| {
            if let Some(url) = &url {
                cx.open_url(url);
            }
        }
    }

    pub(super) fn download_network(&self) -> &NetworkSettings {
        &self.preferences.update_network
    }

    pub(crate) fn sync_update_network(&self, cx: &mut Context<Self>) {
        Updates::set_network(self.preferences.update_network.clone(), cx);
    }

    pub(super) fn apply_appearance(&mut self, appearance: WindowAppearance, force: bool) {
        let dark = match self.preferences.color {
            ColorMode::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
            ColorMode::Light => false,
            ColorMode::Dark => true,
        };
        let dirty = std::mem::take(&mut self.settings.appearance_dirty);
        if force || dirty || self.dark != dark {
            self.dark = dark;
            self.palette = Palette::from_theme(
                self.preferences.theme_definition(),
                dark,
                self.preferences.compact,
            );
        }
    }

    pub(super) fn save_preferences(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.save_device_preferences();
        self.apply_appearance(window.appearance(), true);
        cx.notify();
    }

    pub(super) fn save_device_preferences(&mut self) {
        self.settings.save_status = match self.settings.file.save(&mut self.preferences) {
            Ok(()) => {
                self.device_preferences_changed();
                if self.settings.open {
                    SaveStatus::Saved
                } else {
                    SaveStatus::Idle
                }
            }
            Err(_) => SaveStatus::Failed,
        };
    }

    pub(super) fn device_preferences_save_failed(&self) -> bool {
        matches!(self.settings.save_status, SaveStatus::Failed)
    }

    pub(super) fn reload_device_preferences(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = &self.settings.file.path {
            self.reload_settings_file(SettingsFile::read(path), cx);
        }
    }

    fn reload_settings_file(
        &mut self,
        read: std::io::Result<Option<Vec<u8>>>,
        cx: &mut Context<Self>,
    ) {
        let git_enabled = self.preferences.entries.shows(Entry::Git);
        let network = self.preferences.update_network.clone();
        let cli_paths = self.preferences.agent_cli_paths.clone();
        if !self.settings.file.reload(read, &mut self.preferences) {
            return;
        }
        if self.settings.file.problem.is_none() {
            if self.preferences.update_network != network {
                self.settings.update_network_form = None;
            }
            self.device_preferences_changed();
            if git_enabled != self.preferences.entries.shows(Entry::Git) {
                self.reset_project_files(cx);
            }
            self.sync_update_network(cx);
            Updates::set_automatic(self.preferences.automatic_updates, cx);
            if self.preferences.agent_cli_paths != cli_paths {
                self.settings.setup = Default::default();
                self.read_agent_backends(cx);
            }
            if !self.settings.file.has_pending_changes(&self.preferences) {
                self.settings.save_status = if self.settings.open {
                    SaveStatus::Reloaded
                } else {
                    SaveStatus::Idle
                };
            }
        }
        cx.notify();
    }

    fn device_preferences_changed(&mut self) {
        if self.preferences.forget_closed_webpages {
            self.browser.forget_closed_pages();
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        if self.window_active {
            self.update_tray_menu();
        }
        self.settings.appearance_dirty = true;
        if !self.preferences.notify_finish {
            self.finish_notice = None;
            self.clear_session_alert();
        }
    }

    pub(super) fn edit_settings_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.open {
            self.settings.section = Section::General;
            self.open_settings(window, cx);
        }
        if self.settings.open {
            self.select_settings_destination(
                Destination {
                    section: Section::General,
                    field: Some(Field::SettingsFile),
                },
                window,
                cx,
            );
        }
    }

    fn open_settings_json_editor(&mut self) {
        let has_draft = self
            .settings
            .json_draft
            .as_ref()
            .is_some_and(|draft| draft.original != self.settings.json_input.text);
        if !has_draft && let Err(error) = self.load_json_draft() {
            self.settings.file_open_error = Some(error.to_string());
            return;
        }
        self.settings.file_open_error = None;
        self.settings.json_open = true;
        self.show_settings_form();
    }

    fn load_json_draft(&mut self) -> io::Result<()> {
        let path = self.settings.file.open(&self.preferences)?;
        let bytes = SettingsFile::read(&path)?.ok_or(io::ErrorKind::NotFound)?;
        let original = String::from_utf8(bytes).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "设置文件必须使用 UTF-8 编码。")
        })?;
        let mut input = Buffer::default();
        input.text.clone_from(&original);
        self.settings.json_input = input;
        self.settings.json_layout = None;
        self.settings.json_draft = Some(JsonDraft {
            original,
            status: None,
        });
        Ok(())
    }

    fn save_settings_json(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.settings.json_open || !self.settings.json_input.is_committed() {
            return;
        }
        let Some(draft) = &mut self.settings.json_draft else {
            return;
        };
        let text = &self.settings.json_input.text;
        if draft.original == *text {
            return;
        }
        let result = self
            .settings
            .file
            .save_text(draft.original.as_bytes(), text.as_bytes());
        let written = result.is_ok().then(|| text.as_bytes().to_vec());
        draft.status = Some(result);
        if let Some(bytes) = written {
            draft.original.clone_from(text);
            self.reload_settings_file(Ok(Some(bytes)), cx);
            self.apply_appearance(window.appearance(), true);
        }
        cx.notify();
    }

    fn close_settings_json(&mut self) {
        self.settings.json_open = false;
        self.settings.json_input.finish_composition();
        self.settings.json_layout = None;
        self.composer.inputs.end_drag();
    }

    pub(super) fn open_git_layout_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
        if self.settings.open {
            self.select_settings_destination(
                Destination {
                    section: Section::Appearance,
                    field: Some(Field::GitTreeView),
                },
                window,
                cx,
            );
        }
    }

    pub(super) fn open_feature_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.navigation_keyboard_enabled() {
            return;
        }
        self.dismiss_drawer(window);
        self.settings.section = Section::General;
        self.open_settings(window, cx);
        self.select_settings_destination(Integration::Goal.destination(), window, cx);
    }

    pub(super) fn read_collaboration_status(&mut self, cx: &mut Context<Self>) {
        self.check_node_client(cx);
        self.refresh_local_sharing(None, cx);
        self.check_web_extension(cx);
    }

    pub(super) fn collaboration_settings_open(&self) -> bool {
        self.settings.open && self.settings.section == Section::Collaboration
    }

    pub(super) fn open_collaboration_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.section = Section::Collaboration;
        self.open_settings(window, cx);
        self.settings.browse = false;
        self.focus_settings_title(window);
        cx.notify();
    }

    pub(super) fn open_local_sharing_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_collaboration_settings(window, cx);
        self.select_settings_destination(
            Destination {
                section: Section::Collaboration,
                field: Some(Field::LocalSharing),
            },
            window,
            cx,
        );
    }

    pub(crate) fn open_connection_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_collaboration_settings(window, cx);
        self.show_node_connection(None, window, cx);
    }

    pub(super) fn settings_connection_prompt(
        &self,
        message: &'static str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let reconnect = match &self.node {
            Some(node) if node.is_local() || self.remote_online() => return None,
            Some(_) => self.collaboration_address().is_some(),
            None => false,
        };
        let label = if reconnect {
            self.tr("重新连接", "Reconnect")
        } else {
            self.tr("连接节点", "Connect to Node")
        };
        Some(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_3()
                .child(self.text(message, 13., self.palette.muted))
                .child(
                    self.dialog_button("connect-settings-node", label, true, true)
                        .h(self.settings_action_height())
                        .tab_index(0)
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            if reconnect {
                                shell.open_node_reconnect(cx.entity(), window, cx);
                            } else {
                                shell.show_node_connection(None, window, cx);
                            }
                        })),
                ),
        )
    }

    pub(super) fn resume_node_settings(
        &mut self,
        target: Option<gpui::Entity<Shell>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let section = self.settings.section;
        if !matches!(
            section,
            Section::Configuration | Section::ResourceConfiguration
        ) {
            return;
        }
        if let Some(target) = target {
            // Each node has its own shell. Reopen the same page on the connected node.
            super::workbench::Workbench::switch_to(target, window, cx, move |shell, window, cx| {
                if !shell.settings.open {
                    shell.settings.section = section;
                    shell.settings.browse = false;
                    shell.open_settings(window, cx);
                    shell.focus_settings_title(window);
                } else if !shell.settings_form_open()
                    && !shell.resource_catalog_form_open()
                    && shell.active_settings_modal_focus().is_none()
                {
                    shell.select_settings_destination(
                        Destination {
                            section,
                            field: None,
                        },
                        window,
                        cx,
                    );
                }
            });
        } else if section == Section::Configuration {
            self.refresh_open_provider_catalog(cx);
        } else {
            self.prepare_settings_resources(window, cx);
        }
    }

    pub(super) fn model_settings_open(&self) -> bool {
        self.settings.open && self.settings.section == Section::Configuration
    }

    pub(super) fn open_provider_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.browse = false;
        self.settings.section = Section::Configuration;
        self.settings
            .content_scroll
            .set_offset(point(px(0.0), px(0.0)));
        self.open_settings(window, cx);
    }

    pub(super) fn open_discovery_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The editor has already closed and prepared its target and resource
        // type. Keep them while selecting the destination and loading the catalog.
        self.settings.section = Section::ResourceCatalog;
        self.select_settings_destination(
            Destination {
                section: Section::ResourceCatalog,
                field: None,
            },
            window,
            cx,
        );
    }

    pub(super) fn open_resource_catalog_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.navigation_keyboard_enabled() || self.composer_is_marked() {
            return;
        }
        self.dismiss_drawer(window);
        self.settings.section = Section::ResourceCatalog;
        self.open_settings(window, cx);
        self.settings.browse = false;
        self.focus_settings_title(window);
        cx.notify();
    }

    pub(super) fn open_project_resource_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.open {
            self.select_settings_destination(
                Destination {
                    section: Section::ResourceConfiguration,
                    field: None,
                },
                window,
                cx,
            );
        } else {
            if !self.navigation_keyboard_enabled() {
                return;
            }
            self.dismiss_drawer(window);
            self.settings.section = Section::ResourceConfiguration;
            self.open_settings(window, cx);
            self.settings.browse = false;
            self.focus_settings_title(window);
            cx.notify();
        }
    }

    fn prepare_settings_resources(&mut self, window: &Window, cx: &mut Context<Self>) {
        let scroll = self.settings.content_scroll.clone();
        match self.settings.section {
            Section::ResourceCatalog => match self.settings.install_for {
                Some(integration) => {
                    self.open_extension_catalog(integration.package(), scroll, window, cx)
                }
                None => self.open_resource_catalog(Some(scroll), true, cx),
            },
            Section::ResourceConfiguration => self.prepare_resource_configuration(scroll),
            section if !section.resource_kinds().is_empty() => self.read_resource_catalog(cx),
            _ => (),
        }
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.open || !self.navigation_keyboard_enabled() {
            return;
        }
        self.close_sidebar_display();
        self.close_resource_catalog();
        self.navigation.project_menu = None;
        self.close_session_filter_menu();
        self.composer.welcome_project_picker = false;
        self.drafts.finish_composition(self.draft_key());
        self.composer.config.close_menu();
        self.composer.inputs.end_drag();
        self.browser.restore_composer_focus();
        self.settings.open = true;
        self.settings
            .content_scroll
            .set_offset(point(px(0.0), px(0.0)));
        self.settings.reveal_section();
        if self.settings.section == Section::Archives {
            self.read_session_management_capabilities(cx);
        }
        if self.settings.section == Section::Collaboration {
            self.select_collaboration_page(super::collaboration::Page::Home, cx);
            self.read_connection_history();
            self.read_collaboration_status(cx);
        }
        self.prepare_settings_resources(window, cx);
        if self.settings.section == Section::Configuration {
            self.read_provider_catalog(cx);
        }
        self.read_integration_settings(cx);
        self.settings.compact = window.viewport_size().width <= px(super::COMPACT_NAVIGATION_WIDTH);
        if self.settings.compact {
            self.settings.browse_focus.focus(window);
        } else {
            self.search.focus.focus(window);
        }
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.provider_settings.editing() {
            self.cancel_provider_edit(window, cx);
            return;
        }
        if self.confirm_network_close(window, cx) {
            return;
        }
        self.reset_node_connection();
        self.reset_node_share();
        self.reset_collaboration_modal();
        self.stop_nearby_discovery();
        self.reset_rpi_host_modal();
        if !self.close_resource_catalog() {
            self.reset_resource_catalog();
        }
        self.provider_settings.leave();
        self.chat_integrations = Default::default();
        self.mcp_settings.leave(cx);
        self.plugin_ui.settings = None;
        self.settings.open = false;
        self.agent_navigation = None;
        self.settings.install_for = None;
        self.settings.git_draft = Default::default();
        self.settings.selected_desktop_actions.clear();
        self.settings.agent_backends_request = None;
        self.settings.browse = false;
        self.settings.target = None;
        self.settings.reveal = false;
        self.settings.update_network_form = None;
        self.settings.download_security = Default::default();
        self.close_settings_json();
        self.settings.file_open_error = None;
        if matches!(
            self.settings.save_status,
            SaveStatus::Saved | SaveStatus::Reloaded
        ) {
            self.settings.save_status = SaveStatus::Idle;
        }
        self.search.clear();
        self.composer.inputs.end_drag();
        self.focus_composer(window);
        cx.notify();
    }

    pub(super) fn desktop_preferences(
        &mut self,
        changes: Option<&Value>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        const KEYS: &[&str] = &[
            "locale",
            "color",
            "theme",
            "messageWidth",
            "classic",
            "largeText",
            "compact",
            "expandToolActivity",
            "codeNumbers",
            "wrapCode",
            "showContext",
            "openSessionsInNewTabs",
            "closeToTray",
            "automaticUpdates",
            "showUpdateNotices",
            "detachedReview",
            "notifyFinish",
        ];
        let mut values = self.preferences.value();
        if let Some(changes) = changes {
            let updates = changes.as_object().ok_or("changes must be an object")?;
            for (key, value) in updates {
                if !KEYS.contains(&key.as_str()) {
                    return Err(format!("Unknown desktop preference: {key}"));
                }
                values[key] = value.clone();
            }
            file::validate(&values).map_err(|error| error.to_string())?;
            let mut candidate = Preferences::from_value(&values);
            self.settings
                .file
                .save(&mut candidate)
                .map_err(|error| format!("Could not save desktop preferences: {error}"))?;
            self.preferences = candidate;
            self.device_preferences_changed();
            self.apply_appearance(window.appearance(), true);
            Updates::set_automatic(self.preferences.automatic_updates, cx);
            cx.notify();
            values = self.preferences.value();
        }
        Ok(Value::Object(
            KEYS.iter()
                .map(|&key| (key.into(), values[key].clone()))
                .collect(),
        ))
    }
    pub(super) fn mcp_editor_visible(&self) -> bool {
        self.settings.open
            && !(self.settings.compact && self.settings.browse)
            && self.mcp_selected()
            && self.mcp_settings.editing()
    }

    pub(super) fn desktop_settings_sections() -> Vec<serde_json::Value> {
        Section::NAVIGATION
            .iter()
            .flat_map(|(_, links)| links.iter())
            .map(|link| serde_json::json!({"id":link.id, "label":link.labels.0}))
            .collect()
    }

    pub(super) fn settings_page_label(&self) -> &'static str {
        self.settings.section.label(self.preferences.locale)
    }

    pub(super) fn settings_edit_in_progress(&self) -> bool {
        self.provider_settings.editing()
            || self.settings.git_draft.instructions.is_some()
            || self.resource_catalog_form_open()
            || self.settings_form_open()
            || self.active_settings_modal_focus().is_some()
            || self.mcp_editor_visible()
            || self
                .settings
                .update_network_form
                .as_ref()
                .is_some_and(|form| form.changed(self.download_network()))
    }

    pub(super) fn desktop_settings_section(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        // Older desktop-tools clients used this id for the default agent picker.
        let id = if id == "settings-feature-entries" {
            "settings-agents"
        } else {
            id
        };
        let link = Section::NAVIGATION
            .iter()
            .flat_map(|(_, links)| links.iter())
            .find(|link| link.id == id)
            .ok_or("Unknown settings section")?;
        if self.settings_edit_in_progress() {
            return Err("Finish the current settings form first".into());
        }
        if !self.settings.open {
            self.open_settings(window, cx);
        }
        if !self.settings.open {
            return Err("Settings are unavailable in the current view".into());
        }
        if self.settings.section != link.section || self.settings.browse {
            self.select_settings_destination(
                Destination {
                    section: link.section,
                    field: None,
                },
                window,
                cx,
            );
        }
        Ok(())
    }
    fn select_settings_destination(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.provider_settings.editing() {
            self.cancel_provider_edit(window, cx);
            return;
        }
        self.plugin_ui.settings = None;
        if self.settings.section != destination.section && !self.close_resource_catalog() {
            self.clear_resource_detail();
        }
        let panel = &mut self.settings;
        if destination.section != Section::Appearance {
            panel.git_draft = Default::default();
        }
        if destination.section != Section::DesktopTools {
            panel.selected_desktop_actions.clear();
        }
        if destination.section != Section::ResourceCatalog
            || panel.section == Section::ResourceCatalog
        {
            panel.install_for = None;
        }
        if destination.field == Some(Field::RpiHost) {
            panel.agent_install_guide = Some("rpi");
        }
        panel.section = destination.section;
        panel.target = destination.field;
        panel.reveal = true;
        panel.browse = false;
        panel.reveal_section();
        panel.content_scroll.set_offset(point(px(0.0), px(0.0)));
        self.search.clear();
        if destination.section == Section::Archives {
            self.read_session_management_capabilities(cx);
        }
        if destination.section == Section::Collaboration {
            use super::collaboration::Page;
            let page = match destination.field {
                Some(Field::LocalSharing | Field::DeviceName) => Page::Local,
                Some(Field::WebEntry) => Page::Web,
                Some(Field::RemoteDiscovery) => Page::Remote,
                _ => Page::Home,
            };
            self.select_collaboration_page(page, cx);
            self.read_connection_history();
            self.read_collaboration_status(cx);
        }
        self.prepare_settings_resources(window, cx);
        if !self.read_integration_settings(cx)
            && !matches!(
                destination.section,
                Section::Collaboration | Section::ResourceCatalog | Section::ResourceConfiguration
            )
            && destination.section.resource_kinds().is_empty()
        {
            self.reset_resource_catalog();
        }
        if destination.section != Section::ChatIntegrations {
            self.chat_integrations = Default::default();
        }
        if !self.mcp_selected() {
            self.mcp_settings.leave(cx);
        }
        if destination.section == Section::Configuration {
            self.read_provider_catalog(cx);
        } else {
            self.provider_settings.leave();
        }
        let edit_json = destination.field == Some(Field::SettingsFile);
        if edit_json {
            self.open_settings_json_editor();
        }
        // Finish dispatching the result's key release before focusing a writable control.
        window.prevent_default();
        cx.on_next_frame(window, move |shell, window, _| {
            let panel = &shell.settings;
            if !panel.open || panel.section != destination.section {
                return;
            }
            if edit_json && panel.json_open {
                panel.json_focus.focus(window);
            } else if panel.target == destination.field {
                if matches!(
                    destination.field,
                    Some(Field::QuickPhoneLogin | Field::RemoteDiscovery)
                ) {
                    if (destination.field == Some(Field::QuickPhoneLogin)
                        || shell.roaming_available())
                        && shell.app_authorization_target().is_some()
                    {
                        shell.node_share.trigger.focus(window);
                    } else {
                        panel.title_focus.focus(window);
                    }
                } else if destination.field.is_some() {
                    panel.target_focus.focus(window);
                } else {
                    panel.title_focus.focus(window);
                }
            }
        });
        cx.notify();
    }

    pub(super) fn settings_plugin_open(&self) -> bool {
        self.settings.open
    }

    pub(super) fn open_plugin_settings(
        &mut self,
        surface: super::desktop_plugins::Surface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.open {
            self.dismiss_drawer(window);
            self.open_settings(window, cx);
        }
        if !self.settings.open {
            return;
        }
        self.select_settings_destination(
            Destination {
                section: Section::General,
                field: None,
            },
            window,
            cx,
        );
        self.plugin_ui.settings = Some(surface);
        cx.notify();
    }

    pub(super) fn show_settings_form(&mut self) {
        self.settings.browse = false;
        self.settings.target = None;
        self.settings.reveal = false;
        self.settings
            .content_scroll
            .set_offset(point(px(0.0), px(0.0)));
    }

    pub(super) fn focus_settings_title(&self, window: &mut Window) {
        self.settings.title_focus.focus(window);
    }

    pub(super) fn activate_settings_search(
        &mut self,
        select: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.search.buffer.text.trim();
        if query.is_empty() || !self.search.buffer.is_committed() {
            return;
        }
        let plugin_matches = self.plugin_settings_matches(query).count();
        self.settings.update_search(query, plugin_matches, cx);
        if select {
            if let Some(&first) = self.settings.search_results.first() {
                self.select_settings_destination(first, window, cx);
            } else {
                let surface = self
                    .plugin_settings_matches(query)
                    .next()
                    .map(|(_, surface)| surface);
                if let Some(surface) = surface {
                    self.open_plugin_settings(surface, window, cx);
                }
            }
        } else if let Some(first) = self.settings.search_focus.first() {
            first.focus(window);
            self.settings.search_scroll.scroll_to_item(0);
            cx.notify();
        }
    }

    fn toggle_settings_browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.browse = !self.settings.browse;
        if self.settings.browse {
            self.settings.reveal_section();
            self.search.focus.focus(window);
        } else {
            self.search.clear();
            self.settings.browse_focus.focus(window);
        }
        cx.notify();
    }

    pub(super) fn tr(&self, chinese: &'static str, english: &'static str) -> &'static str {
        self.preferences.locale.text(chinese, english)
    }

    fn settings_navigation(
        &self,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let section = self.settings.section;
        let modal_open = self.active_settings_modal_focus().is_some();
        let query = if modal_open {
            ""
        } else {
            self.search.buffer.text.trim()
        };
        let mut list = div()
            .id("settings-navigation-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let plugin_links = self.plugin_settings_links(
            query,
            &self.settings.search_focus[self.settings.search_results.len()..],
            cx,
        );
        if query.is_empty() {
            list = list.track_scroll(&self.settings.navigation_scroll);
            let mut focus = self.settings.navigation_focus.iter();
            for (index, ((chinese, english), links)) in Section::NAVIGATION.into_iter().enumerate()
            {
                list = list.child(
                    self.text(self.tr(chinese, english), 12.0, palette.muted)
                        .px_2()
                        .pb_1()
                        .when(index > 0, |heading| heading.pt_3()),
                );
                list = list.children(links.iter().zip(focus.by_ref()).map(
                    |(entry, (_, _, focus))| {
                        let tab = entry.section;
                        if !tab.visible() {
                            return div().into_any_element();
                        }
                        self.setting_navigation_button(entry.id)
                            .track_focus(focus)
                            .when(
                                self.plugin_ui.settings.is_none() && section == tab,
                                |button| button.bg(palette.hover),
                            )
                            .child(icon(
                                entry.glyph,
                                16.0,
                                if section == tab {
                                    palette.text
                                } else {
                                    palette.muted
                                },
                            ))
                            .child(
                                self.text(tab.label(self.preferences.locale), 13.0, palette.text)
                                    .when(section == tab, |label| {
                                        label.font_weight(FontWeight::SEMIBOLD)
                                    }),
                            )
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.select_settings_destination(
                                    Destination {
                                        section: tab,
                                        field: None,
                                    },
                                    window,
                                    cx,
                                );
                            }))
                            .into_any_element()
                    },
                ));
            }
        } else {
            list = list.track_scroll(&self.settings.search_scroll);
            if self.settings.search_results.is_empty() && plugin_links.is_empty() {
                list = list.child(
                    self.text(
                        self.tr(
                            "未找到设置。试试搜索‘字体’或‘节点’。",
                            "No settings found. Try searching for ‘font’ or ‘node’.",
                        ),
                        13.0,
                        palette.muted,
                    )
                    .px_2()
                    .py_3(),
                );
            }
            list = list.children(
                self.settings
                    .search_results
                    .iter()
                    .copied()
                    .zip(&self.settings.search_focus)
                    .enumerate()
                    .map(|(index, (destination, focus))| {
                        let locale = self.preferences.locale;
                        let title = destination
                            .field
                            .map_or(destination.section.label(locale), |field| {
                                field.label(locale)
                            });
                        let path = destination.field.map(|_| destination.section.label(locale));
                        self.setting_navigation_button(("settings-match", index))
                            .min_h(px(if path.is_some() { 48.0 } else { 36.0 }))
                            .track_focus(focus)
                            .child(
                                div()
                                    .min_w_0()
                                    .child(self.text(title, 13.0, palette.text))
                                    .when_some(path, |label, path| {
                                        label.child(self.text(path, 11.0, palette.muted))
                                    }),
                            )
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.select_settings_destination(destination, window, cx);
                            }))
                    }),
            );
        }
        div()
            .id("settings-navigation")
            .track_focus(&self.settings.navigation_container)
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .gap_2()
            .child(
                div()
                    .id("settings-search")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .h(px(if compact { 36.0 } else { 32.0 }))
                    .flex_none()
                    .rounded_full()
                    .border_1()
                    .border_color(palette.line)
                    .when(self.search.focus.is_focused(window), |field| {
                        field.border_color(palette.strong_line)
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|shell, _, window, _| shell.search.focus.focus(window)),
                    )
                    .child(icon("search", 15.0, palette.muted))
                    .when(modal_open, |field| {
                        field.child(self.text(
                            self.tr("搜索设置", "Search settings"),
                            13.0,
                            palette.muted,
                        ))
                    })
                    .when(!modal_open, |field| {
                        field.child(self.search_input_element(cx))
                    })
                    .when(
                        !modal_open && !self.search.buffer.text.is_empty(),
                        |field| {
                            field.child(
                                self.navigation_tooltip(
                                    self.icon_button("settings-search-clear", "x", 28.0)
                                        .tab_index(0)
                                        .focus(|button| button.bg(palette.hover))
                                        .on_click(cx.listener(|shell, _, window, cx| {
                                            shell.search.clear();
                                            shell.search.focus.focus(window);
                                            cx.notify();
                                        })),
                                    self.tr("清除搜索", "Clear search"),
                                ),
                            )
                        },
                    ),
            )
            .child(list.children(plugin_links))
    }

    fn setting_navigation_button(&self, id: impl Into<ElementId>) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.button_frame(id)
            .hover(move |style| style.bg(palette.subtle))
            .w_full()
            .h(px(if self.settings.compact { 44.0 } else { 32.0 }))
            .gap_2()
            .justify_start()
            .tab_index(0)
            .border_1()
            .border_color(gpui::transparent_black())
            .focus(|button| button.border_color(palette.strong_line))
    }

    fn about_settings(&self) -> impl IntoElement {
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .border_t_1()
            .border_color(palette.line)
            .py_3()
            .child(
                self.text(self.tr("项目链接", "Project links"), 14.0, palette.text)
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(
                        ABOUT_LINKS
                            .into_iter()
                            .filter_map(|(id, chinese, english, key)| {
                                let url = self.configured_link(key)?;
                                Some(
                                    self.setting_choice(id, self.tr(chinese, english), false)
                                        .child(icon("arrow-up-right", 13.0, palette.muted))
                                        .on_click(move |_, _, cx| cx.open_url(&url)),
                                )
                            }),
                    ),
            )
    }

    fn active_settings_modal_focus(&self) -> Option<&FocusHandle> {
        if self.quick_resources_open() {
            return Some(&self.settings.title_focus);
        }
        if self.node_share.open {
            Some(&self.node_share.scope)
        } else {
            self.provider_settings
                .modal_focus
                .as_ref()
                .or_else(|| self.settings_node_connection_focus())
                .or_else(|| self.collaboration_modal_focus())
                .or_else(|| self.rpi_host_modal_focus())
        }
    }

    fn settings_form_open(&self) -> bool {
        self.settings.json_open || self.chat_integrations.editing()
    }

    fn dismiss_settings_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.json_open {
            self.close_settings_json();
            self.focus_settings_title(window);
            cx.notify();
        } else if self.chat_integrations.editing() {
            self.cancel_chat_edit(window, cx);
        }
    }

    fn settings_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if matches!(key.key.as_str(), "escape" | "tab") && self.dismiss_catalog_menu(window, cx) {
            if key.key == "escape" {
                cx.stop_propagation();
                window.prevent_default();
            }
            return;
        }
        match key.key.as_str() {
            "s" if self.settings.json_open
                && super::primary_modifier(key.modifiers)
                && !key.modifiers.alt
                && !key.modifiers.shift =>
            {
                if !event.is_held {
                    self.save_settings_json(window, cx);
                }
            }
            "escape" => {
                if (self.settings.json_focus.is_focused(window)
                    || self.search.focus.is_focused(window)
                    || self.resource_search.focus.is_focused(window)
                    || self.focused_update_network_field(window).is_some()
                    || self.provider_settings.focused_search(window).is_some()
                    || self
                        .provider_settings
                        .focused_definition_field(window)
                        .is_some()
                    || (self.node_connection.open
                        && self.node_connection.credential.focus.is_focused(window)))
                    && self.focused_input_is_marked(window)
                {
                    return;
                }
                if self.node_share.open {
                    self.close_node_share(window, cx);
                } else if self.clear_provider_search(window, cx) {
                    // Keep provider search independent of the settings navigation search.
                } else if self.provider_settings.editing() {
                    self.cancel_provider_edit(window, cx);
                } else if self.close_settings_node_connection(window, cx)
                    || self.close_collaboration_modal(window, cx)
                    || self.close_rpi_host_modal(window, cx)
                    || (!self
                        .settings
                        .navigation_container
                        .contains_focused(window, cx)
                        && self.cancel_mcp_editor(window, cx))
                {
                    // The close handler restores focus.
                } else if self.settings_form_open() {
                    self.dismiss_settings_form(window, cx);
                } else if matches!(
                    self.settings.section,
                    Section::ResourceCatalog | Section::ResourceConfiguration
                ) && self.dismiss_resource_form(window, cx)
                {
                    // The catalog form restores focus to its parent view.
                } else if self.settings.section == Section::ResourceCatalog
                    && self.resource_search.focus.is_focused(window)
                    && !self.resource_search.buffer.text.is_empty()
                {
                    self.clear_catalog_search(window, cx);
                } else if !self.search.buffer.text.is_empty() {
                    self.search.clear();
                    self.search.focus.focus(window);
                    cx.notify();
                } else if self.collaboration_back(window, cx) {
                    // Return to the collaboration overview before leaving settings.
                } else if self.settings.compact && self.settings.browse {
                    self.toggle_settings_browse(window, cx);
                } else {
                    self.close_settings(window, cx);
                }
            }
            "up" | "down" if !key.modifiers.modified() => {
                let Some(index) = self
                    .settings
                    .search_focus
                    .iter()
                    .position(|focus| focus.is_focused(window))
                else {
                    return;
                };
                let next = if key.key == "up" {
                    index.checked_sub(1)
                } else {
                    Some(index + 1)
                };
                if let Some(focus) = next.and_then(|index| self.settings.search_focus.get(index)) {
                    focus.focus(window);
                    self.settings.reveal_focus(window, cx);
                } else if next.is_none() {
                    self.search.focus.focus(window);
                }
                cx.notify();
            }
            "pageup" | "pagedown"
                if !key.modifiers.modified()
                    && !self.search.focus.is_focused(window)
                    && self.settings.content_focus.contains_focused(window, cx) =>
            {
                let scroll = &self.settings.content_scroll;
                let direction = if key.key == "pageup" { 1.0 } else { -1.0 };
                scroll.set_offset(point(
                    px(0.0),
                    scroll.offset().y + scroll.bounds().size.height * direction * 0.9,
                ));
                cx.notify();
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn settings_dialog(
        &mut self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.sync_credential_recovery(window, cx);
        let palette = self.palette;
        if self.quick_resources_open() {
            return self
                .quick_resource_dialog((width, height), &self.settings.title_focus, window, cx)
                .key_context(SETTINGS_CONTEXT)
                .on_action(cx.listener(|shell, _: &NextSettingsControl, window, cx| {
                    shell.move_settings_focus(false, window, cx)
                }))
                .on_action(
                    cx.listener(|shell, _: &PreviousSettingsControl, window, cx| {
                        shell.move_settings_focus(true, window, cx)
                    }),
                )
                .capture_key_down(
                    cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            shell.close_settings(window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }),
                )
                .into_any_element();
        }
        let compact = width <= super::COMPACT_NAVIGATION_WIDTH;
        let section = self.settings.section;
        let form_open = self.settings_form_open();
        if self.settings.form_open != form_open {
            self.settings.form_open = form_open;
            self.settings
                .content_scroll
                .set_offset(point(px(0.0), px(0.0)));
        }
        let stacked = compact || form_open;
        let title = self
            .plugin_settings_title()
            .unwrap_or_else(|| section.label(self.preferences.locale).to_owned());
        if self.settings.compact != compact {
            self.settings.compact = compact;
            if compact {
                self.settings.browse = !form_open
                    && self
                        .settings
                        .navigation_container
                        .contains_focused(window, cx);
            } else if self.settings.browse_focus.is_focused(window) {
                cx.on_next_frame(window, |shell, window, _| {
                    if shell.settings.open
                        && !shell.settings.compact
                        && shell.active_settings_modal_focus().is_none()
                    {
                        shell.search.focus.focus(window);
                    }
                });
            }
        }
        let browse = compact && self.settings.browse && !form_open;
        let title_in_header = stacked && !browse;
        let query = if form_open || self.active_settings_modal_focus().is_some() {
            ""
        } else {
            self.search.buffer.text.trim()
        };
        let plugin_matches = if query.is_empty() {
            0
        } else {
            self.plugin_settings_matches(query).count()
        };
        self.settings.update_search(query, plugin_matches, cx);
        let titlebar_height = if cfg!(target_os = "macos") { 38.0 } else { 0.0 };
        let content_width = if section == Section::Collaboration {
            802.0
        } else if section == Section::Configuration {
            1080.0
        } else {
            720.0
        };
        let nav_width = (width * 0.205).clamp(218.0, 320.0);
        let content_inset = if compact { 18.0 } else { 28.0 };
        let available_content = width - if stacked { 0.0 } else { nav_width } - content_inset * 2.0;
        let catalog_browse =
            section == Section::ResourceCatalog && !form_open && !self.resource_catalog_form_open();
        let catalog_width = if catalog_browse {
            available_content.max(0.0)
        } else {
            available_content.clamp(0.0, content_width)
        };
        let surface = if self.dark && self.preferences.theme == "codex" {
            palette.titlebar
        } else {
            palette.bg
        };
        let json_open = self.settings.json_open;
        let plugin_review = section == Section::ResourceCatalog
            && !json_open
            && !browse
            && !form_open
            && self.plugin_review_open();
        let (plugin_body, plugin_actions) = if plugin_review {
            let (body, actions) = self.plugin_review(cx);
            (Some(body), Some(actions))
        } else {
            (None, None)
        };
        self.settings.focus_rows.clear();
        let rows = if json_open || browse {
            Vec::new()
        } else if !form_open && let Some(view) = self.plugin_settings_body(cx) {
            vec![SettingsRow(None, view.into_any_element())]
        } else {
            match section {
                Section::General => self.general_settings(cx),
                Section::Appearance => self.appearance_settings(cx),
                Section::Notifications => self.notification_settings(cx),
                Section::Shortcuts => self.shortcut_settings(),
                Section::Configuration => vec![SettingsRow(
                    None,
                    self.provider_settings(cx).into_any_element(),
                )],
                Section::DownloadNetwork => {
                    self.ensure_download_network_form(cx);
                    let mut rows = vec![SettingsRow(
                        None,
                        self.download_security_controls(cx).into_any_element(),
                    )];
                    rows.extend(self.download_network_settings(window, cx));
                    rows
                }

                Section::Skills => vec![SettingsRow(
                    None,
                    self.resource_settings(section.resource_kinds(), cx)
                        .into_any_element(),
                )],
                Section::ResourceCatalog => vec![SettingsRow(
                    None,
                    plugin_body
                        .unwrap_or_else(|| {
                            self.resource_catalog_settings(catalog_width, window, cx)
                        })
                        .into_any_element(),
                )],
                Section::PluginManagement => vec![SettingsRow(
                    None,
                    self.plugin_management(cx).into_any_element(),
                )],
                Section::ResourceConfiguration => vec![SettingsRow(
                    None,
                    self.project_resources_settings(catalog_width, window, cx)
                        .into_any_element(),
                )],
                Section::DesktopTools => self.tools_settings(catalog_width, cx),
                Section::Agents => vec![self.agent_backend_setting(catalog_width, cx)],
                Section::ChatIntegrations => vec![SettingsRow(
                    None,
                    self.chat_integration_settings(cx).into_any_element(),
                )],
                Section::Collaboration => {
                    self.collaboration_settings_rows(available_content <= 620.0, window, cx)
                }
                Section::Archives => vec![SettingsRow(
                    None,
                    self.archive_settings(&self.settings.title_focus, cx)
                        .into_any_element(),
                )],
                Section::About => vec![
                    self.update_setting(available_content < 720.0, cx),
                    SettingsRow(
                        Some(Field::HostUpdate),
                        self.host_update_settings(cx).into_any_element(),
                    ),
                    SettingsRow(None, self.about_settings().into_any_element()),
                ],
            }
        };
        let target = if std::mem::take(&mut self.settings.reveal) {
            self.settings.target
        } else {
            None
        };
        let rows = rows
            .into_iter()
            .enumerate()
            .map(|(index, SettingsRow(field, row))| {
                let mut wrapper = div()
                    .id(("settings-field", index))
                    .w_full()
                    .max_w(px(content_width))
                    .when(
                        matches!(
                            section,
                            Section::ResourceCatalog | Section::ResourceConfiguration
                        ),
                        |row| row.w(px(catalog_width)).max_w(px(catalog_width)),
                    )
                    .flex_none();
                if let Some((_, focus)) = self
                    .settings
                    .row_focus
                    .iter()
                    .find(|(candidate, _)| Some(*candidate) == field)
                {
                    if target == field {
                        if field == Some(Field::GoalShortcut) {
                            // On first open the scroll handle has no viewport yet. Make room
                            // for the installation actions below the Goal Mode switch.
                            self.settings
                                .content_scroll
                                .scroll_to_top_of_item(index + 1);
                        } else {
                            self.settings.content_scroll.scroll_to_item(index + 1);
                        }
                    }
                    self.settings.focus_rows.push((index + 1, focus.clone()));
                    wrapper = wrapper.track_focus(focus).tab_stop(false);
                }
                wrapper.child(row)
            })
            .collect::<Vec<_>>();
        let close_size = if compact { 44.0 } else { 30.0 };
        let nav = div()
            .flex()
            .flex_col()
            .flex_none()
            .min_h_0()
            .gap_2()
            .p_3()
            .pt(px(titlebar_height + 12.0))
            .bg(palette.side)
            .when(browse, |nav| nav.flex_1())
            .when(!stacked, |nav| {
                nav.w(px(nav_width)).border_r_1().border_color(palette.line)
            })
            .when(stacked && !browse, |nav| {
                nav.border_b_1().border_color(palette.line)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h(px(close_size))
                    .when(stacked, |bar| bar.pr(px(close_size + 8.0)))
                    .child(
                        self.text(
                            if title_in_header {
                                title.clone()
                            } else {
                                self.tr("设置", "Settings").to_owned()
                            },
                            if title_in_header { 18.0 } else { 16.0 },
                            palette.text,
                        )
                        .font_weight(FontWeight::SEMIBOLD)
                        .pl_2(),
                    )
                    .when(form_open, |bar| {
                        bar.child(
                            self.button(
                                "settings-form-back",
                                self.tr("返回设置", "Back to Settings"),
                            )
                            .ml_auto()
                            .h(px(close_size))
                            .tab_index(0)
                            .focus(|button| button.bg(palette.hover))
                            .on_click(cx.listener(
                                |shell, _, window, cx| {
                                    shell.dismiss_settings_form(window, cx);
                                },
                            )),
                        )
                    })
                    .when(compact && !form_open, |bar| {
                        bar.child(
                            self.button(
                                "settings-browse",
                                if browse {
                                    self.tr("返回当前页", "Back to Current Page")
                                } else {
                                    self.tr("浏览分类", "Browse Categories")
                                },
                            )
                            .ml_auto()
                            .h(px(44.0))
                            .gap_2()
                            .track_focus(&self.settings.browse_focus)
                            .tab_index(0)
                            .focus(|button| button.bg(palette.hover))
                            .child(icon(
                                if browse {
                                    "chevron-right"
                                } else {
                                    "chevron-down"
                                },
                                14.0,
                                palette.muted,
                            ))
                            .on_click(cx.listener(
                                |shell, _, window, cx| shell.toggle_settings_browse(window, cx),
                            )),
                        )
                    }),
            )
            .when(!form_open && (!compact || browse), |nav| {
                nav.child(self.settings_navigation(compact, window, cx))
            });
        let content_title = div()
            .id("settings-title")
            .track_focus(&self.settings.title_focus)
            .tab_index(0)
            .tab_stop(false)
            .w_full()
            .max_w(px(content_width))
            .flex_none()
            .when(!title_in_header && !plugin_review && section != Section::About, |heading| {
                heading.mb(px(if catalog_browse { 12.0 } else { 24.0 })).child(
                    self.text(title, 28.0, palette.text)
                        .font_weight(FontWeight::SEMIBOLD),
                )
            })
            .when(section == Section::General && !form_open && self.plugin_ui.settings.is_none(), |heading| {
                heading.flex().items_center().gap_2()
                    .when(title_in_header, |heading| heading.mb_3())
                    .child(
                        self.setting_choice(
                            "settings-advanced-edit",
                            Field::SettingsFile.label(self.preferences.locale),
                            false,
                        )
                        .ml_auto()
                        .flex_none()
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.edit_settings_file(window, cx);
                        })),
                    )
            })
            .when(section == Section::Collaboration && !form_open && self.node.as_ref().is_some_and(crate::data::Node::is_local), |heading| {
                heading.flex().items_center().justify_between().flex_wrap().gap_2()
                    .when(title_in_header, |heading| heading.justify_end().mb_3())
                    .child(div().flex().items_center().gap_2()
                        .child(icon("laptop", 15.0, palette.muted))
                        .child(self.text(self.tr("当前节点 · 这台电脑", "Current node · This computer"), 12.0, palette.muted)))
            })
            .when(section == Section::About, |title| {
                title
                    .flex()
                    .items_center()
                    .gap_3()
                    .mb_4()
                    .child(img("branding/rpi-256.png").size(px(60.0)).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_baseline()
                                    .gap_x_2()
                                    .child(self.text(crate::PRODUCT_NAME, 22.0, palette.text)
                                        .font_weight(FontWeight::SEMIBOLD))
                                    .child(self.text(format!("v{VERSION}"), 13.0, palette.muted)),
                            )
                            .child(self.text(
                                self.tr(
                                    "基于 rpi 的开源 AI 编程工作台，支持本机和远程节点。",
                                    "An open-source AI coding workspace built on rpi for local and remote nodes.",
                                ),
                                13.0,
                                palette.muted,
                            ).mt_1()),
                    )
            })
            .when(section == Section::Configuration && !form_open, |title| {
                title.when_some(self.node.as_ref(), |title, node| {
                    let description = if node.is_local() {
                        self.tr("管理这台电脑上的节点使用的模型供应商。", "Manage model providers used by this computer’s node.")
                    } else {
                        self.tr("管理当前远程节点使用的模型供应商。", "Manage model providers used by the current remote node.")
                    };
                    title.mb_3().child(
                        self.text(description, 13.0, palette.muted)
                            .when(!title_in_header, |text| text.mt_1()),
                    )
                })
            });
        div()
            .id("settings-scrim")
            .key_context(SETTINGS_CONTEXT)
            .on_action(cx.listener(|shell, _: &NextSettingsControl, window, cx| {
                shell.move_settings_focus(false, window, cx);
            }))
            .on_action(
                cx.listener(|shell, _: &PreviousSettingsControl, window, cx| {
                    shell.move_settings_focus(true, window, cx);
                }),
            )
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .capture_key_down(cx.listener(Self::settings_key))
            .child(
                div()
                    .id("settings-dialog")
                    .relative()
                    .track_focus(&self.settings.dialog_focus)
                    .tab_group()
                    .flex()
                    .when(stacked, |dialog| dialog.flex_col())
                    .w(px(width))
                    .h(px(height))
                    .overflow_hidden()
                    .bg(surface)
                    .when(json_open, |dialog| {
                        dialog.child(self.settings_json_editor(titlebar_height, compact, cx))
                    })
                    .when(!json_open, |dialog| dialog.child(nav))
                    .when(!json_open && !browse, |dialog| {
                        dialog.child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_h_0()
                                .min_w_0()
                                .child(
                                    div()
                                        .id(("settings-content", section as usize))
                                        .track_focus(&self.settings.content_focus)
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .track_scroll(&self.settings.content_scroll)
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .when(
                                            section == Section::About || catalog_browse,
                                            |content| content.items_start(),
                                        )
                                        .px(px(content_inset))
                                        .pb(px(28.0))
                                        .pt(px(if stacked {
                                            20.0
                                        } else if catalog_browse {
                                            titlebar_height + 16.0
                                        } else {
                                            titlebar_height + 28.0
                                        }))
                                        .child(content_title)
                                        .children(rows),
                                )
                                .when(
                                    matches!(
                                        section,
                                        Section::DesktopTools | Section::DownloadNetwork
                                    ) && !self.mcp_selected()
                                        && !form_open
                                        && self.plugin_ui.settings.is_none(),
                                    |body| {
                                        body.child(
                                            div()
                                                .flex()
                                                .justify_center()
                                                .border_t_1()
                                                .border_color(palette.line)
                                                .flex_none()
                                                .px(px(content_inset))
                                                .py_2()
                                                .child(
                                                    (if section == Section::DownloadNetwork {
                                                        self.download_network_actions(cx)
                                                    } else {
                                                        self.desktop_tool_bulk_controls(cx)
                                                    })
                                                    .w_full()
                                                    .max_w(px(catalog_width)),
                                                ),
                                        )
                                    },
                                )
                                .when_some(plugin_actions, |body, actions| {
                                    body.child(
                                        div()
                                            .flex()
                                            .justify_center()
                                            .flex_none()
                                            .border_t_1()
                                            .border_color(palette.line)
                                            .px(px(content_inset))
                                            .py_2()
                                            .child(actions.w_full().max_w(px(catalog_width))),
                                    )
                                })
                                .when(!form_open && !plugin_review, |body| {
                                    body.children(self.settings_save_status(cx))
                                }),
                        )
                    })
                    .when(titlebar_height > 0.0, |dialog| {
                        dialog.child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(76.0))
                                .right_0()
                                .h(px(titlebar_height))
                                .window_control_area(WindowControlArea::Drag),
                        )
                    })
                    .when(!json_open, |dialog| {
                        dialog.child(
                            self.navigation_tooltip(
                                self.icon_button("settings-close", "x", close_size)
                                    .absolute()
                                    .top(px(if stacked {
                                        titlebar_height + 12.0
                                    } else {
                                        12.0
                                    }))
                                    .right(px(if stacked {
                                        12.0
                                    } else {
                                        width - nav_width + 12.0
                                    }))
                                    .h(px(close_size))
                                    .occlude()
                                    .track_focus(&self.settings.close_focus)
                                    .tab_index(0)
                                    .border_1()
                                    .border_color(gpui::transparent_black())
                                    .focus(|button| button.border_color(palette.strong_line))
                                    .on_click(cx.listener(|shell, _, window, cx| {
                                        shell.close_settings(window, cx)
                                    })),
                                self.tr("关闭设置", "Close Settings"),
                            ),
                        )
                    })
                    .child(
                        div()
                            .id("settings-tab-end")
                            .track_focus(&self.settings.end_focus)
                            .size(px(0.0)),
                    ),
            )
            .when(
                self.node_share.open && !self.node_share.is_background(),
                |scrim| scrim.child(self.node_share_dialog(width, height, cx)),
            )
            .children(self.catalog_menu_overlay())
            .children(self.provider_modal(width, height, cx))
            .children(self.settings_node_connection_modal((width, height), cx))
            .children(self.collaboration_modal((width, height), window, cx))
            .children(self.rpi_host_modal((width, height), cx))
            .into_any_element()
    }

    pub(super) fn settings_modal(
        &self,
        heading: (&'static str, &str),
        scope: &FocusHandle,
        viewport: (f32, f32),
        content: Div,
        close: fn(&mut Self, &mut Window, &mut Context<Self>) -> bool,
        cx: &Context<Self>,
    ) -> Div {
        let (id, title) = heading;
        let (width, height) = viewport;
        let palette = self.palette;
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(if self.dark { 0x00000070 } else { 0x00000030 }))
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .child(
                div()
                    .id(id)
                    .track_focus(scope)
                    .tab_group()
                    // Measure wrapping at the final width before sizing the modal.
                    .w(px((width - 32.0).clamp(0.0, 560.0)))
                    .max_h(px((height - 32.0).max(0.0)))
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_hidden()
                    .rounded(px(16.0))
                    .border_1()
                    .border_color(palette.line)
                    .bg(palette.bg)
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .p_4()
                            .flex_none()
                            .child(
                                self.text(title.to_owned(), 17.0, palette.text)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .flex_1(),
                            )
                            .child(
                                self.dialog_button(
                                    "close-settings-modal",
                                    self.tr("关闭", "Close"),
                                    true,
                                    false,
                                )
                                .tab_index(0)
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        close(shell, window, cx);
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-modal-content")
                            .flex()
                            .flex_col()
                            .flex_auto()
                            .min_h_0()
                            .min_w_0()
                            .overflow_y_scroll()
                            .px_4()
                            .pb_4()
                            .child(content.flex_none()),
                    ),
            )
    }

    fn settings_save_status(&self, cx: &mut Context<Self>) -> Option<Div> {
        let palette = self.palette;
        if self.settings.section == Section::DownloadNetwork
            && matches!(self.settings.save_status, SaveStatus::Saved)
            && self
                .settings
                .update_network_form
                .as_ref()
                .is_some_and(|form| form.changed(self.download_network()))
        {
            return None;
        }
        let retry = matches!(self.settings.save_status, SaveStatus::Failed);
        let (message, color, success) = if let Some(problem) = &self.settings.file.problem {
            (
                format!("设置文件读取失败。{problem}"),
                palette.danger,
                false,
            )
        } else if let Some(error) = &self.settings.file_open_error {
            (format!("无法打开设置文件。{error}"), palette.danger, false)
        } else {
            match self.settings.save_status {
                SaveStatus::Idle => return None,
                SaveStatus::Saved => (
                    self.tr("已保存到本机", "Saved on this device").into(),
                    palette.success,
                    true,
                ),
                SaveStatus::Reloaded => (
                    self.tr(
                        "已应用设置文件的更改",
                        "Applied changes from the settings file",
                    )
                    .into(),
                    palette.success,
                    true,
                ),
                SaveStatus::Failed => (
                    self.tr(
                        "设置已应用，本机保存失败。",
                        "Settings applied. Saving to this device failed.",
                    )
                    .into(),
                    palette.danger,
                    false,
                ),
            }
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap_2()
                .px_4()
                .min_h(px(44.0))
                .border_t_1()
                .border_color(palette.line)
                .bg(palette.side)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .when(success, |status| status.child(icon("check", 14.0, color)))
                        .child(self.text(message, 12.0, color)),
                )
                .when(retry, |status| {
                    status.child(
                        self.setting_choice(
                            "settings-save-retry",
                            self.tr("重试保存", "Retry Save"),
                            false,
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.save_preferences(window, cx);
                            if matches!(shell.settings.save_status, SaveStatus::Saved) {
                                shell.settings.title_focus.focus(window);
                            }
                        })),
                    )
                }),
        )
    }

    fn language_setting(&self, cx: &mut Context<Self>) -> SettingsRow {
        self.settings_row(
            Field::Language,
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(
                    Locale::OPTIONS
                        .into_iter()
                        .enumerate()
                        .map(|(index, locale)| {
                            let selected = self.preferences.locale == locale;
                            self.setting_choice(("settings-locale", index), locale.name(), selected)
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    if shell.preferences.locale != locale {
                                        shell.preferences.locale = locale;
                                        shell.save_device_preferences();
                                        cx.notify();
                                    }
                                }))
                        }),
                ),
        )
    }

    pub(super) fn read_agent_backends(&mut self, cx: &mut Context<Self>) {
        if !self.settings.open || self.settings.section != Section::Agents {
            return;
        }
        self.load_agent_sources(cx);
        self.settings.agent_backends = Ok(Vec::new());
        self.settings.agent_backends_request = self.node.as_ref().map(|node| {
            let read = node.read_agent_backends();
            let abort = crate::data::AbortRead(read.abort_handle());
            cx.spawn(async move |shell, cx| {
                let _abort = abort;
                let result = match read.await {
                    Ok(result) => result.map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                let _ = shell.update(cx, |shell, cx| {
                    shell.settings.agent_backends = result;
                    shell.settings.agent_backends_request = None;
                    cx.notify();
                });
            })
        });
    }

    fn save_scratch_directory(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let previous = std::mem::replace(&mut self.preferences.scratch_project_directory, path);
        self.save_device_preferences();
        if self.device_preferences_save_failed() {
            self.preferences.scratch_project_directory = previous;
        }
        cx.notify();
    }

    fn choose_scratch_directory(&mut self, cx: &mut Context<Self>) {
        if self.settings.scratch_directory_picker.is_some() {
            return;
        }
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                self.tr("选择临时对话目录", "Choose a Scratch Conversation Folder")
                    .into(),
            ),
        });
        self.settings.scratch_directory_picker = Some(cx.spawn(async move |this, cx| {
            let result = prompt.await;
            let _ = this.update(cx, |shell, cx| {
                shell.settings.scratch_directory_picker = None;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths
                            .first()
                            .and_then(|path| path.to_str())
                            .filter(|path| super::help::valid_directory_path(path))
                        {
                            shell.save_scratch_directory(Some(path.to_owned()), cx);
                        } else {
                            shell.show_workbench_notice(
                                shell.tr(
                                    "所选目录路径无效。",
                                    "The selected folder path is invalid.",
                                ),
                                Duration::from_secs(5),
                                cx,
                            );
                        }
                    }
                    Ok(Ok(None)) => (),
                    _ => shell.show_workbench_notice(
                        shell.tr(
                            "无法打开文件夹选择器。",
                            "Could not open the folder picker.",
                        ),
                        Duration::from_secs(5),
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn scratch_directory_controls(&self, cx: &Context<Self>) -> Div {
        let busy = self.settings.scratch_directory_picker.is_some();
        let path = self
            .scratch_project_path()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| {
                self.tr(
                    "本机配置目录不可用",
                    "Local configuration folder unavailable",
                )
                .into()
            });
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.text(path, 12.0, self.palette.muted).w_full())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        self.setting_choice(
                            "settings-scratch-directory",
                            self.tr("选择文件夹…", "Choose Folder…"),
                            false,
                        )
                        .when(busy, |button| button.opacity(0.6).cursor_default())
                        .when(!busy, |button| {
                            button.on_click(
                                cx.listener(|shell, _, _, cx| shell.choose_scratch_directory(cx)),
                            )
                        }),
                    )
                    .when(
                        !busy && self.preferences.scratch_project_directory.is_some(),
                        |row| {
                            row.child(
                                self.setting_choice(
                                    "settings-scratch-directory-reset",
                                    self.tr("恢复默认", "Reset to Default"),
                                    false,
                                )
                                .on_click(cx.listener(
                                    |shell, _, _, cx| shell.save_scratch_directory(None, cx),
                                )),
                            )
                        },
                    ),
            )
    }

    fn general_settings(&self, cx: &mut Context<Self>) -> Vec<SettingsRow> {
        let mut rows = vec![
            self.language_setting(cx),
            self.settings_heading(self.tr("聊天", "Chat"), true),
            self.settings_row(
                Field::Context,
                self.setting_switch("settings-context", self.preferences.show_context)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.preferences.show_context = !shell.preferences.show_context;
                        shell.save_device_preferences();
                        cx.notify();
                    })),
            ),
            self.settings_row(
                Field::SessionTabs,
                self.setting_switch(
                    "settings-session-tabs",
                    self.preferences.open_sessions_in_new_tabs,
                )
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.preferences.open_sessions_in_new_tabs =
                        !shell.preferences.open_sessions_in_new_tabs;
                    shell.save_device_preferences();
                    cx.notify();
                })),
            ),
            self.settings_heading(self.tr("工作区", "Workspace"), true),
            self.settings_row(Field::ScratchDirectory, self.scratch_directory_controls(cx)),
            self.settings_row(
                Field::ProjectGrouping,
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(super::navigation::Layout::ALL.map(|layout| {
                        self.setting_option(
                            layout.settings_id(),
                            layout.label(self.preferences.locale),
                            self.preferences.navigation.layout == layout,
                            82.0,
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.set_sidebar_layout(layout, cx);
                        }))
                    })),
            ),
            self.settings_row(
                Field::CloseToTray,
                self.setting_switch("settings-close-to-tray", self.preferences.close_to_tray)
                    .debug_selector(|| "settings-close-to-tray".into())
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.preferences.close_to_tray = !shell.preferences.close_to_tray;
                        shell.save_device_preferences();
                        cx.notify();
                    })),
            ),
            self.settings_row(
                Field::BackgroundMode,
                self.setting_choice(
                    "settings-background-mode",
                    self.tr("进入后台模式…", "Enter Background Mode…"),
                    false,
                )
                .on_click(
                    cx.listener(|shell, _, window, cx| shell.show_background_mode(window, cx)),
                ),
            ),
        ];
        rows.extend(self.quick_entry_settings(cx));
        rows
    }

    fn update_setting(&self, stacked: bool, cx: &mut Context<Self>) -> SettingsRow {
        let palette = self.palette;
        let update = cx.global::<Updates>();
        let translocated = update.install_support
            == work_update::native::gpui::InstallSupport::MacAppTranslocation;
        let (message, feedback) = match &update.status {
            _ if translocated => (
                self.tr(
                    "请退出 WorkrPi，将 WorkrPi.app 移到「应用程序」，再从那里打开并更新。",
                    "Quit WorkrPi, move WorkrPi.app to Applications, then reopen it there to update.",
                ).into(),
                None,
            ),
            UpdateStatus::Idle if !update.enabled => (
                self.tr(
                    "请通过发布页更新此构建。",
                    "Update this build from the releases page.",
                )
                .into(),
                None,
            ),
            UpdateStatus::Idle => (
                self.tr("尚未检查更新。", "No update check yet.").into(),
                None,
            ),
            UpdateStatus::Checking => (
                self.tr("正在检查更新…", "Checking for updates…").into(),
                Some(InstallFeedback::Working),
            ),
            UpdateStatus::Current => (
                self.tr("已是最新版本。", "You’re on the latest version.")
                    .into(),
                None,
            ),
            UpdateStatus::Available(release) => (
                format!(
                    "{} v{}",
                    self.tr("可更新至", "Update available"),
                    release.manifest.version,
                ),
                Some(InstallFeedback::UpdateAvailable),
            ),
            UpdateStatus::Downloading { release, percent } => (
                UpdateStatus::download_message(&release.manifest.version, *percent),
                Some(InstallFeedback::Working),
            ),
            UpdateStatus::Ready { version, .. } => match &update.install_problem {
                Some(problem) => (
                    format!("安装失败：{problem}"),
                    Some(InstallFeedback::Failed),
                ),
                None => (
                    format!(
                        "v{version} {}",
                        self.tr(
                            "已下载并通过校验，可重启安装。",
                            "is verified and ready to install."
                        ),
                    ),
                    Some(InstallFeedback::UpdateAvailable),
                ),
            },
            UpdateStatus::Installing => (
                self.tr("正在准备安装并重启…", "Preparing to install and restart…")
                    .into(),
                Some(InstallFeedback::Working),
            ),
            UpdateStatus::Installed => (
                self.tr("更新安装成功。", "Update installed.").into(),
                Some(InstallFeedback::Success),
            ),
            UpdateStatus::Failed(problem) => (problem.clone(), Some(InstallFeedback::Failed)),
        };
        let status = match feedback {
            Some(feedback) => self.install_feedback("settings-update-status", message, feedback),
            None => self.text(message, 13.0, self.palette.muted),
        };
        let progress = match &update.status {
            UpdateStatus::Downloading { percent, .. } => Some(*percent),
            _ => None,
        };
        let actions =
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .when(translocated, |actions| {
                    actions.child(
                        self.setting_choice(
                            "settings-open-releases",
                            self.tr("打开下载页", "Open Downloads"),
                            false,
                        )
                        .on_click(self.configured_link_action("RPI_WORK_RELEASE_PAGE_URL")),
                    )
                })
                .when(update.enabled, |actions| {
                    actions.child(
                        self.setting_choice(
                            "settings-check-update",
                            self.tr("检查更新", "Check for Updates"),
                            false,
                        )
                        .when(
                            !update.busy() && !matches!(update.status, UpdateStatus::Ready { .. }),
                            |button| {
                                button
                                    .on_click(cx.listener(|_, _, _, cx| Updates::check(false, cx)))
                            },
                        )
                        .when(
                            update.busy() || matches!(update.status, UpdateStatus::Ready { .. }),
                            |button| button.opacity(0.5).tab_stop(false),
                        ),
                    )
                })
                .when(
                    matches!(update.status, UpdateStatus::Available(_)),
                    |actions| {
                        actions.child(
                            self.setting_choice(
                                "settings-download-update",
                                self.tr("下载更新", "Download Update"),
                                true,
                            )
                            .on_click(cx.listener(
                                |shell, _, window, cx| shell.confirm_app_update(window, cx),
                            )),
                        )
                    },
                )
                .when(progress.is_some(), |actions| {
                    actions.child(
                        self.setting_choice(
                            "settings-cancel-update",
                            self.tr("取消下载", "Cancel Download"),
                            false,
                        )
                        .on_click(cx.listener(|_, _, _, cx| Updates::cancel_download(cx))),
                    )
                })
                .when(
                    matches!(update.status, UpdateStatus::Ready { .. }),
                    |actions| {
                        actions.child(
                            self.setting_choice(
                                "settings-install-update",
                                self.tr("重启并安装", "Restart and Install"),
                                true,
                            )
                            .on_click(cx.listener(
                                |shell, _, window, cx| shell.confirm_app_update(window, cx),
                            )),
                        )
                    },
                )
                .child(
                    self.setting_choice(
                        "settings-changelog",
                        self.tr("更新日志", "Changelog"),
                        false,
                    )
                    .on_click(cx.listener(|shell, _, window, cx| shell.open_changelog(window, cx))),
                );
        SettingsRow(
            Some(Field::AppUpdate),
            div()
                .flex()
                .flex_col()
                .gap_2()
                .border_t_1()
                .border_color(palette.line)
                .py_3()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .when(stacked, |row| row.flex_col())
                        .when(!stacked, |row| row.items_center().justify_between())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .min_w_0()
                                .when(!stacked, |summary| summary.flex_1())
                                .child(
                                    self.text(
                                        Field::AppUpdate.label(self.preferences.locale),
                                        14.0,
                                        palette.text,
                                    )
                                    .font_weight(FontWeight::MEDIUM),
                                )
                                .child(status),
                        )
                        .child(actions.flex_none()),
                )
                .when_some(progress, |control, percent| {
                    control.child(self.install_progress_bar(percent))
                })
                .when(update.enabled, |control| {
                    control.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(self.text(
                                self.tr(
                                    "自动检查和下载更新",
                                    "Check for and download updates automatically",
                                ),
                                13.0,
                                self.palette.text,
                            ))
                            .child(
                                self.setting_switch(
                                    "settings-automatic-updates",
                                    self.preferences.automatic_updates,
                                )
                                .on_click(cx.listener(
                                    |shell, _, _, cx| {
                                        shell.preferences.automatic_updates =
                                            !shell.preferences.automatic_updates;
                                        shell.save_device_preferences();
                                        Updates::set_automatic(
                                            shell.preferences.automatic_updates,
                                            cx,
                                        );
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn sidebar_update_button(&self, cx: &Context<Self>) -> Option<gpui::Stateful<Div>> {
        if !self.preferences.show_update_notices || !self.navigation_keyboard_enabled() {
            return None;
        }
        let update = cx.global::<Updates>();
        let app = matches!(
            update.status,
            UpdateStatus::Available(_)
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::Installing
                | UpdateStatus::Ready { .. }
                | UpdateStatus::Installed
        ) || (matches!(update.status, UpdateStatus::Failed(_))
            && std::env::var_os(work_update::native::gpui::RESULT_ENV).is_some());
        let host = matches!(
            update.host_status,
            HostStatus::Available(_)
                | HostStatus::Installing { .. }
                | HostStatus::Installed(_)
                | HostStatus::Staged(_)
                | HostStatus::Failed { retry: Some(_), .. }
        );
        let (field, label) = match (app, host) {
            (true, true) => (
                Field::AppUpdate,
                self.tr("查看应用和宿主更新", "View app and host updates"),
            ),
            (true, false) => (
                Field::AppUpdate,
                self.tr("查看应用更新", "View app updates"),
            ),
            (false, true) => (
                Field::HostUpdate,
                self.tr("查看宿主更新", "View host updates"),
            ),
            (false, false) => return None,
        };
        Some(
            self.navigation_tooltip(
                self.navigation_control(self.button("workbench-update", ""), true)
                    .size(px(18.0))
                    .px_0()
                    .child(crate::icons::icon("arrow-up", 12.0, self.palette.success))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.open_settings(window, cx);
                        shell.select_settings_destination(
                            Destination {
                                section: Section::About,
                                field: Some(field),
                            },
                            window,
                            cx,
                        );
                    })),
                label,
            ),
        )
    }

    fn collaboration_settings_rows(
        &self,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<SettingsRow> {
        use super::collaboration::Page;
        let mut rows = Vec::new();
        let page = self.collaboration_page();
        let local = self.node.as_ref().is_some_and(crate::data::Node::is_local);
        let locale = self.preferences.locale;
        let security_field = if self.settings.target == Some(Field::StrictSecurityMode) {
            Field::StrictSecurityMode
        } else {
            Field::SharingSecurity
        };
        let mut add = |field, body: Div| rows.push(SettingsRow(field, body.into_any_element()));
        if page != Page::Home {
            add(None, self.collaboration_subheading(cx));
        }
        if (page == Page::Devices
            || (page == Page::Home && (!local || self.local_node_unavailable())))
            && let Some(details) = self.collaboration_node_details(window, cx)
        {
            add(None, details.mb_4());
        }
        if page == Page::Home && !local {
            add(
                Some(security_field),
                div().child(self.security_group(false, cx)),
            );
        }
        match page {
            Page::Home | Page::Local if local => {
                if page == Page::Local {
                    let field = Field::DeviceName;
                    add(
                        Some(field),
                        self.device_name_settings(
                            field.label(locale),
                            field.description(locale),
                            cx,
                        ),
                    );
                }
                add(Some(Field::LocalSharing), self.local_sharing_settings(cx));
                if page == Page::Home {
                    add(Some(Field::QuickPhoneLogin), self.quick_phone_login(cx));
                }
                add(Some(Field::NearbyDiscovery), self.discovery_group(cx));
                add(
                    Some(security_field),
                    div().child(self.security_group(true, cx)),
                );
                if page == Page::Home {
                    add(None, self.collaboration_purposes(narrow, cx));
                } else if let Some(row) = self.stop_collaboration_row(cx) {
                    add(None, row.mt_4());
                }
            }
            Page::Mobile if local => add(None, self.phone_page(cx)),
            Page::Remote if local => add(Some(Field::RemoteDiscovery), self.remote_page(cx)),
            Page::Web if local => {
                add(
                    Some(Field::WebEntry),
                    self.web_access_card(Field::WebEntry.label(locale), narrow, cx),
                );
                add(None, self.browser_security(cx));
            }
            Page::Devices => {
                if local {
                    add(None, self.remote_page(cx));
                }
            }
            Page::Home | Page::Computers => {
                if self.node_client_ready() {
                    add(None, self.outgoing_connections(narrow, cx));
                } else {
                    add(None, self.collaboration_install_card(narrow, cx));
                }
                if !local {
                    add(None, self.app_download(cx).mt_4());
                }
            }
            _ => add(
                None,
                self.text(
                    self.tr(
                        "请在本机工作台中管理访问权限。",
                        "Manage access in the local workbench.",
                    ),
                    13.,
                    self.palette.muted,
                ),
            ),
        }
        rows
    }

    fn settings_json_editor(
        &self,
        titlebar_height: f32,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let draft = self.settings.json_draft.as_ref();
        let dirty = draft.is_some_and(|draft| draft.original != self.settings.json_input.text);
        let can_save = dirty && self.settings.json_input.is_committed();
        let status = draft.and_then(|draft| draft.status.as_ref());
        let error = status.and_then(|status| status.as_ref().err());
        let conflict = error.is_some_and(|error| error.kind() == io::ErrorKind::AlreadyExists);
        let saved = !dirty && status.is_some_and(Result::is_ok);
        let settings_path = self
            .settings
            .file
            .path
            .as_ref()
            .map(|path| path.display().to_string());
        let shortcut = if cfg!(target_os = "macos") {
            "⌘S"
        } else {
            "Ctrl+S"
        };
        let back = self
            .button("settings-json-back", "")
            .gap_1()
            .px_2()
            .tab_index(0)
            .focus(|button| button.bg(palette.hover))
            .child(icon("chevron-left", 14.0, palette.muted))
            .child(self.text(
                Section::General.label(self.preferences.locale),
                12.0,
                palette.muted,
            ))
            .on_click(cx.listener(|shell, _, window, cx| shell.dismiss_settings_form(window, cx)));
        let close = self.navigation_tooltip(
            self.icon_button("settings-json-close", "x", 32.0)
                .track_focus(&self.settings.close_focus)
                .tab_index(0)
                .focus(|button| button.bg(palette.hover))
                .on_click(cx.listener(|shell, _, window, cx| shell.close_settings(window, cx))),
            self.tr("关闭设置", "Close Settings"),
        );
        let save = self.navigation_tooltip(
            self.dialog_button(
                "settings-json-save",
                self.tr("保存", "Save"),
                can_save,
                can_save,
            )
            .h(px(34.0))
            .px_3()
            .when(!can_save, |button| button.border_color(palette.line))
            .when(can_save, |button| {
                button
                    .tab_index(0)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.save_settings_json(window, cx);
                    }))
            }),
            format!("保存设置 {shortcut}"),
        );
        let gutter = if compact { 16.0 } else { 40.0 };
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .justify_center()
            .px(px(gutter))
            .pt(px(titlebar_height + 10.0))
            .pb(px(if compact { 16.0 } else { 28.0 }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(1000.0))
                    .min_w_0()
                    .min_h_0()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_none()
                            .child(back)
                            .child(icon("chevron-right", 12.0, palette.muted))
                            .child(
                                self.text(
                                    Field::SettingsFile.label(self.preferences.locale),
                                    15.0,
                                    palette.text,
                                )
                                .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(div().flex_1())
                            .child(close),
                    )
                    .child(
                        div()
                            .id("settings-json-editor")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .rounded(px(12.0))
                            .border_1()
                            .border_color(palette.line)
                            .bg(palette.bg)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_none()
                                    .gap_2()
                                    .min_h(px(if compact { 50.0 } else { 40.0 }))
                                    .px_3()
                                    .bg(palette.side)
                                    .border_b_1()
                                    .border_color(palette.line)
                                    .child(icon("file-text", 15.0, palette.muted))
                                    .child(
                                        self.text(
                                            self.tr("设置文件", "Settings File"),
                                            12.0,
                                            palette.text,
                                        )
                                        .min_w_0()
                                        .truncate(),
                                    )
                                    .when_some(settings_path, |bar, path| {
                                        bar.child(
                                            self.setting_choice(
                                                "settings-copy-json-path",
                                                self.tr("复制路径", "Copy Path"),
                                                false,
                                            )
                                            .ml_auto()
                                            .flex_none()
                                            .on_click(
                                                move |_, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(path.clone()),
                                                    );
                                                },
                                            ),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .py_2()
                                    .child(self.settings_json_input(cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_none()
                                    .bg(palette.side)
                                    .border_t_1()
                                    .border_color(palette.line)
                                    .when_some(error, |footer, error| {
                                        footer.child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .px_3()
                                                .py_2()
                                                .border_b_1()
                                                .border_color(palette.line)
                                                .child(self.text(
                                                    error.to_string(),
                                                    12.0,
                                                    palette.danger,
                                                ))
                                                .when(conflict, |notice| {
                                                    notice.child(
                                                        self.setting_choice(
                                                            "settings-json-reload",
                                                            self.tr(
                                                                "放弃草稿并重新载入",
                                                                "Discard Draft and Reload",
                                                            ),
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            |shell, _, window, cx| {
                                                                if let Err(error) =
                                                                    shell.load_json_draft()
                                                                    && let Some(draft) = &mut shell
                                                                        .settings
                                                                        .json_draft
                                                                {
                                                                    draft.status = Some(Err(error));
                                                                }
                                                                shell
                                                                    .settings
                                                                    .json_focus
                                                                    .focus(window);
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .min_h(px(50.0))
                                            .px_3()
                                            .py_1()
                                            .when(saved, |bar| {
                                                bar.child(icon("check", 14.0, palette.success))
                                            })
                                            .when(saved, |bar| {
                                                bar.child(self.text(
                                                    self.tr("已保存并应用", "Saved and Applied"),
                                                    12.0,
                                                    palette.success,
                                                ))
                                            })
                                            .when(dirty, |bar| {
                                                bar.child(self.text(
                                                    self.tr("未保存的更改", "Unsaved Changes"),
                                                    12.0,
                                                    palette.muted,
                                                ))
                                            })
                                            .child(div().flex_1())
                                            .child(
                                                self.text(shortcut, 11.0, palette.muted)
                                                    .px_1()
                                                    .rounded(px(4.0))
                                                    .border_1()
                                                    .border_color(palette.line),
                                            )
                                            .child(save),
                                    ),
                            ),
                    ),
            )
    }

    fn set_message_width(&mut self, width: MessageWidth, cx: &mut Context<Self>) {
        if self.preferences.message_width != width {
            self.preferences.message_width = width;
            self.save_device_preferences();
            cx.notify();
        }
    }

    pub(super) fn message_width_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let locale = self.preferences.locale;
        let shell = cx.weak_entity();
        let label = Field::MessageWidth.label(locale);
        Button::new("header-message-width")
            .icon(IconName::Frame)
            .tooltip(label)
            .tab_stop(self.navigation_keyboard_enabled() && self.layout.overlay.is_none())
            .ghost()
            .small()
            .dropdown_menu_with_anchor(Corner::TopRight, move |menu, _, cx| {
                let selected = shell
                    .upgrade()
                    .map(|shell| shell.read(cx).preferences.message_width);
                MessageWidth::OPTIONS.into_iter().fold(menu, |menu, width| {
                    let shell = shell.clone();
                    menu.item(
                        PopupMenuItem::new(width.label(locale))
                            .checked(selected == Some(width))
                            .on_click(move |_, _, cx| {
                                let _ = shell
                                    .update(cx, |shell, cx| shell.set_message_width(width, cx));
                            }),
                    )
                })
            })
    }

    fn appearance_settings(&self, cx: &mut Context<Self>) -> Vec<SettingsRow> {
        let (default_font, larger_font, font_button_width) =
            if self.preferences.theme_definition().design.is_some() {
                (
                    self.tr("主题默认", "Theme Default"),
                    self.tr("加大", "Larger"),
                    110.0,
                )
            } else {
                ("16 px", "18 px", 56.0)
            };
        let mut rows = vec![
            self.settings_heading(self.tr("主题", "Theme"), false),
            self.settings_row(
                Field::Color,
                div().flex().flex_wrap().gap_1().children(
                    [
                        (
                            "settings-system",
                            self.tr("跟随系统", "System"),
                            ColorMode::System,
                        ),
                        ("settings-light", self.tr("浅色", "Light"), ColorMode::Light),
                        ("settings-dark", self.tr("深色", "Dark"), ColorMode::Dark),
                    ]
                    .map(|(id, label, color)| {
                        self.setting_option(id, label, self.preferences.color == color, 68.0)
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.preferences.color = color;
                                shell.save_preferences(window, cx);
                            }))
                    }),
                ),
            ),
            self.settings_row(
                Field::Theme,
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.theme_choices(cx))
                    .child(self.theme_file_controls(cx)),
            ),
            self.settings_heading(self.tr("对话头像", "Conversation Avatars"), true),
            self.settings_row(
                Field::UserAvatar,
                self.avatar_controls(AvatarRole::User, cx),
            ),
            self.settings_row(
                Field::AssistantAvatar,
                self.avatar_controls(AvatarRole::Assistant, cx),
            ),
        ];
        if let Some(error) = self.avatar_error() {
            rows.push(SettingsRow(
                None,
                self.text(error.to_owned(), 12.0, self.palette.danger)
                    .into_any_element(),
            ));
        }
        rows.extend([
            self.settings_heading(self.tr("Git 面板", "Git Panel"), true),
            self.settings_row(
                Field::GitTreeView,
                self.setting_switch(
                    "settings-git-tree-view",
                    self.preferences.git_panel.tree_view,
                )
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.preferences.git_panel.tree_view = !shell.preferences.git_panel.tree_view;
                    shell.save_device_preferences();
                    cx.notify();
                })),
            ),
            self.settings_row(
                Field::GitShowDirectory,
                self.setting_switch(
                    "settings-git-show-directory",
                    self.preferences.git_panel.show_directory,
                )
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.preferences.git_panel.show_directory =
                        !shell.preferences.git_panel.show_directory;
                    shell.save_device_preferences();
                    cx.notify();
                })),
            ),
            self.settings_row(
                Field::GitCommitInstructions,
                self.git_instruction_controls(cx),
            ),
            self.settings_row(Field::GitCommitModel, self.git_model_controls(cx)),
            self.settings_heading(self.tr("字体与阅读", "Typography and Reading"), true),
        ]);
        rows.extend(
            [
                (
                    "settings-layout",
                    Field::Layout,
                    self.tr("阅读", "Reading"),
                    self.tr("经典", "Classic"),
                    56.0,
                    self.preferences.classic,
                    (|p: &mut Preferences, v| p.classic = v) as fn(&mut Preferences, bool),
                ),
                (
                    "settings-font-size",
                    Field::FontSize,
                    default_font,
                    larger_font,
                    font_button_width,
                    self.preferences.large_text,
                    |p, v| p.large_text = v,
                ),
                (
                    "settings-density",
                    Field::Density,
                    self.tr("舒适", "Comfortable"),
                    self.tr("紧凑", "Compact"),
                    56.0,
                    self.preferences.compact,
                    |p, v| p.compact = v,
                ),
                (
                    "settings-tool-activity",
                    Field::ToolActivity,
                    self.tr("分组摘要", "Grouped"),
                    self.tr("全部展开", "Expanded"),
                    84.0,
                    self.preferences.expand_tool_activity,
                    |p, v| p.expand_tool_activity = v,
                ),
            ]
            .map(|(id, title, first, second, width, active, apply)| {
                self.settings_row(
                    title,
                    div().flex().flex_wrap().gap_1().children(
                        [(first, false), (second, true)].map(|(label, value)| {
                            self.setting_option(
                                (id, usize::from(value)),
                                label,
                                value == active,
                                width,
                            )
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    apply(&mut shell.preferences, value);
                                    shell.save_preferences(window, cx);
                                },
                            ))
                        }),
                    ),
                )
            }),
        );
        rows.push(
            self.settings_row(
                Field::MessageWidth,
                div().flex().flex_wrap().gap_1().children(
                    MessageWidth::OPTIONS
                        .into_iter()
                        .enumerate()
                        .map(|(index, width)| {
                            self.setting_choice(
                                ("settings-message-width", index),
                                width.label(self.preferences.locale),
                                self.preferences.message_width == width,
                            )
                            .on_click(cx.listener(
                                move |shell, _, _, cx| {
                                    shell.set_message_width(width, cx);
                                },
                            ))
                        }),
                ),
            ),
        );
        rows.push(
            self.settings_row(
                Field::CodeNumbers,
                self.setting_switch("settings-code-numbers", self.preferences.code_numbers)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.preferences.code_numbers = !shell.preferences.code_numbers;
                        shell.save_device_preferences();
                        cx.notify();
                    })),
            ),
        );
        rows.push(
            self.settings_row(
                Field::WrapCode,
                self.setting_switch("settings-wrap-code", self.preferences.wrap_code)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.preferences.wrap_code = !shell.preferences.wrap_code;
                        shell.save_device_preferences();
                        shell.repaint_transcript(cx);
                        cx.notify();
                    })),
            ),
        );
        rows
    }

    fn theme_choices(&self, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        div().flex().flex_wrap().gap_2().children(
            theme::presets()
                .iter()
                .chain(self.preferences.custom_themes.iter())
                .enumerate()
                .map(|(index, definition)| {
                    let preview =
                        Palette::from_theme(definition, self.dark, self.preferences.compact);
                    let selected = self.preferences.theme == definition.id;
                    let id = definition.id.clone();
                    self.setting_choice(("settings-preset", index), "", selected)
                        .w(px(if self.settings.compact { 140.0 } else { 104.0 }))
                        .h(px(62.0))
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .w_full()
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(preview.bg)
                                .border_1()
                                .border_color(preview.line)
                                .child(
                                    div().flex().gap_1().children(
                                        [preview.side, preview.keyword, preview.text].map(
                                            |color| div().size(px(9.0)).rounded_full().bg(color),
                                        ),
                                    ),
                                )
                                .when(selected, |swatch| {
                                    swatch.child(icon("check", 13.0, preview.text))
                                }),
                        )
                        .child(
                            self.text(definition.name.clone(), 12.0, palette.text)
                                .w_full()
                                .truncate()
                                .text_center(),
                        )
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.preferences.theme.clone_from(&id);
                            shell.save_preferences(window, cx);
                        }))
                }),
        )
    }

    fn shortcut_settings(&self) -> Vec<SettingsRow> {
        let palette = self.palette;
        let shortcuts: [(&str, &[&str]); 9] = [
            (
                self.tr("下一个会话标签", "Next conversation tab"),
                &["Ctrl", "Tab"],
            ),
            (
                self.tr("上一个会话标签", "Previous conversation tab"),
                &["Ctrl", "Shift", "Tab"],
            ),
            (
                self.tr("关闭对话框或抽屉", "Close the dialog or drawer"),
                &["Esc"],
            ),
            (
                self.tr("移至下一个控件", "Move to the next control"),
                &["Tab"],
            ),
            (
                self.tr("移至上一个控件", "Move to the previous control"),
                &["Shift", "Tab"],
            ),
            (self.tr("发送消息", "Send message"), &["Enter"]),
            (
                self.tr("消息换行", "Insert a line break"),
                &["Shift", "Enter"],
            ),
            (
                self.tr(
                    "定位首个设置搜索结果",
                    "Focus the first settings search result",
                ),
                &["Enter"],
            ),
            (
                self.tr("浏览设置搜索结果", "Browse settings search results"),
                &["↑", "↓"],
            ),
        ];
        super::workbench_search::COMMANDS
            .iter()
            .filter_map(|command| command.shortcut.map(|binding| (command.label, binding)))
            .map(|((chinese, english), (key, shift))| {
                let keys = [
                    super::PRIMARY_MODIFIER_LABEL,
                    if shift { "Shift" } else { "" },
                    key,
                ];
                (
                    self.tr(chinese, english),
                    keys.into_iter()
                        .filter(|key| !key.is_empty())
                        .collect::<Vec<_>>(),
                )
            })
            .chain(
                shortcuts
                    .into_iter()
                    .map(|(label, keys)| (label, keys.to_vec())),
            )
            .map(|(label, keys)| {
                SettingsRow(
                    None,
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .min_h(px(46.0))
                        .border_t_1()
                        .border_color(palette.line)
                        .child(self.text(label, 13.0, palette.text))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .gap_1()
                                .children(keys.iter().map(|key| {
                                    self.text(*key, 12.0, palette.text)
                                        .min_w(px(23.0))
                                        .px_1()
                                        .text_center()
                                        .rounded(px(4.0))
                                        .bg(palette.subtle)
                                        .border_1()
                                        .border_color(palette.line)
                                })),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn check_notification(&mut self, delivery: Task<Delivery>, cx: &mut Context<Self>) {
        self.settings.notification_status = None;
        self.settings.notification_check = Some(cx.spawn(async move |shell, cx| {
            let result = delivery.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.settings.notification_check = None;
                shell.settings.notification_status = Some(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn notification_settings(&self, cx: &mut Context<Self>) -> Vec<SettingsRow> {
        let checking = self.settings.notification_check.is_some();
        let status = self
            .settings
            .notification_status
            .map(|result| match result {
                Delivery::Submitted => self.tr("已提交给系统", "Submitted to the system"),
                Delivery::Failed => {
                    self.tr("系统未能发送通知", "System notification could not be sent")
                }
                #[cfg(target_os = "macos")]
                Delivery::Authorized => self.tr("已获得通知权限", "Notifications allowed"),
                #[cfg(target_os = "macos")]
                Delivery::Denied => self.tr(
                    "请在系统设置的「通知」中允许 WorkrPi 发送通知",
                    "Allow WorkrPi notifications in System Settings",
                ),
            });
        vec![
            self.settings_heading(self.tr("工作台提示", "Workbench Alerts"), false),
            self.settings_row(
                Field::NotifyFinish,
                self.setting_switch("settings-notify-finish", self.preferences.notify_finish)
                    .debug_selector(|| "settings-notify-finish".into())
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.preferences.notify_finish = !shell.preferences.notify_finish;
                        shell.settings.notification_check = None;
                        shell.settings.notification_status = None;
                        if !shell.preferences.notify_finish {
                            shell.finish_notice = None;
                            shell.clear_session_alert();
                        }
                        #[cfg(target_os = "macos")]
                        if shell.preferences.notify_finish
                            && let Some(permission) =
                                notifications::request_permission(cx.background_executor())
                        {
                            shell.check_notification(permission, cx);
                        }
                        shell.save_preferences(window, cx);
                    })),
            ),
            self.settings_row(
                Field::TestNotification,
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_1()
                    .child(
                        self.setting_choice(
                            "settings-test-notification",
                            if checking {
                                self.tr("正在检查…", "Checking…")
                            } else {
                                self.tr("发送测试通知", "Send test notification")
                            },
                            false,
                        )
                        .on_click(cx.listener(|shell, _, _, cx| {
                            if shell.settings.notification_check.is_none() {
                                let message =
                                    shell.tr("这是一条测试通知", "This is a test notification");
                                let test = notifications::show_test(message, cx.background_executor());
                                shell.check_notification(test, cx);
                            }
                        })),
                    )
                    .when_some(status, |control, status| {
                        control.child(self.text(status, 12.0, self.palette.muted))
                    })
                    .map(|control| {
                        #[cfg(target_os = "macos")]
                        let control = control.when(
                            self.settings.notification_status == Some(Delivery::Denied),
                            |control| {
                                control.child(
                                    self.setting_choice(
                                        "settings-open-system-notifications",
                                        self.tr("打开系统通知设置", "Open System Notification Settings"),
                                        false,
                                    )
                                    .on_click(|_, _, cx| {
                                        cx.open_url("x-apple.systempreferences:com.apple.Notifications-Settings.extension");
                                    }),
                                )
                            },
                        );
                        control
                    }),
            ),
            self.settings_row(
                Field::UpdateNotices,
                self.setting_switch(
                    "settings-show-update-notices",
                    self.preferences.show_update_notices,
                )
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.preferences.show_update_notices = !shell.preferences.show_update_notices;
                    shell.save_device_preferences();
                    cx.notify();
                })),
            ),
        ]
    }

    fn settings_heading(&self, label: &'static str, after_group: bool) -> SettingsRow {
        SettingsRow(
            None,
            self.text(label, 15.0, self.palette.text)
                .font_weight(FontWeight::SEMIBOLD)
                .mb_3()
                .when(after_group, |heading| heading.mt_7())
                .into_any_element(),
        )
    }

    fn settings_row(&self, field: Field, control: impl IntoElement) -> SettingsRow {
        let stacked = matches!(
            field,
            Field::Theme
                | Field::TestNotification
                | Field::AgentBackend
                | Field::ScratchDirectory
                | Field::GitCommitInstructions
                | Field::GitCommitModel
        ) || (self.settings.compact
            && field != Field::Context
            && field != Field::CodeNumbers
            && field != Field::WrapCode
            && field != Field::GitTreeView
            && field != Field::GitShowDirectory
            && field != Field::GoalShortcut
            && field != Field::GitShortcut
            && field != Field::CollaborationShortcut
            && field != Field::NearbyDiscovery
            && field != Field::NotifyFinish);
        SettingsRow(
            Some(field),
            div()
                .flex()
                .gap_3()
                .min_h(px(64.0))
                .py_3()
                .border_t_1()
                .border_color(self.palette.line)
                .when(stacked, |row| row.flex_col().items_start())
                .when(!stacked, |row| row.items_center().justify_between())
                .child(
                    div()
                        .when(!stacked, |label| label.flex_1())
                        .min_w_0()
                        .child(
                            self.text(
                                field.label(self.preferences.locale),
                                14.0,
                                self.palette.text,
                            )
                            .font_weight(FontWeight::MEDIUM),
                        )
                        .child(
                            self.text(
                                field.description(self.preferences.locale),
                                12.0,
                                self.palette.muted,
                            )
                            .mt_1(),
                        ),
                )
                .child(
                    div()
                        .when(stacked, |control| control.w_full())
                        .when(!stacked, |control| control.flex_none())
                        .child(control),
                )
                .into_any_element(),
        )
    }

    pub(super) fn setting_switch(
        &self,
        id: impl Into<ElementId>,
        enabled: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.setting_choice(id, "", false)
            .border_color(gpui::transparent_black())
            .gap_2()
            .child(self.text(
                if enabled {
                    self.tr("开启", "On")
                } else {
                    self.tr("关闭", "Off")
                },
                12.0,
                palette.muted,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(34.0))
                    .h(px(20.0))
                    .px(px(2.0))
                    .rounded_full()
                    .border_1()
                    .border_color(if enabled {
                        palette.text
                    } else {
                        palette.strong_line
                    })
                    .bg(if enabled { palette.text } else { palette.hover })
                    .when(enabled, |track| track.justify_end())
                    .child(div().size(px(14.0)).rounded_full().bg(palette.bg)),
            )
    }

    fn setting_option(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        selected: bool,
        width: f32,
    ) -> gpui::Stateful<Div> {
        self.setting_choice(id, label, selected)
            .when(!self.settings.compact, |button| button.w(px(width)))
    }

    fn settings_action_height(&self) -> gpui::Pixels {
        if self.settings.compact {
            px(44.)
        } else {
            Self::FORM_ACTION_HEIGHT
        }
    }

    pub(super) fn settings_choice_height(&self) -> gpui::Pixels {
        if self.settings.compact {
            px(44.)
        } else {
            px(34.)
        }
    }

    pub(super) fn setting_choice(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &str,
        selected: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let id = id.into();
        let target = self
            .settings
            .target
            .is_some_and(|field| field.first_control() == id);
        self.button(id, "")
            .when(!label.is_empty(), |button| {
                button.child(self.text(label.to_owned(), 13.0, palette.text))
            })
            .when(target, |button| {
                button.track_focus(&self.settings.target_focus)
            })
            .h(self.settings_choice_height())
            .gap_1()
            .tab_index(0)
            .border_1()
            .border_color(palette.line)
            .when(selected, |button| {
                button
                    .bg(palette.hover)
                    .font_weight(FontWeight::SEMIBOLD)
                    .border_color(palette.muted)
            })
            .focus(|button| button.border_color(palette.text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn close_to_tray_switch_controls_the_next_close(cx: &mut gpui::TestAppContext) {
        use std::{cell::Cell, rc::Rc};
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        std::fs::write(&path, br#"{"closeToTray":true}"#).unwrap();
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let hides = Rc::new(Cell::new(0));
        let notifications = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(
                    crate::data::Snapshot::fixture(),
                    None,
                    window.appearance(),
                    cx,
                );
                (shell.settings.file, shell.preferences) = SettingsFile::load(Some(path.clone()));
                shell
            });
            crate::prepare_node_view(&view, window, cx, false);
            let hides = hides.clone();
            let notifications = notifications.clone();
            window.on_window_should_close(cx, move |window, cx| {
                crate::shell::exit_guard::close_with(
                    window,
                    cx,
                    |_, last| {
                        assert!(last);
                        hides.set(hides.get() + 1);
                        true
                    },
                    |_, _| notifications.set(notifications.get() + 1),
                )
            });
            crate::Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1440.), px(1000.)));
        cx.run_until_parked();
        assert!(!cx.simulate_close());
        assert_eq!((hides.get(), notifications.get()), (1, 1));
        cx.update(|window, cx| {
            let view = crate::Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            view.update(cx, |shell, cx| shell.open_settings(window, cx));
        });
        cx.run_until_parked();
        let toggle = cx.debug_bounds("settings-close-to-tray").unwrap();
        cx.simulate_click(toggle.center(), Default::default());
        cx.run_until_parked();
        assert!(!SettingsFile::load(Some(path)).1.close_to_tray);
        // Last-window quit goes through the asynchronous editor guard.
        assert!(!cx.simulate_close());
        assert_eq!((hides.get(), notifications.get()), (1, 1));
        cx.run_until_parked();
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn completion_notifications_follow_the_switch_after_reconnect(cx: &mut gpui::TestAppContext) {
        use std::{sync::Arc, time::Instant};
        use work_core::{RunPhase, RunProjection, SettlementOutcome};

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        std::fs::write(&path, br#"{"locale":"zh-CN","notifyFinish":false}"#).unwrap();
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(
                    crate::data::Snapshot::fixture(),
                    None,
                    window.appearance(),
                    cx,
                );
                shell.settings._file_watcher = None;
                (shell.settings.file, shell.preferences) = SettingsFile::load(Some(path.clone()));
                shell
            });
            crate::Workbench::root(view, window, cx)
        });
        let view = cx.update(|window, cx| {
            crate::Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active()
        });
        for (width, enabled) in [(1440., true), (620., false)] {
            cx.simulate_resize(gpui::size(px(width), px(850.)));
            cx.update(|window, cx| {
                view.update(cx, |shell, cx| {
                    shell
                        .desktop_settings_section("settings-notifications", window, cx)
                        .unwrap();
                });
            });
            cx.run_until_parked();
            let toggle = cx.debug_bounds("settings-notify-finish").unwrap();
            cx.simulate_click(toggle.center(), Default::default());
            cx.run_until_parked();
            assert_eq!(
                SettingsFile::load(Some(path.clone())).1.notify_finish,
                enabled
            );
            cx.update(|_, cx| {
                view.update(cx, |shell, cx| {
                    shell.window_active = true;
                    shell.runtime.frame = None;
                    let index = shell.session.unwrap();
                    let id = shell.snapshot.sessions[index].id.clone();
                    let frame = |event: &str, cursor, phase, settlement_seq: Option<u64>| {
                        let mut projection = RunProjection::new(&id);
                        projection.cursor = Some(cursor);
                        projection.phase = phase;
                        crate::data::SessionFrame {
                            session_id: id.clone(),
                            projection,
                            history: Default::default(),
                            message_page: Default::default(),
                            settlement: settlement_seq.map(|seq| {
                                Arc::new(work_client::SessionSettlement {
                                    seq: Some(seq),
                                    run_id: None,
                                    execution_id: None,
                                    request_id: None,
                                })
                            }),
                            access: None,
                            dialogs: Vec::new(),
                            pending_resume: false,
                            event: event.into(),
                            tool_call_id: None,
                            thinking_boundary: None,
                            compaction_active: None,
                            observed_at: Instant::now(),
                        }
                    };
                    let completed = RunPhase::Settled(SettlementOutcome::Completed);
                    shell.apply_frame(index, frame("", 3, completed.clone(), Some(3)), cx);
                    assert!(shell.finish_notice.is_none());
                    shell.apply_frame(
                        index,
                        frame("agent_start", 4, RunPhase::Accepted, Some(3)),
                        cx,
                    );
                    shell.apply_frame(
                        index,
                        frame("connection_online", 5, completed.clone(), Some(5)),
                        cx,
                    );
                    assert_eq!(
                        shell
                            .finish_notice
                            .as_ref()
                            .map(|(message, _)| message.as_ref()),
                        enabled.then_some("任务已完成")
                    );
                    shell.finish_notice = None;
                    shell.apply_frame(index, frame("connection_online", 6, completed, Some(5)), cx);
                    assert!(shell.finish_notice.is_none());
                })
            });
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn strict_security_switch_in_collaboration_saves_on_and_off(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        std::fs::write(
            &path,
            br#"{"updateNetwork":{"strictSecurityMode":true,"proxy":"http://127.0.0.1:7890"}}"#,
        )
        .unwrap();
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(
                    crate::data::Snapshot::fixture(),
                    None,
                    window.appearance(),
                    cx,
                );
                (shell.settings.file, shell.preferences) = SettingsFile::load(Some(path.clone()));
                shell
            });
            crate::prepare_node_view(&view, window, cx, false);
            crate::Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1440.), px(1000.)));
        cx.update(|window, cx| {
            let view = crate::Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            view.update(cx, |shell, cx| {
                shell.open_collaboration_settings(window, cx)
            });
        });
        cx.run_until_parked();
        for enabled in [true, false] {
            let group = cx.debug_bounds("sign-in-and-security").unwrap();
            let toggle = cx.debug_bounds("strict-security-mode").unwrap();
            assert!(group.contains(&toggle.center()));
            cx.simulate_click(toggle.center(), Default::default());
            cx.run_until_parked();
            let document: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(document["strictCollaborationSecurity"], enabled);
            assert_eq!(document["updateNetwork"]["strictSecurityMode"], true);
            assert_eq!(document["updateNetwork"]["proxy"], "http://127.0.0.1:7890");
            assert!(cx.debug_bounds("choose-download-ca").is_none());
        }
    }

    #[test]
    fn agent_and_integration_navigation_stays_visible_without_a_chat_toggle() {
        let visible: Vec<_> = Section::NAVIGATION
            .iter()
            .flat_map(|(_, links)| *links)
            .filter(|entry| entry.section.visible())
            .map(|entry| entry.section)
            .collect();
        assert!(
            visible
                .windows(2)
                .any(|pair| pair == [Section::Configuration, Section::Agents])
        );
        assert!(
            visible
                .windows(2)
                .any(|pair| pair == [Section::DesktopTools, Section::ChatIntegrations])
        );
        assert!(!visible.contains(&Section::Skills));
    }

    #[test]
    fn code_wrapping_defaults_on_and_preserves_an_explicit_off_setting() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        let (mut file, mut prefs) = SettingsFile::load(Some(path.clone()));
        assert!(prefs.wrap_code);
        prefs.wrap_code = false;
        file.save(&mut prefs).unwrap();
        let (_, prefs) = SettingsFile::load(Some(path));
        assert!(!prefs.wrap_code);
        assert!(file::validate(&json!({"wrapCode": "false"})).is_err());
    }

    #[test]
    fn extension_guides_return_to_the_same_page_as_a_package_search() {
        for guide in [Integration::Goal, Integration::Mcp, Integration::Chat] {
            let destination = guide.destination();
            let results = search_destinations(guide.package());
            assert!(
                results.first().is_some_and(
                    |hit| hit.section == destination.section && hit.field == destination.field
                ),
                "{}",
                guide.package()
            );
        }
    }

    #[test]
    fn every_settings_field_is_searchable_by_both_localized_labels() {
        for &field in Field::ALL {
            for locale in Locale::OPTIONS {
                let label = field.label(locale);
                let results = search_destinations(label);
                assert!(
                    results.first().is_some_and(|result| {
                        result.field == Some(field) && result.section == field.details().section
                    }),
                    "expected the field for {label:?} first"
                );
                assert_eq!(
                    results
                        .iter()
                        .filter(|result| result.field == Some(field))
                        .count(),
                    1,
                    "expected one search result for {label:?}"
                );
            }
        }
    }

    #[test]
    fn settings_search_matches_aliases_and_prioritizes_exact_names() {
        let cases = [
            ("语言", Section::General, Some(Field::Language)),
            ("LANGUAGE", Section::General, Some(Field::Language)),
            ("locale", Section::General, Some(Field::Language)),
            ("后台模式", Section::General, Some(Field::BackgroundMode)),
            ("headless", Section::General, Some(Field::BackgroundMode)),
            ("系统托盘", Section::General, Some(Field::CloseToTray)),
            ("system tray", Section::General, Some(Field::CloseToTray)),
            ("简体中文", Section::General, Some(Field::Language)),
            ("English", Section::General, Some(Field::Language)),
            ("通知", Section::Notifications, None),
            (
                "会话完成通知",
                Section::Notifications,
                Some(Field::NotifyFinish),
            ),
            (
                "completion notification",
                Section::Notifications,
                Some(Field::NotifyFinish),
            ),
            (
                "手机扫码登录",
                Section::Collaboration,
                Some(Field::QuickPhoneLogin),
            ),
            (
                "Show Login QR Code",
                Section::Collaboration,
                Some(Field::QuickPhoneLogin),
            ),
            (
                "测试系统通知",
                Section::Notifications,
                Some(Field::TestNotification),
            ),
            (
                "Task and approval alerts",
                Section::Notifications,
                Some(Field::NotifyFinish),
            ),
            ("FONT SIZE", Section::Appearance, Some(Field::FontSize)),
            (
                "消息区域宽度",
                Section::Appearance,
                Some(Field::MessageWidth),
            ),
            ("chat width", Section::Appearance, Some(Field::MessageWidth)),
            ("海湾蓝", Section::Appearance, Some(Field::Theme)),
            ("REDDIT", Section::Appearance, Some(Field::Theme)),
            ("API KEY", Section::Configuration, None),
            ("模型", Section::Configuration, None),
            ("Models", Section::Configuration, None),
            ("服务商", Section::Configuration, None),
            ("供应商管理", Section::Configuration, None),
            ("Provider Management", Section::Configuration, None),
            ("资源目录", Section::ResourceCatalog, None),
            ("Resource Catalog", Section::ResourceCatalog, None),
            ("插件管理", Section::PluginManagement, None),
            ("Plugin Management", Section::PluginManagement, None),
            ("卸载插件", Section::PluginManagement, None),
            ("资源配置", Section::ResourceConfiguration, None),
            (
                "Resource Configuration",
                Section::ResourceConfiguration,
                None,
            ),
            ("会话资源配置", Section::ResourceConfiguration, None),
            ("当前会话能力", Section::ResourceConfiguration, None),
            (
                "Conversation Resources",
                Section::ResourceConfiguration,
                None,
            ),
            ("项目资源配置", Section::ResourceConfiguration, None),
            (
                "Project Resource Configuration",
                Section::ResourceConfiguration,
                None,
            ),
            ("扩展功能入口", Section::Agents, None),
            ("功能入口", Section::Agents, None),
            ("默认执行后端", Section::Agents, Some(Field::AgentBackend)),
            ("CLI 可执行文件", Section::Agents, Some(Field::AgentBackend)),
            ("Extension Feature Visibility", Section::Agents, None),
            (
                "工作协同快捷入口",
                Section::General,
                Some(Field::CollaborationShortcut),
            ),
            (
                "Collaboration Shortcut",
                Section::General,
                Some(Field::CollaborationShortcut),
            ),
            (
                "发现附近节点",
                Section::Collaboration,
                Some(Field::NearbyDiscovery),
            ),
            (
                "外网发现",
                Section::Collaboration,
                Some(Field::RemoteDiscovery),
            ),
            (
                "绑定设备",
                Section::Collaboration,
                Some(Field::RemoteDiscovery),
            ),
            (
                "共享密码",
                Section::Collaboration,
                Some(Field::SharingSecurity),
            ),
            ("2FA", Section::Collaboration, Some(Field::SharingSecurity)),
            ("信任域名", Section::Collaboration, Some(Field::WebEntry)),
            (
                "外部访问入口",
                Section::Collaboration,
                Some(Field::WebEntry),
            ),
            ("代码行号", Section::Appearance, Some(Field::CodeNumbers)),
            ("代码块自动换行", Section::Appearance, Some(Field::WrapCode)),
            ("全部展开", Section::Appearance, Some(Field::ToolActivity)),
            ("高级编辑", Section::General, Some(Field::SettingsFile)),
            ("高级设置", Section::General, Some(Field::SettingsFile)),
            ("SETTINGS JSON", Section::General, Some(Field::SettingsFile)),
            ("settings.json", Section::General, Some(Field::SettingsFile)),
            ("自动更新", Section::About, Some(Field::AppUpdate)),
            ("下载网络", Section::DownloadNetwork, None),
            ("gh-proxy", Section::DownloadNetwork, None),
            ("App updates", Section::About, Some(Field::AppUpdate)),
            ("飞书", Section::ChatIntegrations, None),
            ("wecom", Section::ChatIntegrations, None),
            ("native-host", Section::Agents, Some(Field::RpiHost)),
            ("智能体", Section::Agents, None),
            ("Desktop Tools", Section::DesktopTools, None),
            ("MCP", Section::DesktopTools, Some(Field::McpServers)),
            (
                "rpi-mcp-adapter",
                Section::DesktopTools,
                Some(Field::McpServers),
            ),
            ("rpi-goal", Section::General, Some(Field::GoalShortcut)),
            ("Git 快捷操作", Section::General, Some(Field::GitShortcut)),
            ("接入聊天软件", Section::ChatIntegrations, None),
            ("rpi-im-message", Section::ChatIntegrations, None),
            ("关于", Section::About, None),
            ("ABOUT", Section::About, None),
            ("捐赠", Section::About, None),
        ];
        for (query, section, field) in cases {
            let results = search_destinations(query);
            assert!(
                results
                    .first()
                    .is_some_and(|result| { result.section == section && result.field == field }),
                "unexpected first result for {query}"
            );
        }
        for query in ["font missingword", "代码审查", "审查结果呈现方式", "review"] {
            assert!(
                search_destinations(query).is_empty(),
                "unexpected result for {query}"
            );
        }
    }
}
