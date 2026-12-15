//! Shared entry points for the local workbench's background connection panel.
use crate::Workbench;
use gpui::App;

#[cfg(target_os = "macos")]
pub(crate) use crate::macos::enter_background as enter;
#[cfg(target_os = "windows")]
pub(crate) use crate::windows_tray::enter_background as enter;

// A Linux desktop may have no StatusNotifierHost, and a Wayland compositor can
// reject activation requests. Keep the window reachable through the switcher.
#[cfg(target_os = "linux")]
pub(crate) fn enter(window: &gpui::Window) -> bool {
    window.minimize_window();
    true
}

/// Called only by the workbench close handler. The platform minimize button
/// always retains its native behavior. The caller sends the notification.
pub(crate) fn hide_on_close(window: &gpui::Window, last_window: bool) -> bool {
    #[cfg(target_os = "macos")]
    if !last_window {
        // Entering accessory mode would hide every other window as well.
        return crate::macos::hide_window(window);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = last_window;
    #[cfg(target_os = "windows")]
    return crate::windows_tray::hide_window(window, false);
    #[cfg(not(target_os = "windows"))]
    enter(window)
}

pub(crate) fn can_animate(window: &gpui::Window) -> bool {
    // GPUI test windows have no platform window handle.
    if cfg!(test) {
        return true;
    }
    #[cfg(target_os = "macos")]
    return crate::macos::can_animate(window);
    #[cfg(target_os = "windows")]
    return crate::windows_tray::can_animate(window);
    // GPUI does not expose an X11/Wayland minimized flag. A focus or pointer
    // transition repaints the surface and re-arms its animation clock.
    #[cfg(target_os = "linux")]
    return window.is_window_active() || window.is_window_hovered();
}

pub(crate) fn open_panel(cx: &mut App) {
    let target = cx.windows().into_iter().find_map(|window| {
        let root = window.downcast::<gpui_component::Root>()?;
        let workbench = Workbench::from_root(root.read(cx).ok()?)?;
        Some((window, workbench))
    });
    let Some((target, workbench)) = target else {
        return;
    };
    let workbench = workbench.read(cx);
    let view = workbench
        .nodes()
        .iter()
        .find(|view| view.read(cx).is_local_workbench())
        .cloned()
        .unwrap_or_else(|| workbench.active());
    let _ = target.update(cx, |_, window, cx| {
        #[cfg(target_os = "macos")]
        crate::macos::show_window(window);
        #[cfg(not(target_os = "macos"))]
        window.activate_window();
        if Workbench::activate(&view, window, cx) {
            view.update(cx, |shell, cx| shell.show_background_mode(window, cx));
        }
    });
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Labels {
    pub open: &'static str,
    pub enter: &'static str,
    pub quit: &'static str,
    #[cfg(target_os = "windows")]
    pub running: &'static str,
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
impl Labels {
    pub const DEFAULT: Self = Self {
        open: "打开 WorkrPi",
        enter: "进入后台模式…",
        quit: "退出 WorkrPi",
        #[cfg(target_os = "windows")]
        running: "后台运行中",
    };
}
