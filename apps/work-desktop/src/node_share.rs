//! One-time authorization and QR import for node connections.

use std::{
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gpui::{
    Bounds, Context, FocusHandle, FontWeight, Pixels, Task, Window, canvas, div, fill, point,
    prelude::*, px, size,
};
use qrcodegen::{QrCode, QrCodeEcc};
use work_host::http::MobileAuthorization;
use work_viewmodel::connection::normalize_address;

use super::Shell;
use crate::data::NodeAuthorization;

pub(super) struct Share {
    pub(super) open: bool,
    pub(super) trigger: FocusHandle,
    pub(super) scope: FocusHandle,
    #[cfg(target_os = "macos")]
    background: Option<BackgroundEntry>,
    pending: Option<Task<()>>,
    allow_relay: bool,
    ready: Option<(String, Qr, u64)>,
    roaming: Option<RoamingChoice>,
    expiry: Option<Task<()>>,
    watch_devices: Option<Task<()>>,
    new_device: Option<String>,
    error: Option<String>,
}

struct RoamingChoice {
    enabled: bool,
    discoverable: bool,
}

#[cfg(target_os = "macos")]
struct BackgroundEntry {
    previous_focus: Option<gpui::WeakFocusHandle>,
    waiting_for_status: bool,
}

impl Share {
    pub(super) fn new(cx: &Context<Shell>) -> Self {
        Self {
            open: false,
            trigger: cx.focus_handle(),
            scope: cx.focus_handle(),
            #[cfg(target_os = "macos")]
            background: None,
            pending: None,
            roaming: None,
            allow_relay: false,
            ready: None,
            expiry: None,
            watch_devices: None,
            new_device: None,
            error: None,
        }
    }

    pub(super) fn is_background(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.background.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
}

#[derive(Clone)]
pub(super) struct Qr(Rc<QrCode>);

impl Qr {
    pub(super) fn encode(payload: &str) -> Result<Self, qrcodegen::DataTooLong> {
        QrCode::encode_binary(payload.as_bytes(), QrCodeEcc::Medium).map(|code| Self(Rc::new(code)))
    }
}

pub(super) enum NodeCode {
    Address(String),
    Authorization(String, NodeAuthorization),
}

pub(super) fn scan_node_code(path: std::path::PathBuf) -> Result<NodeCode, String> {
    use std::io::Read;

    const MAX_IMAGE: u64 = 20 * 1024 * 1024;
    if !std::fs::metadata(&path).is_ok_and(|info| info.is_file()) {
        return Err("请选择一张图片。".into());
    }
    let mut image = Vec::new();
    let file = std::fs::File::open(path).map_err(|_| "无法打开图片。")?;
    file.take(MAX_IMAGE + 1)
        .read_to_end(&mut image)
        .map_err(|_| "无法读取图片。")?;
    if image.len() as u64 > MAX_IMAGE {
        return Err("图片不能超过 20 MB。".into());
    }
    let raw = decode_qr(&image).ok_or("请选择含有一个清晰二维码的图片。")?;
    parse_node_code(&raw, unix_seconds())
}

#[cfg(target_os = "macos")]
fn decode_qr(image: &[u8]) -> Option<String> {
    unsafe extern "C" {
        fn work_scan_qr(bytes: *const u8, length: usize, text: *mut u8, capacity: usize) -> usize;
    }
    let mut text = [0; 8192];
    // Vision reads the image synchronously and copies at most `capacity` bytes.
    let count = unsafe { work_scan_qr(image.as_ptr(), image.len(), text.as_mut_ptr(), text.len()) };
    let raw = std::str::from_utf8(text.get(..count)?).ok()?;
    (!raw.is_empty()).then(|| raw.to_owned())
}

#[cfg(not(target_os = "macos"))]
use decode_image_qr as decode_qr;

#[cfg(any(not(target_os = "macos"), test))]
fn decode_image_qr(image: &[u8]) -> Option<String> {
    use image::{DynamicImage, ImageDecoder, ImageReader, Limits};

    let mut reader = ImageReader::new(std::io::Cursor::new(image))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 24_000_000 {
        return None;
    }
    let gray = DynamicImage::from_decoder(decoder).ok()?.into_luma8();
    let mut scanner = quircs::Quirc::default();
    let mut codes = scanner
        .identify(width as usize, height as usize, gray.as_raw())
        .filter_map(|code| code.ok()?.decode().ok());
    let code = codes.next()?;
    if codes.next().is_some() || code.payload.is_empty() || code.payload.len() > 8192 {
        return None;
    }
    String::from_utf8(code.payload).ok()
}

fn parse_node_code(raw: &str, now: u64) -> Result<NodeCode, String> {
    let decoded = work_viewmodel::qr::open(raw)?;
    if !decoded.starts_with('{') {
        return normalize_address(&decoded, true).map(NodeCode::Address);
    }
    let value: serde_json::Value =
        serde_json::from_str(&decoded).map_err(|_| "无法解析节点二维码。")?;
    let version = value["v"].as_u64();
    let kind = value["type"].as_str();
    let address = normalize_address(
        value["address"].as_str().ok_or("二维码缺少节点地址。")?,
        true,
    )?;
    let fields = value.as_object().map(|object| object.len());
    match (version, kind, fields) {
        (Some(1), Some("rpi-work-node-address"), Some(3)) => Ok(NodeCode::Address(address)),
        (Some(1), Some("rpi-work-node-auth"), Some(6))
        | (Some(2), Some("rpi-work-node-auth"), Some(7))
        | (Some(3 | 4), Some("rpi-work-node-auth"), Some(8)) => {
            let certificate_pin = if version != Some(1) {
                if !address.starts_with("https://") {
                    return Err("授权二维码需要 HTTPS 节点地址。".into());
                }
                Some(
                    authorization_hex(&value["certSha256"])
                        .ok_or("二维码中的证书指纹无效。")?
                        .to_owned(),
                )
            } else {
                None
            };
            let ticket = authorization_hex(&value["ticket"]).ok_or("二维码中的授权凭据无效。")?;
            let node_id = value["nodeId"]
                .as_str()
                .filter(|id| {
                    id.len() <= 256 && !id.trim().is_empty() && !id.chars().any(char::is_control)
                })
                .ok_or("二维码中的节点标识无效。")?;
            let expires_at = value["expiresAt"]
                .as_u64()
                .filter(|expiry| *expiry > now && *expiry <= now.saturating_add(180))
                .ok_or("二维码已过期或时间无效，请重新扫码。")?;
            Ok(NodeCode::Authorization(
                address,
                NodeAuthorization {
                    ticket: ticket.into(),
                    node_id: node_id.into(),
                    expires_at,
                    certificate_pin,
                },
            ))
        }
        _ => Err("请选择 WorkrPi 节点地址或授权二维码。".into()),
    }
}

fn authorization_hex(value: &serde_json::Value) -> Option<&str> {
    value.as_str().filter(|value| {
        value.len() == 64
            && value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

impl Qr {
    pub(super) fn compact_side(&self) -> Pixels {
        // Two points per module, including the four-module quiet zone on each side.
        px(((self.0.size() + 8) * 2).max(100) as f32)
    }

    pub(super) fn element(&self, height: Pixels) -> impl IntoElement {
        let code = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, (), window, _| {
                let scale = window.scale_factor();
                let modules = code.0.size();
                let grid = (modules + 8) as f32;
                let max_side = f32::from(bounds.size.width.min(bounds.size.height));
                let module_pixels = (max_side * scale / grid).floor();
                if module_pixels < 1.0 {
                    return;
                }
                // Snap the grid to physical pixels, including at fractional display scales.
                let module = px(module_pixels / scale);
                let side = module * grid;
                let snap = |position: Pixels| px((f32::from(position) * scale).round() / scale);
                let origin = point(
                    snap(bounds.origin.x + (bounds.size.width - side) / 2.0),
                    snap(bounds.origin.y + (bounds.size.height - side) / 2.0),
                );
                window.paint_quad(fill(Bounds::new(origin, size(side, side)), gpui::white()));
                for row in 0..modules {
                    for column in (0..modules).filter(|&column| code.0.get_module(column, row)) {
                        let position =
                            origin + point(module * (column + 4) as f32, module * (row + 4) as f32);
                        window.paint_quad(fill(
                            Bounds::new(position, size(module, module)),
                            gpui::black(),
                        ));
                    }
                }
            },
        )
        .w_full()
        .h(height)
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn authorization_payload(
    address: &str,
    expected: &str,
    grant: MobileAuthorization,
    now: u64,
) -> Result<String, String> {
    if grant.node_id != expected {
        return Err("授权的节点与分享地址不匹配。".into());
    }
    if grant.ticket.is_empty()
        || grant.expires_at <= now
        || grant.expires_at > now.saturating_add(120)
    {
        return Err("授权已过期或有效期无效。".into());
    }
    let mut authorization = serde_json::json!({
        "v": 2,
        "type": "rpi-work-node-auth",
        "address": address,
        "ticket": grant.ticket,
        "expiresAt": grant.expires_at,
        "nodeId": grant.node_id,
        "certSha256": grant.cert_sha256,
    });
    if grant.allow_relay {
        authorization["v"] = serde_json::json!(4);
        authorization["allowRelay"] = serde_json::json!(true);
    }
    Ok(work_viewmodel::qr::seal(&authorization.to_string()))
}

impl Shell {
    #[cfg(target_os = "macos")]
    pub(crate) fn is_local_workbench(&self) -> bool {
        self.node.as_ref().is_some_and(crate::data::Node::is_local)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn show_background_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.node_share.is_background() {
            self.node_share.scope.focus(window);
            return;
        }
        self.reset_node_share();
        self.node_share.open = true;
        self.node_share.background = Some(BackgroundEntry {
            previous_focus: window.focused(cx).map(|focus| focus.downgrade()),
            waiting_for_status: self.is_local_workbench() && !self.local_node_unavailable(),
        });
        self.input_dragging = false;
        self.node_share.scope.focus(window);
        self.refresh_local_sharing(None, cx);
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    pub(super) fn background_sharing_loaded(&mut self, cx: &mut Context<Self>) {
        if self
            .node_share
            .background
            .as_mut()
            .is_some_and(|entry| std::mem::take(&mut entry.waiting_for_status))
        {
            self.request_node_qr(cx);
        }
    }

    #[cfg(target_os = "macos")]
    fn enter_background_mode(
        &mut self,
        open_web: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.node_share.is_background()
            || !self.is_local_workbench()
            || self.local_node_unavailable()
        {
            return;
        }
        let web = if open_web {
            let Ok(url) = self.local_web_address() else {
                return;
            };
            Some(url)
        } else {
            None
        };
        if crate::macos::enter_background(window) {
            self.close_node_share(window, cx);
            if let Some(url) = web {
                cx.open_url(&url);
            }
        } else {
            self.node_share.error = Some(
                self.tr(
                    "系统菜单栏入口不可用，工作窗口仍保持打开。",
                    "The menu bar item is unavailable. The workbench remains open.",
                )
                .into(),
            );
            cx.notify();
        }
    }

    pub(super) fn show_node_share(
        &mut self,
        _remote: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_node_share();
        self.node_share.allow_relay = self.roaming_available();
        self.node_share.open = true;
        let settings = &self.preferences.remote_access;
        self.node_share.roaming = settings.discoverable.is_none().then_some(RoamingChoice {
            enabled: settings.enabled,
            discoverable: false,
        });
        self.node_share.scope.focus(window);
        cx.notify();
    }

    pub(super) fn reset_node_share(&mut self) {
        let share = &mut self.node_share;
        share.open = false;
        #[cfg(target_os = "macos")]
        {
            share.background = None;
        }
        share.pending = None;
        share.roaming = None;
        share.allow_relay = false;
        share.ready = None;
        share.expiry = None;
        share.watch_devices = None;
        share.new_device = None;
        share.error = None;
    }

    pub(super) fn node_share_busy(&self) -> bool {
        self.node_share.pending.is_some()
    }

    pub(super) fn close_node_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(entry) = self.node_share.background.take() {
            self.reset_node_share();
            self.input_dragging = false;
            if let Some(focus) = entry.previous_focus.and_then(|focus| focus.upgrade()) {
                focus.focus(window);
            } else {
                self.focus_composer(window);
            }
            cx.notify();
            return;
        }
        if self.node_share.allow_relay {
            self.refresh_relay_devices(cx)
        }
        self.reset_node_share();
        self.input_dragging = false;
        self.node_share.trigger.focus(window);
        cx.notify();
    }

    fn generate_node_qr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.prevent_default();
        self.node_share.scope.focus(window);
        if let Some(choice) = &self.node_share.roaming {
            let enabled = choice.enabled;
            if !self.save_roaming_choices(enabled, enabled && choice.discoverable) {
                self.node_share.error = Some(
                    self.tr(
                        "无法保存漫游选择，请重试。",
                        "Could not save the roaming settings. Try again.",
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
            self.node_share.roaming = None;
            self.node_share.allow_relay = self.roaming_available();
            self.node_share.error = None;
            if self.preferences.remote_access.allows_roaming() && !self.roaming_available() {
                cx.notify();
                return;
            }
        }
        self.request_node_qr(cx);
    }

    fn request_node_qr(&mut self, cx: &mut Context<Self>) {
        if !self.node_share.open
            || self.node_share.ready.is_some()
            || self.node_share.new_device.is_some()
            || self.node_share_busy()
        {
            return;
        }
        let (Some(node), Some((address, expected))) = (&self.node, self.app_authorization_target())
        else {
            return;
        };
        let remote = self.node_share.allow_relay;
        if remote && !self.roaming_available() {
            return;
        }
        let expected = expected.to_owned();
        let before = remote.then(|| node.relay_credentials(None));
        let issuance =
            node.issue_mobile_authorization(address.clone(), self.node_share.allow_relay);
        self.node_share.error = None;
        self.node_share.pending = Some(cx.spawn(async move |this, cx| {
            // Take a baseline before the QR is visible. A list change alone
            // cannot prove which ticket was redeemed, or that the phone saved it.
            let baseline = match before {
                Some(request) => request.await.ok().and_then(Result::ok),
                None => None,
            };
            let result = issuance
                .await
                .unwrap_or_else(|_| Err("无法签发授权。".into()))
                .and_then(|grant| {
                    if grant.allow_relay != remote {
                        return Err("节点返回的授权范围与请求不符，请重新签发。".into());
                    }
                    let expiry = grant.expires_at;
                    let payload =
                        authorization_payload(&address, &expected, grant, unix_seconds())?;
                    Qr::encode(&payload)
                        .map(|code| (code, expiry))
                        .map_err(|_| "无法生成授权二维码。".into())
                });
            let _ = this.update(cx, |shell, cx| {
                shell.node_share.pending = None;
                match result {
                    Ok((code, expiry)) => {
                        shell.node_share.ready = Some((address, code, expiry));
                        if let Some(devices) = baseline {
                            shell.watch_pairing_devices(devices, cx);
                        }
                        shell.node_share.expiry = Some(cx.spawn(async move |this, cx| {
                            loop {
                                cx.background_executor().timer(Duration::from_secs(1)).await;
                                let expired = unix_seconds() >= expiry;
                                if this
                                    .update(cx, |shell, cx| {
                                        if expired {
                                            shell.node_share.ready = None;
                                            shell.node_share.watch_devices = None;
                                            shell.node_share.error = Some(
                                                shell
                                                    .tr(
                                                        "授权已过期，请重新签发。",
                                                        "The code expired. Generate a new one.",
                                                    )
                                                    .into(),
                                            );
                                        }
                                        cx.notify();
                                    })
                                    .is_err()
                                    || expired
                                {
                                    break;
                                }
                            }
                        }));
                    }
                    Err(error) => shell.node_share.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn watch_pairing_devices(
        &mut self,
        baseline: Vec<crate::data::RelayDevice>,
        cx: &mut Context<Self>,
    ) {
        let mut seen: std::collections::HashSet<_> = baseline.into_iter().map(|d| d.id).collect();
        self.node_share.watch_devices = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                if this
                    .update(cx, |shell, _| shell.node_share.new_device.is_some())
                    .unwrap_or(false)
                {
                    continue;
                }
                let Ok(Some(request)) = this.update(cx, |shell, _| {
                    if !shell.relay_available() || shell.node_share.ready.is_none() {
                        return None;
                    }
                    Some(shell.node.as_ref()?.relay_credentials(None))
                }) else {
                    break;
                };
                let Ok(Ok(current)) = request.await else {
                    break;
                };
                if let Some(device) = current.iter().find(|d| !seen.contains(&d.id)) {
                    seen.insert(device.id.clone());
                    let _ = this.update(cx, |shell, cx| {
                        if shell.node_share.ready.is_some() {
                            shell.node_share.new_device = Some(device.id.clone());
                            cx.notify();
                        }
                    });
                }
            }
        }));
    }

    pub(super) fn node_share_dialog(
        &self,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let share = &self.node_share;
        let busy = self.node_share_busy();
        let ready = share.ready.is_some();
        let background = share.is_background();
        let target = self.app_authorization_target();
        let can_issue = target.is_some() && !busy;
        let choosing_roaming = share.roaming.is_some();
        let roaming_unavailable = !background
            && !ready
            && !choosing_roaming
            && self.preferences.remote_access.allows_roaming()
            && !self.roaming_available();
        let restart_required = roaming_unavailable && self.remote_access_restart_required();
        let summary = if share.new_device.is_some() {
            self.tr(
                "请在手机上确认保存结果。",
                "Confirm the save result on your phone.",
            )
        } else if background {
            self.tr(
                "隐藏工作窗口后，本机节点和当前任务会继续运行。可从系统菜单栏恢复桌面。",
                "The local node and current tasks continue while the window is hidden. Restore the desktop from the menu bar.",
            )
        } else {
            self.tr(
            "用手机 WorkrPi 扫码，或在桌面 WorkrPi 导入二维码图片。授权仅可使用一次，最多有效两分钟。",
            "Scan in WorkrPi on your phone, or import a QR image in WorkrPi on desktop. The code can be used once and expires within two minutes.",
        )
        };
        let width = (width - 32.0).clamp(0.0, 440.0);
        let max_height = (height - 32.0).max(0.0);
        let title = if background {
            self.tr("后台模式", "Background Mode")
        } else if share.allow_relay {
            self.tr("绑定设备 · 外网发现", "Pair Device · Remote Discovery")
        } else {
            self.tr("扫码授权", "QR Authorization")
        };
        let contents = div()
            .flex()
            .flex_none()
            .flex_col()
            .min_w_0()
            .gap_3()
            .child(self.text(summary, 13.0, palette.muted))
            .when_some(share.new_device.as_ref(), |dialog, id| {
                dialog.child(self.text(format!("{} · {}", self.tr("检测到新增设备","New device detected"), id.get(..8).unwrap_or(id)), 15.,palette.text))
                    .child(self.text(self.tr("请与手机「连接诊断」的绑定 ID 核对。若手机提示保存失败，请撤销对应设备后重新绑定。","Compare this ID with Connection Diagnostics on the phone. If saving failed, revoke that device and pair again."),13.,palette.muted))
                    .when(ready, |dialog|dialog.child(div().flex().child(
                        self.dialog_button("show-pairing-qr-again",self.tr("其他设备，继续扫码","Different device? Resume scanning"), true, false)
                            .on_click(cx.listener(|shell,_,_,cx| {
                                shell.node_share.new_device = None;
                                cx.notify();
                            }))
                    )))
            })
            .when_some(share.ready.as_ref().filter(|_|share.new_device.is_none()), |dialog, (address, code,expiry)| {
                let seconds=expiry.saturating_sub(unix_seconds());
                dialog
                    .when(background, |dialog| dialog.child(self.text(self.tr(
                        "用手机 WorkrPi 扫码连接。授权仅可使用一次，最多有效两分钟。",
                        "Scan in WorkrPi on your phone. This single-use code expires within two minutes.",
                    ), 13.0, palette.muted)))
                    .child(div().flex_none().child(code.element(px(208.0))))
                    .child(self.text(address.clone(), 12.0, palette.muted))
                    .child(self.text(format!("{} {:02}:{:02}",self.tr("剩余有效时间","Expires in"),seconds/60,seconds%60),12.,palette.muted))
            })
            .when(!ready && !background && share.new_device.is_none(), |dialog| match target {
                Some((address, _)) => dialog
                    .child(self.text(
                        self.tr("授权 HTTPS 地址", "Authorization HTTPS Address"),
                        13.0,
                        palette.text,
                    ))
                    .child(self.text(address, 12.0, palette.muted)),
                None => dialog.child(self.text(
                    self.tr(
                        "本机授权 HTTPS 地址不可用。",
                        "The local authorization HTTPS address is unavailable.",
                    ),
                    13.0,
                    palette.muted,
                )),
            })
            .when_some(share.roaming.as_ref(), |dialog, roaming| {
                let enable = self.setting_switch("qr-roaming", roaming.enabled).on_click(
                    cx.listener(|shell, _, _, cx| {
                        if let Some(choice) = &mut shell.node_share.roaming {
                            choice.enabled = !choice.enabled;
                            cx.notify();
                        }
                    }),
                );
                let discover = self.setting_switch("qr-remote-discovery", roaming.discoverable).on_click(
                    cx.listener(|shell, _, _, cx| {
                        if let Some(choice) = &mut shell.node_share.roaming {
                            choice.discoverable = !choice.discoverable;
                            cx.notify();
                        }
                    }),
                );
                dialog.child(self.roaming_options(roaming.enabled, enable, discover))
            })
            .when(roaming_unavailable, |dialog| {
                let message = if restart_required {
                    self.tr(
                        "重启 WorkrPi 后漫游设置生效。也可以先签发仅局域网可用的授权。",
                        "Restart WorkrPi to apply the roaming settings, or issue a pairing code for the local network now.",
                    )
                } else {
                    self.tr(
                        "漫游暂未就绪，本次可签发局域网授权。",
                        "Roaming is unavailable. You can issue a pairing code for the local network.",
                    )
                };
                dialog.child(self.text(message, 13.0, palette.muted))
            })
            .when(!ready && !background && share.new_device.is_none() && !choosing_roaming && self.roaming_available(), |dialog| {
                dialog.child(self.setting_choice(
                    "authorize-easytier-device",
                    self.tr("允许被该设备发现", "Allow This Device to Discover This Computer"),
                    share.allow_relay,
                ).when(!busy, |choice| choice.on_click(cx.listener(|shell, _, _, cx| {
                    shell.node_share.allow_relay = !shell.node_share.allow_relay;
                    cx.notify();
                }))))
            })
            .when(!background && !choosing_roaming && share.new_device.is_none(), |dialog|dialog.child(self.text(if share.allow_relay {
                self.tr("首次扫码需能访问上述地址。Android 确认后获得 30 天独立凭据。切换网络后，从「最近连接」打开这台电脑。","The phone must reach this address. Confirm on Android to get a 30-day credential. Use Recent connections after switching networks.")
            }else{
                self.tr("仅授权登录，不签发外网发现凭据。","Sign-in only. No remote discovery credential will be issued.")
            },12.,palette.muted)))
            .when_some(share.error.as_ref().filter(|_| share.new_device.is_none()), |dialog, error| {
                dialog.child(self.text(error.clone(), 13.0, palette.danger))
            });
        #[cfg(target_os = "macos")]
        let contents = contents.when(background, |contents| {
            contents.child(self.background_controls(cx))
        });
        let actions = (!background).then(|| {
            div()
                .flex()
                .justify_end()
                .flex_none()
                .flex_wrap()
                .gap_2()
                .child(
                    self.dialog_button(
                        "close-node-authorization",
                        if share.allow_relay && (ready || share.new_device.is_some()) {
                            self.tr("核对绑定设备", "Check Bound Devices")
                        } else if ready {
                            self.tr("完成", "Done")
                        } else {
                            self.tr("取消", "Cancel")
                        },
                        true,
                        ready,
                    )
                    .tab_index(0)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        let check = shell.node_share.allow_relay
                            && (shell.node_share.ready.is_some()
                                || shell.node_share.new_device.is_some());
                        shell.close_node_share(window, cx);
                        if check {
                            shell
                                .select_collaboration_page(super::collaboration::Page::Devices, cx);
                            shell.focus_settings_title(window);
                        }
                    })),
                )
                .when(!ready && share.new_device.is_none(), |actions| {
                    let label = if busy {
                        self.tr("正在签发…", "Issuing…")
                    } else {
                        if share.allow_relay {
                            self.tr("签发绑定授权码", "Issue Pairing Code")
                        } else {
                            self.tr("签发授权", "Issue Code")
                        }
                    };
                    actions.child(
                        self.dialog_button("issue-node-authorization", label, can_issue, true)
                            .when(can_issue, |button| {
                                button
                                    .tab_index(0)
                                    .on_click(cx.listener(|shell, _, window, cx| {
                                        shell.generate_node_qr(window, cx)
                                    }))
                            }),
                    )
                })
                .when(restart_required, |actions| {
                    actions.child(
                        self.dialog_button(
                            "restart-for-roaming",
                            self.tr("重启以启用漫游", "Restart to Apply Roaming"),
                            !busy,
                            true,
                        )
                        .when(!busy, |button| {
                            button
                                .tab_index(0)
                                .on_click(cx.listener(|_, _, _, cx| cx.restart()))
                        }),
                    )
                })
        });
        let dialog = div()
            .id("node-share-dialog")
            .track_focus(&share.scope)
            .tab_index(0)
            .tab_stop(false)
            .tab_group()
            .on_key_down(
                cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                    if shell.node_share.is_background()
                        && event.keystroke.key == "escape"
                        && !event.keystroke.modifiers.modified()
                    {
                        shell.close_node_share(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if shell.node_share.is_background()
                        && event.keystroke.key == "tab"
                        && !event.keystroke.modifiers.platform
                        && !event.keystroke.modifiers.control
                        && !event.keystroke.modifiers.alt
                    {
                        let initial = window.focused(cx);
                        loop {
                            if event.keystroke.modifiers.shift {
                                window.focus_prev();
                            } else {
                                window.focus_next();
                            }
                            if shell.node_share.scope.contains_focused(window, cx)
                                || window.focused(cx) == initial
                            {
                                break;
                            }
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if shell.node_share.scope.is_focused(window)
                        && event.keystroke.key == "enter"
                        && !event.is_held
                        && !event.keystroke.modifiers.modified()
                    {
                        shell.generate_node_qr(window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .w(px(width))
            .max_h(px(max_height))
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_3()
            .p(px(20.0))
            .rounded(px(16.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.bg)
            .shadow_lg()
            .child(
                self.text(title, 17.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_none(),
            )
            .child(
                div()
                    .id("node-share-content")
                    .flex_auto()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .child(contents),
            )
            .children(actions);
        div()
            .id("node-share-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(if self.dark { 0x00000070 } else { 0x00000030 }))
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .child(dialog)
    }

    #[cfg(target_os = "macos")]
    fn background_controls(&self, cx: &Context<Self>) -> gpui::Div {
        let palette = self.palette;
        let local = self.is_local_workbench() && !self.local_node_unavailable();
        let checking = self.sharing_status_pending();
        let issuing = self.node_share_busy();
        let target = self.app_authorization_target();
        let web = self.local_web_address();
        let web_qr = web
            .as_ref()
            .ok()
            .filter(|url| !checking && target.is_none() && normalize_address(url, true).is_ok())
            .and_then(|url| Qr::encode(url).ok());
        let unavailable = if checking || issuing {
            Some(self.tr("正在准备连接入口…", "Preparing connection options…"))
        } else if !local {
            Some(self.tr(
                "请在本机节点的工作窗口中进入后台模式。",
                "Enter Background Mode from the local workbench.",
            ))
        } else if target.is_none() && web_qr.is_none() {
            Some(self.tr(
                "手机扫码需要在「工作协同」中开启「允许 WorkrPi 连接」。",
                "Enable Allow WorkrPi Connections in Collaboration to connect by phone.",
            ))
        } else {
            None
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(unavailable, |body, message| {
                body.child(self.text(message, 13.0, palette.muted))
            })
            .when_some(web_qr, |body, code| {
                body.child(self.text(
                    self.tr(
                        "用手机相机扫码，在浏览器打开工作台。",
                        "Scan with your phone camera to open the workbench in a browser.",
                    ),
                    13.0,
                    palette.muted,
                ))
                .child(code.element(px(208.0)))
            })
            .when_some(web.as_ref().ok().filter(|_| !checking), |body, url| {
                body.child(
                    self.text(url.clone(), 12.0, palette.muted)
                        .line_clamp(1)
                        .truncate(),
                )
            })
            .when_some(
                web.as_ref().err().filter(|_| local && !checking),
                |body, reason| body.child(self.text((*reason).to_owned(), 12.0, palette.muted)),
            )
            .when(
                local && !checking && (target.is_none() || web.is_err()),
                |body| {
                    body.child(
                        div().flex().child(
                            self.button(
                                "background-collaboration-settings",
                                self.tr("工作协同设置", "Collaboration Settings"),
                            )
                            .tab_index(0)
                            .focus(|button| button.bg(palette.hover))
                            .on_click(cx.listener(
                                |shell, _, window, cx| {
                                    shell.close_node_share(window, cx);
                                    shell.open_collaboration_settings(window, cx);
                                },
                            )),
                        ),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(
                        self.dialog_button(
                            "cancel-background-mode",
                            self.tr("取消", "Cancel"),
                            true,
                            false,
                        )
                        .tab_index(0)
                        .on_click(
                            cx.listener(|shell, _, window, cx| shell.close_node_share(window, cx)),
                        ),
                    )
                    .when(
                        target.is_some() && !issuing && self.node_share.ready.is_none(),
                        |row| {
                            row.child(
                                self.dialog_button(
                                    "refresh-background-qr",
                                    self.tr("生成二维码", "Generate QR Code"),
                                    true,
                                    false,
                                )
                                .tab_index(0)
                                .on_click(cx.listener(
                                    |shell, _, window, cx| shell.generate_node_qr(window, cx),
                                )),
                            )
                        },
                    )
                    .when(web.is_ok() && !checking, |row| {
                        row.child(
                            self.dialog_button(
                                "background-open-web",
                                self.tr("打开 Web 并进入后台", "Open Web and Go to Background"),
                                true,
                                false,
                            )
                            .tab_index(0)
                            .on_click(cx.listener(
                                |shell, _, window, cx| {
                                    shell.enter_background_mode(true, window, cx)
                                },
                            )),
                        )
                    })
                    .when(local, |row| {
                        row.child(
                            self.dialog_button(
                                "confirm-background-mode",
                                self.tr("进入后台", "Go to Background"),
                                true,
                                true,
                            )
                            .tab_index(0)
                            .on_click(cx.listener(
                                |shell, _, window, cx| {
                                    shell.enter_background_mode(false, window, cx)
                                },
                            )),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{MobileAuthorization, NodeCode, Qr, authorization_payload, parse_node_code};

    #[test]
    fn authenticator_qr_scans_at_common_display_scales() {
        let key = "A".repeat(32);
        let uri = format!(
            "otpauth://totp/WorkrPi:Device%20login?secret={key}&issuer=WorkrPi&algorithm=SHA1&digits=6&period=30"
        );
        let code = Qr::encode(&uri).unwrap();
        let modules = code.0.size() as u32 + 8;
        for pixels in [256, 320, 384, 512] {
            let scale = pixels / modules;
            let side = modules * scale;
            let origin = (pixels - side) / 2;
            let image = image::GrayImage::from_fn(pixels, pixels, |x, y| {
                let dark = (origin..origin + side).contains(&x)
                    && (origin..origin + side).contains(&y)
                    && code.0.get_module(
                        ((x - origin) / scale) as i32 - 4,
                        ((y - origin) / scale) as i32 - 4,
                    );
                image::Luma([if dark { 0 } else { 255 }])
            });
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).unwrap();
            assert_eq!(
                super::decode_image_qr(png.get_ref()).as_deref(),
                Some(uri.as_str())
            );
            #[cfg(target_os = "macos")]
            assert_eq!(
                super::decode_qr(png.get_ref()).as_deref(),
                Some(uri.as_str())
            );
        }
    }

    #[test]
    fn app_authorization_qr_includes_the_pin_and_requires_a_matching_node_and_short_expiry() {
        let grant = |node: &str, expires_at| MobileAuthorization {
            ticket: "a".repeat(64),
            expires_at,
            node_id: node.into(),
            cert_sha256: "b".repeat(64),
            allow_relay: false,
        };
        let address = "https://work.example.invalid:13032";
        let payload = authorization_payload(address, "node-a", grant("node-a", 120), 60).unwrap();
        let code = Qr::encode(&payload).unwrap();
        assert!(code.0.get_module(0, 0));
        assert!(!code.0.get_module(1, 1));
        let envelope: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(envelope["type"], "rpi-work-qr");
        assert!(!payload.contains(address));
        assert!(!payload.contains(&"a".repeat(64)));
        assert!(!payload.contains("certSha256"));
        let plaintext = work_viewmodel::qr::open(&payload).unwrap();
        let value: serde_json::Value = serde_json::from_str(&plaintext).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "v": 2,
                "type": "rpi-work-node-auth",
                "address": address,
                "ticket": "a".repeat(64),
                "expiresAt": 120,
                "nodeId": "node-a",
                "certSha256": "b".repeat(64),
            })
        );
        for raw in [&payload, &plaintext] {
            let Ok(NodeCode::Authorization(scanned, code)) = parse_node_code(raw, 60) else {
                panic!("expected a v2 authorization QR");
            };
            assert_eq!(scanned, address);
            assert_eq!(
                code.certificate_pin.as_deref(),
                value["certSha256"].as_str()
            );
            assert_eq!(code.node_id, "node-a");
            assert_eq!(code.expires_at, 120);
            assert!(parse_node_code(raw, 120).is_err());
        }
        let mut remote = grant("node-a", 120);
        remote.allow_relay = true;
        let bound = authorization_payload(address, "node-a", remote, 60).unwrap();
        let binding: serde_json::Value =
            serde_json::from_str(&work_viewmodel::qr::open(&bound).unwrap()).unwrap();
        assert_eq!(binding["v"], 4);
        assert_eq!(binding["allowRelay"], true);
        assert!(binding.get("easyTier").is_none());
        assert!(matches!(
            parse_node_code(&bound, 60),
            Ok(NodeCode::Authorization(..))
        ));
        let mut invalid = value.clone();
        invalid["address"] = serde_json::json!("http://work.example.invalid:13032");
        assert!(parse_node_code(&invalid.to_string(), 60).is_err());
        invalid["address"] = value["address"].clone();
        invalid["certSha256"] = serde_json::json!("invalid");
        assert!(parse_node_code(&invalid.to_string(), 60).is_err());

        let scale = 6;
        let size = u32::try_from(code.0.size()).unwrap();
        let pixels = (size + 8) * scale;
        let image = image::GrayImage::from_fn(pixels, pixels, |x, y| {
            let dark = code
                .0
                .get_module((x / scale) as i32 - 4, (y / scale) as i32 - 4);
            image::Luma([if dark { 0 } else { 255 }])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert_eq!(
            super::decode_image_qr(png.get_ref()).as_deref(),
            Some(payload.as_str())
        );
        assert_eq!(
            super::decode_qr(png.get_ref()).as_deref(),
            Some(payload.as_str())
        );
        assert!(authorization_payload(address, "node-a", grant("node-b", 120), 60).is_err());
        assert!(authorization_payload(address, "node-a", grant("node-a", 60), 60).is_err());
        assert!(authorization_payload(address, "node-a", grant("node-a", 180), 60).is_ok());
        assert!(authorization_payload(address, "node-a", grant("node-a", 181), 60).is_err());
    }

    #[test]
    fn previously_generated_authorization_codes_can_still_be_imported() {
        let address = "http://work.example.invalid:13031";
        let payload = serde_json::json!({
            "v": 1,
            "type": "rpi-work-node-auth",
            "address": address,
            "ticket": "a".repeat(64),
            "expiresAt": 120,
            "nodeId": "node-a",
        })
        .to_string();
        let encoded = work_viewmodel::qr::seal(&payload);
        for raw in [&payload, &encoded] {
            let Ok(NodeCode::Authorization(scanned, code)) = parse_node_code(raw, 60) else {
                panic!("expected a desktop authorization QR");
            };
            assert_eq!(scanned, address);
            assert_eq!(code.node_id, "node-a");
            assert_eq!(code.expires_at, 120);
            assert_eq!(code.ticket, "a".repeat(64));
            assert_eq!(code.certificate_pin, None);
            assert!(parse_node_code(raw, 120).is_err());
        }
    }

    #[test]
    fn previously_generated_address_codes_can_still_be_imported() {
        let address = "https://work.example.invalid";
        let encoded = work_viewmodel::qr::seal(
            r#"{"v":1,"type":"rpi-work-node-address","address":"https://work.example.invalid"}"#,
        );
        for raw in [address, &encoded] {
            assert!(matches!(
                parse_node_code(raw, 60),
                Ok(NodeCode::Address(scanned)) if scanned == address
            ));
        }
    }
}
