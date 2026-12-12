//! Runtime provider chooser and native subscription authorization.
use std::time::Duration;

use gpui::{Context, Div, FontWeight, Task, Window, div, prelude::*, px};
use work_client::WorkspaceClient;
use work_core::api::{
    ProviderCatalog, ProviderEntry, ProviderExtensionInstall, ProviderExtensionStatus,
    StoredCredential, SubscriptionCancel, SubscriptionChallenge, SubscriptionExchange,
    SubscriptionProvider, SubscriptionStart,
};

use super::{CredentialChange, Notice, ProviderSearch, Shell};

const SUBSCRIPTIONS: [SubscriptionProvider; 2] = [
    SubscriptionProvider::OpenaiCodex,
    SubscriptionProvider::Antigravity,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectoryGroup {
    Subscription,
    Vendor,
    Gateway,
    Local,
}

impl DirectoryGroup {
    const ALL: [Self; 4] = [Self::Subscription, Self::Vendor, Self::Gateway, Self::Local];

    fn for_provider(id: &str) -> Self {
        if subscription_for(id).is_some() {
            return Self::Subscription;
        }
        match id {
            "openrouter" | "siliconflow" | "siliconflow-cn" | "vercel" | "aihubmix"
            | "opencode-go" | "opencode-zen" | "modelscope" | "proxy" => Self::Gateway,
            "ollama" | "llama-cpp" | "lmstudio" | "lm-studio" => Self::Local,
            _ => Self::Vendor,
        }
    }

    fn title(self, shell: &Shell) -> &'static str {
        match self {
            Self::Subscription => shell.tr("订阅", "Subscriptions"),
            Self::Vendor => shell.tr("模型厂商", "Model Providers"),
            Self::Gateway => shell.tr("聚合与中转", "Gateways and Relays"),
            Self::Local => shell.tr("本地服务", "Local Services"),
        }
    }
}

pub(super) fn is_local_service(id: &str) -> bool {
    DirectoryGroup::for_provider(id) == DirectoryGroup::Local
}

fn subscription_name(provider: SubscriptionProvider) -> &'static str {
    match provider {
        SubscriptionProvider::OpenaiCodex => "ChatGPT / Codex",
        SubscriptionProvider::Antigravity => "Google Antigravity",
    }
}

fn subscription_for(id: &str) -> Option<SubscriptionProvider> {
    SUBSCRIPTIONS
        .into_iter()
        .find(|provider| provider.id() == id)
}

pub(super) fn provider_name(id: &str) -> &str {
    match id {
        "anthropic" => "Anthropic",
        "openai" => "OpenAI",
        "deepseek" => "DeepSeek",
        "openrouter" => "OpenRouter",
        "llama-cpp" => "llama.cpp",
        "ollama" => "Ollama",
        "lmstudio" | "lm-studio" => "LM Studio",
        "proxy" => "Proxy",
        "moonshot" => "Kimi",
        "siliconflow" => "SiliconFlow",
        "groq" => "Groq",
        "opencode-go" => "OpenCode Go",
        _ => match subscription_for(id) {
            Some(provider) => subscription_name(provider),
            None => id,
        },
    }
}

pub(super) fn entry_name<'a>(id: &'a str, entry: Option<&'a ProviderEntry>) -> &'a str {
    entry
        .and_then(|entry| entry.definition.as_ref())
        .map(|definition| definition.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| provider_name(id))
}

pub(super) enum QuickSetup {
    Loading { _task: Task<()> },
    Ready(Vec<String>),
    Failed(Option<String>),
}

struct Authorization {
    challenge: SubscriptionChallenge,
    client: WorkspaceClient,
    runtime: tokio::runtime::Handle,
}

impl Drop for Authorization {
    fn drop(&mut self) {
        let client = self.client.clone();
        let request = SubscriptionCancel {
            flow_id: self.challenge.flow_id.clone(),
        };
        self.runtime.spawn(async move {
            let _ = work_viewmodel::config_requests::bounded(
                "取消订阅登录",
                client.provider_subscription_cancel(request),
            )
            .await;
        });
    }
}

#[derive(Default)]
pub(super) enum ExtensionInstall {
    #[default]
    Idle,
    Installing {
        _task: Task<()>,
    },
    Complete(ProviderExtensionStatus),
    Failed,
}

pub(super) struct Dialog {
    provider: SubscriptionProvider,
    state: LoginState,
}

enum LoginState {
    Checking { _task: Task<()> },
    Install,
    CheckFailed,
    Starting { _task: Task<()> },
    Authorize(Box<Authorization>),
    Unavailable,
}

impl Dialog {
    pub(super) fn accepting_callback(&self) -> bool {
        matches!(self.state, LoginState::Authorize(_))
    }
}

fn install_subscription(panel: &super::Panel) -> Option<SubscriptionProvider> {
    let dialog = panel.subscription.as_ref()?;
    matches!(dialog.state, LoginState::Install).then_some(dialog.provider)
}

impl Shell {
    pub(super) fn load_quick_providers(&mut self, cx: &mut Context<Self>) {
        let Some(node) = &self.node else { return };
        let client = node.resource_client();
        let read = node.provider_request_runtime().spawn(async move {
            work_viewmodel::config_requests::bounded("读取可用供应商", client.provider_available())
                .await
        });
        self.provider_settings.quick_setup = Some(QuickSetup::Loading {
            _task: cx.spawn(async move |this, cx| {
                let setup = match read.await {
                    Ok(Ok(ids)) => QuickSetup::Ready(ids),
                    Ok(Err(error)) => QuickSetup::Failed(Some(error.to_string())),
                    Err(_) => QuickSetup::Failed(None),
                };
                let _ = this.update(cx, |shell, cx| {
                    shell.provider_settings.quick_setup = Some(setup);
                    cx.notify();
                });
            }),
        });
        cx.notify();
    }

    pub(super) fn provider_logo(&self, id: &str) -> Div {
        let palette = self.palette;
        let (path, color) = match id {
            "anthropic" => ("providers/claude", gpui::rgb(0xd97757).into()),
            "openai" | "openai-codex" => ("providers/openai", palette.text),
            "antigravity" | "google" | "google-gemini" => {
                ("providers/gemini", gpui::rgb(0x5685f8).into())
            }
            "deepseek" => ("providers/deepseek", gpui::rgb(0x4d6bfe).into()),
            "openrouter" => ("providers/openrouter", palette.text),
            _ => {
                let initial = provider_name(id)
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase();
                return div()
                    .size(px(22.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .bg(palette.hover)
                    .child(self.text(initial.to_string(), 12.0, palette.text));
            }
        };
        div()
            .flex_none()
            .child(crate::icons::icon(path, 22.0, color))
    }

    pub(super) fn provider_directory(
        &self,
        catalog: &ProviderCatalog,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let writable = self.provider_settings.writable_catalog().is_some();
        let columns = (width / 184.0).floor().clamp(1.0, 4.0) as u16;
        let query = self
            .provider_settings
            .search_query(ProviderSearch::Directory);
        let advanced = self.provider_settings.advanced_setup;
        let hint = if advanced {
            self.tr(
                "自定义连接、协议与模型能力，或管理已有供应商。",
                "Configure connections, protocols and model capabilities or manage a provider.",
            )
        } else {
            self.tr(
                "选择供应商 → 登录或填写密钥 → 选择模型",
                "Choose provider → Sign in or enter key → Choose model",
            )
        };
        let modes = [
            (false, self.tr("普通模式", "Basic mode")),
            (true, self.tr("高级模式", "Advanced mode")),
        ]
        .into_iter()
        .map(|(mode, label)| {
            self.setting_choice(
                ("provider-setup-mode", mode as usize),
                label,
                advanced == mode,
            )
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.provider_settings.advanced_setup = mode;
                cx.notify();
            }))
        });
        let panel = div().flex().flex_col().gap_3().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(modes)
                .child(self.text(hint, 12., palette.muted)),
        );
        if advanced {
            let configured: Vec<_> = catalog
                .providers
                .iter()
                .filter(|entry| {
                    entry.id.to_lowercase().contains(&query)
                        || entry_name(&entry.id, Some(entry))
                            .to_lowercase()
                            .contains(&query)
                })
                .collect();
            return panel
                .when(writable, |body| {
                    body.child(
                        self.provider_button(
                            "add-provider-definition",
                            self.tr("添加自定义供应商", "Add custom provider"),
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.open_new_provider(None, window, cx)
                        })),
                    )
                })
                .children(configured.into_iter().map(|entry| {
                    let id = entry.id.clone();
                    self.provider_button(
                        gpui::SharedString::from(format!("advanced-provider-{id}")),
                        "",
                    )
                    .justify_start()
                    .gap_2()
                    .h(px(44.))
                    .child(self.provider_logo(&id))
                    .child(
                        self.text(entry_name(&id, Some(entry)).to_owned(), 13., palette.text)
                            .truncate(),
                    )
                    .child(self.text(id.clone(), 12., palette.muted).truncate())
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.provider_settings.begin_provider_setup();
                        shell.open_provider_management(&id, window, cx);
                    }))
                }));
        }
        let body = match &self.provider_settings.quick_setup {
            None => panel,
            Some(QuickSetup::Loading { .. }) => panel.child(self.text(
                self.tr(
                    "正在读取节点支持的供应商…",
                    "Loading the node’s available providers…",
                ),
                13.0,
                palette.muted,
            )),
            Some(QuickSetup::Failed(detail)) => panel
                .child(self.text(
                    self.tr(
                        "无法读取节点支持的供应商。",
                        "Could not load the node’s available providers.",
                    ),
                    13.0,
                    palette.danger,
                ))
                .when_some(detail.as_ref(), |body, detail| {
                    body.child(self.text(detail.clone(), 13.0, palette.danger))
                })
                .when(writable, |body| {
                    body.child(
                        div().child(
                            self.setting_choice(
                                "retry-quick-setup",
                                self.tr("重试", "Retry"),
                                false,
                            )
                            .on_click(
                                cx.listener(|shell, _, _, cx| shell.load_quick_providers(cx)),
                            ),
                        ),
                    )
                }),
            Some(QuickSetup::Ready(ids)) => {
                let matching: Vec<_> = ids
                    .iter()
                    .map(String::as_str)
                    .filter(|id| {
                        let entry = catalog.providers.iter().find(|entry| entry.id == *id);
                        id.to_lowercase().contains(&query)
                            || entry_name(id, entry).to_lowercase().contains(&query)
                            || provider_name(id).to_lowercase().contains(&query)
                    })
                    .collect();
                panel
                    .when(ids.is_empty(), |body| {
                        body.child(self.text(
                            self.tr(
                                "节点未返回可用的供应商。",
                                "The node returned no available providers.",
                            ),
                            13.0,
                            palette.muted,
                        ))
                    })
                    .when(!ids.is_empty() && matching.is_empty(), |body| {
                        body.child(self.text(
                            self.tr("没有匹配的供应商。", "No matching providers."),
                            13.0,
                            palette.muted,
                        ))
                    })
                    .children(DirectoryGroup::ALL.into_iter().filter_map(|group| {
                        let entries: Vec<_> = matching
                            .iter()
                            .copied()
                            .filter(|id| DirectoryGroup::for_provider(id) == group)
                            .collect();
                        if entries.is_empty() {
                            return None;
                        }
                        Some(self.quick_provider_group(
                            group.title(self),
                            &entries,
                            catalog,
                            columns,
                            cx,
                        ))
                    }))
                    .when(
                        writable
                            && query.is_empty()
                            && SUBSCRIPTIONS
                                .iter()
                                .any(|provider| !ids.iter().any(|id| id == provider.id())),
                        |body| body.child(self.provider_extension_install_view(None, cx)),
                    )
            }
        };
        body.when(writable, |body| {
            body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.text(
                        self.tr("其他连接", "Other connections"),
                        12.0,
                        palette.muted,
                    ))
                    .child(
                        div().grid().grid_cols(columns).gap_2().child(
                            self.provider_focus_region(
                                "custom-provider-region",
                                self.provider_directory_tile(gpui::SharedString::from(
                                    "add-provider-definition",
                                ))
                                .tab_index(0)
                                .cursor_pointer()
                                .child(
                                    div()
                                        .flex_none()
                                        .size(px(22.0))
                                        .rounded(px(5.0))
                                        .bg(palette.subtle)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(crate::icons::icon("plus", 14.0, palette.muted)),
                                )
                                .child(self.provider_tile_label(
                                    self.tr("高级模式", "Advanced mode"),
                                    self.tr("自定义地址与协议", "Custom URL and protocol"),
                                ))
                                .on_click(cx.listener(
                                    |shell, _, window, cx| {
                                        shell.open_new_provider(None, window, cx);
                                    },
                                )),
                                cx,
                            ),
                        ),
                    ),
            )
        })
    }

    fn provider_directory_tile(&self, id: gpui::SharedString) -> gpui::Stateful<Div> {
        let palette = self.palette;
        div()
            .id(id)
            .min_w_0()
            .h(px(50.0))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.bg)
            .hover(move |tile| tile.bg(palette.hover))
            .focus(move |tile| tile.border_color(palette.strong_line))
    }

    fn provider_tile_label(&self, name: &str, detail: &str) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                self.text(name.to_owned(), 13.0, self.palette.text)
                    .truncate(),
            )
            .child(
                self.text(detail.to_owned(), 11.0, self.palette.muted)
                    .truncate(),
            )
    }

    fn quick_provider_group(
        &self,
        title: &str,
        ids: &[&str],
        catalog: &ProviderCatalog,
        columns: u16,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let writable = self.provider_settings.writable_catalog().is_some();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                self.text(title.to_owned(), 12.0, palette.muted)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(columns)
                    .gap_2()
                    .children(ids.iter().map(|&id| {
                        let entry = catalog.providers.iter().find(|entry| entry.id == id);
                        let name = entry_name(id, entry);
                        let group = DirectoryGroup::for_provider(id);
                        let saved = entry.is_some_and(|entry| match group {
                            DirectoryGroup::Local => entry.configured,
                            DirectoryGroup::Subscription => {
                                entry.stored_credential == StoredCredential::OAuth
                            }
                            _ => {
                                entry.configured
                                    || entry.stored_credential != StoredCredential::None
                                    || entry.config_key_present
                            }
                        });
                        let id = id.to_owned();
                        let detail = if saved {
                            self.tr("已配置", "Configured")
                        } else if group == DirectoryGroup::Local {
                            self.tr("配置服务地址", "Configure endpoint")
                        } else if group == DirectoryGroup::Subscription {
                            self.tr("登录订阅", "Sign in")
                        } else {
                            self.tr("使用 API Key", "Use an API key")
                        };
                        let row = self
                            .provider_directory_tile(gpui::SharedString::from(format!(
                                "quick-provider-{id}"
                            )))
                            .child(self.provider_logo(&id))
                            .child(self.provider_tile_label(name, detail))
                            .when(saved, |button| {
                                button.child(crate::icons::icon("check", 14.0, palette.success))
                            })
                            .when(writable, |button| {
                                button.tab_index(0).cursor_pointer().on_click(cx.listener({
                                    let id = id.clone();
                                    move |shell, _, window, cx| {
                                        shell.select_quick_provider(&id, window, cx)
                                    }
                                }))
                            });
                        self.provider_focus_region(
                            gpui::SharedString::from(format!("directory-provider-region-{id}")),
                            row,
                            cx,
                        )
                    })),
            )
    }

    fn select_quick_provider(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        if !panel.choosing_provider()
            || !matches!(&panel.quick_setup, Some(QuickSetup::Ready(ids)) if ids.iter().any(|item| item == id))
            || panel.writable_catalog().is_none()
        {
            return;
        }
        let subscription = subscription_for(id);
        let configured = panel.provider_entry(id).is_some_and(|entry| {
            entry.configured
                || entry.stored_credential != StoredCredential::None
                || entry.config_key_present
        });
        if !configured
            && subscription.is_some()
            && matches!(panel.extension_install, ExtensionInstall::Installing { .. })
        {
            return;
        }
        if is_local_service(id)
            && !panel
                .provider_entry(id)
                .is_some_and(|entry| entry.configured)
        {
            self.open_new_provider(Some(id), window, cx);
            return;
        }
        panel.begin_provider_setup();
        if configured {
            self.open_provider_management(id, window, cx);
        } else if let Some(provider) = subscription {
            self.begin_subscription(provider, window, cx);
        } else {
            self.begin_credential_edit(id, CredentialChange::SetKey, window, cx);
        }
    }

    pub(super) fn provider_subscription_action(
        &self,
        entry: &ProviderEntry,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let provider = subscription_for(&entry.id)?;
        let enabled = enabled
            && !matches!(
                self.provider_settings.extension_install,
                ExtensionInstall::Installing { .. }
            );
        Some(
            self.provider_button(
                "manage-provider-subscription",
                if entry.stored_credential == StoredCredential::OAuth {
                    self.tr("重新登录订阅", "Sign In Again")
                } else {
                    self.tr("登录订阅", "Sign In to Subscription")
                },
            )
            .when(!enabled, |button| button.opacity(0.55).tab_stop(false))
            .when(enabled, |button| {
                button.on_click(cx.listener(move |shell, _, window, cx| {
                    if shell
                        .provider_settings
                        .begin_management_action(provider.id())
                    {
                        shell.begin_subscription(provider, window, cx);
                    }
                }))
            }),
        )
    }

    fn provider_extension_install_view(
        &self,
        subscription: Option<SubscriptionProvider>,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let body = div().flex().flex_col().items_start().gap_2();
        match &self.provider_settings.extension_install {
            ExtensionInstall::Installing { .. } => body.child(self.text(
                self.tr("正在为当前节点安装 rpi-provider…", "Installing rpi-provider on the current node…"),
                13.0, palette.muted,
            )),
            ExtensionInstall::Complete(status) => {
                let label = match status {
                    ProviderExtensionStatus::Installed { version } => format!(
                        "{} v{version}", self.tr("当前节点已安装 rpi-provider", "Installed on this node: rpi-provider"),
                    ),
                    ProviderExtensionStatus::AlreadyInstalled => self.tr(
                        "当前节点已安装供应商扩展。", "The provider extension is already installed on this node.",
                    ).into(),
                };
                body.child(self.text(label, 13.0, palette.success))
            }
            state => body
                .child(self.text(
                    self.tr(
                        "订阅登录需要 rpi-provider。安装将使用官网发布包，作用于当前节点全局。",
                        "Subscription sign-in requires rpi-provider. Install the official release globally on the current node.",
                    ),
                    13.0, palette.muted,
                ))
                .when(matches!(state, ExtensionInstall::Failed), |body| {
                    body.child(self.text(self.tr(
                        "无法确认安装。请检查节点的网络和 rpi 版本，再重试。",
                        "Installation could not be confirmed. Check the node’s network and rpi version before retrying.",
                    ), 13.0, palette.danger))
                })
                .child(self.provider_button(
                    "install-provider-extension",
                    if matches!(state, ExtensionInstall::Failed) {
                        self.tr("重试安装 rpi-provider", "Retry rpi-provider Installation")
                    } else {
                        self.tr("安装 rpi-provider", "Install rpi-provider")
                    },
                ).on_click(cx.listener(move |shell, _, window, cx| {
                    if subscription.is_some() {
                        shell.focus_provider_modal(window, cx);
                    }
                    shell.install_provider_extension(subscription, cx);
                }))),
        }
    }

    fn install_provider_extension(
        &mut self,
        subscription: Option<SubscriptionProvider>,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.provider_settings;
        if subscription.is_some() && install_subscription(panel) != subscription {
            return;
        }
        let state = &mut panel.extension_install;
        if !matches!(state, ExtensionInstall::Idle | ExtensionInstall::Failed) {
            return;
        }
        let Some(node) = self.node.as_ref() else {
            return;
        };
        let client = node.resource_client();
        let task = node.provider_request_runtime().spawn(async move {
            tokio::time::timeout(
                Duration::from_secs(240),
                client.provider_extension_install(ProviderExtensionInstall { trusted: true }),
            )
            .await
            .ok()?
            .ok()
        });
        *state = ExtensionInstall::Installing {
            _task: cx.spawn(async move |this, cx| {
                let status = task.await.ok().flatten();
                let _ = this.update(cx, |shell, cx| {
                    let installed = status.is_some();
                    shell.provider_settings.extension_install =
                        status.map_or(ExtensionInstall::Failed, ExtensionInstall::Complete);
                    // Closing the dialog clears the sign-in intent while the installation finishes.
                    if let Some(provider) = subscription.filter(|&provider| {
                        installed
                            && install_subscription(&shell.provider_settings) == Some(provider)
                    }) {
                        shell.start_subscription(provider, cx);
                    }
                    if installed && shell.provider_settings.quick_setup.is_some() {
                        shell.load_quick_providers(cx);
                    }
                    cx.notify();
                });
            }),
        };
        cx.notify();
    }

    fn begin_subscription(
        &mut self,
        provider: SubscriptionProvider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &self.provider_settings;
        if panel.editing()
            || matches!(panel.extension_install, ExtensionInstall::Installing { .. })
            || panel.writable_catalog().is_none()
            || self.node.is_none()
        {
            return;
        }
        self.provider_settings.notice = None;
        self.check_subscription_extension(provider, cx);
        self.search.clear();
        self.focus_provider_modal(window, cx);
    }

    fn check_subscription_extension(
        &mut self,
        provider: SubscriptionProvider,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = &self.node else { return };
        let client = node.resource_client();
        let check = node.provider_request_runtime().spawn(async move {
            work_viewmodel::config_requests::bounded(
                "检查供应商扩展安装状态",
                client.provider_extension_installed(),
            )
            .await
        });
        let task = cx.spawn(async move |this, cx| {
            let status = check.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |shell, cx| {
                let panel = &mut shell.provider_settings;
                let Some(dialog) = panel.subscription.as_mut().filter(|dialog| {
                    dialog.provider == provider
                        && matches!(dialog.state, LoginState::Checking { .. })
                }) else {
                    return;
                };
                match status {
                    Some(Some(true)) => shell.start_subscription(provider, cx),
                    Some(_) => {
                        if matches!(panel.extension_install, ExtensionInstall::Complete(_)) {
                            panel.extension_install = ExtensionInstall::Idle;
                        }
                        dialog.state = LoginState::Install;
                    }
                    None => dialog.state = LoginState::CheckFailed,
                }
                cx.notify();
            });
        });
        self.provider_settings.subscription = Some(Dialog {
            provider,
            state: LoginState::Checking { _task: task },
        });
        cx.notify();
    }

    fn start_subscription(&mut self, provider: SubscriptionProvider, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        let (Some(catalog), Some(node)) = (panel.writable_catalog(), self.node.as_ref()) else {
            if let Some(dialog) = panel.subscription.as_mut() {
                dialog.state = LoginState::Unavailable;
            }
            return;
        };
        let request = SubscriptionStart {
            provider,
            expected_revision: catalog.revision.clone(),
        };
        let client = node.resource_client();
        let runtime = node.provider_request_runtime().handle().clone();
        let request_runtime = runtime.clone();
        let start = runtime.spawn(async move {
            let challenge = tokio::time::timeout(
                Duration::from_secs(25),
                client.provider_subscription_start(request),
            )
            .await
            .ok()?
            .ok()?;
            Some(Authorization {
                challenge,
                client,
                runtime: request_runtime,
            })
        });
        let task = cx.spawn(async move |this, cx| {
            let state = start
                .await
                .ok()
                .flatten()
                .filter(|auth| provider.accepts_authorization_url(&auth.challenge.url))
                .map_or(LoginState::Unavailable, |auth| {
                    LoginState::Authorize(Box::new(auth))
                });
            let _ = this.update(cx, |shell, cx| {
                if let Some(dialog) =
                    shell
                        .provider_settings
                        .subscription
                        .as_mut()
                        .filter(|dialog| {
                            dialog.provider == provider
                                && matches!(dialog.state, LoginState::Starting { .. })
                        })
                {
                    dialog.state = state;
                    cx.notify();
                }
            });
        });
        panel.subscription = Some(Dialog {
            provider,
            state: LoginState::Starting { _task: task },
        });
    }

    pub(super) fn submit_subscription(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let origin = self.navigation_node_key();
        let panel = &mut self.provider_settings;
        if !panel.entering_subscription_callback()
            || !self.search.buffer.is_committed()
            || self.search.buffer.text.trim().is_empty()
        {
            return;
        }
        let callback = std::mem::take(&mut self.search.buffer.text);
        self.search.clear();
        let Some(Dialog {
            provider,
            state: LoginState::Authorize(auth),
        }) = panel.subscription.take()
        else {
            return;
        };
        let runtime = auth.runtime.clone();
        let exchange = runtime.spawn({
            let client = auth.client.clone();
            async move {
                let request = SubscriptionExchange {
                    flow_id: auth.challenge.flow_id.clone(),
                    callback,
                };
                let receipt = tokio::time::timeout(
                    Duration::from_secs(50),
                    client.provider_subscription_exchange(request),
                )
                .await;
                drop(auth);
                let receipt = receipt.ok()?.ok()?;
                let catalog = work_viewmodel::config_requests::bounded(
                    "回读订阅凭据状态",
                    client.provider_catalog(),
                )
                .await
                .ok()?;
                Some((receipt, catalog)).filter(|(receipt, catalog)| {
                    catalog.revision == receipt.catalog.revision
                        && catalog.providers.iter().any(|entry| {
                            entry.id == provider.id()
                                && entry.stored_credential == StoredCredential::OAuth
                        })
                })
            }
        });
        panel.leave_for_write(Some(provider.id()));
        panel.writing = true;
        panel.pending = Some(cx.spawn(async move |this, cx| {
            let result = exchange.await.ok().flatten();
            let _ = this.update(cx, |shell, cx| {
                let same_node = origin == shell.navigation_node_key();
                let panel = &mut shell.provider_settings;
                panel.pending = None;
                panel.writing = false;
                if !same_node {
                    panel.models_after_read = None;
                    panel.catalog = None;
                    shell.refresh_open_provider_catalog(cx);
                    cx.notify();
                    return;
                }
                panel.needs_refresh = result.is_none();
                panel.notice = Some(match result {
                    Some((receipt, catalog)) => {
                        panel.catalog = Some(Ok(catalog));
                        panel.reveal_provider(provider.id().to_owned());
                        Notice::Saved {
                            requires_restart: receipt.requires_restart,
                        }
                    }
                    None => Notice::SubscriptionUnconfirmed,
                });
                cx.notify();
            });
        }));
        self.focus_settings_title(window);
        cx.notify();
    }

    pub(super) fn subscription_form(&self, dialog: &Dialog, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let form = div().flex().flex_col().gap_3().child(
            self.text(subscription_name(dialog.provider), 16.0, palette.text)
                .font_weight(FontWeight::SEMIBOLD),
        );
        let provider = dialog.provider;
        let form = match &dialog.state {
            LoginState::Checking { .. } => form.child(self.text(
                self.tr("正在检查 rpi-provider 安装状态…", "Checking whether rpi-provider is installed…"),
                13.0,
                palette.muted,
            )),
            LoginState::Install => form.child(self.provider_extension_install_view(Some(provider), cx)),
            LoginState::CheckFailed => form.child(self.text(
                self.tr("无法检查当前节点的 rpi-provider 安装状态。", "Could not check whether rpi-provider is installed on this node."),
                13.0,
                palette.danger,
            )),
            LoginState::Starting { .. } => form.child(self.text(
                self.tr("正在向节点请求授权…", "Requesting authorization from the node…"),
                13.0,
                palette.muted,
            )),
            LoginState::Unavailable => form
                .child(self.text(
                    self.tr(
                        "节点未能开始授权。",
                        "The node could not start authorization.",
                    ),
                    13.0,
                    palette.muted,
                ))
                .when(dialog.provider == SubscriptionProvider::Antigravity, |form| {
                    form.child(self.text(
                        self.tr("Antigravity 还需要在节点上配置 Google OAuth 客户端。", "Antigravity also requires a Google OAuth client configured on the node."),
                        13.0,
                        palette.muted,
                    ))
                }),
            LoginState::Authorize(auth) => {
                let url = auth.challenge.url.clone();
                let replacing = self.provider_settings.writable_catalog().is_some_and(|catalog| {
                    catalog.providers.iter().any(|entry| {
                        entry.id == dialog.provider.id() && entry.stored_credential != StoredCredential::None
                    })
                });
                form.child(self.text(
                    self.tr(
                        "在浏览器完成授权，然后粘贴回调地址或授权码。如果 localhost 页面无法打开，请复制浏览器地址栏中的完整地址。",
                        "Authorize in your browser, then paste the callback URL or code. If the localhost page cannot load, copy the full URL from the address bar.",
                    ),
                    13.0,
                    palette.text,
                ))
                .when(replacing, |form| {
                    form.child(self.text(
                        self.tr("完成登录会替换节点上此供应商的已保存凭据。", "Finishing sign-in replaces the saved credentials for this provider on the node."),
                        13.0,
                        palette.muted,
                    ))
                })
                .child(div().child(
                    self.provider_button("open-subscription-authorization", self.tr("打开授权页面", "Open Authorization Page"))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            cx.open_url(&url);
                            shell.search.focus.focus(window);
                        })),
                ))
                .child(div().flex().items_center().h(px(44.0)).px_2().rounded(px(8.0))
                    .border_1().border_color(palette.strong_line).child(self.search_input_element(cx)))
            }
        };
        form.child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap_2()
                .child(
                    self.provider_button("cancel-subscription", self.tr("取消", "Cancel"))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.cancel_provider_edit(window, cx)
                        })),
                )
                .when(
                    matches!(
                        dialog.state,
                        LoginState::CheckFailed | LoginState::Unavailable
                    ),
                    |actions| {
                        actions.child(
                            self.provider_button(
                                "retry-subscription",
                                self.tr("重试登录", "Retry Sign-In"),
                            )
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    shell.focus_provider_modal(window, cx);
                                    shell.check_subscription_extension(provider, cx);
                                },
                            )),
                        )
                    },
                )
                .when(dialog.accepting_callback(), |actions| {
                    actions.child(
                        self.provider_button(
                            "submit-subscription",
                            self.tr("完成登录", "Finish Sign-In"),
                        )
                        .on_click(
                            cx.listener(|shell, _, window, cx| {
                                shell.submit_subscription(window, cx)
                            }),
                        ),
                    )
                }),
        )
    }
}
