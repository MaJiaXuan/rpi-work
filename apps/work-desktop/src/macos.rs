use std::{cell::OnceCell, ffi::c_void, time::Duration};

use gpui::{App, AsyncApp, KeyBinding, Menu, MenuItem, Window, actions};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::notifications::Delivery;
use tokio::sync::oneshot;

const DOCK_ICON: &[u8] = include_bytes!("../../../assets/branding/rpi-macos-256.png");
const MENU_ICON: &[u8] = include_bytes!("../../../assets/branding/rpi-256.png");

actions!(workbench, [Quit]);

pub(crate) fn install_app_menu(cx: &mut App) {
    APP.with(|app| {
        app.get_or_init(|| cx.to_async());
    });
    // SAFETY: Both callbacks run on the AppKit main thread for the app lifetime.
    unsafe {
        work_mac_guard_termination(request_quit);
        work_mac_install_notifications();
        work_mac_observe_visibility(refresh_visibility);
    }
    cx.on_action(|_: &Quit, cx| crate::shell::exit_guard::quit(cx));
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    cx.set_menus(vec![Menu {
        name: crate::PRODUCT_NAME.into(),
        items: vec![MenuItem::action("退出 WorkrPi", Quit)],
    }]);
}

thread_local! {
    static APP: OnceCell<AsyncApp> = const { OnceCell::new() };
}

unsafe extern "C" {
    fn work_mac_guard_termination(request: extern "C" fn());
    fn work_mac_approve_termination();
    fn work_mac_reply_to_termination(approved: bool);
    fn work_mac_install_icons(
        view: *mut c_void,
        dock_bytes: *const u8,
        dock_length: usize,
        menu_bytes: *const u8,
        menu_length: usize,
        open_background_mode: extern "C" fn(),
    ) -> bool;
    fn work_mac_show_workbench();
    fn work_mac_show_window(view: *mut c_void);
    fn work_mac_enter_background(view: *mut c_void) -> bool;
    fn work_mac_hide_window(view: *mut c_void) -> bool;
    fn work_mac_double_click_interval() -> f64;
    fn work_mac_install_notifications();
    fn work_mac_observe_visibility(refresh: extern "C" fn());
    fn work_mac_can_animate(view: *mut c_void) -> bool;
    fn work_mac_notify(
        bytes: *const u8,
        length: usize,
        allow_prompt: bool,
        context: *mut c_void,
        report: extern "C" fn(*mut c_void, bool, bool),
    ) -> bool;
}

extern "C" fn refresh_visibility() {
    APP.with(|app| {
        if let Some(app) = app.get() {
            let _ = app.update(App::refresh_windows);
        }
    });
}

pub(crate) fn can_animate(window: &Window) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return true;
    };
    let RawWindowHandle::AppKit(host) = handle.as_raw() else {
        return true;
    };
    // SAFETY: GPUI is painting a live NSView on the AppKit main thread.
    unsafe { work_mac_can_animate(host.ns_view.as_ptr()) }
}

extern "C" fn request_quit() {
    APP.with(|app| {
        let started = app
            .get()
            .and_then(|app| app.update(crate::shell::exit_guard::system_quit).ok());
        if started != Some(true) {
            reply_to_termination(false);
        }
    });
}

pub(crate) fn reply_to_termination(approved: bool) {
    // SAFETY: This answers a pending applicationShouldTerminate: on the main thread.
    unsafe { work_mac_reply_to_termination(approved) };
}

pub(crate) fn approve_termination() {
    // SAFETY: Called on the main thread immediately before GPUI quit/restart.
    unsafe { work_mac_approve_termination() };
}

pub(crate) fn notify(
    message: Option<&str>,
    allow_prompt: bool,
) -> Option<oneshot::Receiver<Delivery>> {
    let message = message.unwrap_or_default();
    let (tx, rx) = oneshot::channel::<Delivery>();
    let context = Box::into_raw(Box::new(tx));
    // SAFETY: AppKit copies the string synchronously. A successful handoff calls
    // notification_result once, on a system queue. The sender is Send.
    if unsafe {
        work_mac_notify(
            message.as_ptr(),
            message.len(),
            allow_prompt,
            context.cast(),
            notification_result,
        )
    } {
        Some(rx)
    } else {
        // SAFETY: No callback was registered, so we still own this sender.
        drop(unsafe { Box::from_raw(context) });
        None
    }
}

extern "C" fn notification_result(context: *mut c_void, submitted: bool, denied: bool) {
    // SAFETY: This is the sole completion of work_mac_notify's successful handoff.
    let tx = unsafe { Box::from_raw(context.cast::<oneshot::Sender<Delivery>>()) };
    let _ = tx.send(if denied {
        Delivery::Denied
    } else if submitted {
        Delivery::Submitted
    } else {
        Delivery::Failed
    });
}

pub(crate) fn double_click_interval() -> Duration {
    // SAFETY: Called from the AppKit event thread. The function takes no pointers.
    Duration::from_secs_f64(unsafe { work_mac_double_click_interval() })
}

pub(crate) fn install(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(host) = handle.as_raw() else {
        return;
    };
    // SAFETY: GPUI calls this on the AppKit thread. The handle borrows a live NSView
    // and AppKit copies the static PNG bytes before returning.
    unsafe {
        work_mac_install_icons(
            host.ns_view.as_ptr(),
            DOCK_ICON.as_ptr(),
            DOCK_ICON.len(),
            MENU_ICON.as_ptr(),
            MENU_ICON.len(),
            open_background_mode,
        )
    };
}

pub(crate) fn hide_window(window: &Window) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::AppKit(host) = handle.as_raw() else {
        return false;
    };
    // SAFETY: The close callback runs on the AppKit thread with a live NSView.
    unsafe { work_mac_hide_window(host.ns_view.as_ptr()) }
}

extern "C" fn open_background_mode() {
    APP.with(|app| {
        let Some(app) = app.get() else { return };
        let _ = app.update(crate::background::open_panel);
    });
}

pub(crate) fn show_window(window: &Window) {
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::AppKit(host) = handle.as_raw()
    {
        // SAFETY: The status menu dispatches on the AppKit main thread.
        unsafe { work_mac_show_window(host.ns_view.as_ptr()) };
    }
}

pub(crate) fn enter_background(window: &Window) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::AppKit(host) = handle.as_raw() else {
        return false;
    };
    // SAFETY: This is called by the workbench on the AppKit thread with a live NSView.
    unsafe { work_mac_enter_background(host.ns_view.as_ptr()) }
}

pub(crate) fn show_workbench() {
    // SAFETY: This is called from GPUI's AppKit reopen handler.
    unsafe { work_mac_show_workbench() };
}
