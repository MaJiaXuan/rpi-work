//! Win32 window subclass for the notification area and native IME key routing.

use std::{cell::RefCell, future, mem::size_of};

use crate::{background::Labels, windows_instance};
use gpui::{App, AsyncApp, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{
            Input::KeyboardAndMouse::VK_PROCESSKEY,
            Shell::{
                DefSubclassProc, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD,
                NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION, NIN_BALLOONUSERCLICK,
                NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, RemoveWindowSubclass,
                SetWindowSubclass, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, DestroyMenu, GCLP_HICON, GetClassLongPtrW,
                GetForegroundWindow, GetMessagePos, GetMessageTime, HICON, IDI_APPLICATION,
                IsIconic, LoadIconW, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
                RegisterWindowMessageW, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow,
                ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
                TranslateMessage, WM_APP, WM_CONTEXTMENU, WM_KEYDOWN, WM_LBUTTONUP, WM_NCDESTROY,
                WM_NULL, WM_SHOWWINDOW,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

// The Windows headers define NIN_KEYSELECT as NIN_SELECT | NINF_KEY (1).
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const TRAY_MESSAGE: u32 = WM_APP + 0x200;
const OPEN: u32 = 1;
const QUIT: u32 = 2;
const BACKGROUND: u32 = 3;

thread_local! {
    static TRAY: RefCell<Tray> = const { RefCell::new(Tray {
        app: None,
        windows: Vec::new(),
        hidden: Vec::new(),
        icon: None,
        taskbar_created: 0,
        activation_message: 0,
        labels: Labels::DEFAULT,
    }) };
}

struct Tray {
    app: Option<AsyncApp>,
    windows: Vec<HWND>,
    hidden: Vec<HWND>,
    icon: Option<HWND>,
    taskbar_created: u32,
    activation_message: u32,
    labels: Labels,
}

pub(crate) fn initialize(activation_message: u32, cx: &App) {
    // SAFETY: Registration takes a static, NUL-terminated string.
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    TRAY.with_borrow_mut(|tray| {
        tray.app = Some(cx.to_async());
        tray.taskbar_created = taskbar_created;
        tray.activation_message = activation_message;
    });
    cx.on_app_quit(|_| {
        let icon = TRAY.with_borrow_mut(|tray| {
            tray.app = None;
            tray.icon.take()
        });
        if let Some(owner) = icon {
            delete_icon(owner);
        }
        future::ready(())
    })
    .detach();
}

fn window_handle(window: &Window) -> Option<HWND> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    Some(HWND(handle.hwnd.get() as *mut _))
}

pub(crate) fn can_animate(window: &Window) -> bool {
    window_handle(window).is_none_or(|hwnd| {
        // SAFETY: The window handle is borrowed for these synchronous queries.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
        }
    })
}

pub(crate) fn enter_background(window: &Window) -> bool {
    hide_window(window, true)
}

pub(crate) fn hide_window(window: &Window, announce: bool) -> bool {
    window_handle(window).is_some_and(|hwnd| {
        TRAY.with_borrow(|tray| tray.windows.contains(&hwnd)) && hide_to_tray(hwnd, announce)
    })
}

pub(crate) fn install(window: &Window) {
    let Some(hwnd) = window_handle(window) else {
        return;
    };
    if TRAY.with_borrow(|tray| tray.windows.contains(&hwnd)) {
        return;
    }
    // SAFETY: GPUI owns the HWND on this thread. The subclass uses no borrowed data.
    if unsafe { SetWindowSubclass(hwnd, Some(window_proc), 1, 0) }.as_bool() {
        let activation_message = TRAY.with_borrow_mut(|tray| {
            tray.windows.push(hwnd);
            tray.activation_message
        });
        if activation_message != 0
            && let Err(error) =
                windows_instance::publish_window(hwnd, windows_instance::INSTANCE_NAME)
        {
            work_host::report_error(&format!("[workrpi] {error}"));
        }
        ensure_icon();
    }
}

pub(crate) fn set_menu_labels(labels: Labels) {
    TRAY.with_borrow_mut(|tray| tray.labels = labels);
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

fn tooltip(hidden: bool) -> String {
    if hidden {
        TRAY.with_borrow(|tray| format!("{} · {}", crate::PRODUCT_NAME, tray.labels.running))
    } else {
        crate::PRODUCT_NAME.to_owned()
    }
}

fn set_tooltip(owner: HWND, hidden: bool) -> bool {
    let mut data = icon_data(owner);
    data.uFlags = NIF_TIP | NIF_SHOWTIP;
    copy_utf16(&mut data.szTip, &tooltip(hidden));
    // SAFETY: The Shell copies the NUL-terminated tooltip for our registered icon.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
}

fn hide_to_tray(hwnd: HWND, announce: bool) -> bool {
    let Some(owner) = ensure_icon() else {
        return false;
    };
    // Explorer can restart between registration and close. Confirm the icon
    // still exists before taking the workbench off the taskbar.
    if !set_tooltip(owner, true) {
        return false;
    }
    let newly_hidden = TRAY.with_borrow_mut(|tray| {
        if tray.hidden.contains(&hwnd) {
            return false;
        }
        tray.hidden.push(hwnd);
        true
    });
    if newly_hidden {
        // SAFETY: The subclass is handling a live HWND on its owner thread.
        // ShowWindow can dispatch more messages, so release the tray borrow first.
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        if announce {
            notify(TRAY.with_borrow(|tray| tray.labels.running));
        }
    }
    true
}

fn forget_hidden(hwnd: HWND) {
    let reset = TRAY.with_borrow_mut(|tray| {
        let was_hidden = tray.hidden.contains(&hwnd);
        tray.hidden.retain(|&window| window != hwnd);
        tray.icon.filter(|_| was_hidden && tray.hidden.is_empty())
    });
    if let Some(owner) = reset {
        set_tooltip(owner, false);
    }
}

fn ensure_icon() -> Option<HWND> {
    let (icon, owner) = TRAY.with_borrow(|tray| {
        (
            tray.icon,
            tray.app
                .as_ref()
                .and_then(|_| tray.windows.first().copied()),
        )
    });
    if icon.is_some() {
        return icon;
    }
    let owner = owner?;
    let mut data = icon_data(owner);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = TRAY_MESSAGE;
    let hidden = TRAY.with_borrow(|tray| !tray.hidden.is_empty());
    copy_utf16(&mut data.szTip, &tooltip(hidden));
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
    if !hidden.is_empty()
        && let Some(owner) = TRAY.with_borrow(|tray| tray.icon)
    {
        set_tooltip(owner, false);
    }
    // SAFETY: WM_NCDESTROY removes HWNDs from this thread's tray state.
    unsafe {
        for &hwnd in &hidden {
            // A closed-to-tray window can still be maximized. Preserve its placement.
            let show = if IsIconic(hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(hwnd, show);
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
    let labels = TRAY.with_borrow(|tray| tray.labels);
    let x = coordinates.0 as i16 as i32;
    let y = (coordinates.0 >> 16) as i16 as i32;
    // SAFETY: This runs on the owner window's thread. The Shell supplied menu
    // coordinates, and the menu and its string parameters live through each call.
    let command = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let command = if AppendMenuW(menu, MF_STRING, OPEN as usize, &HSTRING::from(labels.open))
            .is_ok()
            && AppendMenuW(
                menu,
                MF_STRING,
                BACKGROUND as usize,
                &HSTRING::from(labels.enter),
            )
            .is_ok()
            && AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()).is_ok()
            && AppendMenuW(menu, MF_STRING, QUIT as usize, &HSTRING::from(labels.quit)).is_ok()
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
        BACKGROUND | QUIT => {
            let app = TRAY.with_borrow(|tray| tray.app.clone());
            if let Some(app) = app {
                if command == BACKGROUND {
                    restore_workbenches();
                    let _ = app.update(crate::background::open_panel);
                } else {
                    let _ = app.update(crate::shell::exit_guard::quit);
                }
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
            // GPUI unwraps VK_PROCESSKEY before dispatching shortcuts. An IME
            // can own a key while keeping preedit text only in its candidate window.
            WM_KEYDOWN if wparam.0 == usize::from(VK_PROCESSKEY.0) => {
                let pos = GetMessagePos();
                let _ = TranslateMessage(&MSG {
                    hwnd,
                    message,
                    wParam: wparam,
                    lParam: lparam,
                    time: GetMessageTime() as u32,
                    pt: POINT {
                        x: i32::from(pos as i16),
                        y: i32::from((pos >> 16) as i16),
                    },
                });
                return LRESULT(0);
            }
            // GPUI's close callback handles the tray preference. Ordinary minimize
            // must keep the taskbar entry and never send a background notification.
            WM_SHOWWINDOW if wparam.0 != 0 => forget_hidden(hwnd),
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
                windows_instance::unpublish_window(hwnd, windows_instance::INSTANCE_NAME);
                forget_hidden(hwnd);
                let owned_icon = TRAY.with_borrow_mut(|tray| {
                    tray.windows.retain(|&window| window != hwnd);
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
                    tray.activation_message != 0 && tray.activation_message == other
                }) =>
            {
                restore_workbenches();
                return LRESULT(0);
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
