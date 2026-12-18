//! Local paths for the executables launched by the node.

use crate::icons::icon;
use gpui::{ClipboardItem, Context, Div, FontWeight, PathPromptOptions, div, prelude::*, px};

use super::{
    Destination, Field, InstallFeedback, SaveStatus, Section, SettingsRow, Shell, Updates,
};
use crate::updates::HostPathStatus;
use managed_acp::Check;
#[path = "agent_setup.rs"]
mod setup;
pub(super) use setup::Setup;
pub(in crate::shell) fn agent_name(id: &str) -> &str {
    local_agents()
        .find(|item| item.0 == id)
        .map_or(id, |item| item.1)
}
use work_host::managed_acp::{self, InstallError};

pub(in crate::shell) fn local_agents() -> impl Iterator<Item = (&'static str, &'static str)> {
    std::iter::once(("rpi", "RPI")).chain(
        managed_acp::BACKENDS
            .iter()
            .map(|spec| (spec.id, spec.name)),
    )
}

pub(super) enum InstallStatus {
    Running {
        abort: tokio::task::AbortHandle,
        cancelling: bool,
    },
    Cancelled,
    Installed,
    Failed(String),
}

impl Shell {
    fn install_agent(&mut self, agent: &'static str, cx: &mut Context<Self>) {
        if matches!(
            self.settings.agent_install,
            Some((_, InstallStatus::Running { .. }))
        ) {
            return;
        }
        let Some(node) = self.node.as_ref().filter(|node| node.is_local()) else {
            return;
        };
        self.settings.agent_install_guide = Some(agent);
        let task = node.provider_request_runtime().spawn(async move {
            let settings = work_host::desktop_settings_path().ok_or(InstallError::Settings)?;
            managed_acp::install(&settings, agent).await
        });
        self.settings.agent_install = Some((
            agent,
            InstallStatus::Running {
                abort: task.abort_handle(),
                cancelling: false,
            },
        ));
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                let status = match result {
                    Ok(Ok(())) => InstallStatus::Installed,
                    Ok(Err(InstallError::Node)) => InstallStatus::Failed(
                        shell
                            .tr(
                                "请先安装 Node.js 22.19 或更新版本（含 npm），然后重试。",
                                "Install Node.js 22.19 or newer with npm, then retry.",
                            )
                            .into(),
                    ),
                    Ok(Err(error)) => InstallStatus::Failed(error.to_string()),
                    Err(error) if error.is_cancelled() => InstallStatus::Cancelled,
                    Err(error) => InstallStatus::Failed(error.to_string()),
                };
                if matches!(status, InstallStatus::Installed) {
                    shell.read_agent_backends(cx);
                    shell.settings.agent_install_guide = Some(agent);
                    shell.test_agent(agent, cx);
                }
                shell.settings.agent_install = Some((agent, status));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_agent_cli(&mut self, agent: &'static str, cx: &mut Context<Self>) {
        if self.settings.choosing_agent_cli.is_some() {
            return;
        }
        self.settings.choosing_agent_cli = Some(agent);
        self.settings.agent_cli_error = None;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                self.tr("选择 ACP CLI 可执行文件", "Choose an ACP CLI Executable")
                    .into(),
            ),
        });
        cx.spawn(async move |shell, cx| {
            let selection = picker.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.settings.choosing_agent_cli = None;
                match selection {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            if let Some(path) = path.to_str().filter(|value| super::file::valid_cli_path(value)) {
                                shell.set_agent_cli_path(agent, Some(path.to_owned()), cx);
                            } else {
                                shell.settings.agent_cli_error = Some(shell.tr(
                                    "请使用可在设置文件中保存的绝对路径。",
                                    "Choose an absolute path that can be saved in the settings file.",
                                ).into());
                            }
                        }
                    }
                    Ok(Ok(None)) => (),
                    _ => shell.settings.agent_cli_error = Some(shell.tr(
                        "无法打开文件选择器。",
                        "Could not open the file picker.",
                    ).into()),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn set_agent_cli_path(&mut self, agent: &str, path: Option<String>, cx: &mut Context<Self>) {
        if self.preferences.agent_cli_paths.get(agent) == path.as_ref() {
            return;
        }
        let previous = self.preferences.agent_cli_paths.clone();
        if let Some(path) = path {
            self.preferences
                .agent_cli_paths
                .insert(agent.to_owned(), path);
        } else {
            self.preferences.agent_cli_paths.remove(agent);
        }
        self.settings.agent_cli_error = None;
        self.save_device_preferences();
        if matches!(self.settings.save_status, SaveStatus::Failed) {
            self.preferences.agent_cli_paths = previous;
        } else {
            self.settings.setup = Setup::default();
            self.read_agent_backends(cx);
        }
        cx.notify();
    }

    fn select_default_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.preferences.agent_backend != id {
            let old = std::mem::replace(&mut self.preferences.agent_backend, id.to_owned());
            self.save_device_preferences();
            if self.device_preferences_save_failed() {
                self.preferences.agent_backend = old;
                self.settings.agent_cli_error = Some(
                    self.tr(
                        "默认 Agent 保存失败，已恢复原选择。",
                        "Could not save the default Agent. Previous selection restored.",
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
            self.creation.clear_agent_error(&old);
            self.settings.agent_cli_error = None;
            self.composer.config.close_menu();
        }
        self.settings.setup.status = None;
        self.settings.setup.confirming = None;
        self.settings.agent_install_guide =
            local_agents().find(|(agent, _)| *agent == id).map(|p| p.0);
        cx.notify();
    }

    pub(super) fn agent_backend_setting(&self, width: f32, cx: &Context<Self>) -> SettingsRow {
        let palette = self.palette;
        let selected = self.preferences.agent_backend.as_str();
        let catalog = self.settings.agent_backends.as_deref().unwrap_or_default();
        let loading = self.settings.agent_backends_request.is_some();
        let observed = !loading && self.node.is_some() && self.settings.agent_backends.is_ok();
        let known = |id: &str| local_agents().any(|(agent, _)| agent == id);
        let mut agents = local_agents().collect::<Vec<_>>();
        agents.extend(
            catalog
                .iter()
                .filter(|b| !known(&b.id))
                .map(|b| (b.id.as_str(), b.name.as_str())),
        );
        if !agents.iter().any(|&(id, _)| id == selected) {
            agents.push((selected, selected));
        }
        let update = cx.global::<Updates>();
        let pending = update.staged_host();
        let rpi_path = pending
            .or(update.host_runtime.as_ref())
            .map(|host| host.path.as_path())
            .or(update.configured_host_path.as_deref())
            .map(super::host_path::display);
        let narrow = width < 520.0;
        let name_width = if narrow { 116.0 } else { 146.0 };
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .bg(palette.subtle)
            .child(self.text("Agent", 11.0, palette.muted).w(px(name_width)))
            .when(!narrow, |row| {
                row.child(
                    self.text(self.tr("节点状态", "Node status"), 11.0, palette.muted)
                        .w(px(88.0)),
                )
            })
            .child(self.text(
                self.tr("本机 CLI 路径", "Local CLI path"),
                11.0,
                palette.muted,
            ));
        let mut list = div()
            .w_full()
            .border_1()
            .border_color(palette.line)
            .rounded(px(8.0))
            .overflow_hidden()
            .child(header);
        for (index, (id, name)) in agents.into_iter().enumerate() {
            let entry = catalog.iter().find(|b| b.id == id);
            let available = id == "rpi" || entry.is_some_and(|b| b.available);
            let active = selected == id;
            let status = self.agent_check(id);
            let label = if available && id != "rpi" {
                if self.settings.setup.testing == Some(id) {
                    self.tr("测试中…", "Testing…")
                } else {
                    match status {
                        Some(Check::Ready) => self.tr("可用", "Ready"),
                        Some(Check::SignIn) => self.tr("未登录", "Sign in"),
                        Some(Check::Failed | Check::Timeout) => self.tr("测试失败", "Failed"),
                        None => self.tr("已安装", "Installed"),
                    }
                }
            } else if available {
                self.tr("可用", "Available")
            } else if observed {
                self.tr("不可用", "Unavailable")
            } else {
                "—"
            };
            let state = div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().size(px(5.0)).rounded_full().bg(
                    if available && (id == "rpi" || status == Some(Check::Ready)) {
                        palette.success
                    } else {
                        palette.strong_line
                    },
                ))
                .child(self.text(label, 11.0, palette.muted));
            let state = self.navigation_tooltip(
                state.id(("backend-state", index)),
                entry
                    .and_then(|b| b.reason.as_deref())
                    .unwrap_or(label)
                    .to_owned(),
            );
            let radio = div()
                .flex_none()
                .size(px(14.0))
                .rounded_full()
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .border_color(if active {
                    palette.text
                } else {
                    palette.strong_line
                })
                .when(active, |ring| {
                    ring.child(div().size(px(7.0)).rounded_full().bg(palette.text))
                });
            let mut choice = self
                .setting_choice(("settings-agent-backend", index), "", false)
                .px_1()
                .w(px(name_width))
                .justify_start()
                .gap_2()
                .border_color(gpui::transparent_black())
                .tab_stop(available)
                .child(radio)
                .child(
                    self.text(name.to_owned(), 13.0, palette.text)
                        .min_w_0()
                        .truncate()
                        .when(active, |name| name.font_weight(FontWeight::SEMIBOLD)),
                );
            if available {
                let id = id.to_owned();
                choice = choice.on_click(cx.listener(move |shell, _, _, cx| {
                    shell.select_default_agent(&id, cx);
                }));
            } else {
                choice = choice.cursor_default();
            }
            let identity = div()
                .flex_none()
                .flex()
                .when(narrow, |col| col.flex_col())
                .child(choice);
            let identity = if narrow {
                identity.child(div().pl(px(26.0)).child(state))
            } else {
                identity
                    .gap_2()
                    .items_center()
                    .child(div().w(px(88.0)).child(state))
            };
            let path = if id == "rpi" {
                rpi_path.as_deref()
            } else {
                self.preferences.agent_cli_paths.get(id).map(String::as_str)
            };
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(palette.line)
                .child(identity);
            let local_agent = local_agents().find_map(|(agent, _)| (agent == id).then_some(agent));
            if let Some(agent) = local_agent {
                let can_choose = self.settings.choosing_agent_cli.is_none()
                    && (agent != "rpi" || update.can_choose_host_path());
                row = row.child(self.agent_path_control(index, agent, path, can_choose, cx));
            } else {
                row = row.child(self.text("—", 12.0, palette.muted));
            }
            let mut instructions = None;
            if let Some(agent) = local_agent {
                let expanded = self.settings.agent_install_guide == Some(agent);
                instructions = expanded.then(|| {
                    if agent == "rpi" {
                        self.rpi_host_settings(cx).px_3().pb_3()
                    } else if available && self.node.as_ref().is_some_and(|node| node.is_local()) {
                        self.agent_setup_panel(agent, cx)
                    } else {
                        self.agent_install_instructions(agent, cx)
                    }
                });
                let can_install = observed
                    && !available
                    && self.node.as_ref().is_some_and(|node| node.is_local());
                let idle = !matches!(
                    self.settings.agent_install,
                    Some((_, InstallStatus::Running { .. }))
                );
                if can_install {
                    let label = if narrow {
                        self.tr("安装", "Install")
                    } else {
                        self.tr("一键安装", "Install")
                    };
                    row = row.child(
                        self.setting_choice(("install-agent", index), label, false)
                            .flex_none()
                            .px_2()
                            .tab_stop(idle)
                            .when(!idle, |button| button.opacity(0.6).cursor_default())
                            .when(idle, |button| {
                                button.on_click(cx.listener(move |shell, _, _, cx| {
                                    shell.install_agent(agent, cx)
                                }))
                            }),
                    );
                }
                let label = if !narrow && agent == "rpi" {
                    self.tr("Host 模式", "Host Mode")
                } else if !narrow && !available && !can_install {
                    self.tr("安装指引", "Install guide")
                } else {
                    ""
                };
                let button = self
                    .setting_choice(("agent-install-guide", index), label, expanded)
                    .flex_none()
                    .px_2()
                    .child(icon(
                        if expanded {
                            "chevron-up"
                        } else {
                            "chevron-down"
                        },
                        15.0,
                        palette.muted,
                    ))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.settings.setup.status = None;
                        shell.settings.setup.confirming = None;
                        shell.settings.agent_install_guide =
                            (shell.settings.agent_install_guide != Some(agent)).then_some(agent);
                        cx.notify();
                    }));
                row = row.child(self.navigation_tooltip(
                    button,
                    if agent == "rpi" {
                        self.tr("Host 模式与高级设置", "Host mode and advanced settings")
                    } else {
                        self.tr("安装与配置", "Install and configure")
                    },
                ));
            }
            list = list.child(row).children(instructions);
        }
        let notice = if loading {
            Some(self.tr("正在读取节点后端…", "Loading node backends…"))
        } else if self.settings.agent_backends.is_err() {
            Some(self.tr("无法读取节点后端", "Could not load node backends"))
        } else if self.node.is_none() {
            Some(self.tr(
                "连接节点后可查看其他后端",
                "Connect to a node to see other backends",
            ))
        } else if selected != "rpi" && !catalog.iter().any(|b| b.id == selected && b.available) {
            Some(self.tr(
                "当前节点无法启动所选后端",
                "The selected backend is unavailable on this node",
            ))
        } else {
            None
        };
        let host_note = match &update.host_path_status {
            HostPathStatus::Verifying => {
                Some((self.tr("正在验证 rpi…", "Verifying rpi…"), palette.muted))
            }
            HostPathStatus::Failed(error) => Some((error.as_str(), palette.danger)),
            _ if pending.is_some() => Some((
                self.tr(
                    "RPI 路径将在下次启动本机工作台时启用。",
                    "The RPI path applies on the next local workbench start.",
                ),
                palette.muted,
            )),
            _ => None,
        };
        self.settings_row(
            Field::AgentBackend,
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .child(list)
                .when(self.node.is_some() && !loading, |panel| {
                    panel.child(
                        div().child(
                            self.setting_choice(
                                "recheck-agent-backends",
                                self.tr("重新检测 Agent", "Recheck Agents"),
                                false,
                            )
                            .on_click(cx.listener(
                                |shell, _, _, cx| {
                                    shell.settings.setup = Setup::default();
                                    shell.read_integration_settings(cx);
                                    cx.notify();
                                },
                            )),
                        ),
                    )
                })
                .when(
                    self.node.as_ref().is_some_and(|node| !node.is_local()),
                    |panel| {
                        panel.child(self.text(
                            self.tr(
                                "远程节点使用自己的 CLI 路径。",
                                "Remote nodes use their own CLI paths.",
                            ),
                            11.0,
                            palette.muted,
                        ))
                    },
                )
                .when_some(notice, |panel, text| {
                    panel.child(self.text(text, 12.0, palette.muted))
                })
                .when_some(host_note, |panel, (text, color)| {
                    panel.child(self.text(text.to_owned(), 12.0, color))
                })
                .when_some(self.settings.agent_cli_error.as_ref(), |panel, error| {
                    panel.child(self.text(error.clone(), 12.0, palette.danger))
                }),
        )
    }

    fn agent_install_instructions(&self, agent: &str, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let remote = self.node.as_ref().is_some_and(|node| !node.is_local());
        let location = if remote {
            self.tr(
                "请在当前远程节点上安装。",
                "Install on the connected remote node.",
            )
        } else {
            self.tr(
                "如需手动安装，请使用本机终端。",
                "To install manually, use a terminal on this computer.",
            )
        };
        let feedback = self.settings.agent_install.as_ref().filter(|(id, _)| *id == agent).map(|(_, status)| match status {
            InstallStatus::Running { cancelling, .. } => (if *cancelling {
                self.tr("正在取消下载…", "Cancelling download…")
            } else {
                self.tr("正在下载并验证 Agent…", "Downloading and verifying Agent…")
            }.to_owned(), InstallFeedback::Working),
            InstallStatus::Cancelled => (self.tr("下载已取消。", "Download cancelled.").to_owned(), InstallFeedback::Cancelled),
            InstallStatus::Installed => (self.tr("安装完成，ACP 握手已通过。手动配置的路径优先。", "Installed and verified via ACP. Explicitly configured paths take precedence.").to_owned(), InstallFeedback::Success),
            InstallStatus::Failed(error) => (format!("{} {error}", self.tr("安装失败", "Installation failed")), InstallFeedback::Failed),
        });
        let spec = managed_acp::backend(agent);
        let command = spec.and_then(|spec| spec.install_command);
        let executable = spec.map_or(agent, |spec| spec.program);
        let configure = if remote {
            self.tr(
                "把启动程序加入远程节点进程的 PATH，或按平台说明指定路径。重启节点以加载环境变量，再重新检测。",
                "Add the executable to the remote node's PATH or set its path using the platform instructions. Restart the node to load environment changes, then recheck.",
            )
        } else {
            self.tr(
                "手动安装后点击「重新检测 Agent」。找不到时，用上方文件夹按钮选择启动程序。若更改了 PATH，请重启 WorkrPi。",
                "After a manual install, click Recheck Agents. If detection fails, use the folder button above to select the executable. Restart WorkrPi after changing PATH.",
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(palette.subtle)
            .when_some(feedback, |panel, (message, status)| {
                panel.child(self.install_feedback("agent-install-feedback", message, status))
                    .when(status == InstallFeedback::Working, |panel| panel.child(self.pending_download_bar("agent-install-progress")))
                    .when(matches!(&self.settings.agent_install, Some((id, InstallStatus::Running { cancelling: false, .. })) if *id == agent), |panel| {
                        panel.child(self.setting_choice("cancel-agent-install", self.tr("取消下载", "Cancel Download"), false)
                            .on_click(cx.listener(|shell, _, _, cx| {
                                if let Some((_, InstallStatus::Running { abort, cancelling })) = &mut shell.settings.agent_install {
                                    *cancelling = true;
                                    abort.abort();
                                    cx.notify();
                                }
                            })))
                    })
            })
            .child(self.text(location, 12.0, palette.text))
            .when_some(command, |panel, command| {
                panel
                    .child(self.text(
                        self.tr("需要 Node.js 22.19 或更新版本。", "Requires Node.js 22.19 or newer."),
                        12.0,
                        palette.muted,
                    ))
                    .child(self.text(command, 12.0, palette.text))
            })
            .child(self.text(
                format!("{} {executable}", self.tr("启动程序", "Executable")),
                12.0,
                palette.text,
            ))
            .child(self.text(configure, 12.0, palette.muted))
            .when(command.is_some(), |panel| {
                panel.child(self.text(
                    self.tr(
                        "Windows 的 npm 适配器需要按平台说明配置 node.exe 和入口文件。",
                        "On Windows, see the platform instructions to configure node.exe and the adapter entry point.",
                    ),
                    12.0,
                    palette.muted,
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when_some(command, |actions, command| {
                        actions
                            .child(
                                self.setting_choice(
                                    "agent-copy-install",
                                    self.tr("复制安装命令", "Copy install command"),
                                    false,
                                )
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(command.into()));
                                }),
                            )
                            .child(
                                self.setting_choice("agent-node-download", "Node.js", false)
                                    .on_click(self.configured_link_action("RPI_WORK_NODEJS_PAGE_URL")),
                            )
                    })
                    .when(agent == "opencode", |actions| {
                        actions.child(
                            self.setting_choice("agent-node-download", "Node.js", false)
                                .on_click(self.configured_link_action("RPI_WORK_NODEJS_PAGE_URL")),
                        ).child(
                            self.setting_choice(
                                "agent-opencode-install",
                                self.tr("OpenCode 官方安装说明", "Official OpenCode install guide"),
                                false,
                            )
                            .on_click(self.configured_link_action("RPI_WORK_OPENCODE_PAGE_URL")),
                        )
                    })
                    .child(
                        self.setting_choice(
                            "agent-platform-guide",
                            self.tr("平台配置说明", "Platform instructions"),
                            false,
                        )
                        .on_click(self.configured_link_action("RPI_WORK_ACP_GUIDE_URL")),
                    ),
            )
    }

    fn agent_path_control(
        &self,
        index: usize,
        agent: &'static str,
        path: Option<&str>,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let display = path.map_or_else(
            || self.tr("自动检测", "Auto-detect").to_owned(),
            |value| {
                let path = std::path::Path::new(value);
                if value.chars().count() > 32
                    && let Some(parent) = path.parent().and_then(std::path::Path::file_name)
                    && let Some(file) = path.file_name()
                {
                    return std::path::Path::new("…")
                        .join(parent)
                        .join(file)
                        .display()
                        .to_string();
                }
                value.to_owned()
            },
        );
        let hint = if agent == "rpi" {
            self.tr("选择本机 RPI 可执行文件", "Choose the local RPI executable")
        } else {
            self.tr("选择本机 ACP 可执行文件", "Choose a local ACP executable")
        };
        let tip = path.map_or_else(|| hint.to_owned(), |path| format!("{path}\n{hint}"));
        let choose = self
            .setting_choice(("settings-choose-agent-cli", index), "", false)
            .flex_initial()
            .min_w_0()
            .px_2()
            .gap_2()
            .border_color(gpui::transparent_black())
            .tab_stop(enabled)
            .child(icon("folder", 14.0, palette.muted).flex_none())
            .child(
                self.text(
                    display,
                    12.0,
                    if path.is_some() {
                        palette.text
                    } else {
                        palette.muted
                    },
                )
                .min_w_0()
                .truncate(),
            )
            .when(!enabled, |button| button.opacity(0.6).cursor_default())
            .when(enabled, |button| {
                button.on_click(cx.listener(move |shell, _, _, cx| {
                    if agent == "rpi" {
                        shell.choose_host_path(cx);
                    } else {
                        shell.choose_agent_cli(agent, cx);
                    }
                }))
            });
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .child(self.navigation_tooltip(choose, tip))
            .when(agent != "rpi" && path.is_some(), |cell| {
                let reset = self
                    .setting_choice(("settings-reset-agent-cli", index), "", false)
                    .px_1()
                    .border_color(gpui::transparent_black())
                    .tab_stop(enabled)
                    .child(icon("refresh-cw", 13.0, palette.muted))
                    .when(!enabled, |button| button.opacity(0.6).cursor_default())
                    .when(enabled, |button| {
                        button.on_click(cx.listener(move |shell, _, _, cx| {
                            shell.set_agent_cli_path(agent, None, cx)
                        }))
                    });
                cell.child(
                    self.navigation_tooltip(
                        reset,
                        self.tr("恢复自动检测", "Restore auto-detection"),
                    ),
                )
            })
    }
}
