//! Only localized status text goes to the system, never prompts or dialog contents.

use gpui::{BackgroundExecutor, Task};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    Submitted,
    Failed,
    #[cfg(target_os = "macos")]
    Denied,
    #[cfg(target_os = "macos")]
    Authorized,
}

#[cfg(target_os = "macos")]
pub(crate) fn request_permission(background: &BackgroundExecutor) -> Option<Task<Delivery>> {
    let result = crate::macos::notify(None, true)?;
    Some(background.spawn(async move {
        match result.await {
            Ok(Delivery::Submitted) => Delivery::Authorized,
            Ok(other) => other,
            Err(_) => Delivery::Failed,
        }
    }))
}

pub(crate) fn show(message: &'static str, background: &BackgroundExecutor) -> Task<Delivery> {
    deliver(message, background, false)
}

pub(crate) fn show_test(message: &'static str, background: &BackgroundExecutor) -> Task<Delivery> {
    deliver(message, background, true)
}

fn deliver(
    message: &'static str,
    background: &BackgroundExecutor,
    allow_prompt: bool,
) -> Task<Delivery> {
    #[cfg(not(target_os = "macos"))]
    let _ = allow_prompt;
    #[cfg(target_os = "windows")]
    {
        let _ = background;
        Task::ready(if crate::windows_tray::notify(message) {
            Delivery::Submitted
        } else {
            Delivery::Failed
        })
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(result) = crate::macos::notify(Some(message), allow_prompt) {
            return background.spawn(async move { result.await.unwrap_or(Delivery::Failed) });
        }
        // A bare executable launched by Cargo has no bundle for UserNotifications.
        // Pass the message as an argument, never as AppleScript source.
        let mut command = std::process::Command::new("/usr/bin/osascript");
        command.args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title \"WorkrPi\"",
            "-e",
            "end run",
            "--",
            message,
        ]);
        submit(command, background)
    }
    #[cfg(target_os = "linux")]
    {
        let mut command = std::process::Command::new("notify-send");
        command.args([
            "--app-name",
            crate::PRODUCT_NAME,
            "--",
            crate::PRODUCT_NAME,
            message,
        ]);
        submit(command, background)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn submit(mut command: std::process::Command, background: &BackgroundExecutor) -> Task<Delivery> {
    use std::process::Stdio;
    background.spawn(async move {
        let result = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if result.is_ok_and(|status| status.success()) {
            Delivery::Submitted
        } else {
            Delivery::Failed
        }
    })
}
