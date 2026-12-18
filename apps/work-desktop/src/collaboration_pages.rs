//! Task-oriented views in Settings → Collaboration. All actions use the node's
//! existing local capabilities; remote workspaces never inherit local controls.
use super::*;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Page {
    #[default]
    Home,
    Local,
    Mobile,
    Remote,
    Computers,
    Web,
    Devices,
}

impl Shell {
    pub(crate) fn collaboration_page(&self) -> Page {
        self.collaboration.page
    }

    pub(crate) fn select_collaboration_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if page != Page::Computers {
            self.stop_nearby_discovery();
            self.collaboration.connections = None;
        }
        self.collaboration.page = page;
        self.collaboration.sharing_settings_notice = None;
        self.settings
            .content_scroll
            .set_offset(gpui::point(px(0.), px(0.)));
        if matches!(page, Page::Remote | Page::Devices) && self.relay_available() {
            self.update_relay_devices(None, cx);
        }
        cx.notify();
    }

    pub(crate) fn collaboration_back(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.collaboration_settings_open() || self.collaboration.page == Page::Home {
            return false;
        }
        self.select_collaboration_page(Page::Home, cx);
        self.focus_settings_title(window);
        true
    }

    pub(super) fn page_link(
        &self,
        id: &'static str,
        title: &'static str,
        page: Page,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.setting_choice(id, title, false)
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.select_collaboration_page(page, cx);
                shell.focus_settings_title(window);
            }))
    }

    pub(crate) fn collaboration_subheading(&self, cx: &Context<Self>) -> Div {
        let title = match self.collaboration.page {
            Page::Local => self.tr("本机设置", "This Computer"),
            Page::Mobile => self.tr("用手机连接这台电脑", "Connect a Phone"),
            Page::Remote => self.tr("外网发现", "Remote Discovery"),
            Page::Computers => self.tr("连接另一台电脑", "Connect to Another Computer"),
            Page::Web => self.tr("Web 设置", "Web Settings"),
            Page::Devices => self.tr("设备与连接", "Devices and Connections"),
            Page::Home => return div(),
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .mb_4()
            .child(self.page_link(
                "collaboration-back",
                self.tr("返回", "Back"),
                Page::Home,
                cx,
            ))
            .child(
                self.text(title, 17., self.palette.text)
                    .font_weight(FontWeight::SEMIBOLD),
            )
    }

    fn access_box(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(self.palette.line)
            .rounded(px(10.))
            .px_4()
    }

    pub(in crate::shell) fn access_row(
        &self,
        image: &'static str,
        title: &'static str,
        detail: &str,
        action: impl IntoElement,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_3()
            .py_3()
            .child(icon(image, 17., self.palette.muted))
            .child(
                div()
                    .flex_1()
                    .min_w(px(133.))
                    .child(self.collaboration_heading(title))
                    .child(self.text(detail.to_owned(), 12., self.palette.muted).mt_1()),
            )
            .child(action)
    }

    fn relay_summary(&self) -> String {
        if self.sharing_access() != Ok(true) {
            return self
                .tr(
                    "请先允许 WorkrPi 连接。",
                    "Allow WorkrPi connections first.",
                )
                .into();
        }
        if !self.preferences.remote_access.allows_roaming() {
            return self
                .tr(
                    "请开启「允许跨网配对和自动重连」。",
                    "Enable remote pairing and reconnection first.",
                )
                .into();
        }
        if !self.roaming_available() {
            return self
                .tr(
                    "请更新 rpi-node 至支持设备隔离的版本，并确认 EasyTier 已开启安全模式。",
                    "Update rpi-node for device isolation and check that EasyTier Secure Mode is enabled.",
                )
                .into();
        }
        match self.collaboration.relay_devices.as_ref() {
            Some(Ok(devices)) if !devices.is_empty() => format!(
                "{} {}",
                devices.len(),
                self.tr(
                    "台已绑定 · 从手机「最近连接」回连",
                    "bound · Reconnect from Recent connections on your phone"
                )
            ),
            Some(Err(_)) => self
                .tr(
                    "无法读取绑定设备，请重试。",
                    "Could not load devices. Try again.",
                )
                .into(),
            _ => self
                .tr(
                    "扫码配对后，手机会自动重连。",
                    "Paired phones reconnect automatically.",
                )
                .into(),
        }
    }

    pub(crate) fn quick_phone_login(&self, cx: &Context<Self>) -> Div {
        let reason = self.authorization_unavailable();
        let button = self.dialog_button(
            "show-local-qr",
            self.tr("显示本机二维码", "Show QR Code"),
            true,
            true,
        );
        let button = if let Some(reason) = reason {
            if self.sharing_access() == Ok(false) && self.is_local_workbench() {
                self.dialog_button(
                    "manage-paused-invitations",
                    self.tr("管理分享邀请", "Manage Invitations"),
                    true,
                    false,
                )
                .tab_index(0)
                .track_focus(&self.node_share.trigger.clone().tab_stop(true))
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.open_share_invitations(window, cx);
                }))
            } else {
                self.unavailable_control(button, reason)
            }
        } else {
            button
                .tab_index(0)
                .track_focus(&self.node_share.trigger.clone().tab_stop(true))
                .on_click(cx.listener(|shell, _, window, cx| {
                    if shell.authorization_unavailable().is_none() {
                        shell.show_node_share(window, cx);
                    }
                }))
        };
        let detail = self.tr(
            "用手机扫码登录，或创建可自定义有效期的分享邀请。",
            "Sign in by scanning a QR code, or create a share invitation with a custom expiry.",
        );
        self.access_box().mt_3().child(self.access_row(
            "qr-image",
            self.tr("手机扫码登录", "Phone Sign-in"),
            reason.unwrap_or(detail),
            button,
        ))
    }

    pub(crate) fn discovery_group(&self, cx: &Context<Self>) -> Div {
        let lan = self.discovery_access();
        let detail = match lan {
            Ok(true) => self.tr(
                "同网设备可在「附近节点」找到本机，连接仍需登录。",
                "Nearby devices can find this computer. Sign-in is still required.",
            ),
            Ok(false) => self.tr(
                "未广播。已知地址、扫码和外网绑定不受影响。",
                "Not advertised. Known addresses, QR codes and remote bindings still work.",
            ),
            Err(reason) => reason,
        };
        let manage = self
            .collaboration
            .relay_devices
            .as_ref()
            .is_some_and(|r| r.as_ref().is_ok_and(|d| !d.is_empty()));
        let label = if !self.roaming_available() {
            self.tr("查看条件", "Requirements")
        } else if manage {
            self.tr("管理绑定", "Manage Devices")
        } else {
            self.tr("绑定设备", "Bind Device")
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .mt_4()
            .child(self.collaboration_heading(self.tr("发现方式", "Discovery")))
            .child(
                self.access_box()
                    .child(
                        self.access_row(
                            "nearby-radar",
                            self.tr("局域网发现", "LAN Discovery"),
                            detail,
                            self.discovery_settings_control(cx),
                        )
                        .border_b_1()
                        .border_color(self.palette.line),
                    )
                    .child(
                        self.access_row(
                            "cloud",
                            self.tr("外网发现", "Remote Discovery"),
                            &self.relay_summary(),
                            self.setting_choice("remote-discovery", label, false)
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.select_collaboration_page(Page::Remote, cx);
                                    if !manage
                                        && shell.roaming_available()
                                        && shell.app_authorization_target().is_some()
                                    {
                                        shell.show_node_share(window, cx);
                                    } else {
                                        shell.focus_settings_title(window);
                                    }
                                })),
                        ),
                    ),
            )
    }

    fn password_action(&self, cx: &Context<Self>) -> Stateful<Div> {
        let label = match self.local_access().ok().and_then(|s| s.password_configured) {
            Some(true) => self.tr("更改密码", "Change Password"),
            Some(false) => self.tr("设置密码", "Set Password"),
            None => self.tr("管理密码", "Manage Password"),
        };
        let action = self.setting_choice("set-sharing-password", label, false);
        if self.local_access().is_ok() && !self.sharing_status_pending() {
            action.on_click(cx.listener(|shell, _, window, cx| {
                shell.open_collaboration_modal(Modal::SharingPassword, window, cx)
            }))
        } else {
            self.unavailable_control(
                action,
                self.tr("请先连接本机节点。", "Connect to the local node first."),
            )
        }
    }

    fn password_row(&self, cx: &Context<Self>) -> Div {
        let detail = match self.local_access().ok().and_then(|s| s.password_configured) {
            Some(false) => self.tr(
                "尚未设置。设置后可用于客户端和 Web 登录。",
                "Set a password for clients and browsers.",
            ),
            Some(true) => self.tr(
                "已设置 · 电脑、手机和 Web 共用。",
                "Configured for desktop, mobile and Web.",
            ),
            None => self.tr(
                "用于电脑、手机和浏览器登录。",
                "Used by desktop, mobile and browsers.",
            ),
        };
        self.access_row(
            "keyboard",
            self.tr("共享密码", "Shared Password"),
            detail,
            self.password_action(cx),
        )
    }

    fn strict_security_control(&self, cx: &Context<Self>) -> Div {
        let enabled = self.preferences.strict_collaboration_security;
        let active = work_host::node_client::strict_security_mode();
        let toggle = self
            .setting_switch("strict-security-mode", enabled)
            .debug_selector(|| "strict-security-mode".into())
            .on_click(cx.listener(|shell, _, _, cx| {
                let previous = shell.preferences.strict_collaboration_security;
                shell.preferences.strict_collaboration_security = !previous;
                shell.save_device_preferences();
                if shell.device_preferences_save_failed() {
                    shell.preferences.strict_collaboration_security = previous;
                }
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .child(self.access_row(
                "globe",
                self.tr("严格安全模式", "Strict Security Mode"),
                self.tr(
                    "协同仅使用 HTTPS。连接其他节点时，只信任已核对的节点自签证书指纹。",
                    "Collaboration uses HTTPS only. Connections to other nodes require a verified fingerprint of the node’s self-signed certificate.",
                ),
                toggle,
            ))
            .when(active != enabled, |row| {
                row.child(self.text(
                    self.tr("完全退出并重新打开 WorkrPi 后生效。", "Quit and reopen WorkrPi to apply."),
                    12.,
                    self.palette.muted,
                ).pb_3())
            })
    }

    pub(crate) fn security_group(&self, local: bool, cx: &Context<Self>) -> Stateful<Div> {
        let required = self.local_access().ok().and_then(|s| s.login_code_required);
        let enabled = required == Some(true);
        let toggle = self.setting_switch("toggle-two-factor", enabled);
        let toggle = if required.is_some() && !self.sharing_status_pending() {
            toggle.on_click(cx.listener(move |shell, _, window, cx| {
                shell.open_collaboration_modal(Modal::TwoFactor, window, cx);
                shell.collaboration.login_code_required = Some(!enabled);
                if !enabled {
                    shell.begin_two_factor_setup(window, cx)
                }
            }))
        } else {
            self.unavailable_control(
                toggle,
                self.tr(
                    "本机协同入口未就绪。",
                    "Local collaboration is unavailable.",
                ),
            )
        };
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .when(enabled && !self.sharing_status_pending(), |row| {
                row.child(
                    self.collaboration_button("replace-totp", self.tr("重新绑定", "Rebind"))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.open_collaboration_modal(Modal::TwoFactor, window, cx);
                            shell.collaboration.rebind_authenticator = true;
                            shell.begin_two_factor_setup(window, cx)
                        })),
                )
            })
            .child(toggle);
        let detail = if required.is_some() {
            self.tr("电脑和手机使用密码登录时需验证动态码。扫码和 Web 不受影响。","Adds an authenticator code to client password sign-in. QR and Web sign-in are unchanged.")
        } else {
            self.tr(
                "请先启用支持两步验证的本机协同节点。",
                "Enable a local node with two-factor support first.",
            )
        };
        div()
            .id("sign-in-and-security")
            .debug_selector(|| "sign-in-and-security".into())
            .flex()
            .flex_col()
            .gap_2()
            .mt_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        self.collaboration_heading(self.tr("登录与安全", "Sign-in and Security")),
                    )
                    .when(local, |heading| {
                        heading.child(
                            self.collaboration_button(
                                "security-details",
                                self.tr("地址与证书", "Addresses and Certificate"),
                            )
                            .on_click(cx.listener(
                                |shell, _, window, cx| {
                                    shell.open_collaboration_modal(Modal::Certificate, window, cx)
                                },
                            )),
                        )
                    }),
            )
            .child(
                self.access_box()
                    .when(local, |card| {
                        card.child(
                            self.password_row(cx)
                                .border_b_1()
                                .border_color(self.palette.line),
                        )
                        .child(
                            self.access_row(
                                "timer",
                                self.tr("两步验证（2FA）", "Two-Factor Authentication"),
                                detail,
                                actions,
                            )
                            .border_b_1()
                            .border_color(self.palette.line),
                        )
                    })
                    .child(self.strict_security_control(cx)),
            )
            .when_some(self.collaboration.sharing_settings_notice, |body, msg| {
                body.child(self.text(msg, 12., self.palette.success))
            })
    }

    fn purpose_tile(&self, page: Page, narrow: bool, cx: &Context<Self>) -> Stateful<Div> {
        let (id, image, title, detail) = match page {
            Page::Mobile => (
                "connect-phone",
                "smartphone",
                self.tr("用手机连接这台电脑", "Connect a Phone"),
                self.tr(
                    "扫码连接、密码登录和下载 App",
                    "QR authorization, password sign-in and app download",
                ),
            ),
            Page::Computers => (
                "connect-computer",
                "laptop",
                self.tr("连接另一台电脑", "Connect to Another Computer"),
                self.tr(
                    "附近节点、最近连接、地址和二维码",
                    "Nearby and recent nodes, address or QR image",
                ),
            ),
            Page::Web => (
                "open-web-settings",
                "globe",
                self.tr("通过浏览器访问", "Browser Access"),
                if self.web_access() == Ok(true) {
                    self.tr("Web 已开启 · 管理访问地址", "Web is on · Manage access")
                } else {
                    self.tr(
                        "启动 Web、监听端口和信任域名",
                        "Start Web, set the port and trusted domains",
                    )
                },
            ),
            Page::Devices => (
                "manage-connections",
                "laptop-phone",
                self.tr("设备与连接", "Devices and Connections"),
                self.tr(
                    "已绑定手机、已打开节点和连接记录",
                    "Bound phones, open nodes and connection history",
                ),
            ),
            _ => unreachable!(),
        };
        let palette = self.palette;
        div()
            .id(id)
            .tab_index(0)
            .when(!narrow, |tile| tile.flex_1())
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .p_3()
            .border_1()
            .rounded(px(10.))
            .border_color(palette.line)
            .cursor_pointer()
            .focus(|tile| tile.border_color(palette.strong_line))
            .hover(|tile| tile.bg(palette.hover))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded(px(9.))
                    .bg(palette.subtle)
                    .child(icon(image, 17., palette.text)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.collaboration_heading(title))
                    .child(self.text(detail, 12., palette.muted).mt_1()),
            )
            .child(icon("chevron-right", 14., palette.muted))
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.select_collaboration_page(page, cx);
                shell.focus_settings_title(window);
            }))
    }

    pub(crate) fn collaboration_purposes(&self, narrow: bool, cx: &Context<Self>) -> Div {
        let row = |a, b| {
            div()
                .flex()
                .gap_3()
                .when(narrow, |r| r.flex_col())
                .child(self.purpose_tile(a, narrow, cx))
                .child(self.purpose_tile(b, narrow, cx))
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .mt_4()
            .child(self.collaboration_heading(self.tr("连接与管理", "Connections")))
            .child(row(Page::Mobile, Page::Computers))
            .child(row(Page::Web, Page::Devices))
    }

    pub(crate) fn stop_collaboration_row(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.local_collaboration_enabled() || self.collaboration.stopped {
            return None;
        }
        let available = self.sharing_access().is_ok()
            && self.collaboration.local_pending.is_none()
            && self.collaboration.relay_pending.is_none();
        let button = self
            .dialog_button(
                "stop-local-collaboration",
                self.tr("关闭本机协同", "Turn Off"),
                available,
                false,
            )
            .when(available, |button| {
                button.on_click(cx.listener(|shell, _, window, cx| {
                    shell.open_collaboration_modal(Modal::StopLocal, window, cx)
                }))
            });
        Some(self.access_box().child(self.access_row("laptop",self.tr("关闭本机协同","Turn Off Local Collaboration"),
            self.tr("停止连接并关闭自启动。若只需暂时断开，请使用上方连接开关。","Stop connections and disable startup. Use the switch above to pause temporarily."),button))
            .when(self.relay_available(), |body|body.child(div().flex().pb_3().child(self.page_link("check-before-stop",self.tr("管理绑定设备","Manage Bound Devices"),Page::Devices,cx)))))
    }

    pub(crate) fn phone_page(&self, cx: &Context<Self>) -> Div {
        div().flex().flex_col().gap_4()
            .child(self.access_box()
                .child(self.access_row("qr-image",self.tr("扫码连接","Scan to Connect"),
                    self.tr("使用手机 WorkrPi 扫码，核对电脑信息后确认连接。","Scan in WorkrPi, verify the computer and confirm the connection."),
                    self.authorization_button(false,cx)).border_b_1().border_color(self.palette.line))
                .child(self.access_row("keyboard",self.tr("密码登录","Password Sign-in"),
                    self.tr("使用账号 work 和共享密码。仅登录不会签发异地凭据。","Sign in as work with the shared password. This does not issue remote credentials."),
                    self.collaboration_button("phone-login-details",self.tr("地址与证书","Address and Certificate"))
                        .on_click(cx.listener(|shell,_,window,cx|shell.open_collaboration_modal(Modal::Certificate,window,cx))))))
            .when(self.sharing_access()!=Ok(true),|body|body.child(self.page_link("phone-local",self.tr("开启本机连接","Enable Connections"),Page::Local,cx)))
            .child(self.app_download(cx))
    }

    pub(crate) fn remote_page(&self, cx: &Context<Self>) -> Div {
        div().flex().flex_col().gap_3()
            .child(self.remote_access_settings(cx))
            .child(self.access_box().child(self.access_row(
                "settings",
                self.tr("高级设置", "Advanced Settings"),
                self.tr("配置私有信令服务器和接入密钥。", "Configure a private signaling server and access key."),
                self.collaboration_button("private-signaling", self.tr("信令服务器", "Signaling Server"))
                    .tab_stop(true)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.open_collaboration_modal(Modal::Signaling, window, cx);
                    })),
            )))
            .when(self.preferences.remote_access.allows_roaming(),|body|{
                use work_host::remote_access::Mode;
                let mut steps = vec![self.tr("直连", "Direct").to_owned()];
                for route in &self.preferences.remote_access.routes {
                    let label = match route.mode {
                        Mode::P2p => self.tr("打洞", "P2P"),
                        Mode::Relay => self.tr("中继", "Relay"),
                        Mode::Auto => self.tr("自动", "Auto"),
                    };
                    steps.push(format!("{label} ({})", route.url));
                }
                body.child(self.text(steps.join(" → "), 12., self.palette.muted))
            })
            .child(self.access_box().child(self.access_row("smartphone",self.tr("配对手机","Pair a Phone"),
                &self.relay_summary(), self.authorization_button(true,cx))))
            .when(self.relay_available(),|body|body
                .child(self.relay_device_settings(cx))
                .child(self.text(self.tr("漫游仅开放本机 App 入口。请将手机更新到最新版以阻止设备互访。同一节点的项目和会话仍然共享。","Roaming exposes only this computer’s App endpoint. Update all phones to block connections between devices. Projects and sessions on this node remain shared."),13.,self.palette.muted)))
            .when(!self.relay_available(),|body|body.child(self.page_link("relay-requirements",self.tr("本机设置","Local Settings"),Page::Local,cx)))
            .child(self.text(self.tr("配对服务可用时，首次扫码可使用 Wi-Fi 或移动网络。设备会自动续签，撤销或丢失凭据后需重新扫码。","With the pairing service available, scan over Wi-Fi or mobile data. Credentials renew automatically. Scan again after revocation or credential loss."),13.,self.palette.muted))
    }

    fn web_prompt_control(&self, enabled: bool, cx: &Context<Self>) -> Div {
        let toggle = self
            .setting_switch("web-allow-prompts", enabled)
            .when(self.sharing_status_pending(), |switch| {
                switch.opacity(0.55).tab_stop(false)
            })
            .when(!self.sharing_status_pending(), |switch| {
                switch.on_click(cx.listener(move |shell, _, _, cx| {
                    shell.set_web_allow_prompts(!enabled, cx);
                }))
            });
        self.access_row(
            "message-circle",
            self.tr("允许浏览器发送消息", "Allow Messages from the Browser"),
            self.tr(
                "保存共享密码后，已登录的浏览器可向桌面上已打开且空闲的会话发送文本。更改会重启网页入口。",
                "After you save a shared password, signed-in browsers can send text to open, idle desktop sessions. Changing this restarts Web access.",
            ),
            toggle,
        )
    }

    pub(crate) fn browser_security(&self, cx: &Context<Self>) -> Div {
        let allow_prompts = self.local_access().ok().and_then(|s| s.web_allow_prompts);
        let hosts = self
            .local_access()
            .ok()
            .and_then(|s| s.web_trusted_hosts.as_ref());
        let detail = match hosts {
            Some(list) if !list.is_empty() => list.join(", "),
            Some(_) => self
                .tr("使用默认本机地址", "Default local addresses")
                .to_owned(),
            None => self
                .tr(
                    "当前节点不支持设置信任域名。",
                    "This node does not support trusted domains.",
                )
                .to_owned(),
        };
        let button = self.collaboration_button("trusted-domains", self.tr("编辑", "Edit"));
        let button = if hosts.is_some() && !self.sharing_status_pending() {
            button.on_click(cx.listener(|shell, _, window, cx| {
                shell.open_collaboration_modal(Modal::TrustedHosts, window, cx)
            }))
        } else {
            button.opacity(0.5).tab_stop(false)
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .mt_4()
            .child(
                self.access_box()
                    .child(
                        self.password_row(cx)
                            .border_b_1()
                            .border_color(self.palette.line),
                    )
                    .child(self.access_row(
                        "globe",
                        self.tr("Web 信任域名", "Web Trusted Domains"),
                        &detail,
                        button,
                    ))
                    .when_some(allow_prompts, |card, enabled| {
                        card.child(
                            self.web_prompt_control(enabled, cx)
                                .border_t_1()
                                .border_color(self.palette.line),
                        )
                    }),
            )
            .when_some(self.collaboration.sharing_settings_notice, |body, msg| {
                body.child(self.text(msg, 12., self.palette.success))
            })
    }
}
