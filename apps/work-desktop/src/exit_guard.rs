//! Resolve outstanding editor writes before relinquishing a node or window.
use futures_util::future::join_all;
use gpui::{AnyWindowHandle, App, AsyncApp, Entity, Global, PromptButton, PromptLevel, Window};
use gpui_component::Root;

use super::{
    Shell,
    node_actions::NodeAction,
    project_files::{Edit, Save},
    settings::Locale,
    workbench::Workbench,
};
use crate::updates::Updates;

enum Action {
    Column(AnyWindowHandle, Entity<Shell>),
    Node(AnyWindowHandle, NodeAction),
    Close(AnyWindowHandle),
    Quit,
    #[cfg(target_os = "macos")]
    SystemQuit,
    Restart,
    Install(String),
}

#[derive(Default)]
struct Guard {
    pending: bool,
}
impl Global for Guard {}

pub(crate) fn quit(cx: &mut App) {
    request(Action::Quit, cx);
}
#[cfg(target_os = "macos")]
pub(crate) fn system_quit(cx: &mut App) -> bool {
    request(Action::SystemQuit, cx)
}

pub(super) fn restart(cx: &mut App) {
    request(Action::Restart, cx);
}
pub(super) fn install(version: String, cx: &mut App) {
    request(Action::Install(version), cx);
}
pub(super) fn node_action(action: NodeAction, window: &Window, cx: &mut App) {
    request(Action::Node(window.window_handle(), action), cx);
}

pub(super) fn close_column(view: Entity<Shell>, window: &Window, cx: &mut App) {
    request(Action::Column(window.window_handle(), view), cx);
}

pub(crate) fn close(window: &mut Window, cx: &mut App) -> bool {
    close_with(
        window,
        cx,
        crate::background::hide_on_close,
        announce_background,
    )
}

fn announce_background(locale: Locale, cx: &App) {
    let message = if cfg!(target_os = "macos") {
        locale.text(
            "WorkrPi 正在后台运行，可从菜单栏恢复窗口或退出。",
            "WorkrPi is running in the background. Restore the window or quit from the menu bar.",
        )
    } else if cfg!(target_os = "linux") {
        locale.text(
            "WorkrPi 正在后台运行，可从任务栏或窗口切换器恢复。",
            "WorkrPi is running in the background. Restore it from the taskbar or window switcher.",
        )
    } else {
        locale.text(
            "WorkrPi 正在后台运行，可从托盘恢复窗口或退出。",
            "WorkrPi is running in the background. Restore the window or quit from the system tray.",
        )
    };
    crate::notifications::show(message, cx.background_executor()).detach();
}

pub(super) fn close_with(
    window: &mut Window,
    cx: &mut App,
    hide: impl FnOnce(&Window, bool) -> bool,
    announce: impl FnOnce(Locale, &App),
) -> bool {
    if cx.default_global::<Guard>().pending {
        return false;
    }
    let Some(workbench) = Workbench::from_window(window, cx) else {
        return true;
    };
    let active = workbench.read(cx).active();
    let preferences = &active.read(cx).preferences;
    let last_window = cx.windows().len() == 1;
    if preferences.close_to_tray {
        if hide(window, last_window) {
            announce(preferences.locale, cx);
        } else {
            // A missing tray must not terminate tasks or leave the window unreachable.
            window.minimize_window();
        }
        return false;
    }
    // macOS otherwise keeps a windowless app alive. Explicit Quit and closing
    // the last window both need the same editor guard and node shutdown.
    if last_window {
        quit(cx);
        return false;
    }
    if !workbench
        .read(cx)
        .all_views()
        .any(|node| node.read(cx).retained_edits().next().is_some())
    {
        return true;
    }
    request(Action::Close(window.window_handle()), cx);
    false
}

fn request(action: Action, cx: &mut App) -> bool {
    if std::mem::replace(&mut cx.default_global::<Guard>().pending, true) {
        return false;
    }
    // Leave the originating window/entity update before reading all windows.
    cx.spawn(async move |cx| {
        #[cfg(target_os = "macos")]
        let system_quit = matches!(action, Action::SystemQuit);
        let _outcome = resolve(action, cx).await;
        #[cfg(target_os = "macos")]
        if system_quit {
            crate::macos::reply_to_termination(_outcome.is_some());
        }
        let _ = cx.update(|cx| cx.default_global::<Guard>().pending = false);
    })
    .detach();
    true
}

type Files = Vec<(Entity<Shell>, Edit)>;
type Writes = Vec<(String, Option<Save>)>;

struct Scope {
    host: Option<AnyWindowHandle>,
    locale: Locale,
    files: Files,
    writes: Writes,
}

fn label(shell: &Shell, edit: &Edit) -> String {
    format!(
        "{} · {}/{}",
        shell.navigation_node_label(),
        edit.id.project,
        edit.id.path
    )
}

impl Action {
    fn scan(&self, cx: &App) -> Option<Scope> {
        let windows = match self {
            Self::Node(window, _) | Self::Column(window, _) | Self::Close(window) => vec![*window],
            _ => cx.windows(),
        };
        let mut scope = Scope {
            host: None,
            locale: Locale::default(),
            files: vec![],
            writes: vec![],
        };
        let mut found = false;
        for window in windows {
            let Some(handle) = window.downcast::<Root>() else {
                continue;
            };
            let Some(workbench) = Workbench::from_root(handle.read(cx).ok()?) else {
                continue;
            };
            if matches!(self, Self::Node(_, NodeAction::RemoveSaved { .. })) {
                // A saved address owns no editors. Do not prompt for another node's files.
                scope.host = Some(window);
                scope.locale = workbench.read(cx).active().read(cx).preferences.locale;
                return Some(scope);
            }
            for node in workbench.read(cx).all_views() {
                if matches!(self, Self::Column(_, target) if target != node)
                    || matches!(self, Self::Node(_, action) if !action.target().is_some_and(|target| Workbench::same_node(target, node, cx)))
                {
                    continue;
                }
                found = true;
                let shell = node.read(cx);
                if scope.host.is_none() || cx.active_window() == Some(window) {
                    scope.host = Some(window);
                    scope.locale = shell.preferences.locale;
                }
                for (edit, saving) in shell.retained_edits() {
                    if saving.is_some() {
                        scope.writes.push((label(shell, &edit), saving));
                    }
                    scope.files.push((node.clone(), edit));
                }
            }
        }
        if !found && matches!(self, Self::Node(..) | Self::Column(..) | Self::Close(_)) {
            return None;
        }
        scope.files.sort_by(|(a, x), (b, y)| {
            (a.entity_id(), &x.id.project, &x.id.path).cmp(&(
                b.entity_id(),
                &y.id.project,
                &y.id.path,
            ))
        });
        Some(scope)
    }

    fn save_label(&self, locale: Locale) -> &'static str {
        match self {
            Self::Node(_, NodeAction::Disconnect(_)) => {
                locale.text("全部保存并断开", "Save All and Disconnect")
            }
            Self::Node(..) => locale.text("全部保存并移除", "Save All and Remove"),
            Self::Close(_) | Self::Column(..) => {
                locale.text("全部保存并关闭", "Save All and Close")
            }
            #[cfg(target_os = "macos")]
            Self::SystemQuit => locale.text("全部保存并退出", "Save All and Quit"),
            Self::Quit => locale.text("全部保存并退出", "Save All and Quit"),
            Self::Restart | Self::Install(_) => {
                locale.text("全部保存并重启", "Save All and Restart")
            }
        }
    }

    fn finish(self, cx: &mut App) {
        match self {
            Self::Column(window, view) => {
                let _ = window.update(cx, |_, window, cx| {
                    Workbench::close_column(view, window, cx)
                });
            }
            Self::Node(window, action) => {
                let _ = window.update(cx, |_, window, cx| action.finish(window, cx));
            }
            Self::Close(window) => {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
            // AppKit is already terminating and receives the result in request().
            #[cfg(target_os = "macos")]
            Self::SystemQuit => {}
            Self::Quit | Self::Restart => {
                #[cfg(target_os = "macos")]
                crate::macos::approve_termination();
                if matches!(self, Self::Restart) {
                    cx.restart()
                } else {
                    cx.quit()
                }
            }
            Self::Install(_) => unreachable!("installation must finish before quitting"),
        }
    }
}

fn details(paths: impl Iterator<Item = String>) -> String {
    let mut names: Vec<_> = paths.take(6).collect();
    if names.len() == 6 {
        names[5] = "…".into();
    }
    names.join("\n")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Save,
    Discard,
}
#[derive(PartialEq, Eq, Debug)]
enum Step {
    Wait,
    Ask,
    Save,
    Proceed,
}

fn step<T: PartialEq>(
    files: &[T],
    waiting: bool,
    disconnect: bool,
    approval: Option<(&[T], Choice)>,
) -> Step {
    if waiting {
        return Step::Wait;
    }
    if files.is_empty() && (!disconnect || approval.is_some()) {
        return Step::Proceed;
    }
    match approval {
        Some((approved, choice)) if approved == files => match choice {
            Choice::Save => Step::Save,
            Choice::Discard => Step::Proceed,
        },
        _ => Step::Ask,
    }
}

fn response(count: usize, button: usize) -> Option<Choice> {
    match (count, button) {
        (0, 0) => Some(Choice::Discard), // Disconnect with no unsaved files.
        (_, 0) => Some(Choice::Save),
        (1.., 1) => Some(Choice::Discard),
        _ => None,
    }
}

async fn failed_writes(writes: Writes) -> Vec<String> {
    join_all(writes.into_iter().map(|(path, save)| async move {
        if let Some(save) = save
            && save.await
        {
            None
        } else {
            Some(path)
        }
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

async fn resolve(mut action: Action, cx: &mut AsyncApp) -> Option<()> {
    let mut approval: Option<(Files, Choice)> = None;
    loop {
        let scope = cx.update(|cx| action.scan(cx)).ok()??;
        let next = step(
            &scope.files,
            !scope.writes.is_empty(),
            matches!(action, Action::Node(..)),
            approval
                .as_ref()
                .map(|(files, choice)| (files.as_slice(), *choice)),
        );
        match next {
            Step::Wait | Step::Save => {
                let writes = if next == Step::Wait {
                    scope.writes
                } else {
                    cx.update(|cx| {
                        scope
                            .files
                            .iter()
                            .map(|(node, edit)| {
                                let save =
                                    node.update(cx, |shell, cx| shell.save_for_exit(edit, cx));
                                (label(node.read(cx), edit), save)
                            })
                            .collect()
                    })
                    .ok()?
                };
                let failures = failed_writes(writes).await;
                if !failures.is_empty() {
                    let message = scope.locale.text(
                        "部分文件未能保存，已保留修改。",
                        "Some files could not be saved. Your edits are still open.",
                    );
                    let paths = details(failures.into_iter());
                    prompt(
                        scope.host?,
                        message,
                        &paths,
                        vec![PromptButton::ok(
                            scope.locale.text("返回检查", "Review Files"),
                        )],
                        cx,
                    )
                    .await;
                    return None;
                }
                // Re-scan after every await, including edits made while writing.
            }
            Step::Ask => {
                let locale = scope.locale;
                let n = scope.files.len();
                let mut paths = cx
                    .update(|cx| {
                        details(
                            scope
                                .files
                                .iter()
                                .map(|(node, edit)| label(node.read(cx), edit)),
                        )
                    })
                    .ok()?;
                let mut buttons = Vec::new();
                let removal_label = match &action {
                    Action::Node(_, NodeAction::RemoveSaved { address, .. }) => {
                        Some(address.clone())
                    }
                    Action::Node(_, NodeAction::Remove(target)) => Some(
                        cx.update(|cx| target.read(cx).navigation_node_label())
                            .ok()?,
                    ),
                    _ => None,
                };
                let removing = removal_label.is_some();
                let message = if n == 0 {
                    if removing {
                        buttons.push(PromptButton::ok(locale.text("移除节点", "Remove Node")));
                        locale
                            .text("从此设备移除节点？", "Remove this node from this device?")
                            .to_owned()
                    } else {
                        buttons.push(PromptButton::ok(locale.text("断开连接", "Disconnect")));
                        locale
                            .text("断开此节点？", "Disconnect this node?")
                            .to_owned()
                    }
                } else {
                    buttons.push(PromptButton::ok(action.save_label(locale)));
                    buttons.push(PromptButton::new(if removing {
                        locale.text("放弃更改并移除", "Discard Changes and Remove")
                    } else {
                        locale.text("放弃更改", "Discard Changes")
                    }));
                    match locale {
                        Locale::ZhCn => format!("有 {n} 个文件尚未保存，是否保存修改？"),
                        Locale::EnUs if n == 1 => "Save changes to this file?".into(),
                        Locale::EnUs => format!("Save changes to {n} files?"),
                    }
                };
                if matches!(action, Action::Node(..)) {
                    if !paths.is_empty() {
                        paths.push_str("\n\n");
                    }
                    if let Some(label) = removal_label {
                        paths.push_str(&label);
                        paths.push('\n');
                        paths.push_str(locale.text(
                            "将从左栏和最近连接中移除。保留本机已记住的密码，远端项目、会话和运行中的任务不受影响。",
                            "Removes the node from the sidebar and recent connections. Saved passwords, remote projects, conversations and running tasks are kept.",
                        ));
                    } else {
                        paths.push_str(locale.text(
                            "节点上运行的任务会继续。",
                            "Tasks on the node will continue running.",
                        ));
                    }
                }
                buttons.push(PromptButton::cancel(locale.text("取消", "Cancel")));
                let choice =
                    response(n, prompt(scope.host?, &message, &paths, buttons, cx).await?)?;
                approval = Some((scope.files, choice));
            }
            Step::Proceed => {
                if let Action::Install(version) = &action {
                    let install = cx.update(|cx| Updates::install(version, cx)).ok()??;
                    if !install.await {
                        return None;
                    }
                    action = Action::Quit;
                } else {
                    return cx.update(|cx| action.finish(cx)).ok();
                }
            }
        }
    }
}

async fn prompt(
    host: AnyWindowHandle,
    message: &str,
    detail: &str,
    buttons: Vec<PromptButton>,
    cx: &mut AsyncApp,
) -> Option<usize> {
    host.update(cx, |_, window, cx| {
        #[cfg(target_os = "macos")]
        crate::macos::show_workbench();
        #[cfg(target_os = "windows")]
        crate::windows_tray::restore_workbenches();
        window.activate_window();
        window.prompt(PromptLevel::Warning, message, Some(detail), &buttons, cx)
    })
    .ok()?
    .await
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use gpui::Task;

    #[test]
    fn clean_exit_is_silent_and_clean_disconnect_keeps_the_task_warning() {
        let clean: &[u8] = &[];
        assert_eq!(step(clean, false, false, None), Step::Proceed);
        assert_eq!(step(clean, false, true, None), Step::Ask);
        assert_eq!(response(0, 1), None);
        let confirmed = response(0, 0).unwrap();
        assert_eq!(
            step(clean, false, true, Some((clean, confirmed))),
            Step::Proceed
        );
        assert_eq!(step(&[1], false, true, Some((clean, confirmed))), Step::Ask);
    }

    #[test]
    fn save_discard_and_cancel_are_distinct() {
        assert_eq!(step(&[1, 2], false, false, None), Step::Ask);
        assert_eq!(response(2, 0), Some(Choice::Save));
        assert_eq!(response(2, 1), Some(Choice::Discard));
        assert_eq!(response(2, 2), None);
        assert_eq!(response(2, usize::MAX), None);
        assert_eq!(
            step(&[1, 2], false, true, Some((&[1, 2], Choice::Save))),
            Step::Save
        );
        assert_eq!(
            step(&[1, 2], false, true, Some((&[1, 2], Choice::Discard))),
            Step::Proceed
        );
        assert_eq!(
            step(&[], false, true, Some((&[1, 2], Choice::Save))),
            Step::Proceed
        );
    }

    #[test]
    fn changes_while_waiting_require_fresh_approval() {
        for choice in [Choice::Save, Choice::Discard] {
            let approval = Some((&[1, 2][..], choice));
            assert_eq!(step(&[1, 2], true, false, approval), Step::Wait);
            assert_eq!(step(&[1, 3], false, false, approval), Step::Ask);
            assert_eq!(step(&[1, 2, 3], false, false, approval), Step::Ask);
            assert_eq!(step(&[3], false, false, approval), Step::Ask);
        }
        assert_eq!(step(&[1], true, true, None), Step::Wait);
    }

    #[test]
    fn partial_failure_and_refused_writes_keep_the_window_open() {
        let ongoing = Task::ready(true).shared();
        let writes = vec![
            ("saved".into(), Some(ongoing.clone())),
            ("conflict".into(), Some(Task::ready(false).shared())),
            ("read-only".into(), None),
        ];
        assert_eq!(
            failed_writes(writes).now_or_never().unwrap(),
            ["conflict", "read-only"]
        );
        assert!(ongoing.now_or_never().unwrap());
    }
}
