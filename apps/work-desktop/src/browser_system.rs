//! System WebView hosted in a child window on Windows and Linux/X11.

use super::Profile;
use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};

use gpui::{Bounds, Entity, Pixels, SharedString, Subscription, Window};
use gpui_component::input::InputState;
use raw_window_handle::HasWindowHandle;
use work_viewmodel::conversation::markdown::safe_href;
use wry::{
    NewWindowResponse, Rect, WebContext, WebView, WebViewBuilder,
    dpi::{PhysicalPosition, PhysicalSize},
};

#[derive(Clone)]
pub(super) struct Surface {
    profile: Profile,
    pub(super) address: Entity<InputState>,
    state: Rc<RefCell<State>>,
    title: Rc<RefCell<String>>,
    changed: tokio::sync::mpsc::Sender<()>,
    _address_events: Rc<Subscription>,
    // Includes unmounted tabs in other windows. Dropped after the native view.
    _store: Option<Rc<std::fs::File>>,
}

#[derive(Default)]
struct State {
    url: Option<String>,
    loaded: Option<String>,
    notice: Option<SharedString>,
    native: Option<NativeView>,
    #[cfg(target_os = "windows")]
    starting: bool,
    mobile: bool,
}

struct NativeView {
    view: WebView,
    bounds: Rect,
    logical_size: (u32, u32),
    visible: bool,
}

impl Surface {
    pub(super) fn new(
        profile: Profile,
        address: Entity<InputState>,
        address_events: Subscription,
        changed: tokio::sync::mpsc::Sender<()>,
    ) -> Self {
        Self {
            profile,
            address,
            state: Rc::default(),
            title: Rc::default(),
            changed,
            _address_events: Rc::new(address_events),
            // prepare_profile acquired the lease before creating this tab.
            _store: CONTEXTS.with(|contexts| {
                contexts
                    .borrow()
                    .get(&profile)
                    .map(|entry| entry.store.clone())
            }),
        }
    }

    pub(super) fn profile(&self) -> Profile {
        self.profile
    }

    pub(super) fn history(&self, forward: bool) -> bool {
        self.state.borrow().native.as_ref().is_some_and(|native| {
            let web = &native.view;
            if forward {
                web.can_go_forward().unwrap_or(false) && web.go_forward().is_ok()
            } else {
                web.can_go_back().unwrap_or(false) && web.go_back().is_ok()
            }
        })
    }
    pub(super) fn reload(&self) -> bool {
        self.state
            .borrow()
            .native
            .as_ref()
            .is_some_and(|native| native.view.reload().is_ok())
    }

    pub(super) fn set_mobile(&self, mobile: bool) -> Result<(), String> {
        if !can_embed() {
            return Err("An embedded browser is required for viewport controls".into());
        }
        self.state.borrow_mut().mobile = mobile;
        Ok(())
    }

    pub(super) fn mobile(&self) -> bool {
        self.state.borrow().mobile
    }

    pub(super) fn title(&self) -> String {
        self.title.borrow().clone()
    }

    pub(super) fn current_url(&self) -> Option<String> {
        self.external_url(None)
    }

    pub(super) fn open_devtools(&self) -> bool {
        let state = self.state.borrow();
        let Some(native) = state.native.as_ref().filter(|view| view.visible) else {
            return false;
        };
        #[cfg(target_os = "windows")]
        {
            use wry::WebViewExtWindows;
            // The toolbar click runs on the same UI thread as the WebView2 controller.
            unsafe { native.view.webview().OpenDevToolsWindow().is_ok() }
        }
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::{WebInspectorExt, WebViewExt};
            use wry::WebViewExtUnix;
            let Some(inspector) = native.view.webview().inspector() else {
                return false;
            };
            inspector.show();
            true
        }
    }

    pub(super) fn console(&self, tx: super::interaction::Sender) -> Result<(), String> {
        self.read_script_result(super::READ_CONSOLE, tx)
    }

    pub(super) fn page_operation(
        &self,
        script: &str,
        tx: super::interaction::Sender,
    ) -> Result<(), String> {
        self.read_script_result(script, tx)
    }

    fn read_script_result(
        &self,
        script: &str,
        tx: super::interaction::Sender,
    ) -> Result<(), String> {
        let state = self.state.borrow();
        let view = &state.native.as_ref().ok_or("Webpage is not loaded")?.view;
        let tx = std::sync::Mutex::new(Some(tx));
        view.evaluate_script_with_callback(script, move |value| {
            if let Some(tx) = tx.lock().ok().and_then(|mut sender| sender.take()) {
                // Wry returns a JSON envelope around the script's UTF-8 JSON string.
                const LIMIT: usize = 256 * 1024;
                let result = (value.len() <= LIMIT * 6 + 2)
                    .then(|| serde_json::from_str::<String>(&value).ok())
                    .flatten()
                    .filter(|s| !s.is_empty() && s.len() <= LIMIT)
                    .map(String::into_bytes)
                    .ok_or_else(|| {
                        "The webpage returned an invalid or oversized response".to_owned()
                    });
                let _ = tx.send(result);
            }
        })
        .map_err(|error| error.to_string())
    }

    pub(super) fn external_url(&self, address_field: Option<&str>) -> Option<String> {
        let state = self.state.borrow();
        if let Some(entered) = address_field {
            let edited = safe_href(entered.trim())?;
            if state.url.as_ref() != Some(&edited) {
                return Some(edited);
            }
        }
        state
            .native
            .as_ref()
            .and_then(|n| n.view.url().ok())
            .and_then(|url| safe_href(&url))
            .or_else(|| state.url.as_deref().and_then(safe_href))
    }

    pub(super) fn page_size(&self) -> Option<(u32, u32)> {
        let state = self.state.borrow();
        let view = state.native.as_ref().filter(|n| n.visible)?;
        safe_href(&view.view.url().ok()?)?;
        Some(view.logical_size)
    }

    pub(super) fn gesture(
        &self,
        script: &str,
        tx: super::interaction::Sender,
    ) -> Result<(), String> {
        let state = self.state.borrow();
        let view = &state.native.as_ref().ok_or("Webpage is not loaded")?.view;
        let tx = std::sync::Mutex::new(Some(tx));
        view.evaluate_script_with_callback(script, move |value| {
            if let Some(tx) = tx.lock().ok().and_then(|mut sender| sender.take()) {
                let result = if value == "true" {
                    Ok(Vec::new())
                } else {
                    Err("No actionable element at this point or webpage unavailable".to_owned())
                };
                let _ = tx.send(result);
            }
        })
        .map_err(|e| e.to_string())
    }

    pub(super) fn screenshot(&self, tx: super::interaction::Sender) -> Result<(), String> {
        let state = self.state.borrow();
        let native = state.native.as_ref().ok_or("Webpage is not loaded")?;
        snapshot(&native.view, tx)
    }

    pub(super) fn navigate(&self, url: String) {
        let mut state = self.state.borrow_mut();
        self.title.borrow_mut().clear();
        state.url = Some(url);
        state.loaded = None;
        state.notice = None;
    }

    pub(super) fn notice(&self) -> Option<SharedString> {
        self.state.borrow().notice.clone()
    }

    pub(super) fn set_notice(&self, notice: Option<SharedString>) {
        self.state.borrow_mut().notice = notice;
    }

    pub(super) fn mount(
        &self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        failure: &'static str,
        _cx: &gpui::App,
    ) {
        let mut state = self.state.borrow_mut();
        let Some(url) = state.url.clone() else { return };
        if bounds.size.width <= gpui::px(0.) || bounds.size.height <= gpui::px(0.) {
            hide(&mut state);
            return;
        }
        #[cfg(target_os = "windows")]
        if state.starting {
            return;
        }
        // A failed mount can be retried explicitly by submitting the address again.
        let navigate = state.loaded.as_ref() != Some(&url);
        state.loaded = Some(url.clone());
        let mut bounds = bounds;
        if state.mobile && bounds.size.width > gpui::px(390.) {
            bounds.origin.x += (bounds.size.width - gpui::px(390.)) * 0.5;
            bounds.size.width = gpui::px(390.);
        }
        let logical_size = (
            f32::from(bounds.size.width).floor() as u32,
            f32::from(bounds.size.height).floor() as u32,
        );
        let scale = window.scale_factor();
        let physical = |pixels: Pixels| (f32::from(pixels) * scale).round();
        let bounds = Rect {
            position: PhysicalPosition::new(
                physical(bounds.origin.x) as i32,
                physical(bounds.origin.y) as i32,
            )
            .into(),
            size: PhysicalSize::new(
                physical(bounds.size.width).max(1.0) as u32,
                physical(bounds.size.height).max(1.0) as u32,
            )
            .into(),
        };
        if let Some(native) = &mut state.native {
            native.logical_size = logical_size;
            let result = (|| {
                if native.bounds.position != bounds.position || native.bounds.size != bounds.size {
                    native.view.set_bounds(bounds)?;
                    native.bounds = bounds;
                }
                if navigate {
                    native.view.load_url(&url)?;
                }
                if !native.visible {
                    native.view.set_visible(true)?;
                    native.visible = true;
                }
                Ok::<_, wry::Error>(())
            })();
            if let Err(error) = result {
                hide(&mut state);
                state.notice = Some(format!("{failure} {error}").into());
                window.refresh();
            }
        } else if navigate {
            #[cfg(target_os = "windows")]
            {
                state.starting = true;
                let profile = self.profile;
                let title = self.title.clone();
                let changed = self.changed.clone();
                let store = self._store.clone();
                super::startup::schedule(
                    window,
                    _cx,
                    &self.state,
                    move |cx| {
                        // Keep the profile lease even if the tab closes in WebView2's message loop.
                        let _store = store;
                        create_windows(cx, profile, bounds, title, changed)
                    },
                    move |state, result| {
                        state.starting = false;
                        match result {
                            Ok(view) => {
                                // Only the next visible mount may navigate or show the child.
                                state.loaded = None;
                                state.native = Some(NativeView {
                                    view,
                                    bounds,
                                    logical_size,
                                    visible: false,
                                });
                            }
                            Err(error) if state.loaded.is_some() && state.notice.is_none() => {
                                state.notice = Some(format!("{failure} {error}").into());
                            }
                            Err(_) => {} // A newer address or validation error superseded this attempt.
                        }
                    },
                );
            }
            #[cfg(target_os = "linux")]
            match with_browser_context(self.profile, |context| {
                let builder =
                    browser_builder(context, bounds, self.title.clone(), self.changed.clone())
                        .with_url(&url);
                let view = build_embedded_child(window, builder)?;
                view.set_bounds(bounds).map_err(|error| error.to_string())?;
                Ok(view)
            }) {
                Ok(view) => {
                    state.native = Some(NativeView {
                        view,
                        bounds,
                        logical_size,
                        visible: true,
                    })
                }
                Err(error) => {
                    state.notice = Some(format!("{failure} {error}").into());
                    window.refresh();
                }
            }
        }
    }

    pub(super) fn focus_page(&self) -> Result<(), String> {
        let state = self.state.borrow();
        let native = state
            .native
            .as_ref()
            .filter(|n| n.visible)
            .ok_or("Reveal this webpage first")?;
        native.view.focus().map_err(|error| error.to_string())
    }

    pub(super) fn restore_focus(&self) {
        if let Some(native) = self
            .state
            .borrow()
            .native
            .as_ref()
            .filter(|native| native.visible)
        {
            let _ = native.view.focus_parent();
        }
    }

    pub(super) fn hide(&self) {
        hide(&mut self.state.borrow_mut());
    }
}

#[cfg(target_os = "linux")]
fn snapshot(view: &WebView, tx: super::interaction::Sender) -> Result<(), String> {
    use gtk::prelude::WidgetExt;
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
    use wry::WebViewExtUnix;
    let web = view.webview();
    let (w, h) = (web.allocated_width(), web.allocated_height());
    web.snapshot(
        SnapshotRegion::Visible,
        SnapshotOptions::empty(),
        None::<&gtk::gio::Cancellable>,
        move |result| {
            let result = result.map_err(|e| e.to_string()).and_then(|surface| {
                gtk::gdk::pixbuf_get_from_surface(&surface, 0, 0, w, h)
                    .ok_or_else(|| "Could not read WebKit snapshot".to_owned())?
                    .save_to_bufferv("jpeg", &[("quality", "84")])
                    .map_err(|e| e.to_string())
            });
            let _ = tx.send(result);
        },
    );
    Ok(())
}

#[cfg(target_os = "windows")]
fn snapshot(view: &WebView, tx: super::interaction::Sender) -> Result<(), String> {
    use webview2_com::{
        CapturePreviewCompletedHandler,
        Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG,
    };
    use windows::Win32::{
        System::Com::{STREAM_SEEK_END, STREAM_SEEK_SET},
        UI::Shell::SHCreateMemStream,
    };
    use wry::WebViewExtWindows;
    // WebView2 and the memory stream belong to the UI STA until capture completes.
    unsafe {
        let stream = SHCreateMemStream(None).ok_or("Could not create snapshot stream")?;
        let output = stream.clone();
        view.webview()
            .CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG,
                &stream,
                &CapturePreviewCompletedHandler::create(Box::new(move |status| {
                    let result = (|| {
                        status.map_err(|e| e.to_string())?;
                        let mut len = 0;
                        output
                            .Seek(0, STREAM_SEEK_END, Some(&mut len))
                            .map_err(|e| e.to_string())?;
                        if len == 0 || len > 40 * 1024 * 1024 {
                            return Err("Invalid WebView2 snapshot size".to_owned());
                        }
                        output
                            .Seek(0, STREAM_SEEK_SET, None)
                            .map_err(|e| e.to_string())?;
                        let mut bytes = vec![0u8; len as usize];
                        let mut read = 0;
                        output
                            .Read(bytes.as_mut_ptr().cast(), len as u32, Some(&mut read))
                            .ok()
                            .map_err(|e| e.to_string())?;
                        if u64::from(read) != len {
                            return Err("Incomplete WebView2 snapshot".to_owned());
                        }
                        Ok(bytes)
                    })();
                    let _ = tx.send(result);
                    Ok(())
                })),
            )
            .map_err(|e| e.to_string())
    }
}

fn hide(state: &mut State) {
    if let Some(native) = state.native.as_mut().filter(|native| native.visible) {
        let _ = native.view.set_visible(false);
        native.visible = false;
    }
}

fn browser_builder(
    context: &mut WebContext,
    bounds: Rect,
    title: Rc<RefCell<String>>,
    changed: tokio::sync::mpsc::Sender<()>,
) -> WebViewBuilder<'_> {
    let loaded = changed.clone();
    WebViewBuilder::new_with_web_context(context)
        .with_bounds(bounds)
        .with_focused(false)
        .with_devtools(true)
        .with_initialization_script(super::CONSOLE_SCRIPT)
        .with_document_title_changed_handler(move |value| {
            *title.borrow_mut() = value.chars().take(512).collect();
            let _ = changed.try_send(());
        })
        .with_on_page_load_handler(move |_, _| {
            let _ = loaded.try_send(());
        })
        .with_navigation_handler(|url| safe_href(&url).is_some())
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
}

#[cfg(target_os = "windows")]
fn create_windows(
    cx: &mut gpui::AsyncWindowContext,
    profile: Profile,
    bounds: Rect,
    title: Rc<RefCell<String>>,
    changed: tokio::sync::mpsc::Sender<()>,
) -> Result<WebView, String> {
    use raw_window_handle::{RawWindowHandle, WindowHandle};
    use wry::WebViewBuilderExtWindows;

    // Wry uses the context's directory on Windows. Release the registry borrow
    // before the nested message loop can open or close another profile.
    let directory = with_browser_context(profile, |context| {
        context
            .data_directory()
            .map(PathBuf::from)
            .ok_or_else(|| "Missing browser profile directory".into())
    })?;
    let mut context = WebContext::new(Some(directory.clone()));
    let name = match profile {
        Profile::Personal => None,
        Profile::Work => Some("Work".to_owned()),
        Profile::Named(_) => Some(profile.id()),
    };
    let mut builder = browser_builder(&mut context, bounds, title, changed).with_visible(false);
    if let Some(name) = name.as_deref() {
        builder = builder.with_profile_name(name);
    }
    let raw = cx
        .update(|window, _| HasWindowHandle::window_handle(window).map(|h| h.as_raw()))
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let RawWindowHandle::Win32(_) = raw else {
        return Err("WebView2 requires a Win32 window".into());
    };
    // SAFETY: Wry copies the HWND immediately on this same UI thread, before
    // pumping any messages. No GPUI window borrow survives into build_as_child.
    let parent = unsafe { WindowHandle::borrow_raw(raw) };
    let view = builder
        .build_as_child(&parent)
        .map_err(|error| error.to_string())?;
    if let Some(name) = name.as_deref() {
        verify_profile_storage(&view, &directory, name)?;
    }
    Ok(view)
}

fn browser_profile_path(profile: Profile) -> Result<PathBuf, String> {
    let root = work_client::native_config_directory()
        .filter(|path| path.is_absolute())
        .ok_or("Browser profile directory is unavailable")?;
    Ok(match profile {
        Profile::Personal => root.join("browser-profile"),
        Profile::Work => root.join("browser-profile-work"),
        Profile::Named(_) => root.join(format!("browser-profile-{}", profile.id())),
    })
}

fn browser_profile_directory(profile: Profile) -> Result<PathBuf, String> {
    let directory = browser_profile_path(profile)?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&directory)
        .map_err(|error| format!("Could not create the browser profile directory: {error}"))?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::symlink_metadata(&directory).map_err(|error| error.to_string())?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
            return Err("Browser profile directory is not private".into());
        }
    }
    Ok(directory)
}

pub(super) fn check_work_profile() -> Result<(), &'static str> {
    #[cfg(target_os = "windows")]
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_some_and(|value| !value.is_empty()) {
        return Err(
            "Account profile unavailable while WEBVIEW2_USER_DATA_FOLDER overrides browser storage",
        );
    }
    if !can_embed() {
        return Err("Account profiles require an embedded browser (X11 on Linux)");
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn verify_profile_storage(
    view: &WebView,
    expected: &std::path::Path,
    expected_name: &str,
) -> Result<(), String> {
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{ICoreWebView2_13, ICoreWebView2Environment7},
        take_pwstr,
    };
    use windows::core::{Interface, PWSTR};
    use wry::WebViewExtWindows;
    // WebView2 environment variables and enterprise policy can override Wry's explicit path.
    let environment: ICoreWebView2Environment7 = view
        .environment()
        .cast()
        .map_err(|e| format!("Could not verify WebView2 storage: {e}"))?;
    let mut directory = PWSTR::null();
    unsafe { environment.UserDataFolder(&mut directory) }.map_err(|e| e.to_string())?;
    let actual = PathBuf::from(take_pwstr(directory))
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if actual != expected.canonicalize().map_err(|e| e.to_string())? {
        return Err("WebView2 redirected the browser profile to another directory".into());
    }
    // Older WebView2 runtimes can create the controller without the requested profile name.
    let web: ICoreWebView2_13 = view
        .webview()
        .cast()
        .map_err(|e| format!("WebView2 named profiles are unavailable: {e}"))?;
    let profile = unsafe { web.Profile() }.map_err(|e| e.to_string())?;
    let mut name = PWSTR::null();
    unsafe { profile.ProfileName(&mut name) }.map_err(|e| e.to_string())?;
    if take_pwstr(name) != expected_name {
        return Err("WebView2 did not open the requested browser profile".into());
    }
    Ok(())
}

struct CachedContext {
    web: WebContext,
    store: Rc<std::fs::File>,
}

thread_local! {
    static CONTEXTS: RefCell<HashMap<Profile, CachedContext>> = RefCell::default();
}

pub(super) fn release_profile(profile: Profile) -> Result<(), String> {
    CONTEXTS.with(|contexts| {
        let mut contexts = contexts
            .try_borrow_mut()
            .map_err(|_| super::profiles::BUSY)?;
        if let Some(entry) = contexts.get(&profile) {
            if Rc::strong_count(&entry.store) != 1 {
                return Err(super::profiles::BUSY.into());
            }
            if entry.web.data_directory() != Some(browser_profile_path(profile)?.as_path()) {
                return Err("Browser profile directory changed".into());
            }
        }
        let entry = contexts.remove(&profile);
        drop(contexts);
        drop(entry);
        Ok(())
    })
}

pub(super) fn remove_store(profile: Profile) -> Result<(), String> {
    let path = browser_profile_path(profile)?;
    remove_directory(&path).map_err(|e| {
        format!(
            "Could not remove browser storage. {}: {e}",
            super::profiles::BUSY
        )
    })
}

fn remove_directory(path: &std::path::Path) -> std::io::Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other("Redirected profile directory"));
        }
    }
    if !metadata.is_dir() {
        return Err(std::io::Error::other("Invalid profile directory"));
    }
    std::fs::remove_dir_all(path)
}

pub(super) fn prepare_profile(profile: Profile) -> Result<(), String> {
    with_browser_context(profile, |_| Ok(()))
}

fn with_browser_context<T>(
    profile: Profile,
    use_context: impl FnOnce(&mut WebContext) -> Result<T, String>,
) -> Result<T, String> {
    profile.check()?;
    #[cfg(target_os = "linux")]
    initialize_gtk_for_browser()?;
    CONTEXTS.with(|contexts| {
        use std::collections::hash_map::Entry;
        let mut contexts = contexts
            .try_borrow_mut()
            .map_err(|error| error.to_string())?;
        // Keep each profile's cookie manager alive even after its last tab closes.
        let context = match contexts.entry(profile) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let store = Rc::new(super::profiles::acquire_store(profile)?);
                entry.insert(CachedContext {
                    web: WebContext::new(Some(browser_profile_directory(profile)?)),
                    store,
                })
            }
        };
        use_context(&mut context.web)
    })
}

#[cfg(target_os = "linux")]
fn initialize_gtk_for_browser() -> Result<(), String> {
    if !can_embed() {
        return Err("Embedded WebKit requires an X11 window".into());
    }
    if !gtk::is_initialized_main_thread() {
        if gtk::is_initialized() {
            return Err("GTK is already initialized on another thread".into());
        }
        gtk::gdk::set_allowed_backends("x11");
        gtk::init().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn build_embedded_child(
    window: &mut Window,
    builder: WebViewBuilder<'_>,
) -> Result<WebView, String> {
    initialize_gtk_for_browser()?;
    // GPUI 0.2.2's public X11 HasWindowHandle panics. Identify this GPUI window
    // through a temporary title, independent of focus and window manager state.
    let marker = format!(
        "{} {:?}",
        crate::PRODUCT_NAME,
        Window::window_handle(window).window_id()
    );
    window.set_window_title(&marker);
    let xid = workbench_xid(&marker);
    window.set_window_title(crate::PRODUCT_NAME);
    let parent = X11Parent {
        _window: window,
        xid: xid.map_err(|error| error.to_string())?.into(),
    };
    builder
        .build_as_child(&parent)
        .map_err(|error| error.to_string())
}

pub(super) fn can_embed() -> bool {
    #[cfg(target_os = "linux")]
    {
        gpui::guess_compositor() == "X11"
    }
    #[cfg(target_os = "windows")]
    {
        true
    }
}

#[cfg(target_os = "linux")]
struct X11Parent<'a> {
    _window: &'a Window,
    xid: libc::c_ulong,
}

#[cfg(target_os = "linux")]
impl HasWindowHandle for X11Parent<'_> {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let handle = raw_window_handle::XlibWindowHandle::new(self.xid);
        // SAFETY: The synthesized Xlib handle borrows the live GPUI X11 window for this call.
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.into()) })
    }
}

#[cfg(target_os = "linux")]
fn workbench_xid(marker: &str) -> Result<u32, Box<dyn std::error::Error>> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConnectionExt},
    };
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    let clients = connection
        .intern_atom(true, b"_NET_CLIENT_LIST")?
        .reply()?
        .atom;
    let pid = connection.intern_atom(true, b"_NET_WM_PID")?.reply()?.atom;
    if pid == 0 {
        return Err("X11 window ownership is unavailable".into());
    }
    let mut windows = if clients == 0 {
        Vec::new()
    } else {
        connection
            .get_property(false, root, clients, AtomEnum::WINDOW, 0, 4096)?
            .reply()?
            .value32()
            .into_iter()
            .flatten()
            .collect()
    };
    windows.extend(connection.query_tree(root)?.reply()?.children);
    if windows.len() > 8192 {
        return Err("X11 root window has too many children".into());
    }
    windows.sort_unstable();
    windows.dedup();
    let mut matched = None;
    for xid in windows {
        let title = connection
            .get_property(false, xid, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 64)?
            .reply();
        if !title.is_ok_and(|title| title.value == marker.as_bytes()) {
            continue;
        }
        let owner = connection
            .get_property(false, xid, pid, AtomEnum::CARDINAL, 0, 1)?
            .reply();
        if owner.ok().and_then(|reply| reply.value32()?.next()) == Some(std::process::id())
            && matched.replace(xid).is_some()
        {
            return Err("Ambiguous WorkrPi X11 window".into());
        }
    }
    matched.ok_or_else(|| "Could not identify the WorkrPi X11 window".into())
}
