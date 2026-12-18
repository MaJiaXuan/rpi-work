//! Single Windows desktop instance per interactive session.

use std::time::{Duration, Instant};

use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, FindWindowExW, GetPropW, GetWindowThreadProcessId,
            PostMessageW, RegisterWindowMessageW, RemovePropW, SetPropW,
        },
    },
    core::{Error, Owned, PCWSTR, Result, w},
};

pub(crate) const INSTANCE_NAME: PCWSTR = w!("Local\\com.pirust.workrpi.desktop");
const STARTUP_WAIT: Duration = Duration::from_secs(5);

pub(crate) struct Instance {
    mutex: Owned<HANDLE>,
    pub(crate) activation_message: u32,
}

impl Instance {
    pub(crate) fn claim() -> Result<Option<Self>> {
        Self::claim_named(INSTANCE_NAME)
    }

    fn claim_named(name: PCWSTR) -> Result<Option<Self>> {
        // SAFETY: The name is NUL-terminated and the returned handle belongs to us.
        let (activation_message, mutex) = unsafe {
            let message = RegisterWindowMessageW(name);
            if message == 0 {
                return Err(Error::from_thread());
            }
            (message, Owned::new(CreateMutexW(None, false, name)?))
        };
        let deadline = Instant::now() + STARTUP_WAIT;
        let mut wait_ms = 0;
        loop {
            // SAFETY: The handle stays open and ownership stays on this thread.
            match unsafe { WaitForSingleObject(*mutex, wait_ms) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => {
                    return Ok(Some(Self {
                        mutex,
                        activation_message,
                    }));
                }
                WAIT_TIMEOUT => {}
                _ => return Err(Error::from_thread()),
            }
            // A concurrent launch can hold the mutex before its first window is ready.
            if request_activation(name, activation_message) || Instant::now() >= deadline {
                return Ok(None);
            }
            wait_ms = 50;
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: This thread acquired the mutex and still owns its handle.
        let _ = unsafe { ReleaseMutex(*self.mutex) };
    }
}

pub(crate) fn publish_window(hwnd: HWND, name: PCWSTR) -> Result<()> {
    // SAFETY: Called on the owner thread with a live HWND and NUL-terminated name.
    unsafe { SetPropW(hwnd, name, Some(HANDLE(hwnd.0))) }
}

pub(crate) fn unpublish_window(hwnd: HWND, name: PCWSTR) {
    // SAFETY: The owner window is still alive during WM_NCDESTROY.
    let _ = unsafe { RemovePropW(hwnd, name) };
}

fn request_activation(name: PCWSTR, message: u32) -> bool {
    let mut after = None;
    // SAFETY: These queries take borrowed window handles. The posted message carries no pointers.
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, after, PCWSTR::null(), PCWSTR::null()) {
            after = Some(hwnd);
            if GetPropW(hwnd, name) != HANDLE(hwnd.0) {
                continue;
            }
            let mut pid = 0;
            if GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 {
                continue;
            }
            // A launcher running in the foreground can pass that right to the existing process.
            let _ = AllowSetForegroundWindow(pid);
            if PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)).is_ok() {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, WINDOW_EX_STYLE,
            WS_OVERLAPPED,
        },
        core::HSTRING,
    };

    #[test]
    fn second_launch_posts_activation_to_the_published_window() {
        let name = HSTRING::from(format!(
            "Local\\com.pirust.workrpi.test.{}",
            std::process::id()
        ));
        let key = PCWSTR(name.as_ptr());
        let primary = Instance::claim_named(key).unwrap().unwrap();
        // SAFETY: STATIC is a built-in class. This hidden top-level window is owned by the test thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR::null(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        publish_window(hwnd, key).unwrap();
        // A different thread contends for the mutex just as a different process would.
        let secondary = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    Instance::claim_named(PCWSTR(name.as_ptr()))
                        .unwrap()
                        .is_none()
                })
                .join()
                .unwrap()
        });
        let mut msg = MSG::default();
        let activation = primary.activation_message;
        // SAFETY: Only this thread retrieves messages and destroys its own test window.
        let received =
            unsafe { PeekMessageW(&mut msg, Some(hwnd), activation, activation, PM_REMOVE) };
        unpublish_window(hwnd, key);
        unsafe { DestroyWindow(hwnd) }.unwrap();
        assert!(secondary);
        assert!(received.as_bool());
        assert_eq!(msg.message, activation);
        drop(primary);
        assert!(std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    Instance::claim_named(PCWSTR(name.as_ptr()))
                        .unwrap()
                        .is_some()
                })
                .join()
                .unwrap()
        }));
    }
}
