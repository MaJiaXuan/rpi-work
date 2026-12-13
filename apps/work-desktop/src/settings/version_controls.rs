use std::{collections::BTreeMap, path::Path};

use gpui::{
    Context, Div, FontWeight, PathPromptOptions, PromptButton, PromptLevel, Window, div,
    prelude::*, px,
};
use work_update::native::gpui::{NetworkField, NetworkSettings};

use super::{
    Destination, Field, HostStatus, InstallFeedback, SaveStatus, Section, SettingsRow, Shell,
    UpdateStatus, Updates,
};
use crate::{
    icons::icon,
    shell::editor::SearchInput,
    updates::{HostInstallProgress, HostPathStatus, HostReload},
};

struct SourceGroup {
    zh: &'static str,
    en: &'static str,
    sources: &'static [(&'static str, &'static str, &'static str)],
}

const GROUPS: &[SourceGroup] = &[
    SourceGroup {
        zh: "更新",
        en: "Updates",
        sources: &[
            (
                "RPI_WORK_UPDATE_METADATA_URL",
                "应用更新元数据",
                "App update metadata",
            ),
            (
                "RPI_WORK_UPDATE_RELEASES_URL",
                "应用发布目录",
                "App release directory",
            ),
            (
                "RPI_WORK_RUNTIME_METADATA_URL",
                "rpi 宿主版本元数据",
                "rpi host metadata",
            ),
            (
                "RPI_WORK_RUNTIME_RELEASES_URL",
                "rpi 宿主发布目录",
                "rpi host releases",
            ),
        ],
    },
    SourceGroup {
        zh: "资源",
        en: "Resources",
        sources: &[
            ("RPI_PORTAL_URL", "资源目录", "Resource directory"),
            ("RPI_WORK_SKILLS_PORTAL_URL", "技能目录", "Skill directory"),
            (
                "RPI_WORK_EXTENSIONS_PORTAL_URL",
                "扩展目录",
                "Extension directory",
            ),
            (
                "RPI_WORK_PACKAGES_PORTAL_URL",
                "Agent Package 目录",
                "Agent Package directory",
            ),
            (
                "RPI_WORK_PACKAGE_RELEASES_URL",
                "Skill 与 Package 发布源",
                "Skill and Package publisher",
            ),
            (
                "RPI_WORK_PROVIDER_CDN_URL",
                "模型扩展镜像",
                "Provider extension mirror",
            ),
            (
                "RPI_WORK_PLUGIN_CDN_INDEX_URL",
                "桌面插件镜像索引",
                "Desktop plugin mirror index",
            ),
            (
                "RPI_WORK_PLUGIN_INDEX_URL",
                "桌面插件发布索引",
                "Desktop plugin publisher index",
            ),
            (
                "RPI_WORK_PLUGIN_RELEASES_API_URL",
                "桌面插件版本列表 API",
                "Desktop plugin release API",
            ),
        ],
    },
    SourceGroup {
        zh: "下载",
        en: "Downloads",
        sources: &[
            (
                "RPI_WORK_APP_DOWNLOAD_URL",
                "Android 下载链接",
                "Android download link",
            ),
            (
                "RPI_CDN_BASE_URL",
                "官方资源镜像根地址",
                "Official mirror base",
            ),
            (
                "RPI_WORK_NPM_REGISTRY_URL",
                "Agent 安装 npm 源",
                "Agent installation npm registry",
            ),
            (
                "RPI_WORK_NODEJS_PAGE_URL",
                "Node.js 下载页",
                "Node.js downloads",
            ),
        ],
    },
    SourceGroup {
        zh: "帮助",
        en: "Help",
        sources: &[
            (
                "RPI_WORK_PROJECT_PAGE_URL",
                "WorkrPi 项目页",
                "WorkrPi project page",
            ),
            (
                "RPI_WORK_HOST_PAGE_URL",
                "rpi 宿主项目页",
                "rpi host project page",
            ),
            (
                "RPI_WORK_EXTENSIONS_PAGE_URL",
                "rpi 扩展项目页",
                "rpi extensions project page",
            ),
            (
                "RPI_WORK_RELEASE_PAGE_URL",
                "浏览器发布页",
                "Release page in browser",
            ),
            ("RPI_WORK_DONATION_URL", "赞助页", "Donation page"),
            (
                "RPI_WORK_ACP_GUIDE_URL",
                "ACP 安装指南",
                "ACP install guide",
            ),
            (
                "RPI_WORK_OPENCODE_PAGE_URL",
                "OpenCode 安装指南",
                "OpenCode install guide",
            ),
            ("RPI_WORK_GOAL_GUIDE_URL", "目标模式指南", "Goal mode guide"),
            (
                "RPI_WORK_CHAT_GUIDE_URL",
                "接入聊天软件指南",
                "Chat integrations guide",
            ),
            (
                "RPI_WORK_MCP_GUIDE_URL",
                "MCP 安装指南",
                "MCP install guide",
            ),
        ],
    },
];

fn sources() -> impl Iterator<Item = &'static (&'static str, &'static str, &'static str)> {
    GROUPS.iter().flat_map(|group| group.sources)
}

fn source_group(field: NetworkField) -> Option<usize> {
    let NetworkField::Source(key) = field else {
        return None;
    };
    GROUPS
        .iter()
        .position(|g| g.sources.iter().any(|s| s.0 == key))
}

pub(in crate::shell) fn network_fields() -> impl Iterator<Item = NetworkField> {
    [
        NetworkField::Proxy,
        NetworkField::Cdn,
        NetworkField::GitHubPrefix,
    ]
    .into_iter()
    .chain(sources().map(|(key, _, _)| NetworkField::Source(key)))
}

pub(in crate::shell) struct NetworkForm {
    github_prefix: SearchInput,
    proxy: SearchInput,
    cdn: SearchInput,
    urls: BTreeMap<&'static str, SearchInput>,
    expanded: [bool; GROUPS.len()],
    invalid: Option<NetworkField>,
    reveal_error: bool,
    save_failed: bool,
}

fn parse_network_fields<'a>(
    value: impl Fn(NetworkField) -> &'a str,
) -> Result<NetworkSettings, NetworkField> {
    let github = value(NetworkField::GitHubPrefix);
    let mut network =
        NetworkSettings::parse(value(NetworkField::Proxy), value(NetworkField::Cdn), github)
            .map_err(|field| {
                // The accelerator is displayed above the proxy, which the shared parser checks first.
                NetworkSettings::parse("", "", github)
                    .err()
                    .unwrap_or(field)
            })?;
    for &(key, _, _) in sources() {
        let field = NetworkField::Source(key);
        network.set_url(key, value(field)).map_err(|_| field)?;
    }
    Ok(network)
}

impl NetworkForm {
    fn parsed(&self) -> Result<NetworkSettings, NetworkField> {
        parse_network_fields(|field| &self.input(field).buffer.text)
    }

    pub(super) fn changed(&self, saved: &NetworkSettings) -> bool {
        self.parsed().map_or(true, |network| network != *saved)
    }

    pub(in crate::shell) fn input(&self, field: NetworkField) -> &SearchInput {
        match field {
            NetworkField::Proxy => &self.proxy,
            NetworkField::Cdn => &self.cdn,
            NetworkField::GitHubPrefix => &self.github_prefix,
            NetworkField::Source(key) => &self.urls[key],
        }
    }

    pub(in crate::shell) fn input_mut(&mut self, field: NetworkField) -> &mut SearchInput {
        match field {
            NetworkField::Proxy => &mut self.proxy,
            NetworkField::Cdn => &mut self.cdn,
            NetworkField::GitHubPrefix => &mut self.github_prefix,
            NetworkField::Source(key) => self.urls.get_mut(key).expect("known download source"),
        }
    }
}

fn app_candidate(status: &UpdateStatus) -> Option<(&str, bool)> {
    match status {
        UpdateStatus::Available(release) => Some((&release.manifest.version, false)),
        UpdateStatus::Ready { version, .. } => Some((version, true)),
        _ => None,
    }
}

impl Shell {
    pub(super) fn ensure_download_network_form(&mut self, cx: &mut Context<Self>) {
        if self.settings.update_network_form.is_some() {
            return;
        }
        let network = self.download_network();
        let mut proxy = SearchInput::new(cx);
        proxy.set_value(network.proxy().unwrap_or_default());
        let mut cdn = SearchInput::new(cx);
        cdn.set_value(network.cdn().unwrap_or_default());
        let mut github_prefix = SearchInput::new(cx);
        github_prefix.set_value(network.github_prefix().unwrap_or_default());
        let urls = sources()
            .map(|&(key, _, _)| {
                let mut input = SearchInput::new(cx);
                input.set_value(network.url_override(key).map_or("", |url| url.as_str()));
                (key, input)
            })
            .collect();
        self.settings.update_network_form = Some(NetworkForm {
            proxy,
            cdn,
            github_prefix,
            urls,
            expanded: [false; GROUPS.len()],
            invalid: None,
            reveal_error: false,
            save_failed: false,
        });
    }

    pub(super) fn confirm_network_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .settings
            .update_network_form
            .as_ref()
            .is_some_and(|f| f.changed(self.download_network()))
        {
            return false;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            self.tr(
                "要保存下载网络设置的更改吗？",
                "Save changes to download settings?",
            ),
            None,
            &[
                PromptButton::ok(self.tr("保存", "Save")),
                PromptButton::new(self.tr("放弃更改", "Discard changes")),
                PromptButton::cancel(self.tr("继续编辑", "Keep editing")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = answer.await else { return };
            let _ = this.update_in(cx, |shell, window, cx| {
                if !shell.settings.open || shell.settings.update_network_form.is_none() {
                    return;
                }
                if choice == 1 {
                    shell.settings.update_network_form = None;
                } else {
                    shell.select_settings_destination(
                        Destination {
                            section: Section::DownloadNetwork,
                            field: None,
                        },
                        window,
                        cx,
                    );
                    if choice != 0 || !shell.save_update_network(window, cx) {
                        return;
                    }
                }
                shell.close_settings(window, cx);
            });
        })
        .detach();
        true
    }

    fn save_update_network(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(form) = &mut self.settings.update_network_form else {
            return false;
        };
        form.save_failed = false;
        form.invalid = None;
        let network = match form.parsed() {
            Ok(network) => network,
            Err(field) => {
                if let Some(group) = source_group(field) {
                    form.expanded[group] = true;
                }
                form.invalid = Some(field);
                form.reveal_error = true;
                cx.on_next_frame(window, move |shell, window, _| {
                    if shell.settings.section == Section::DownloadNetwork
                        && let Some(form) = &shell.settings.update_network_form
                        && form.invalid == Some(field)
                    {
                        form.input(field).focus.focus(window);
                    }
                });
                cx.notify();
                return false;
            }
        };
        let previous = std::mem::replace(&mut self.preferences.update_network, network);
        if self.settings.file.save(&mut self.preferences).is_err() {
            self.preferences.update_network = previous;
            form.save_failed = true;
            cx.notify();
            return false;
        }
        self.device_preferences_changed();
        self.settings.save_status = SaveStatus::Saved;
        self.sync_update_network(cx);
        let form = self.settings.update_network_form.as_mut().unwrap();
        let network = &self.preferences.update_network;
        form.proxy.set_value(network.proxy().unwrap_or_default());
        form.cdn.set_value(network.cdn().unwrap_or_default());
        form.github_prefix
            .set_value(network.github_prefix().unwrap_or_default());
        for (&key, input) in &mut form.urls {
            input.set_value(network.url_override(key).map_or("", |url| url.as_str()));
        }
        cx.notify();
        true
    }

    fn network_error(&self, field: NetworkField, label: &str) -> String {
        let hint = match field {
            NetworkField::Proxy => self.tr(
                "请填写 HTTP、HTTPS、SOCKS5 或 SOCKS5H 代理主机和端口。",
                "Enter an HTTP, HTTPS, SOCKS5 or SOCKS5H host and optional port.",
            ),
            NetworkField::Source(key) if key.ends_with("PORTAL_URL") => self.tr(
                "请填写完整的 HTTP 或 HTTPS 地址。",
                "Use a full HTTP or HTTPS URL.",
            ),
            NetworkField::Source(
                "RPI_WORK_PACKAGE_RELEASES_URL"
                | "RPI_WORK_PLUGIN_INDEX_URL"
                | "RPI_WORK_PLUGIN_CDN_INDEX_URL",
            ) => self.tr(
                "请使用 HTTPS 地址或本机回环 HTTP 地址。",
                "Use HTTPS or a local loopback HTTP URL.",
            ),
            _ => self.tr(
                "请填写完整的 HTTPS 地址，例如 https://example.com/path。",
                "Use a full HTTPS URL such as https://example.com/path.",
            ),
        };
        let suffix = if matches!(field, NetworkField::Source(_)) && !label.ends_with("地址") {
            self.tr("地址无效。", " URL is invalid.")
        } else {
            self.tr("无效。", " is invalid.")
        };
        format!("{label}{suffix} {hint}")
    }

    pub(super) fn download_network_actions(&self, cx: &Context<Self>) -> Div {
        let Some(form) = &self.settings.update_network_form else {
            return div();
        };
        let changed = form.changed(self.download_network());
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .when(form.save_failed, |bar| {
                bar.child(self.text(
                    self.tr(
                        "保存下载网络设置失败。",
                        "Could not save download settings.",
                    ),
                    13.,
                    self.palette.danger,
                ))
            })
            .child(
                self.dialog_button(
                    "save-update-network",
                    self.tr("保存", "Save"),
                    changed,
                    changed,
                )
                .h(self.settings_action_height())
                .px_4()
                .when(changed, |button| {
                    button
                        .tab_index(0)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.save_update_network(window, cx);
                        }))
                }),
            )
    }

    pub(super) fn download_network_settings(
        &mut self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<SettingsRow> {
        let reveal = self
            .settings
            .update_network_form
            .as_mut()
            .is_some_and(|form| std::mem::take(&mut form.reveal_error));
        let Some(form) = self.settings.update_network_form.as_ref() else {
            return Vec::new();
        };
        let invalid = form
            .invalid
            .filter(|&field| form.parsed().err() == Some(field));
        let palette = self.palette;
        let mut rows = Vec::new();
        let mut focus_rows = Vec::new();
        let mut field = |rows: &mut Vec<SettingsRow>,
                         field,
                         label: &'static str,
                         clear_label: &'static str,
                         id| {
            let index = rows.len() + 1; // The first child is the settings title.
            if reveal && invalid == Some(field) {
                // The group may be visible for the first time, before the viewport has bounds.
                self.settings.content_scroll.scroll_to_top_of_item(index);
            }
            let input = form.input(field);
            focus_rows.push((index, input.focus.clone()));
            let row = div()
                .mt_3()
                .flex()
                .flex_col()
                .gap_1()
                .child(self.text(label, 13.0, palette.text))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .min_h(px(42.0))
                        .px_2()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(if invalid == Some(field) {
                            palette.danger
                        } else if input.focus.is_focused(window) {
                            palette.info
                        } else {
                            palette.line
                        })
                        .bg(palette.subtle)
                        .child(self.update_network_input(field, cx))
                        .when(!input.buffer.text.is_empty(), |row| {
                            row.child(
                                self.navigation_tooltip(
                                    self.button(id, "")
                                        .size(Self::COMPACT_ICON_SIZE)
                                        .px_0()
                                        .child(icon("x", 14.0, palette.muted))
                                        .on_click(cx.listener(move |shell, _, window, cx| {
                                            if let Some(form) =
                                                &mut shell.settings.update_network_form
                                            {
                                                let input = form.input_mut(field);
                                                input.clear();
                                                input.focus.focus(window);
                                                cx.notify();
                                            }
                                        })),
                                    clear_label,
                                ),
                            )
                        }),
                )
                .when(invalid == Some(field), |row| {
                    row.child(self.text(self.network_error(field, label), 13., palette.danger))
                });
            rows.push(SettingsRow(None, row.into_any_element()));
        };
        let sources = std::iter::once((self.tr("直连", "Direct"), ""))
            .chain(work_host::GITHUB_PREFIX_PRESETS.iter().copied())
            .enumerate()
            .map(|(index, (label, url))| {
                let selected = form.github_prefix.buffer.text.trim().trim_end_matches('/')
                    == url.trim_end_matches('/');
                self.setting_choice(("download-source", index), label, selected)
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if let Some(form) = &mut shell.settings.update_network_form {
                            form.github_prefix.set_value(url);
                            form.invalid = None;
                            cx.notify();
                        }
                    }))
            });
        let presets = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.text(
                self.tr(
                    "应用更新、rpi 宿主和本机资源库的下载共用此设置。",
                    "App updates, the rpi host, and the local resource library share these download settings.",
                ),
                13.0,
                palette.muted,
            ))
            .child(self.text(self.tr("GitHub 加速源", "GitHub Accelerator"), 14.0, palette.text))
            .child(div().flex().flex_wrap().gap_2().children(sources));
        rows.push(SettingsRow(None, presets.into_any_element()));
        field(
            &mut rows,
            NetworkField::GitHubPrefix,
            self.tr("加速源地址", "Accelerator URL"),
            self.tr("清空加速源地址", "Clear accelerator URL"),
            "clear-github-prefix",
        );
        field(
            &mut rows,
            NetworkField::Proxy,
            self.tr("代理地址", "Proxy URL"),
            self.tr("清空代理地址", "Clear proxy URL"),
            "clear-update-proxy",
        );
        rows.push(SettingsRow(
            None,
            self.text(
                self.tr(
                    "代理留空时使用系统网络设置。",
                    "Leave the proxy blank to use the default network settings.",
                ),
                12.,
                palette.muted,
            )
            .mt_1()
            .into_any_element(),
        ));
        field(
            &mut rows,
            NetworkField::Cdn,
            self.tr("应用更新镜像根地址", "App update mirror base"),
            self.tr("恢复默认镜像", "Restore default mirror"),
            "clear-update-cdn",
        );
        for (index, group) in GROUPS.iter().enumerate() {
            let expanded = form.expanded[index];
            let custom = group
                .sources
                .iter()
                .filter(|(key, _, _)| !form.urls[key].buffer.text.trim().is_empty())
                .count();
            let changed = group
                .sources
                .iter()
                .filter(|(key, _, _)| {
                    form.urls[key].buffer.text.trim()
                        != self
                            .download_network()
                            .url_override(key)
                            .map_or("", |url| url.as_str())
                })
                .count();
            let mut summary = format!(
                "{} {custom}/{}",
                self.tr("已自定义", "Custom"),
                group.sources.len()
            );
            if changed > 0 {
                summary.push_str(&format!(" · {} {changed}", self.tr("未保存", "Unsaved")));
            }
            let header = self
                .button(("download-group", index), "")
                .w_full()
                .mt_2()
                .gap_2()
                .tab_index(0)
                .h(px(if self.settings.compact { 44. } else { 36. }))
                .focus(|b| b.bg(palette.hover))
                .child(icon(
                    if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    15.,
                    palette.muted,
                ))
                .child(
                    self.text(self.tr(group.zh, group.en), 14., palette.text)
                        .font_weight(FontWeight::MEDIUM)
                        .flex_1(),
                )
                .child(self.text(
                    summary,
                    12.,
                    if invalid.and_then(source_group) == Some(index) {
                        palette.danger
                    } else {
                        palette.muted
                    },
                ))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if let Some(form) = &mut shell.settings.update_network_form {
                        form.expanded[index] = !form.expanded[index];
                        cx.notify();
                    }
                }));
            rows.push(SettingsRow(None, header.into_any_element()));
            if expanded {
                for &(key, zh, en) in group.sources {
                    field(
                        &mut rows,
                        NetworkField::Source(key),
                        self.tr(zh, en),
                        self.tr("恢复默认地址", "Restore default URL"),
                        key,
                    );
                }
            }
        }
        self.settings.focus_rows.extend(focus_rows);
        rows
    }

    pub(super) fn confirm_app_update(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((version, ready)) = app_candidate(&cx.global::<Updates>().status) else {
            return;
        };
        let version = version.to_owned();
        let (action, detail) = if ready {
            (
                self.tr("重启并安装", "Restart and Install"),
                self.tr("重启会关闭所有工作台窗口。请先保存草稿，并等待正在运行的任务结束。", "Restarting closes all workbench windows. Save drafts and wait for running tasks to finish."),
            )
        } else {
            (
                self.tr("下载更新", "Download Update"),
                self.tr(
                    "下载完成后，可在方便时重启并安装。",
                    "After the download, restart and install when you’re ready.",
                ),
            )
        };
        let answer = window.prompt(
            if ready {
                PromptLevel::Warning
            } else {
                PromptLevel::Info
            },
            &format!("{action} · WorkrPi v{version}"),
            Some(detail),
            &[
                PromptButton::ok(action),
                PromptButton::cancel(self.tr("稍后", "Later")),
            ],
            cx,
        );
        cx.spawn(async move |_, cx| {
            if answer.await == Ok(0) {
                let _ = cx.update(|cx| {
                    if app_candidate(&cx.global::<Updates>().status)
                        == Some((version.as_str(), ready))
                    {
                        if ready {
                            crate::shell::exit_guard::install(version, cx)
                        } else {
                            Updates::download(cx)
                        }
                    }
                });
            }
        })
        .detach();
    }

    fn confirm_host_update(&self, window: &mut Window, cx: &mut Context<Self>) {
        let update = cx.global::<Updates>();
        let Some(release) = update.host_update_candidate() else {
            return;
        };
        let Some(current) = &update.host_runtime else {
            return;
        };
        let current = &current.version;
        let version = release.version.clone();
        let action = self.tr("更新宿主", "Update Host");
        let answer = window.prompt(
            PromptLevel::Info,
            &format!("{action} · v{current} → v{version}"),
            Some(self.tr(
                "将下载并验证官方 rpi 版本。新会话自动使用新版，已有会话可以在空闲后重启。",
                "Download and verify the official rpi release. New conversations use it automatically. Existing conversations can restart once idle.",
            )),
            &[PromptButton::ok(action), PromptButton::cancel(self.tr("稍后", "Later"))],
            cx,
        );
        cx.spawn(async move |_, cx| {
            if answer.await == Ok(0) {
                let _ = cx.update(|cx| Updates::install_host(&version, cx));
            }
        })
        .detach();
    }

    pub(super) fn choose_host_path(&self, cx: &mut Context<Self>) {
        if !Updates::begin_host_path_choice(cx) {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                self.tr("选择 rpi 可执行文件", "Choose rpi Executable")
                    .into(),
            ),
        });
        let picker_error = self.tr("无法打开文件选择器。", "Could not open the file picker.");
        cx.spawn(async move |_, cx| {
            let selection = match picker.await {
                Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                _ => Err(picker_error.to_owned()),
            };
            let _ = cx.update(|cx| Updates::finish_host_path_choice(selection, cx));
        })
        .detach();
    }

    fn restart_idle_session_hosts(&mut self, cx: &mut Context<Self>) {
        let update = cx.global::<Updates>();
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        if !matches!(
            update.host_reload,
            Some(HostReload::Ready | HostReload::Blocked | HostReload::Failed)
        ) || matches!(update.host_status, HostStatus::Installing { .. })
            || self.local_node_unavailable()
        {
            return;
        }
        let work = node.release_idle_session_hosts();
        cx.global_mut::<Updates>().host_reload = Some(HostReload::Restarting);
        cx.spawn(async move |this, cx| {
            let report = work.await.ok().and_then(Result::ok);
            let _ = cx.update(|cx| {
                cx.global_mut::<Updates>().host_reload = Some(match &report {
                    Some(report) if report.blocked.is_empty() => HostReload::Done,
                    Some(_) => HostReload::Blocked,
                    None => HostReload::Failed,
                });
                let _ = this.update(cx, |shell, cx| {
                    if shell.node.as_ref().is_some_and(|node| node.is_local())
                        && report.is_some_and(|report| {
                            shell.session.is_some_and(|index| {
                                report.released.contains(&shell.snapshot.sessions[index].id)
                            })
                        })
                    {
                        shell.rebind_session(cx);
                    }
                });
            });
        })
        .detach();
    }

    fn host_path_line(&self, id: &'static str, label: &str, path: &Path) -> Div {
        let text = format!("{label} · {}", super::host_path::display(path));
        div().mt_1().child(
            self.navigation_tooltip(
                self.text(text.clone(), 13.0, self.palette.muted)
                    .id(id)
                    .truncate(),
                text,
            ),
        )
    }

    pub(super) fn host_update_settings(&self, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let update = cx.global::<Updates>();
        let heading = update.host_runtime.as_ref().map_or_else(
            || self.tr("rpi 宿主", "rpi Host").to_owned(),
            |host| format!("{} v{}", self.tr("rpi 宿主", "rpi Host"), host.version),
        );
        let status = match &update.host_status {
            HostStatus::Idle if update.host_runtime.is_none() => self
                .tr(
                    "连接本机 rpi 后可查看版本和检查更新。",
                    "Connect to a local rpi host to see its version and check for updates.",
                )
                .to_owned(),
            HostStatus::Idle => self.tr("尚未检查更新。", "No update check yet.").to_owned(),
            HostStatus::Checking => self
                .tr("正在检查宿主更新…", "Checking for host updates…")
                .to_owned(),
            HostStatus::Current => self
                .tr("已是最新版本。", "You’re on the latest version.")
                .to_owned(),
            HostStatus::Available(release) => format!(
                "{} v{}",
                self.tr("可更新至", "Update available"),
                release.version
            ),
            HostStatus::Installing { version, progress } => match progress {
                HostInstallProgress::Preparing => format!(
                    "{} v{version}",
                    self.tr("正在准备下载", "Preparing download")
                ),
                HostInstallProgress::Downloading(percent) => format!(
                    "{} v{version} · {percent}%",
                    self.tr("正在下载", "Downloading")
                ),
                HostInstallProgress::Verifying => {
                    format!("{} v{version}", self.tr("正在校验", "Verifying"))
                }
                HostInstallProgress::Extracting => format!(
                    "{} v{version}",
                    self.tr("正在解压并验证宿主", "Extracting and validating host")
                ),
            },
            HostStatus::Installed(host) => format!(
                "v{} {}",
                host.version,
                self.tr(
                    "已安装，新会话将自动使用此版本。",
                    "installed. New conversations use this version automatically."
                )
            ),
            HostStatus::Staged(host) => format!(
                "v{} {}",
                host.version,
                self.tr(
                    "已准备就绪，下次启动本机工作台时启用。",
                    "is ready and will be used the next time you launch the local workbench."
                )
            ),
            HostStatus::Failed { error, .. } => format!(
                "{} · {error}",
                self.tr("宿主更新失败", "Host update failed")
            ),
        };
        let details = div()
            .child(
                self.text(heading, 14.0, palette.text)
                    .font_weight(FontWeight::MEDIUM),
            )
            .map(
                |details| match (&update.host_runtime, &update.host_status) {
                    (Some(host), _) => details.child(self.host_path_line(
                        "current-host-path",
                        self.tr("当前路径", "Current Path"),
                        &host.path,
                    )),
                    (None, HostStatus::Staged(_)) => details,
                    (None, _) => details.when_some(
                        update.configured_host_path.as_deref(),
                        |details, path| {
                            details.child(self.host_path_line(
                                "configured-host-path",
                                self.tr("已配置路径", "Configured Path"),
                                path,
                            ))
                        },
                    ),
                },
            )
            .when_some(update.staged_host(), |details, host| {
                details.child(self.host_path_line(
                    "staged-host-path",
                    self.tr("待启用路径", "Pending Path"),
                    &host.path,
                ))
            })
            .child(
                match &update.host_status {
                    HostStatus::Available(_) | HostStatus::Staged(_) => self.install_feedback(
                        "settings-host-update-status",
                        status,
                        InstallFeedback::UpdateAvailable,
                    ),
                    HostStatus::Installed(_) => self.install_feedback(
                        "settings-host-update-status",
                        status,
                        InstallFeedback::Success,
                    ),
                    HostStatus::Failed { .. } => self.text(status, 13.0, palette.danger),
                    _ => self.text(status, 13.0, palette.muted),
                }
                .mt_1(),
            )
            .map(|details| match update.host_status {
                HostStatus::Installing {
                    progress: HostInstallProgress::Downloading(percent),
                    ..
                } => details.child(self.install_progress_bar(percent).mt_2().max_w(px(280.0))),
                _ => details,
            })
            .when_some(update.host_reload, |details, reload| {
                let message = match reload {
                    HostReload::Ready => self.tr(
                        "已有会话可在空闲后重启，历史会保留。",
                        "Restart existing conversations when idle. Their history is preserved.",
                    ),
                    HostReload::Restarting => {
                        self.tr("正在重启空闲会话宿主…", "Restarting idle session hosts…")
                    }
                    HostReload::Done => self.tr(
                        "已重启空闲会话宿主。",
                        "Idle session hosts have been restarted.",
                    ),
                    HostReload::Blocked => self.tr(
                        "部分会话仍在运行或排队。请在结束后重试。",
                        "Some conversations are running or queued. Retry after they finish.",
                    ),
                    HostReload::Failed => self.tr(
                        "未能确认会话重启结果，请重试。",
                        "Could not confirm the session restart. Try again.",
                    ),
                };
                details.child(self.text(message, 13.0, palette.muted).mt_1())
            })
            .map(|details| match &update.host_path_status {
                HostPathStatus::Verifying => details.child(
                    self.text(
                        self.tr("正在验证 rpi 可执行文件…", "Verifying the rpi executable…"),
                        13.0,
                        palette.muted,
                    )
                    .mt_1(),
                ),
                HostPathStatus::Failed(error) => {
                    details.child(self.text(error.clone(), 13.0, palette.danger).mt_1())
                }
                _ => details,
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .border_t_1()
            .border_color(palette.line)
            .py_3()
            .child(details)
            .child(self.host_update_actions(cx))
    }

    fn host_update_actions(&self, cx: &mut Context<Self>) -> Div {
        let update = cx.global::<Updates>();
        let can_choose = update.can_choose_host_path();
        let can_install = update.host_update_candidate().is_some();
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                self.dialog_button(
                    "settings-choose-rpi-path",
                    self.tr("选择 rpi 路径", "Choose rpi Path"),
                    can_choose,
                    false,
                )
                .h(self.settings_choice_height())
                .when(
                    !can_install && self.settings.target == Some(Field::HostUpdate),
                    |button| button.track_focus(&self.settings.target_focus),
                )
                .when(can_choose, |button| {
                    button
                        .tab_index(0)
                        .on_click(cx.listener(|shell, _, _, cx| shell.choose_host_path(cx)))
                }),
            )
            .when(
                matches!(
                    update.host_reload,
                    Some(HostReload::Ready | HostReload::Blocked | HostReload::Failed)
                ) && !matches!(update.host_status, HostStatus::Installing { .. })
                    && self.node.as_ref().is_some_and(|node| node.is_local())
                    && !self.local_node_unavailable(),
                |actions| {
                    actions.child(
                        self.setting_choice(
                            "settings-restart-idle-sessions",
                            self.tr("重启空闲会话", "Restart Idle Conversations"),
                            false,
                        )
                        .on_click(
                            cx.listener(|shell, _, _, cx| shell.restart_idle_session_hosts(cx)),
                        ),
                    )
                },
            )
            .when(update.can_check_host(), |actions| {
                actions.child(
                    self.setting_choice(
                        "settings-check-host-update",
                        self.tr("检查更新", "Check for Updates"),
                        false,
                    )
                    .on_click(cx.listener(|_, _, _, cx| Updates::check_host(cx))),
                )
            })
            .when(can_install, |actions| {
                actions.child(
                    self.setting_choice(
                        "settings-install-host-update",
                        self.tr("更新宿主", "Update Host"),
                        true,
                    )
                    .on_click(
                        cx.listener(|shell, _, window, cx| shell.confirm_host_update(window, cx)),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;

    #[test]
    fn every_download_override_has_one_group_and_can_be_reset() {
        let keys: std::collections::BTreeSet<_> = sources().map(|s| s.0).collect();
        assert_eq!(keys.len(), 27);
        assert_eq!(keys.len(), sources().count());
        for (index, group) in GROUPS.iter().enumerate() {
            for &(key, zh, en) in group.sources {
                assert_eq!(source_group(NetworkField::Source(key)), Some(index));
                assert!(!zh.is_empty() && !en.is_empty());
            }
        }
        assert_eq!(
            parse_network_fields(|_| "").unwrap(),
            NetworkSettings::direct()
        );
    }

    #[test]
    fn invalid_urls_follow_the_visible_field_order_including_collapsed_groups() {
        use NetworkField::*;
        let invalid = |field| match field {
            Source("RPI_WORK_UPDATE_RELEASES_URL" | "RPI_WORK_MCP_GUIDE_URL") => "invalid",
            _ => "",
        };
        assert_eq!(
            parse_network_fields(invalid),
            Err(Source("RPI_WORK_UPDATE_RELEASES_URL"))
        );
        assert_eq!(parse_network_fields(|_| "invalid"), Err(GitHubPrefix));
        let mcp = Source("RPI_WORK_MCP_GUIDE_URL");
        assert_eq!(
            parse_network_fields(|field| if field == mcp { "bad-url" } else { "" }),
            Err(mcp)
        );
        assert_eq!(GROUPS[source_group(mcp).unwrap()].zh, "帮助");
    }
}
