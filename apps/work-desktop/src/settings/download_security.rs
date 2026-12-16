//! Local download trust controls in Collaboration settings.
use super::{SaveStatus, Shell};
use gpui::{Context, Div, PathPromptOptions, Task, div, prelude::*};
use work_host::download_tls;

#[derive(Default)]
pub(super) struct Controls {
    picker: Option<Task<()>>,
    invalid_certificate: bool,
    save_failed: bool,
}

impl Shell {
    fn save_download_security(&mut self, enabled: bool, ca_file: &str, cx: &mut Context<Self>) {
        if download_tls::environment_exclusive() != Ok(false) {
            return;
        }
        self.settings.download_security.save_failed = false;
        let previous = self.preferences.update_network.clone();
        self.preferences
            .update_network
            .set_security(enabled, ca_file);
        match self.settings.file.save(&mut self.preferences) {
            Ok(()) => {
                self.device_preferences_changed();
                self.settings.save_status = SaveStatus::Saved;
                self.sync_update_network(cx);
            }
            Err(_) => {
                self.preferences.update_network = previous;
                self.settings.download_security.save_failed = true;
            }
        }
        cx.notify();
    }

    fn choose_download_ca(&mut self, cx: &mut Context<Self>) {
        if !self.download_network().strict_security_mode()
            || self.settings.download_security.picker.is_some()
            || download_tls::environment_exclusive() != Ok(false)
        {
            return;
        }
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                self.tr("选择 CA 证书（PEM）", "Choose CA Certificate (PEM)")
                    .into(),
            ),
        });
        self.settings.download_security.invalid_certificate = false;
        let background = cx.background_executor().clone();
        // Closing settings drops the task and invalidates any pending selection.
        self.settings.download_security.picker = Some(cx.spawn(async move |this, cx| {
            let result = match prompt.await {
                Ok(Ok(paths)) => match paths.and_then(|paths| paths.into_iter().next()) {
                    Some(path) => {
                        background
                            .spawn(async move {
                                download_tls::validate_bundle(&path).map_err(|_| ())?;
                                path.into_os_string()
                                    .into_string()
                                    .map(Some)
                                    .map_err(|_| ())
                            })
                            .await
                    }
                    None => Ok(None),
                },
                _ => Err(()),
            };
            let _ = this.update(cx, |shell, cx| {
                shell.settings.download_security.picker = None;
                match result {
                    Ok(Some(path)) if shell.download_network().strict_security_mode() => {
                        shell.save_download_security(true, &path, cx);
                    }
                    Ok(_) => (),
                    Err(()) => shell.settings.download_security.invalid_certificate = true,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::shell) fn download_security_controls(&self, cx: &Context<Self>) -> Div {
        let policy = download_tls::environment_exclusive();
        let locked = policy != Ok(false);
        let network = self.download_network();
        let strict = locked || network.strict_security_mode();
        let palette = self.palette;
        let toggle = self
            .setting_switch("strict-security-mode", strict)
            .debug_selector(|| "strict-security-mode".into())
            .when(locked, |switch| switch.opacity(0.6).cursor_default())
            .when(!locked, |switch| {
                switch.on_click(cx.listener(|shell, _, _, cx| {
                    let network = shell.download_network();
                    let enabled = !network.strict_security_mode();
                    let path = network.ca_bundle_file().to_owned();
                    shell.settings.download_security = Controls::default();
                    shell.save_download_security(enabled, &path, cx);
                }))
            });
        let status = if self.settings.download_security.save_failed {
            Some(self.tr(
                "未能保存严格安全模式设置。",
                "Could not save Strict Security Mode settings.",
            ))
        } else if self.settings.download_security.invalid_certificate {
            Some(self.tr(
                "无法读取有效的 PEM 证书，原选择已保留。",
                "Could not read a valid PEM certificate. The previous selection was kept.",
            ))
        } else if policy.is_err() {
            Some(self.tr(
                "RPI_WORK_TLS_TRUST 配置无效，已阻止下载。",
                "Invalid RPI_WORK_TLS_TRUST setting. Downloads are blocked.",
            ))
        } else {
            None
        };
        let mode = self.access_row(
            "globe",
            self.tr("严格安全模式", "Strict Security Mode"),
            self.tr("本机下载只信任指定 CA。证书校验失败时拒绝连接。", "Local downloads trust only the selected CA. Certificate failures block the connection."),
            toggle,
        );
        div()
            .flex()
            .flex_col()
            .child(mode.when(strict && policy.is_ok(), |row| {
                row.border_b_1().border_color(palette.line)
            }))
            .when(strict && policy.is_ok(), |body| {
                body.child(self.download_ca_row(locked, cx))
            })
            .when_some(status, |body, message| {
                body.child(self.text(message, 12., palette.danger).pb_2())
            })
    }

    fn download_ca_row(&self, locked: bool, cx: &Context<Self>) -> Div {
        let path = self.download_network().ca_bundle_file();
        let selected = !locked && !path.is_empty();
        let env_file = std::env::var_os("RPI_CA_BUNDLE_FILE").is_some_and(|path| !path.is_empty());
        let detail = if selected {
            path
        } else if locked && env_file {
            self.tr(
                "启动环境已锁定此模式，并提供 CA 证书。",
                "The launch environment locks this mode and provides the CA certificate.",
            )
        } else if env_file {
            self.tr(
                "使用启动环境中的 RPI_CA_BUNDLE_FILE。",
                "Using RPI_CA_BUNDLE_FILE from the launch environment.",
            )
        } else if locked {
            self.tr("启动环境已锁定此模式。尚未指定 CA，下载已阻止。", "This mode is locked by the launch environment. Downloads are blocked until a CA is configured.")
        } else {
            self.tr(
                "尚未指定 CA，下载已阻止。",
                "Downloads are blocked until a CA is selected.",
            )
        };
        let pending = self.settings.download_security.picker.is_some();
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .when(!locked, |actions| {
                actions
                    .child(
                        self.collaboration_button(
                            "choose-download-ca",
                            self.tr("选择 PEM 文件", "Choose PEM File"),
                        )
                        .debug_selector(|| "choose-download-ca".into())
                        .when(pending, |button| button.opacity(0.5).tab_stop(false))
                        .when(!pending, |button| {
                            button.on_click(
                                cx.listener(|shell, _, _, cx| shell.choose_download_ca(cx)),
                            )
                        }),
                    )
                    .when(selected && !pending, |actions| {
                        actions.child(
                            self.collaboration_button(
                                "clear-download-ca",
                                self.tr("清除", "Clear"),
                            )
                            .on_click(cx.listener(
                                |shell, _, _, cx| shell.save_download_security(true, "", cx),
                            )),
                        )
                    })
            });
        self.access_row(
            "file-code",
            self.tr("CA 证书", "CA Certificate"),
            detail,
            actions,
        )
    }
}
