use super::{Modal, Shell};
use crate::agent::signaling;
use gpui::{Context, Div, Entity, Task, Window, div, prelude::*};
use gpui_component::input::{Input, InputState};
use work_host::http::PrivatePairingServer;

pub(super) struct SignalingSettings {
    address: Entity<InputState>,
    key: Entity<InputState>,
    pending: Option<Task<()>>,
    pub(super) saving: bool,
    error: Option<&'static str>,
}

impl Shell {
    pub(super) fn open_signaling_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("bridge.example.com"));
        let key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let lookup = cx.background_executor().spawn(async { signaling::load() });
        let pending = cx.spawn_in(window, async move |this, cx| {
            let saved = lookup.await;
            let _ = this.update_in(cx, |shell, window, cx| {
                let read_error = shell.tr(
                    "无法读取系统凭据库。",
                    "Could not read the system credential store.",
                );
                let Some(settings) = shell.collaboration.signaling.as_mut() else {
                    return;
                };
                settings.pending = None;
                match saved {
                    Ok(Some(server)) => {
                        settings.address.update(cx, |input, cx| {
                            input.set_value(server.endpoint().to_owned(), window, cx)
                        });
                    }
                    Ok(None) => (),
                    Err(_) => settings.error = Some(read_error),
                }
                cx.notify();
            });
        });
        self.collaboration.signaling = Some(SignalingSettings {
            address,
            key,
            pending: Some(pending),
            saving: false,
            error: None,
        });
    }

    fn save_signaling_settings(
        &mut self,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let invalid_address = self.tr(
            "请输入有效的域名或 WSS 地址。",
            "Enter a valid domain or WSS address.",
        );
        let invalid_key = self.tr(
            "密钥须为 64 位小写十六进制字符。",
            "Enter a 64-character lowercase hexadecimal key.",
        );
        let Some(settings) = self
            .collaboration
            .signaling
            .as_mut()
            .filter(|settings| settings.pending.is_none())
        else {
            return;
        };
        let server = if reset {
            None
        } else {
            match PrivatePairingServer::new(
                settings.address.read(cx).value().as_str(),
                settings.key.read(cx).value().as_str(),
            ) {
                Ok(server) => Some(server),
                Err(error) => {
                    settings.error = Some(if error == "invalid bridge access key" {
                        invalid_key
                    } else {
                        invalid_address
                    });
                    cx.notify();
                    return;
                }
            }
        };
        settings.error = None;
        settings.saving = true;
        let write = cx
            .background_executor()
            .spawn(async move { signaling::save(server.as_ref()) });
        settings.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            let _ = this.update_in(cx, |shell, window, cx| {
                let save_error = shell.tr(
                    "无法保存到系统凭据库。",
                    "Could not save to the system credential store.",
                );
                if let Some(settings) = shell.collaboration.signaling.as_mut() {
                    settings.pending = None;
                    settings.saving = false;
                }
                if result.is_ok() {
                    shell.collaboration.signaling_changed = true;
                    if matches!(shell.collaboration.modal, Some((Modal::Signaling, _))) {
                        shell.close_collaboration_modal(window, cx);
                    }
                } else if let Some(settings) = shell.collaboration.signaling.as_mut() {
                    settings.error = Some(save_error);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn signaling_body(&self, cx: &Context<Self>) -> Div {
        let Some(settings) = self.collaboration.signaling.as_ref() else {
            return div();
        };
        let busy = settings.pending.is_some();
        let palette = self.palette;
        div().flex().flex_col().gap_3()
            .child(self.text(self.tr(
                "手机需要使用相同的信令服务器和接入密钥。保存后重启 WorkrPi 生效。",
                "Use the same signaling server and access key on your phone. Restart WorkrPi to apply changes.",
            ), 13., palette.muted))
            .child(self.text(self.tr("域名或 WSS 地址", "Domain or WSS address"), 13., palette.text))
            .child(Input::new(&settings.address).disabled(busy))
            .child(self.text(self.tr("接入密钥（可选）", "Access key (optional)"), 13., palette.text))
            .child(Input::new(&settings.key).disabled(busy))
            .child(self.text(self.tr(
                "保存时请重新输入密钥。留空将使用无密钥接入。",
                "Re-enter the key when saving. Leave blank for access without a key.",
            ), 12., palette.muted))
            .when_some(settings.error, |body, error| body.child(self.text(error, 13., palette.danger)))
            .child(div().flex().flex_wrap().justify_end().gap_2()
                .child(self.dialog_button("cancel-signaling", self.tr("取消", "Cancel"), !settings.saving, false)
                    .when(!settings.saving, |button| button.tab_index(0).on_click(cx.listener(|shell, _, window, cx| { shell.close_collaboration_modal(window, cx); }))))
                .child(self.dialog_button("reset-signaling", self.tr("恢复默认", "Use Default"), !busy, false)
                    .when(!busy, |button| button.tab_index(0).on_click(cx.listener(|shell, _, window, cx| shell.save_signaling_settings(true, window, cx)))))
                .child(self.dialog_button("save-signaling", self.tr("保存", "Save"), !busy, true)
                    .when(!busy, |button| button.tab_index(0).on_click(cx.listener(|shell, _, window, cx| shell.save_signaling_settings(false, window, cx))))))
    }
}
