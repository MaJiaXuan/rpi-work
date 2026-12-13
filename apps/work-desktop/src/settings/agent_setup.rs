//! Local Agent onboarding. No terminal launch or credential sharing on remote nodes.
use super::{Check, Context, Destination, Div, Field, LOCAL_AGENTS, Section, Shell, managed_acp};
use gpui::{Task, Window, div, prelude::*};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Setup {
    checks: HashMap<String, Check>,
    pub(super) testing: Option<&'static str>,
    test: Option<Task<()>>,
    catalog: Option<Task<()>>,
    sources: Option<(Option<String>, Vec<String>)>,
    pub(super) status: Option<String>,
    pub(super) confirming: Option<String>,
}

impl Shell {
    pub(in crate::shell) fn open_agent_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = if self.session.is_some() {
            self.composer
                .config
                .observed
                .as_ref()
                .map(|obs| obs.backend.clone())
        } else {
            None
        }
        .unwrap_or_else(|| self.preferences.agent_backend.clone());
        self.open_backend_settings(&backend, window, cx);
    }

    pub(in crate::shell) fn open_backend_settings(
        &mut self,
        backend: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.setup.confirming = None;
        self.settings.setup.status = None;
        self.open_settings(window, cx);
        if self.settings.open {
            self.settings.agent_install_guide = LOCAL_AGENTS
                .iter()
                .find(|p| p.0 == backend && p.0 != "rpi")
                .map(|p| p.0);
            self.select_settings_destination(
                Destination {
                    section: Section::FeatureEntries,
                    field: Some(Field::AgentBackend),
                },
                window,
                cx,
            );
        }
    }

    pub(super) fn agent_check(&self, id: &str) -> Option<Check> {
        self.node.as_ref().filter(|n| n.is_local())?;
        self.settings.setup.checks.get(id).copied()
    }

    pub(in crate::shell) fn note_agent_result(&mut self, id: &str, result: Check) {
        if result == Check::Ready {
            self.creation.clear_agent_error(id);
        }
        if id != "rpi" && self.node.as_ref().is_some_and(|n| n.is_local()) {
            self.settings.setup.status = None;
            self.settings.setup.checks.insert(id.to_owned(), result);
        }
    }

    pub(super) fn test_agent(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|n| n.is_local()) else {
            return;
        };
        let Some(settings) = work_host::desktop_settings_path() else {
            return;
        };
        self.settings.setup.testing = Some(id);
        self.settings.setup.status = None;
        let work = node
            .provider_request_runtime()
            .spawn(async move { managed_acp::check_connection(&settings, id).await });
        let abort = crate::data::AbortRead(work.abort_handle());
        self.settings.setup.test = Some(cx.spawn(async move |this, cx| {
            let _abort = abort;
            let result = work.await.unwrap_or(Check::Failed);
            let _ = this.update(cx, |s, cx| {
                s.settings.setup.testing = None;
                s.note_agent_result(id, result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::shell::settings) fn load_agent_sources(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|n| n.is_local()) else {
            return;
        };
        let Some(path) = work_host::desktop_settings_path() else {
            return;
        };
        let work = node
            .provider_request_runtime()
            .spawn_blocking(move || managed_acp::pi_providers(&path));
        self.settings.setup.catalog = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                if let Ok(Ok(catalog)) = result {
                    s.settings.setup.sources = catalog;
                } else {
                    s.settings.setup.sources = None;
                    s.settings.setup.status = Some(
                        s.tr(
                            "读取本机供应商失败，请重新检测。",
                            "Unable to read local providers. Recheck Agents.",
                        )
                        .into(),
                    );
                }
                cx.notify();
            });
        }));
    }

    fn set_pi_source(&mut self, provider: Option<&str>, cx: &mut Context<Self>) {
        if !self.node.as_ref().is_some_and(|n| n.is_local()) {
            return;
        }
        self.settings.setup.confirming = None;
        self.settings.setup.checks.remove("pi");
        if work_host::desktop_settings_path()
            .is_some_and(|path| managed_acp::select_pi_provider(&path, provider).is_ok())
        {
            self.load_agent_sources(cx);
            self.test_agent("pi", cx);
        } else {
            self.settings.setup.status = Some(
                self.tr(
                    "未能应用配置，请重新检测供应商。",
                    "Cannot apply provider. Recheck settings.",
                )
                .into(),
            );
        }
        cx.notify();
    }

    fn start_agent_cli(&mut self, agent: &'static str, models: bool, cx: &mut Context<Self>) {
        if !self.node.as_ref().is_some_and(|n| n.is_local()) {
            return;
        }
        let ok = work_host::desktop_settings_path()
            .and_then(|path| managed_acp::terminal_command(&path, agent, models))
            .is_some_and(|argv| open_terminal(&argv).is_ok());
        self.settings.setup.checks.remove(agent);
        let hint = match (ok, agent, models) {
            (false, _, _) => self.tr(
                "无法打开终端，请检查 Agent CLI 和终端权限。",
                "Could not open the terminal. Check the CLI and terminal permissions.",
            ),
            (true, "pi", false) => self.tr(
                "在终端输入 /login 完成登录，然后测试连接。",
                "Run /login in the terminal, then test the connection.",
            ),
            (true, "opencode", true) => self.tr(
                "在终端输入 /models 选择模型。",
                "Use /models in the terminal.",
            ),
            (true, _, true) => self.tr(
                "在终端输入 /model 选择模型。",
                "Use /model in the terminal.",
            ),
            (true, _, false) => self.tr(
                "完成终端登录后，点击测试连接。",
                "Finish signing in, then test the connection.",
            ),
        };
        self.settings.setup.status = Some(hint.into());
        cx.notify();
    }

    pub(super) fn agent_setup_panel(&self, id: &'static str, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let setup = &self.settings.setup;
        let testing = setup.testing == Some(id);
        let status = match self.agent_check(id) {
            _ if testing => self.tr("正在创建空白测试会话…", "Opening a blank test session…"),
            Some(Check::Ready) => self.tr(
                "会话连接成功。测试不会发送消息。",
                "Session connected. No prompt was sent.",
            ),
            Some(Check::SignIn) => self.tr(
                "请先登录或配置模型，再测试连接。",
                "Sign in or configure a model, then test the connection.",
            ),
            Some(Check::Failed) => self.tr(
                "无法启动会话，请检查 CLI 路径和模型配置。",
                "Could not start a session. Check the CLI and model settings.",
            ),
            Some(Check::Timeout) => self.tr(
                "连接超时，请检查 Agent 后重试。",
                "Connection timed out. Check the Agent and retry.",
            ),
            None => self.tr(
                "安装完成后，请先登录并测试连接。测试不会发送消息。",
                "Sign in and test the connection. No prompt will be sent.",
            ),
        };
        let shared = id == "pi" && setup.sources.as_ref().is_some_and(|p| p.0.is_some());
        let actions = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .when(shared, |a| {
                a.child(
                    self.setting_choice(
                        "pi-provider-settings",
                        self.tr("管理供应商", "Manage providers"),
                        false,
                    )
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.select_settings_destination(
                            Destination {
                                section: Section::Configuration,
                                field: None,
                            },
                            w,
                            cx,
                        )
                    })),
                )
            })
            .when(!shared, |a| {
                a.child(
                    self.setting_choice("agent-login", self.tr("登录", "Sign in"), false)
                        .on_click(cx.listener(move |s, _, _, cx| s.start_agent_cli(id, false, cx))),
                )
                .child(
                    self.setting_choice(
                        "agent-model",
                        self.tr("模型配置", "Model settings"),
                        false,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| s.start_agent_cli(id, true, cx))),
                )
            })
            .child(
                self.setting_choice("agent-test", self.tr("测试连接", "Test connection"), false)
                    .when(!testing, |b| {
                        b.on_click(cx.listener(move |s, _, _, cx| s.test_agent(id, cx)))
                    })
                    .when(testing, |b| b.opacity(0.5).cursor_default()),
            );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .bg(palette.subtle)
            .child(self.text(
                setup.status.as_deref().unwrap_or(status).to_owned(),
                12.,
                palette.muted,
            ))
            .child(actions);
        if id == "pi"
            && let Some((selected, sources)) = &setup.sources
        {
            let mut choices = div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(self.text(
                    self.tr("Pi 模型来源", "Pi model source"),
                    12.,
                    palette.muted,
                ))
                .child(
                    self.setting_choice(
                        "pi-own",
                        self.tr("Pi 独立配置", "Pi settings"),
                        selected.is_none(),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.set_pi_source(None, cx))),
                );
            for (i, source) in sources.iter().enumerate() {
                let name = source.clone();
                choices = choices.child(
                    self.setting_choice(
                        ("pi-source", i),
                        source,
                        selected.as_ref() == Some(source),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.settings.setup.confirming = Some(name.clone());
                        cx.notify();
                    })),
                );
            }
            panel = panel.child(choices);
            if let Some(name) = setup.confirming.clone() {
                let hint = if self.preferences.locale == super::super::Locale::ZhCn {
                    format!(
                        "允许本机 Pi 使用 {name} 的模型和 API Key？仅传给新启动的 Pi 进程，不写入 Pi 配置文件。"
                    )
                } else {
                    format!(
                        "Share {name} models and API key with new local Pi processes? The key is not written to Pi settings."
                    )
                };
                panel = panel.child(self.text(hint, 12., palette.text)).child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            self.setting_choice(
                                "pi-share-cancel",
                                self.tr("取消", "Cancel"),
                                false,
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.settings.setup.confirming = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            self.setting_choice(
                                "pi-share-confirm",
                                self.tr("允许复用", "Allow sharing"),
                                true,
                            )
                            .on_click(
                                cx.listener(move |s, _, _, cx| s.set_pi_source(Some(&name), cx)),
                            ),
                        ),
                );
            } else if selected.as_ref().is_some_and(|id| !sources.contains(id)) {
                panel = panel.child(self.text(
                    self.tr(
                        "已选供应商不可用，请切换模型来源或检查本机配置。",
                        "Selected provider unavailable. Check settings or choose another source.",
                    ),
                    12.,
                    palette.danger,
                ));
            } else if let Some(selected) = selected {
                panel = panel.child(self.text(
                    format!(
                        "{} · {}",
                        selected,
                        self.tr(
                            "新会话使用该供应商，连接后可切换模型。",
                            "New sessions use this provider. Switch models after connecting."
                        )
                    ),
                    12.,
                    palette.muted,
                ));
            } else {
                panel = panel.child(self.text(
                    self.tr(
                        "可复用本机已保存 API Key 且包含模型的自定义供应商。",
                        "Custom providers with a saved API key and model list can be shared.",
                    ),
                    12.,
                    palette.muted,
                ));
            }
        }
        panel
    }
}

fn open_terminal(argv: &[String]) -> std::io::Result<()> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("/usr/bin/osascript");
        command.args([
            "-e",
            r#"on run argv
set lineText to "cd ~ && "
repeat with wordText in argv
set lineText to lineText & quoted form of (wordText as text) & " "
end repeat
tell application "Terminal"
activate
do script lineText
end tell
end run"#,
            "--",
        ]);
        command
    };
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut cmd = Command::new("x-terminal-emulator");
        cmd.arg("-e");
        cmd
    };
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(&argv[0]);
        cmd.creation_flags(0x10);
        cmd
    };
    #[cfg(windows)]
    let argv = &argv[1..];
    let mut child = command.args(argv).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
