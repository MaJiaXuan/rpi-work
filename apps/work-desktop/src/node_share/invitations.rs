use std::num::NonZeroU64;
use std::time::Duration;

use gpui::{ClipboardItem, Context, Div, Entity, FontWeight, Task, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Sizable,
    checkbox::Checkbox,
    input::{Input, InputState},
};
use work_client::ClientError;

use super::{LOGIN_QR_SIDE, Qr, Shell, unix_seconds};
use crate::data::sharing_invitations::{CreatedInvitation, InvitationList, Request, Response};

pub(super) struct Invitations {
    pub(super) visible: bool,
    invite: DurationField,
    access: DurationField,
    list: Option<InvitationList>,
    created: Option<DisplayedInvitation>,
    pending: Option<Task<()>>,
    expiry: Option<Task<()>>,
    error: Option<&'static str>,
}

struct DurationField {
    input: Entity<InputState>,
    permanent: bool,
}

impl DurationField {
    fn new(default: &'static str, window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            input: cx.new(|cx| InputState::new(window, cx).default_value(default)),
            permanent: false,
        }
    }

    fn seconds(&self, cx: &Context<Shell>) -> Result<Option<NonZeroU64>, ()> {
        duration_seconds(self.permanent, self.input.read(cx).value().as_str())
    }
}

fn duration_seconds(permanent: bool, text: &str) -> Result<Option<NonZeroU64>, ()> {
    if permanent {
        return Ok(None);
    }
    text.trim().parse().map(Some).map_err(|_| ())
}

struct DisplayedInvitation {
    invitation: CreatedInvitation,
    qr: Option<Qr>,
    copied: bool,
}

impl Shell {
    pub(super) fn select_share_invitations(
        &mut self,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.node_share.open || self.node_share.is_background() || !self.is_local_workbench() {
            return;
        }
        if show {
            let invitations = self
                .node_share
                .invitations
                .get_or_insert_with(|| Invitations {
                    visible: true,
                    invite: DurationField::new("120", window, cx),
                    access: DurationField::new("86400", window, cx),
                    list: None,
                    created: None,
                    pending: None,
                    expiry: None,
                    error: None,
                });
            invitations.visible = true;
            self.request_share_invitations(Request::List, cx);
        } else if let Some(invitations) = self.node_share.invitations.as_mut() {
            invitations.visible = false;
        }
        self.node_share.scope.focus(window);
        cx.notify();
    }

    fn create_share_invitation(&mut self, cx: &mut Context<Self>) {
        if self.app_authorization_target().is_none() {
            return;
        }
        let invalid = self.tr(
            "请输入大于零的整数秒，或选择永久。",
            "Enter a positive whole number of seconds or choose Permanent.",
        );
        let Some(invitations) = self.node_share.invitations.as_mut() else {
            return;
        };
        let (Ok(invite_seconds), Ok(access_seconds)) = (
            invitations.invite.seconds(cx),
            invitations.access.seconds(cx),
        ) else {
            invitations.error = Some(invalid);
            cx.notify();
            return;
        };
        self.request_share_invitations(
            Request::Create {
                invite_seconds,
                access_seconds,
            },
            cx,
        );
    }

    fn request_share_invitations(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some(invitations) = self.node_share.invitations.as_mut() else {
            return;
        };
        if invitations.pending.is_some() {
            return;
        }
        let Some(call) = self
            .node
            .as_ref()
            .and_then(|node| node.sharing_invitations(request.clone()))
        else {
            return;
        };
        invitations.error = None;
        invitations.pending = Some(cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_share_invitation_request(request, result.ok().transpose(), cx);
            });
        }));
        cx.notify();
    }

    fn finish_share_invitation_request(
        &mut self,
        request: Request,
        result: Result<Option<Response>, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let unavailable = self.tr(
            "本机节点尚未提供可配置邀请。",
            "Configurable invitations are unavailable on this local node.",
        );
        let failure = match request {
            Request::List => self.tr(
                "无法读取邀请和设备。",
                "Could not load invitations and devices.",
            ),
            Request::Create { .. } => self.tr(
                "无法创建邀请。请刷新列表查看结果。",
                "Could not create an invitation. Refresh the list to check the result.",
            ),
            _ => self.tr(
                "无法撤销。请刷新列表查看结果。",
                "Could not revoke access. Refresh the list to check the result.",
            ),
        };
        let Some(invitations) = self.node_share.invitations.as_mut() else {
            return;
        };
        invitations.pending = None;
        match result {
            Ok(Some(Response::List(list))) => {
                if invitations.created.as_ref().is_some_and(|created| {
                    !list
                        .invitations
                        .iter()
                        .any(|invite| invite.id == created.invitation.id)
                }) {
                    invitations.created = None;
                    invitations.expiry = None;
                }
                invitations.list = Some(list);
            }
            Ok(Some(Response::Created(invitation))) => {
                let expiry = invitation.invite_expires_at;
                let qr = Qr::encode(&invitation.link).ok();
                invitations.created = Some(DisplayedInvitation {
                    invitation,
                    qr,
                    copied: false,
                });
                invitations.expiry = expiry.map(|expires_at| {
                    cx.spawn(async move |this, cx| {
                        loop {
                            let left = expires_at.saturating_sub(unix_seconds());
                            if left == 0 {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_secs(left.min(86_400)))
                                .await;
                        }
                        let _ = this.update(cx, |shell, cx| {
                            if let Some(invitations) = shell.node_share.invitations.as_mut() {
                                invitations.created = None;
                                cx.notify();
                            }
                        });
                    })
                });
                self.request_share_invitations(Request::List, cx);
            }
            Ok(Some(Response::Revoked)) => {
                match request {
                    Request::RevokeInvite { id } => {
                        if let Some(list) = invitations.list.as_mut() {
                            list.invitations.retain(|invite| invite.id != id);
                        }
                        if invitations
                            .created
                            .as_ref()
                            .is_some_and(|created| created.invitation.id == id)
                        {
                            invitations.created = None;
                            invitations.expiry = None;
                        }
                    }
                    Request::RevokeDevice { id } => {
                        if let Some(list) = invitations.list.as_mut() {
                            list.devices.retain(|device| device.id != id);
                        }
                    }
                    _ => {}
                }
                self.request_share_invitations(Request::List, cx);
            }
            Err(ClientError::Unsupported { .. }) => invitations.error = Some(unavailable),
            Err(_) | Ok(None) => invitations.error = Some(failure),
        }
        cx.notify();
    }

    pub(super) fn share_invitations_body(
        &self,
        invitations: &Invitations,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let busy = invitations.pending.is_some();
        let can_create =
            !busy && invitations.list.is_some() && self.app_authorization_target().is_some();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(
                invitations.created.as_ref().filter(|created| {
                    created
                        .invitation
                        .invite_expires_at
                        .is_none_or(|until| until > unix_seconds())
                }),
                |body, created| body.child(self.display_created_invitation(created, cx)),
            )
            .child(self.text(
                self.tr(
                    "每份邀请可授权一台设备访问此电脑的工作空间。",
                    "Each invitation grants one device access to this computer’s workspace.",
                ),
                13.0,
                palette.muted,
            ))
            .child(self.invitation_duration_field(true, &invitations.invite, busy, cx))
            .child(self.invitation_duration_field(false, &invitations.access, busy, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        self.dialog_button(
                            "create-pairing-invitation",
                            self.tr("创建邀请", "Create Invitation"),
                            can_create,
                            true,
                        )
                        .when(can_create, |button| {
                            button.tab_index(0).on_click(
                                cx.listener(|shell, _, _, cx| shell.create_share_invitation(cx)),
                            )
                        }),
                    )
                    .child(
                        self.dialog_button(
                            "refresh-pairing-invitations",
                            if busy {
                                self.tr("处理中…", "Working…")
                            } else {
                                self.tr("刷新列表", "Refresh List")
                            },
                            !busy,
                            false,
                        )
                        .when(!busy, |button| {
                            button.tab_index(0).on_click(cx.listener(|shell, _, _, cx| {
                                shell.request_share_invitations(Request::List, cx)
                            }))
                        }),
                    ),
            )
            .when_some(invitations.error, |body, message| {
                body.child(self.text(message, 13.0, palette.danger))
            })
            .when_some(invitations.list.as_ref(), |body, list| {
                body.child(self.invitation_list_body(list, busy, cx))
            })
    }

    fn invitation_duration_field(
        &self,
        is_invite: bool,
        field: &DurationField,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        let (id, label) = if is_invite {
            (
                "pairing-invite-permanent",
                self.tr("邀请有效期（秒）", "Invitation Validity (seconds)"),
            )
        } else {
            (
                "pairing-access-permanent",
                self.tr("设备访问时长（秒）", "Device Access Duration (seconds)"),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.text(label, 13.0, self.palette.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&field.input)
                                .small()
                                .disabled(busy || field.permanent),
                        ),
                    )
                    .child(
                        Checkbox::new(id)
                            .label(self.tr("永久", "Permanent"))
                            .checked(field.permanent)
                            .disabled(busy)
                            .on_click(cx.listener(move |shell, checked, _, cx| {
                                if let Some(invitations) = shell.node_share.invitations.as_mut() {
                                    let field = if is_invite {
                                        &mut invitations.invite
                                    } else {
                                        &mut invitations.access
                                    };
                                    field.permanent = *checked;
                                    cx.notify();
                                }
                            })),
                    ),
            )
    }

    fn display_created_invitation(&self, created: &DisplayedInvitation, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.text(
                self.tr(
                    "用手机 WorkrPi 扫码或复制邀请链接。",
                    "Scan in WorkrPi on your phone or copy the invitation link.",
                ),
                13.0,
                palette.text,
            ))
            .child(self.text(
                self.invitation_expiry(created.invitation.invite_expires_at),
                12.0,
                palette.muted,
            ))
            .child(
                div().flex().child(
                    self.dialog_button(
                        "copy-pairing-invitation",
                        if created.copied {
                            self.tr("已复制", "Copied")
                        } else {
                            self.tr("复制链接", "Copy Link")
                        },
                        true,
                        false,
                    )
                    .tab_index(0)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let Some(created) = shell
                            .node_share
                            .invitations
                            .as_mut()
                            .and_then(|state| state.created.as_mut())
                        else {
                            return;
                        };
                        if created
                            .invitation
                            .invite_expires_at
                            .is_none_or(|until| until > unix_seconds())
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                created.invitation.link.clone(),
                            ));
                            created.copied = true;
                            cx.notify();
                        }
                    })),
                ),
            )
            .when_some(created.qr.as_ref(), |body, qr| {
                body.child(qr.element(px(LOGIN_QR_SIDE as f32)))
            })
            .when(created.qr.is_none(), |body| {
                body.child(self.text(
                    self.tr("无法生成二维码。", "Could not display a QR code."),
                    13.0,
                    palette.danger,
                ))
            })
    }

    fn invitation_list_body(&self, list: &InvitationList, busy: bool, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let now = unix_seconds();
        let pending = list
            .invitations
            .iter()
            .filter(|invite| invite.invite_expires_at.is_none_or(|until| until > now));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                self.text(
                    self.tr("待使用邀请", "Pending Invitations"),
                    13.0,
                    palette.text,
                )
                .font_weight(FontWeight::SEMIBOLD),
            )
            .when(pending.clone().next().is_none(), |body| {
                body.child(self.text(
                    self.tr("暂无待使用邀请。", "No pending invitations."),
                    12.0,
                    palette.muted,
                ))
            })
            .children(pending.enumerate().map(|(index, invite)| {
                let access = self.tr("设备访问时长", "Device access duration");
                let duration = invite.access_seconds.map_or_else(
                    || self.tr("永久", "Permanent").into(),
                    |seconds| format!("{seconds} {}", self.tr("秒", "s")),
                );
                self.invitation_revoke_row(
                    ("revoke-pairing-invitation", index),
                    format!(
                        "{} · {}",
                        invite.id.get(..8).unwrap_or(&invite.id),
                        self.invitation_expiry(invite.invite_expires_at)
                    ),
                    format!("{access} · {duration}"),
                    Request::RevokeInvite {
                        id: invite.id.clone(),
                    },
                    busy,
                    cx,
                )
            }))
            .child(
                self.text(self.tr("已签发设备", "Issued Devices"), 13.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .when(list.devices.is_empty(), |body| {
                body.child(self.text(
                    self.tr("暂无已签发设备。", "No issued devices."),
                    12.0,
                    palette.muted,
                ))
            })
            .children(list.devices.iter().enumerate().map(|(index, device)| {
                self.invitation_revoke_row(
                    ("revoke-pairing-device", index),
                    device.device_name.clone(),
                    self.invitation_expiry(device.expires_at),
                    Request::RevokeDevice {
                        id: device.id.clone(),
                    },
                    busy,
                    cx,
                )
            }))
    }

    fn invitation_revoke_row(
        &self,
        key: impl Into<gpui::ElementId>,
        title: String,
        detail: String,
        request: Request,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(self.text(title, 13.0, self.palette.text).truncate())
                    .child(self.text(detail, 12.0, self.palette.muted)),
            )
            .child(
                self.dialog_button(key, self.tr("撤销", "Revoke"), !busy, false)
                    .when(!busy, |button| {
                        button
                            .tab_index(0)
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.request_share_invitations(request.clone(), cx);
                            }))
                    }),
            )
    }

    fn invitation_expiry(&self, timestamp: Option<u64>) -> String {
        let Some(timestamp) = timestamp else {
            return self.tr("永久有效", "No expiration").into();
        };
        let Some(date) = i64::try_from(timestamp)
            .ok()
            .and_then(|timestamp| chrono::DateTime::from_timestamp(timestamp, 0))
        else {
            return self.tr("到期时间未知", "Unknown expiration").into();
        };
        let date = date
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S");
        format!("{} {date}", self.tr("到期于", "Expires"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invitation_duration_requires_positive_seconds_or_permanent() {
        assert_eq!(duration_seconds(false, " 90 "), Ok(NonZeroU64::new(90)));
        assert_eq!(duration_seconds(true, ""), Ok(None));
        for invalid in ["", "0", "-1", "1.5", "18446744073709551616"] {
            assert_eq!(duration_seconds(false, invalid), Err(()));
        }
    }
}
