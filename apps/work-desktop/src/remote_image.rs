//! Inline raster previews for assistant replies and the inspector. Fetch without browser
//! credentials, node headers or ambient proxies, and validate every redirect.
use super::*;
use futures_util::{FutureExt, future::Shared};
use reqwest::{Client, Url, header};
use std::{
    cell::RefCell,
    collections::VecDeque,
    net::{IpAddr, UdpSocket},
    time::{Duration, Instant},
};

#[derive(Clone)]
struct Picture {
    image: Arc<RenderImage>,
    original: Arc<Vec<u8>>,
}

type Load = Shared<Task<Option<Picture>>>;

const CACHE_ENTRIES: usize = 6;
const MAX_HEIGHT: f32 = 288.0;

struct Entry {
    url: String,
    allow_local: bool,
    started: Instant,
    load: Load,
}

// Keep a few recently displayed images when the virtual list recycles its rows.
// The cache belongs to one workbench and never writes signed URLs to disk.
#[derive(Default)]
pub(in crate::shell) struct Cache(RefCell<VecDeque<Entry>>);

impl Cache {
    pub(in crate::shell) fn clear(&self, cx: &mut App) {
        let entries = self.0.take();
        if entries.is_empty() {
            return;
        }
        // Release atlas entries after the window update, when the current
        // window is accessible again. Visible cards retain their own handles.
        cx.defer(move |cx| {
            for entry in entries {
                if let Some(Some(picture)) = entry.load.peek() {
                    cx.drop_image(picture.image.clone(), None);
                }
            }
        });
    }

    fn get(&self, url: &str, node: &crate::data::Node, allow_local_share: bool, cx: &App) -> Load {
        // Never reuse a local agent's LAN preview for a document or a different node.
        let allow_local = allow_local_share && node.is_local();
        let mut entries = self.0.borrow_mut();
        if let Some(i) = entries
            .iter()
            .position(|entry| entry.url == url && entry.allow_local == allow_local)
            && let Some(entry) = entries.remove(i)
            && !(matches!(entry.load.peek(), Some(None))
                && entry.started.elapsed() > Duration::from_secs(30))
        {
            let load = entry.load.clone();
            entries.push_front(entry);
            return load;
        }
        let task = node
            .provider_request_runtime()
            .spawn(fetch(url.to_owned(), allow_local));
        let abort = crate::data::AbortRead(task.abort_handle());
        let load = cx
            .background_executor()
            .spawn(async move {
                let _abort = abort;
                task.await.ok().flatten()
            })
            .shared();
        entries.truncate(CACHE_ENTRIES - 1);
        entries.push_front(Entry {
            url: url.to_owned(),
            allow_local,
            started: Instant::now(),
            load: load.clone(),
        });
        load
    }
}

fn public_ip(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            a != 0
                && a < 224
                && !ip.is_loopback()
                && !ip.is_private()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && matches!(b, 18 | 19))
                && !(a == 192 && b == 0 && c == 0)
        }
        // Global unicast only. Exclude transition ranges that embed IPv4.
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && a != 0x2002
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
        }
    }
}

fn local_share(url: &Url, ip: IpAddr) -> bool {
    // Local agents often serve a QR PNG on this machine's Wi-Fi address.
    // Don't treat an arbitrary LAN server, hostname or redirect as a local file.
    matches!(ip, IpAddr::V4(v4) if v4.is_private())
        && url.port().is_some_and(|port| port >= 1024)
        && is_raster_filename(url.path())
        && UdpSocket::bind((ip, 0)).is_ok()
}

async fn client_for(url: &Url, allow_local: bool) -> Option<Client> {
    let host = url.host_str()?.trim_matches(['[', ']']);
    let mut builder = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !(public_ip(ip) || allow_local && local_share(url, ip)) {
            return None;
        }
    } else {
        let addresses = tokio::net::lookup_host((host, url.port_or_known_default()?))
            .await
            .ok()?
            .collect::<Vec<_>>();
        if addresses.is_empty() || !addresses.iter().all(|addr| public_ip(addr.ip())) {
            return None;
        }
        // Pin the validated results so the connection cannot resolve a second address.
        builder = builder.resolve_to_addrs(host, &addresses);
    }
    builder.build().ok()
}

async fn fetch(source: String, local: bool) -> Option<Picture> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
    let permit = SLOTS.acquire().await.ok()?;
    let original = tokio::time::timeout(Duration::from_secs(12), download(&source, local))
        .await
        .ok()??;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        Some(Picture {
            image: raster_bytes(&original)?,
            original,
        })
    })
    .await
    .ok()?
}

async fn download(source: &str, local: bool) -> Option<Arc<Vec<u8>>> {
    let mut url = Url::parse(&markdown::safe_href(source)?).ok()?;
    for hop in 0..=3 {
        let client = client_for(&url, local && hop == 0).await?;
        let mut response = client
            .get(url.clone())
            .header(
                header::ACCEPT,
                "image/png,image/jpeg,image/webp,image/gif,image/bmp",
            )
            .send()
            .await
            .ok()?;
        if response.status().is_redirection() {
            let next = url
                .join(response.headers().get(header::LOCATION)?.to_str().ok()?)
                .ok()?;
            markdown::safe_href(next.as_str())?;
            if url.scheme() == "https" && next.scheme() != "https" {
                return None;
            }
            url = next;
            continue;
        }
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|len| len > MAX_IMAGE_BYTES as u64)
        {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > MAX_IMAGE_BYTES - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        bytes.shrink_to_fit();
        return Some(Arc::new(bytes));
    }
    None
}

impl Picture {
    fn preview(&self, label: &str, keyboard: bool) -> (impl IntoElement + use<>, f32) {
        let image = self.image.clone();
        let size = image.size(0);
        let aspect = size.width.0 as f32 / size.height.0 as f32;
        let width = (MAX_HEIGHT * aspect).min(420.0);
        let button = div()
            .id("remote-image")
            .max_w_full()
            .w(px(width))
            .cursor_pointer()
            .focus(|b| b.shadow_md())
            .child(
                img(image)
                    .w_full()
                    .h(px(width / aspect))
                    .object_fit(ObjectFit::Contain),
            );
        (self.preview_link(button, label, keyboard), width)
    }

    fn preview_link(
        &self,
        button: Stateful<Div>,
        label: &str,
        keyboard: bool,
    ) -> impl IntoElement + use<> {
        let title = label.to_owned();
        let image = self.image.clone();
        PreviewLink {
            button,
            keyboard,
            open: move |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
                shell.show_attachment(
                    title.clone(),
                    OpenAttachment::Preview(PreviewContent::Image(image.clone())),
                    window,
                    cx,
                );
            },
        }
    }

    fn file_link(&self, label: &str, palette: Palette, keyboard: bool) -> impl IntoElement + use<> {
        self.preview_link(
            file_open_button(
                "image-file-preview",
                Kind::Image,
                label,
                palette,
                keyboard,
                None,
            )
            .debug_selector(|| "image-file-preview".into()),
            label,
            keyboard,
        )
    }
}

#[derive(IntoElement)]
pub(super) struct ProjectCard {
    pub(super) label: String,
    pub(super) path: String,
    pub(super) palette: Palette,
    pub(super) keyboard: bool,
}

impl RenderOnce for ProjectCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use crate::shell::project_files::{Contents, Route};
        static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
        let Self {
            label,
            path,
            palette,
            keyboard,
        } = self;
        let fallback = || div().text_color(palette.muted).child(label.clone());
        let Some(shell) = owner(window, cx) else {
            return fallback();
        };
        let Some((project, revision)) = shell.read(cx).preview_image_source(&path) else {
            return fallback();
        };
        let key = SharedString::from(format!(
            "{:?}:{revision}:{project}:{path}",
            shell.entity_id()
        ));
        let state = window.use_keyed_state(key, cx, |_, cx| {
            let task = cx.spawn(async move |this, cx| {
                let Ok(_slot) = SLOTS.acquire().await else {
                    return;
                };
                let Ok(Some(work)) = shell.read_with(cx, |shell, _| {
                    shell
                        .node
                        .as_ref()
                        .map(|node| node.read_project(project, Route::Source(path)))
                }) else {
                    return;
                };
                let _abort = crate::data::AbortRead(work.abort_handle());
                let picture = match work.await {
                    Ok(Ok(Contents::Image(preview))) => preview
                        .into_parts()
                        .map(|(image, original)| Picture { image, original }),
                    _ => None,
                };
                let _ = this.update(cx, |state: &mut (Option<Picture>, Task<()>), cx| {
                    state.0 = picture;
                    cx.notify();
                });
            });
            (None, task)
        });
        let Some(picture) = &state.read(cx).0 else {
            return fallback();
        };
        let (preview, width) = picture.preview(&label, keyboard);
        div()
            .flex()
            .flex_col()
            .items_start()
            .max_w_full()
            .gap_1()
            .child(preview)
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(width.max(176.)))
                    .max_w_full()
                    .gap_1()
                    .child(picture.file_link(&label, palette, keyboard))
                    .child(CopyButton::image(
                        picture.original.clone(),
                        palette,
                        keyboard,
                    )),
            )
    }
}

#[derive(IntoElement)]
pub(super) struct Card {
    pub(super) label: String,
    pub(super) url: String,
    pub(super) allow_local_share: bool,
    pub(super) palette: Palette,
    pub(super) keyboard: bool,
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            label,
            url,
            allow_local_share,
            palette,
            keyboard,
        } = self;
        let key = SharedString::from(format!("{allow_local_share}:{url}"));
        let state = window.use_keyed_state(key, cx, |window, cx| {
            let shell = owner(window, cx)?;
            let shell = shell.read(cx);
            let load = shell.attachment_panel.images.get(
                &url,
                shell.node.as_ref()?,
                allow_local_share,
                cx,
            );
            let waiting = load.clone();
            let task = cx.spawn(async move |this, cx| {
                waiting.await;
                let _ = this.update(cx, |_, cx| cx.notify());
            });
            Some((load, task))
        });
        let Some(picture) = state
            .read(cx)
            .as_ref()
            .and_then(|(load, _)| load.peek())
            .and_then(Option::as_ref)
        else {
            return link_card(Kind::Image, &label, url, palette, keyboard);
        };
        let (preview, width) = picture.preview(&label, keyboard);
        let copy_link = CopyButton::link(url.clone(), palette, keyboard);
        // Keep controls outside the raster, including the quiet zone around QR codes.
        div()
            .flex()
            .flex_col()
            .items_start()
            .max_w_full()
            .gap_1()
            .child(preview)
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(width.max(176.0)))
                    .max_w_full()
                    .child(picture.file_link(&label, palette, keyboard))
                    .child(div().id("copy-remote-link").child(copy_link))
                    .child(CopyButton::image(
                        picture.original.clone(),
                        palette,
                        keyboard,
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_images_and_standalone_downloads_are_recognized() {
        let url = "http://192.168.1.7:8300/qr.PNG?build=17802#download";
        for markup in [
            format!("![下载二维码]({url})"),
            format!("[打开下载二维码]({url})"),
            "![二维码](https://example.com/render?id=42)".into(),
        ] {
            for view in [
                markdown::present(&markup),
                markdown::present_streaming(&markup),
            ] {
                let [Node::Element { children, .. }] = view.nodes.as_slice() else {
                    panic!()
                };
                let (kind, label, href) = markdown_attachment(children).unwrap();
                assert!(kind == Kind::Image && label.contains("二维码"));
                assert!(markup.contains(href));
            }
        }
        for markup in [
            "文字 [链接](https://example.com/qr.png)",
            "![本地](file:///tmp/qr.png)",
            "[网页](https://example.com/?name=qr.png)",
            "[视频](https://example.com/qr.mp4)",
        ] {
            let view = markdown::present(markup);
            let [Node::Element { children, .. }] = view.nodes.as_slice() else {
                panic!()
            };
            assert!(!matches!(
                markdown_attachment(children),
                Some((Kind::Image, ..))
            ));
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn clicking_the_image_filename_opens_the_inspector(cx: &mut gpui::TestAppContext) {
        use crate::{
            Workbench,
            data::{Node, Snapshot},
            shell::project_files::Tab,
        };
        use serde_json::json;

        let url = "https://example.com/screenshot.png";
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(32, 16, image::Rgba([0, 0, 255, 255]))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let image = raster_bytes(png.get_ref()).unwrap();
        let original = Arc::new(png.into_inner());
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut snapshot = Snapshot::fixture();
                snapshot.history = Arc::new(vec![json!({
                    "role": "assistant",
                    "content": format!("[screenshot.png]({url})"),
                })]);
                snapshot.blocks.clear();
                let mut shell = Shell::new(snapshot, None, window.appearance(), cx);
                shell.node = Some(Node::column_test_node());
                shell
                    .attachment_panel
                    .images
                    .0
                    .borrow_mut()
                    .push_front(Entry {
                        url: url.into(),
                        allow_local: false,
                        started: Instant::now(),
                        load: Task::ready(Some(Picture { image, original })).shared(),
                    });
                shell
            });
            Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1440.), px(900.)));
        cx.run_until_parked();
        let filename = cx.debug_bounds("image-file-preview").unwrap();
        cx.simulate_click(filename.center(), Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(
                owner(window, cx).unwrap().read(cx).files.tab,
                Tab::Attachment
            );
        });
    }

    #[test]
    fn preview_addresses_exclude_internal_and_special_networks() {
        for address in [
            "127.0.0.1",
            "0.0.0.0",
            "169.254.169.254",
            "192.168.1.2",
            "10.0.1.2",
            "100.64.0.1",
            "172.16.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fd00::1",
            "fe80::1",
            "ff02::1",
            "64:ff9b::a00:1",
        ] {
            assert!(!public_ip(address.parse().unwrap()), "{address}");
        }
        for address in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public_ip(address.parse().unwrap()));
        }
    }

    #[test]
    fn local_qr_share_loads_and_remains_scannable() {
        use qrcodegen::{QrCode, QrCodeEcc};
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        // A routed private interface is optional on offline and IPv6-only hosts.
        let Some(ip) = socket
            .connect("192.0.2.1:9")
            .ok()
            .and_then(|_| socket.local_addr().ok())
            .map(|addr| addr.ip())
            .filter(|ip| matches!(ip, IpAddr::V4(v4) if v4.is_private()))
        else {
            eprintln!("No private LAN interface for the temporary share");
            return;
        };
        let payload = "https://example.org/WorkrPi-arm64.apk?build=17802";
        let code = QrCode::encode_text(payload, QrCodeEcc::Medium).unwrap();
        let side = (code.size() as u32 + 8) * 12;
        let qr = image::GrayImage::from_fn(side, side, |x, y| {
            image::Luma([
                if code.get_module((x / 12) as i32 - 4, (y / 12) as i32 - 4) {
                    0
                } else {
                    255
                },
            ])
        });
        let mut png = Cursor::new(Vec::new());
        qr.write_to(&mut png, ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let picture = runtime.block_on(check_share(ip, &png));
        assert_eq!(picture.original.as_slice(), png);
        let pixels = picture.image.as_bytes(0).unwrap();
        let gray = image::GrayImage::from_fn(side, side, |x, y| {
            image::Luma([pixels[((y * side + x) * 4) as usize]])
        });
        let size = MAX_HEIGHT as u32;
        let scaled =
            image::imageops::resize(&gray, size, size, image::imageops::FilterType::Triangle);
        let decoded = quircs::Quirc::default()
            .identify(size as usize, size as usize, &scaled)
            .next()
            .unwrap()
            .unwrap()
            .decode()
            .unwrap();
        assert_eq!(decoded.payload, payload.as_bytes());
    }

    async fn check_share(ip: IpAddr, png: &[u8]) -> Picture {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let url = format!("{base}/qr.png?build=17802");
        assert!(
            client_for(&Url::parse(&url).unwrap(), false)
                .await
                .is_none()
        );
        assert!(
            client_for(&Url::parse(&format!("{base}/open")).unwrap(), true)
                .await
                .is_none()
        );
        let responses = [
            ("200 OK\r\nContent-Type: image/png", png),
            ("404 Not Found", &[][..]),
            ("200 OK", &b"oops"[..]),
            ("200 OK\r\nContent-Length: 10485761", &[][..]),
            ("302 Found\r\nLocation: /redirect.png", &[][..]),
        ];
        let mut preview = None;
        for (index, (status, body)) in responses.into_iter().enumerate() {
            let serve = async {
                let (mut stream, peer) = listener.accept().await.unwrap();
                assert_eq!(peer.ip(), ip);
                let mut lines = BufReader::new(&mut stream).lines();
                let line = lines.next_line().await.unwrap().unwrap();
                assert!(line.starts_with("GET /qr.png?build=17802 "));
                while let Some(header) = lines.next_line().await.unwrap() {
                    if header.is_empty() {
                        break;
                    }
                }
                let response = format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
                stream.write_all(response.as_bytes()).await.unwrap();
                stream.write_all(body).await.unwrap();
            };
            let check = futures_util::future::join(serve, fetch(url.clone(), true));
            let (_, result) = tokio::time::timeout(Duration::from_secs(5), check)
                .await
                .unwrap();
            if index == 0 {
                preview = result;
            } else {
                assert!(result.is_none(), "{status}");
            }
        }
        preview.unwrap()
    }
}
