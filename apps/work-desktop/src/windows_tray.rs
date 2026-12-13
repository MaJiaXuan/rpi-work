//! Windows notification-area integration for WorkrPi workbench windows.

use std::{cell::RefCell, future, mem::size_of};

use gpui::{App, AsyncApp, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Shell::{
                DefSubclassProc, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD,
                NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION, NIN_BALLOONUSERCLICK,
                NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, RemoveWindowSubclass,
                SetWindowSubclass, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, DestroyMenu, GCLP_HICON, GetClassLongPtrW,
                GetForegroundWindow, HICON, IDI_APPLICATION, IsIconic, IsWindowVisible, LoadIconW,
                MF_SEPARATOR, MF_STRING, PostMessageW, RegisterWindowMessageW, SIZE_MINIMIZED,
                SW_HIDE, SW_RESTORE, SetForegroundWindow, ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD,
                TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CONTEXTMENU, WM_LBUTTONUP,
                WM_NCDESTROY, WM_NULL, WM_SIZE,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

// The Windows headers define NIN_KEYSELECT as NIN_SELECT | NINF_KEY (1).
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const TRAY_MESSAGE: u32 = WM_APP + 0x200;
const HIDE_MINIMIZED: u32 = WM_APP + 0x201;
const OPEN: u32 = 1;
const QUIT: u32 = 2;

thread_local! {
    static TRAY: RefCell<Tray> = const { RefCell::new(Tray {
        app: None,
        windows: Vec::new(),
        hidden: Vec::new(),
        icon: None,
        taskbar_created: 0,
        labels: ("打开 WorkrPi", "退出 WorkrPi"),
    }) };
}

struct Tray {
    app: Option<AsyncApp>,
    windows: Vec<HWND>,
    hidden: Vec<HWND>,
    icon: Option<HWND>,
    taskbar_created: u32,
    labels: (&'static str, &'static str),
}

pub(crate) fn initialize(cx: &App) {
    // SAFETY: Registration takes a static, NUL-terminated string.
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    TRAY.with_borrow_mut(|tray| {
        tray.app = Some(cx.to_async());
        tray.taskbar_created = taskbar_created;
    });
    cx.on_app_quit(|_| {
        let icon = TRAY.with_borrow_mut(|tray| tray.icon.take());
        if let Some(owner) = icon {
            delete_icon(owner);
        }
        future::ready(())
    })
    .detach();
}

pub(crate) fn install(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut _);
    if TRAY.with_borrow(|tray| tray.windows.contains(&hwnd)) {
        return;
    }
    // SAFETY: GPUI owns the HWND on this thread. The subclass uses no borrowed data.
    if unsafe { SetWindowSubclass(hwnd, Some(window_proc), 1, 0) }.as_bool() {
        TRAY.with_borrow_mut(|tray| tray.windows.push(hwnd));
        ensure_icon();
    }
}

pub(crate) fn set_menu_labels(open: &'static str, quit: &'static str) {
    TRAY.with_borrow_mut(|tray| tray.labels = (open, quit));
}

pub(crate) fn notify(message: &str) -> bool {
    let Some(owner) = ensure_icon() else {
        return false;
    };
    let mut data = icon_data(owner);
    data.uFlags = NIF_INFO;
    copy_utf16(&mut data.szInfoTitle, crate::PRODUCT_NAME);
    copy_utf16(&mut data.szInfo, message);
    // SAFETY: The Shell copies the notification text from the initialized struct.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

fn copy_utf16(buffer: &mut [u16], text: &str) {
    // Callers provide zeroed buffers. Leave room for the terminating NUL.
    let limit = buffer.len() - 1;
    buffer[..limit]
        .iter_mut()
        .zip(text.encode_utf16())
        .for_each(|(dst, src)| *dst = src);
}

fn ensure_icon() -> Option<HWND> {
    let (icon, owner) = TRAY.with_borrow(|tray| (tray.icon, tray.windows.first().copied()));
    if icon.is_some() {
        return icon;
    }
    let owner = owner?;
    let mut data = icon_data(owner);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = TRAY_MESSAGE;
    copy_utf16(&mut data.szTip, crate::PRODUCT_NAME);
    // SAFETY: The icon is shared with the workbench's window class, or loaded
    // from the system. Neither shared icon should be destroyed by the caller.
    unsafe {
        data.hIcon = HICON(GetClassLongPtrW(owner, GCLP_HICON) as *mut _);
        if data.hIcon.is_invalid() {
            data.hIcon = LoadIconW(None, IDI_APPLICATION).ok()?;
        }
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            return None;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if !Shell_NotifyIconW(NIM_SETVERSION, &data).as_bool() {
            delete_icon(owner);
            return None;
        }
    }
    TRAY.with_borrow_mut(|tray| tray.icon = Some(owner));
    Some(owner)
}

fn delete_icon(owner: HWND) {
    // SAFETY: The data identifies this process's icon by HWND and ID.
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(owner)) };
}

pub(crate) fn restore_workbenches() {
    // SAFETY: GetForegroundWindow takes no parameters and returns a borrowed HWND.
    let foreground = unsafe { GetForegroundWindow() };
    let (hidden, target) = TRAY.with_borrow_mut(|tray| {
        let target = tray.hidden.last().copied().or_else(|| {
            if tray.windows.contains(&foreground) {
                return None;
            }
            tray.windows.last().copied()
        });
        (std::mem::take(&mut tray.hidden), target)
    });
    // SAFETY: WM_NCDESTROY removes HWNDs from this thread's tray state.
    unsafe {
        for &hwnd in &hidden {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if let Some(hwnd) = target {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn show_menu(hwnd: HWND, coordinates: WPARAM) {
    let (open, quit) = TRAY.with_borrow(|tray| tray.labels);
    let x = coordinates.0 as i16 as i32;
    let y = (coordinates.0 >> 16) as i16 as i32;
    // SAFETY: This runs on the owner window's thread. The Shell supplied menu
    // coordinates, and the menu and its string parameters live through each call.
    let command = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let command = if AppendMenuW(menu, MF_STRING, OPEN as usize, &HSTRING::from(open)).is_ok()
            && AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()).is_ok()
            && AppendMenuW(menu, MF_STRING, QUIT as usize, &HSTRING::from(quit)).is_ok()
        {
            let _ = SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                x,
                y,
                None,
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            command.0 as u32
        } else {
            0
        };
        let _ = DestroyMenu(menu);
        command
    };
    match command {
        OPEN => restore_workbenches(),
        QUIT => {
            let app = TRAY.with_borrow(|tray| tray.app.clone());
            if let Some(app) = app {
                let _ = app.update(crate::shell::exit_guard::quit);
            }
        }
        _ => {
            // SAFETY: The menu was dismissed. Return focus to this tray icon.
            let _ = unsafe { Shell_NotifyIconW(NIM_SETFOCUS, &icon_data(hwnd)) };
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: Comctl32 calls this on the workbench thread with live message
    // parameters. Keep the subclass chain intact, including during destruction.
    unsafe {
        match message {
            WM_SIZE if wparam.0 == SIZE_MINIMIZED as usize => {
                // Let GPUI process WM_SIZE before hiding the minimized window.
                let _ = PostMessageW(Some(hwnd), HIDE_MINIMIZED, WPARAM(0), LPARAM(0));
            }
            HIDE_MINIMIZED => {
                if IsWindowVisible(hwnd).as_bool()
                    && IsIconic(hwnd).as_bool()
                    && ensure_icon().is_some()
                {
                    TRAY.with_borrow_mut(|tray| {
                        tray.hidden.retain(|&window| window != hwnd);
                        tray.hidden.push(hwnd);
                    });
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                return LRESULT(0);
            }
            TRAY_MESSAGE => {
                match lparam.0 as u16 as u32 {
                    WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => {
                        restore_workbenches();
                    }
                    WM_CONTEXTMENU => show_menu(hwnd, wparam),
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let owned_icon = TRAY.with_borrow_mut(|tray| {
                    tray.windows.retain(|&window| window != hwnd);
                    tray.hidden.retain(|&window| window != hwnd);
                    let owned_icon = tray.icon == Some(hwnd);
                    if owned_icon {
                        tray.icon = None;
                    }
                    owned_icon
                });
                let _ = RemoveWindowSubclass(hwnd, Some(window_proc), 1);
                if owned_icon {
                    delete_icon(hwnd);
                    if ensure_icon().is_none() {
                        restore_workbenches();
                    }
                }
            }
            other
                if TRAY.with_borrow(|tray| {
                    tray.taskbar_created != 0
                        && tray.taskbar_created == other
                        && tray.windows.first() == Some(&hwnd)
                }) =>
            {
                if let Some(owner) = TRAY.with_borrow_mut(|tray| tray.icon.take()) {
                    delete_icon(owner);
                }
                if ensure_icon().is_none() {
                    restore_workbenches();
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}
