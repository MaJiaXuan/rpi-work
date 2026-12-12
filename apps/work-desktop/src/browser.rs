//! Workbench webpage tabs backed by system web views.

use gpui::{
    AnyElement, App, ClipboardItem, Context, Corner, DismissEvent, Div, PromptButton, PromptLevel,
    Subscription, Task, Window, prelude::*, px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
};
use std::collections::HashSet;
use work_viewmodel::conversation::markdown::safe_href;

use super::{Shell, project_files::Tab};
use crate::icons::icon;

#[cfg(target_os = "macos")]
use mac::Surface;
#[cfg(not(target_os = "macos"))]
#[path = "browser_system.rs"]
mod system;
#[cfg(not(target_os = "macos"))]
use system::Surface;
#[cfg(target_os = "linux")]
pub(in crate::shell) use system::build_embedded_child;

#[path = "browser_interaction.rs"]
mod interaction;
pub(super) use interaction::{Interaction, Pending};

const CONSOLE_SCRIPT: &str = include_str!("browser_console.js");
const READ_CONSOLE: &str = "window.__workrpiReadConsoleErrors?.() ?? null";

#[path = "browser_profiles.rs"]
mod profiles;
use profiles::Profile;

#[path = "browser_profile_ui.rs"]
mod profile_ui;
use profile_ui::ProfileForm;
#[path = "browser_manager.rs"]
mod manager;
use manager::Manager;
pub(super) use manager::{MAX_TILES, tile_columns};

fn page_title(title: &str, url: Option<&str>) -> Option<String> {
    let title: String = title
        .split_whitespace()
        .flat_map(|word| word.chars().chain(std::iter::once(' ')))
        .filter(|character| !character.is_control())
        .take(160)
        .collect();
    if !title.trim().is_empty() {
        return Some(title.trim_end().to_owned());
    }
    let url = reqwest::Url::parse(url?).ok()?;
    Some(url.host_str()?.to_owned())
}

#[derive(Default)]
pub(super) struct Tabs {
    next_id: u64,
    items: Vec<(u64, Surface)>,
    pinned: HashSet<u64>,
    closed: Vec<(Profile, Option<String>)>,
    tab_menu: Option<Subscription>,
    named_profiles: Vec<(Profile, String)>,
    profile_form: Option<ProfileForm>,
    manager: Option<Manager>,
    removing: Option<Profile>,
    tiles: Vec<u64>,
    console: Option<ConsolePanel>,
    #[cfg(target_os = "linux")]
    gtk_events: Option<gpui::Task<()>>,
}

struct ConsolePanel {
    id: u64,
    url: Option<String>,
    request: Option<Task<()>>,
    result: Option<Result<Vec<String>, String>>,
}

#[derive(Clone, Copy)]
enum BrowserTabAction {
    New(Profile),
    CreateProfile,
    ManageProfiles,
    CopyLink(u64),
    Pin(u64),
    Reopen,
    Close(u64),
    Others(u64),
    Right(u64),
    All,
}

impl Tabs {
    pub(super) fn restore_composer_focus(&self) {
        for (_, surface) in &self.items {
            surface.restore_focus();
        }
    }

    pub(super) fn hide_inactive(
        &self,
        active: Option<u64>,
        window: &Window,
        cx: &mut Context<Shell>,
    ) {
        for (id, surface) in &self.items {
            if !active.is_some_and(|selected| self.visible_in_layout(selected, *id)) {
                let surface = surface.clone();
                window.defer(cx, move |_, _| surface.hide());
            }
        }
    }
}

impl Shell {
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn bind_browser_keys(cx: &mut App) {
        use gpui::KeyBinding;
        use gpui_component::input::{Copy, Cut, Paste, Redo};

        // Input already binds Ctrl+A/C/X/V/Z/Y. Keep the alternate keys local to the address bar.
        let context = Some("BrowserAddress > Input");
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-z", Redo, context),
            KeyBinding::new("ctrl-insert", Copy, context),
            KeyBinding::new("shift-insert", Paste, context),
            KeyBinding::new("shift-delete", Cut, context),
        ]);
    }

    pub(super) fn selected_browser_tab(&self) -> Option<u64> {
        self.files
            .tab
            .browser_id()
            .filter(|_| self.plugin_ui.inspector.is_none())
    }

    pub(super) fn toggle_browser_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.exit_immersive(window);
        let drawer = self.inspector_uses_drawer(f32::from(window.viewport_size().width));
        self.sync_inspector_layout(drawer);
        if self.selected_browser_tab().is_some()
            && (self.layout.overlay == Some(super::Overlay::Inspector)
                || self.desktop_inspector_open())
        {
            self.close_inspector_panel(window);
        } else {
            self.reveal_inspector(window);
            self.open_browser_from_search(window, cx);
        }
        cx.notify();
    }

    pub(super) fn browser_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let menu_shell = cx.entity().downgrade();
        let profile_shell = menu_shell.clone();
        gpui::div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .children(self.browser.items.iter().map(|(id, surface)| {
                let id = *id;
                let tab = Tab::Browser(id);
                let title = page_title(&surface.title(), surface.current_url().as_deref())
                    .unwrap_or_else(|| self.tr("新网页", "New Webpage").to_owned());
                let profile = self.browser_profile_name(surface.profile());
                let shell = cx.entity().downgrade();
                let keyboard = self.project_keyboard_enabled();
                let pinned = self.browser.pinned.contains(&id);
                gpui::div()
                    .id(("browser-tab-menu", id))
                    .flex()
                    .flex_none()
                    .items_center()
                    .rounded(px(7.0))
                    .when(self.selected_browser_tab() == Some(id), |row| {
                        row.bg(palette.subtle)
                    })
                    .child(
                        self.navigation_control(self.button(("browser-tab", id), ""), keyboard)
                            .gap(px(5.0))
                            .child(
                                icon(if pinned { "pin" } else { "globe" }, 13.0, palette.muted)
                                    .flex_none(),
                            )
                            .child(
                                self.text(format!("{profile} · {title}"), 12.0, palette.text)
                                    .max_w(px(150.0))
                                    .truncate(),
                            )
                            .when(self.browser.tab_menu.is_none(), |button| {
                                self.navigation_tooltip(button, title.clone())
                            })
                            .on_click(
                                cx.listener(move |shell, _, _, cx| shell.show_project_tab(tab, cx)),
                            ),
                    )
                    .child(
                        self.navigation_control(
                            self.button(("close-browser-tab", id), "")
                                .w(px(24.0))
                                .px_0()
                                .child(icon("x", 14.0, palette.muted)),
                            keyboard,
                        )
                        .when(self.browser.tab_menu.is_none(), |button| {
                            self.navigation_tooltip(
                                button,
                                format!("{} · {title}", self.tr("关闭网页", "Close Webpage")),
                            )
                        })
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                shell.close_browser_tab(id, window, cx);
                            },
                        )),
                    )
                    .context_menu(move |menu, _, cx| {
                        Self::browser_tab_menu(menu, Some(id), &shell, cx)
                    })
            }))
            .child(
                self.navigation_tooltip(
                    self.navigation_control(
                        self.icon_button("add-browser-tab", "plus", 24.0),
                        self.project_keyboard_enabled(),
                    ),
                    self.tr("新建个人网页", "New Personal Tab"),
                )
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.add_browser_tab(None, window, cx);
                }))
                .context_menu(move |menu, _, cx| {
                    Self::browser_tab_menu(menu, None, &menu_shell, cx)
                }),
            )
            .child(
                Button::new("browser-profile-menu")
                    .label("▾")
                    .tooltip(self.tr("选择网页账号容器", "Choose Browser Profile"))
                    .ghost()
                    .xsmall()
                    .compact()
                    .tab_stop(self.project_keyboard_enabled())
                    .dropdown_menu_with_anchor(Corner::TopRight, move |menu, _, cx| {
                        Self::browser_tab_menu(menu, None, &profile_shell, cx)
                    }),
            )
            .relative()
            .when_some(self.browser.profile_form.as_ref(), |bar, form| {
                bar.child(self.browser_profile_editor(form, cx))
            })
    }

    fn watch_browser_tab_menu(&mut self, menu: &gpui::Entity<PopupMenu>, cx: &mut Context<Self>) {
        self.browser.tab_menu = Some(cx.subscribe(menu, |shell, _, _: &DismissEvent, cx| {
            shell.browser.tab_menu = None;
            cx.notify();
        }));
        cx.notify();
    }

    fn browser_tab_menu(
        menu: PopupMenu,
        id: Option<u64>,
        shell: &gpui::WeakEntity<Self>,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(shell) = shell
            .upgrade()
            .filter(|s| s.read(cx).project_keyboard_enabled())
        else {
            return menu;
        };
        let view = cx.entity();
        shell.update(cx, |shell, cx| {
            shell.watch_browser_tab_menu(&view, cx);
            shell.build_browser_tab_menu(menu, id, cx.entity().downgrade())
        })
    }

    fn build_browser_tab_menu(
        &mut self,
        mut menu: PopupMenu,
        id: Option<u64>,
        shell: gpui::WeakEntity<Self>,
    ) -> PopupMenu {
        let mut actions = Vec::new();
        if let Some(id) = id {
            let pinned = self.browser.pinned.contains(&id);
            actions.extend(
                [
                    (
                        BrowserTabAction::CopyLink(id),
                        self.tr("复制网页链接", "Copy Page Link"),
                        self.browser_link(id).is_some(),
                    ),
                    (
                        BrowserTabAction::Pin(id),
                        if pinned {
                            self.tr("取消固定", "Unpin Tab")
                        } else {
                            self.tr("固定标签", "Pin Tab")
                        },
                        true,
                    ),
                    (
                        BrowserTabAction::Close(id),
                        self.tr("关闭当前", "Close Tab"),
                        true,
                    ),
                    (
                        BrowserTabAction::Others(id),
                        self.tr("关闭其他", "Close Other Tabs"),
                        !self
                            .browser_bulk_targets(BrowserTabAction::Others(id))
                            .is_empty(),
                    ),
                    (
                        BrowserTabAction::Right(id),
                        self.tr("关闭右侧", "Close Tabs to the Right"),
                        !self
                            .browser_bulk_targets(BrowserTabAction::Right(id))
                            .is_empty(),
                    ),
                    (
                        BrowserTabAction::All,
                        self.tr("关闭全部", "Close All Tabs"),
                        !self.browser_bulk_targets(BrowserTabAction::All).is_empty(),
                    ),
                ]
                .map(|(action, label, enabled)| (action, label.to_owned(), enabled)),
            );
        }
        if id.is_none() {
            actions.push((
                BrowserTabAction::New(Profile::Personal),
                self.tr("新建个人网页", "New Personal Tab").to_owned(),
                true,
            ));
            let available = Profile::Work.check();
            actions.push((
                BrowserTabAction::New(Profile::Work),
                available
                    .err()
                    .unwrap_or(self.tr("新建工作网页", "New Work Tab"))
                    .to_owned(),
                available.is_ok(),
            ));
            actions.push((
                BrowserTabAction::CreateProfile,
                self.tr("创建命名容器…", "Create Named Container…")
                    .to_owned(),
                available.is_ok(),
            ));
            actions.push((
                BrowserTabAction::ManageProfiles,
                self.tr("管理容器与并排查看…", "Manage and Tile Containers…")
                    .to_owned(),
                available.is_ok(),
            ));
            match self.refresh_browser_profiles() {
                Ok(()) => {
                    actions.extend(self.browser.named_profiles.iter().map(|(profile, name)| {
                        (
                            BrowserTabAction::New(*profile),
                            name.clone(),
                            available.is_ok(),
                        )
                    }))
                }
                Err(error) => {
                    let label = self.tr("无法读取容器列表", "Could not read saved containers");
                    menu =
                        menu.item(PopupMenuItem::new(format!("{label} · {error}")).disabled(true));
                }
            }
            menu = menu.scrollable(true);
        }
        actions.push((
            BrowserTabAction::Reopen,
            self.tr("重新打开已关闭的网页", "Reopen Closed Webpage")
                .to_owned(),
            !self.browser.closed.is_empty(),
        ));
        for (action, label, enabled) in actions {
            let shell = shell.clone();
            menu = menu.item(PopupMenuItem::new(label).disabled(!enabled).on_click(
                move |_, window, cx| {
                    let shell = shell.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = shell.update(cx, |shell, cx| {
                            shell.run_browser_tab_action(action, window, cx)
                        });
                    });
                },
            ));
        }
        menu
    }

    fn browser_bulk_targets(&self, action: BrowserTabAction) -> Vec<u64> {
        let right = match action {
            BrowserTabAction::Right(anchor) => self
                .browser
                .items
                .iter()
                .position(|(id, _)| *id == anchor)
                .map(|index| index + 1)
                .unwrap_or(self.browser.items.len()),
            _ => 0,
        };
        self.browser
            .items
            .iter()
            .skip(right)
            .filter_map(|(id, _)| {
                (!self.browser.pinned.contains(id)
                    && !matches!(action, BrowserTabAction::Others(anchor) if anchor == *id))
                .then_some(*id)
            })
            .collect()
    }

    fn run_browser_tab_action(
        &mut self,
        action: BrowserTabAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            BrowserTabAction::CreateProfile => self.start_browser_profile_form(window, cx),
            BrowserTabAction::ManageProfiles => self.start_browser_manager(window, cx),
            BrowserTabAction::New(profile) => {
                if let Err(error) = self.open_browser_profile(None, &profile.id(), window, cx) {
                    self.browser_open_error(&error, window, cx);
                }
            }
            BrowserTabAction::CopyLink(id) => self.copy_browser_link(id, cx),
            BrowserTabAction::Pin(id) => {
                if self.browser.items.iter().any(|(key, _)| *key == id)
                    && !self.browser.pinned.remove(&id)
                {
                    self.browser.pinned.insert(id);
                }
                cx.notify();
            }
            BrowserTabAction::Reopen => {
                if let Some((profile, url)) = self.browser.closed.last().cloned() {
                    match self.open_browser_profile(url, &profile.id(), window, cx) {
                        Ok(_) => {
                            self.browser.closed.pop();
                        }
                        Err(error) => self.browser_open_error(&error, window, cx),
                    }
                }
            }
            BrowserTabAction::Close(id) => {
                self.close_browser_tab(id, window, cx);
            }
            _ => {
                for id in self.browser_bulk_targets(action) {
                    self.close_browser_tab(id, window, cx);
                }
            }
        }
    }

    pub(super) fn browser_console_control(
        &self,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let id = self.selected_browser_tab()?;
        #[cfg(not(target_os = "macos"))]
        if !system::can_embed() {
            return None;
        }
        let open = self
            .browser
            .console
            .as_ref()
            .is_some_and(|panel| panel.id == id);
        Some(
            self.navigation_tooltip(
                self.navigation_control(
                    self.icon_button("browser-console", "terminal-square", 26.0),
                    self.project_keyboard_enabled(),
                )
                .when(open, |button| button.bg(self.palette.subtle)),
                self.tr("控制台错误", "Console Errors"),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                if open {
                    shell.browser.console = None;
                    cx.notify();
                } else {
                    shell.refresh_browser_console(id, window, cx);
                }
            })),
        )
    }

    fn refresh_browser_console(&mut self, id: u64, window: &Window, cx: &mut Context<Self>) {
        let mut panel = ConsolePanel {
            id,
            url: self.tool_surface(id).ok().and_then(Surface::current_url),
            request: None,
            result: None,
        };
        match self.browser_interaction(id, Interaction::ConsoleErrors, window) {
            Err(error) => panel.result = Some(Err(error)),
            Ok(pending) => {
                let timeout = cx
                    .background_executor()
                    .timer(desktop_tools_protocol::TIMEOUT);
                panel.request = Some(cx.spawn(async move |this, cx| {
                    let result =
                        match futures_util::future::select(Box::pin(pending.finish()), timeout)
                            .await
                        {
                            futures_util::future::Either::Left((result, _)) => result,
                            futures_util::future::Either::Right(_) => {
                                Err("Browser operation timed out".into())
                            }
                        };
                    let result = result.map(|value| {
                        value["errors"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|entry| {
                                Some(format!(
                                    "{} · {}",
                                    entry["kind"].as_str()?,
                                    entry["message"].as_str()?
                                ))
                            })
                            .collect()
                    });
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(panel) = shell
                            .browser
                            .console
                            .as_mut()
                            .filter(|panel| panel.id == id)
                        {
                            panel.request = None;
                            panel.result = Some(result);
                            cx.notify();
                        }
                    });
                }));
            }
        }
        self.browser.console = Some(panel);
        cx.notify();
    }

    fn browser_console_panel(&self, id: u64, cx: &Context<Self>) -> Option<Div> {
        let panel = self
            .browser
            .console
            .as_ref()
            .filter(|panel| panel.id == id)?;
        let palette = self.palette;
        let changed = self.tool_surface(id).ok().and_then(Surface::current_url) != panel.url;
        let entries = panel
            .result
            .as_ref()
            .filter(|_| !changed)
            .and_then(|result| result.as_ref().ok());
        let status = match &panel.result {
            _ if changed => Some(self.tr(
                "网页地址已变化，请刷新错误列表。",
                "The page address changed. Refresh to read its errors.",
            )),
            None => Some(self.tr("正在读取控制台…", "Reading console…")),
            Some(Err(error)) => Some(error.as_str()),
            Some(Ok(entries)) if entries.is_empty() => Some(self.tr(
                "当前页面没有记录到错误。",
                "No recorded errors on this page.",
            )),
            _ => None,
        };
        let revision = self.navigation_revision;
        Some(
            gpui::div()
                .flex()
                .flex_col()
                .flex_none()
                .max_h(px(190.0))
                .border_t_1()
                .border_color(palette.line)
                .child(
                    gpui::div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .child(
                            self.text(self.tr("控制台错误", "Console Errors"), 12.0, palette.text)
                                .flex_1(),
                        )
                        .child(
                            self.navigation_tooltip(
                                self.icon_button("refresh-browser-console", "refresh-cw", 24.0),
                                self.tr("刷新", "Refresh"),
                            )
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    shell.refresh_browser_console(id, window, cx)
                                },
                            )),
                        )
                        .when_some(
                            entries.filter(|entries| !entries.is_empty()),
                            |bar, entries| {
                                let text = entries.join("\n");
                                bar.child(
                                    self.button(
                                        "copy-all-browser-errors",
                                        self.tr("复制全部", "Copy All"),
                                    )
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                text.clone(),
                                            ))
                                        },
                                    ),
                                )
                            },
                        )
                        .child(
                            self.navigation_tooltip(
                                self.icon_button("close-browser-console", "x", 24.0),
                                self.tr("关闭", "Close"),
                            )
                            .on_click(cx.listener(
                                |shell, _, _, cx| {
                                    shell.browser.console = None;
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .when_some(status, |body, status| {
                    body.child(
                        self.text(status.to_owned(), 12.0, palette.muted)
                            .px_2()
                            .py_1(),
                    )
                })
                .when_some(entries, |body, entries| {
                    body.child(
                        gpui::div()
                            .id("browser-console-entries")
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(entries.iter().enumerate().map(|(index, text)| {
                                let copy = text.clone();
                                let draft = text.clone();
                                gpui::div()
                                    .flex()
                                    .gap_2()
                                    .items_start()
                                    .px_2()
                                    .py_1()
                                    .border_t_1()
                                    .border_color(palette.line)
                                    .child(
                                        self.text(text.clone(), 11.0, palette.text)
                                            .flex_1()
                                            .min_w_0()
                                            .whitespace_normal(),
                                    )
                                    .child(
                                        self.navigation_tooltip(
                                            self.button(("copy-browser-error", index), "")
                                                .child(icon("copy", 13.0, palette.muted)),
                                            self.tr("复制此错误", "Copy Error"),
                                        )
                                        .on_click(
                                            move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy.clone(),
                                                ))
                                            },
                                        ),
                                    )
                                    .when(self.session.is_some() && self.project.is_some(), |row| {
                                        row.child(
                                            self.navigation_tooltip(
                                                self.button(("draft-browser-error", index), "")
                                                    .child(icon("plus", 13.0, palette.muted)),
                                                self.tr("添加到会话草稿", "Add to Draft"),
                                            )
                                            .on_click(
                                                cx.listener(move |shell, _, _, cx| {
                                                    if shell.navigation_revision == revision
                                                        && shell.selected_browser_tab() == Some(id)
                                                        && shell.append_plugin_draft(&draft, cx)
                                                    {
                                                        cx.notify();
                                                    }
                                                }),
                                            ),
                                        )
                                    })
                            })),
                    )
                }),
        )
    }

    fn browser_link(&self, id: u64) -> Option<String> {
        self.tool_surface(id).ok()?.current_url()
    }

    fn copy_browser_link(&mut self, id: u64, cx: &mut Context<Self>) {
        let message = if let Some(url) = self.browser_link(id) {
            cx.write_to_clipboard(ClipboardItem::new_string(url));
            self.tr("已复制网页链接。", "Page link copied.")
        } else {
            self.tr("此标签没有可复制的网址。", "No URL to copy for this tab.")
        };
        self.show_workbench_notice(message, std::time::Duration::from_secs(2), cx);
    }

    pub(super) fn browser_copy_control(&self, cx: &Context<Self>) -> Option<gpui::Stateful<Div>> {
        let id = self.selected_browser_tab()?;
        self.browser_link(id)?;
        Some(
            self.navigation_tooltip(
                self.navigation_control(
                    self.icon_button("copy-browser-link", "copy", 26.0),
                    self.project_keyboard_enabled(),
                ),
                self.tr("复制当前网页链接", "Copy Current Page Link"),
            )
            .on_click(cx.listener(move |shell, _, _, cx| shell.copy_browser_link(id, cx))),
        )
    }

    pub(super) fn close_browser_tab(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self.browser.items.iter().position(|(key, _)| *key == id) else {
            return false;
        };
        let (_, surface) = self.browser.items.remove(index);
        self.browser.pinned.remove(&id);
        let tiled = self.browser.tiles.contains(&id);
        self.browser.tiles.retain(|key| *key != id);
        self.browser
            .closed
            .push((surface.profile(), surface.current_url()));
        if self.browser.closed.len() > 30 {
            self.browser.closed.remove(0);
        }
        if self
            .browser
            .console
            .as_ref()
            .is_some_and(|panel| panel.id == id)
        {
            self.browser.console = None;
        }
        window.defer(cx, move |_, _| drop(surface));
        if self.files.tab == Tab::Browser(id) {
            let next = self
                .browser
                .items
                .get(index)
                .or_else(|| self.browser.items.last());
            self.files.tab = if tiled && !self.browser.tiles.is_empty() {
                Tab::Browser(self.browser.tiles[0])
            } else {
                next.map_or(Tab::Files, |(id, _)| Tab::Browser(*id))
            };
            self.reset_project_files(cx);
        }
        if self.browser.tiles.len() < 2 {
            self.browser.tiles.clear();
        }
        self.layout.inspector_focus.focus(window);
        cx.notify();
        true
    }

    pub(super) fn browser_ids(&self) -> Vec<u64> {
        self.browser.items.iter().map(|(id, _)| *id).collect()
    }
    pub(super) fn browser_history(&self, id: u64, forward: bool) -> bool {
        self.browser
            .items
            .iter()
            .find(|(key, _)| *key == id)
            .is_some_and(|(_, s)| s.history(forward))
    }
    pub(super) fn desktop_navigate(
        &self,
        id: u64,
        url: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((_, surface)) = self.browser.items.iter().find(|(key, _)| *key == id) else {
            return false;
        };
        #[cfg(target_os = "macos")]
        surface.navigate(&url);
        #[cfg(not(target_os = "macos"))]
        {
            surface
                .address
                .update(cx, |input, cx| input.set_value(url.clone(), _window, cx));
            surface.navigate(url);
        }
        cx.notify();
        true
    }
    fn tool_surface(&self, id: u64) -> Result<&Surface, String> {
        self.browser
            .items
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, s)| s)
            .ok_or_else(|| "Unknown browser tab".into())
    }

    pub(super) fn focus_browser_page(&self, id: u64) -> Result<(), String> {
        self.tool_surface(id)?.focus_page()
    }

    pub(super) fn browser_interaction(
        &self,
        id: u64,
        action: Interaction,
        window: &Window,
    ) -> Result<Pending, String> {
        self.check_visible_browser(id, window)?;
        Pending::start(self.tool_surface(id)?, id, action)
    }

    pub(super) fn check_visible_browser(&self, id: u64, window: &Window) -> Result<(), String> {
        let visible = if self.inspector_uses_drawer(f32::from(window.viewport_size().width)) {
            self.layout.overlay == Some(super::Overlay::Inspector)
        } else {
            self.desktop_inspector_open()
        };
        if self.selected_browser_tab() != Some(id)
            || !(visible || self.layout.inspector_fullscreen)
            || self.layout.immersive
            || !self.browser_surface_available()
        {
            return Err("Select and reveal this browser tab first".into());
        }
        Ok(())
    }

    pub(super) fn set_browser_viewport(
        &self,
        id: u64,
        mobile: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.tool_surface(id)?.set_mobile(mobile)?;
        cx.notify();
        Ok(())
    }

    pub(super) fn browser_external(&self, id: u64, cx: &mut Context<Self>) -> Result<(), String> {
        let surface = self.tool_surface(id)?;
        #[cfg(target_os = "macos")]
        {
            let _ = cx;
            if !surface.open_external() {
                return Err("No HTTP(S) page could be opened externally".into());
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let url = surface
                .external_url(None)
                .ok_or("No navigated HTTP(S) page")?;
            cx.open_url(&url);
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn set_browser_annotation(
        &self,
        id: u64,
        enabled: bool,
        window: &Window,
    ) -> Result<(), String> {
        if enabled {
            self.check_visible_browser(id, window)?;
        }
        if self
            .tool_surface(id)?
            .set_annotation(enabled, self.navigation_revision)
        {
            Ok(())
        } else {
            Err("Select a loaded webpage in the current session to start annotation".into())
        }
    }

    pub(super) fn reload_browser_tab(&self, id: u64) -> bool {
        self.browser
            .items
            .iter()
            .find(|(key, _)| *key == id)
            .is_some_and(|(_, surface)| surface.reload())
    }

    pub(super) fn open_browser_from_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self
            .files
            .tab
            .browser_id()
            .or_else(|| self.browser.items.last().map(|(id, _)| *id))
        {
            self.show_project_tab(Tab::Browser(id), cx);
        } else {
            self.add_browser_tab(None, window, cx);
        }
    }

    pub(super) fn open_message_link(url: &str, window: &mut Window, cx: &mut App) {
        let Some(url) = safe_href(url) else { return };
        #[cfg(not(target_os = "macos"))]
        if !system::can_embed() {
            cx.open_url(&url);
            return;
        }
        let shell = window
            .root::<gpui_component::Root>()
            .flatten()
            .and_then(|root| crate::workbench(root.read(cx), cx));
        if let Some(shell) = shell {
            shell.update(cx, |shell, cx| {
                shell.add_browser_tab(Some(url), window, cx);
                cx.notify();
            });
        } else {
            cx.open_url(&url);
        }
    }

    pub(super) fn browser_profile(&self, id: u64) -> Option<String> {
        Some(self.tool_surface(id).ok()?.profile().id())
    }

    pub(super) fn browser_profiles(&self) -> Result<Vec<(String, String)>, String> {
        let mut entries = vec![(
            Profile::Personal.id(),
            self.browser_profile_name(Profile::Personal),
        )];
        if Profile::Work.check().is_ok() {
            entries.push((Profile::Work.id(), self.browser_profile_name(Profile::Work)));
            entries.extend(
                profiles::list()?
                    .into_iter()
                    .map(|(profile, name)| (profile.id(), name)),
            );
        }
        Ok(entries)
    }

    pub(super) fn create_browser_profile(
        &mut self,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Result<(String, String), String> {
        Profile::Work.check()?;
        if let Some(profile) = self.browser.removing
            && self.browser_profile_name(profile) == name.trim()
        {
            return Err(profiles::BUSY.into());
        }
        let (profile, name) = profiles::create(name)?;
        self.refresh_browser_profiles()?;
        cx.notify();
        Ok((profile.id(), name))
    }

    fn refresh_browser_profiles(&mut self) -> Result<(), String> {
        self.browser.named_profiles = profiles::list()?;
        Ok(())
    }

    fn browser_profile_name(&self, profile: Profile) -> String {
        match profile {
            Profile::Personal => self.tr("个人", "Personal").to_owned(),
            Profile::Work => self.tr("工作", "Work").to_owned(),
            Profile::Named(_) => self
                .browser
                .named_profiles
                .iter()
                .find(|(p, _)| *p == profile)
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| profile.id()),
        }
    }

    fn browser_open_error(&self, error: &str, window: &mut Window, cx: &mut Context<Self>) {
        let _answer = window.prompt(
            PromptLevel::Warning,
            self.tr("无法打开网页容器", "Could not open browser profile"),
            Some(error),
            &[PromptButton::ok(self.tr("确定", "OK"))],
            cx,
        );
    }

    pub(super) fn add_browser_tab(
        &mut self,
        url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) =
            self.open_browser_profile(url.clone(), &Profile::Personal.id(), window, cx)
        {
            if let Some(url) = url.and_then(|url| safe_href(&url)) {
                cx.open_url(&url);
            } else {
                self.browser_open_error(&error, window, cx);
            }
        }
    }

    pub(super) fn open_browser_profile(
        &mut self,
        url: Option<String>,
        profile: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        let profile = match profile {
            "default" => Profile::Personal,
            "work" => Profile::Work,
            id => {
                self.refresh_browser_profiles()?;
                self.browser
                    .named_profiles
                    .iter()
                    .find(|(profile, _)| profile.id() == id)
                    .map(|(profile, _)| *profile)
                    .ok_or("Unknown browser profile")?
            }
        };
        if self.browser.removing == Some(profile) {
            return Err(profiles::BUSY.into());
        }
        profile.check()?;
        self.create_browser_tab(url, profile, window, cx)
    }

    #[cfg(target_os = "macos")]
    fn create_browser_tab(
        &mut self,
        url: Option<String>,
        profile: Profile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        let (sender, mut events) = tokio::sync::mpsc::channel(8);
        let surface = mac::Surface::new(sender, profile)
            .ok_or("Could not create the selected WebKit data store")?;
        if let Some(url) = url {
            self.reveal_inspector(window);
            surface.navigate(&url);
        }
        self.browser.next_id += 1;
        let id = self.browser.next_id;
        self.browser.items.push((id, surface));
        self.show_project_tab(Tab::Browser(id), cx);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.recv().await {
                let _ = cx.update(|window, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        let Some(selected) = event else {
                            cx.notify();
                            return;
                        };
                        let visible = if shell
                            .inspector_uses_drawer(f32::from(window.viewport_size().width))
                        {
                            shell.layout.overlay == Some(super::Overlay::Inspector)
                        } else {
                            shell.desktop_inspector_open()
                        };
                        if (visible || shell.layout.inspector_fullscreen)
                            && !shell.layout.immersive
                            && !shell.search_input_open()
                            && !shell.session_context.open
                            && shell.browser_surface_available()
                            && shell.selected_browser_tab() == Some(id)
                            && shell.navigation_revision == selected.scope
                            && shell.runtime.frame.is_some()
                            && shell.session.is_some()
                        {
                            shell.open_page_comment(selected.location, window, cx);
                        }
                    });
                });
            }
        })
        .detach();
        Ok(id)
    }

    #[cfg(not(target_os = "macos"))]
    fn create_browser_tab(
        &mut self,
        url: Option<String>,
        profile: Profile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        use gpui_component::input::{InputEvent, InputState};
        if profile != Profile::Personal {
            system::prepare_profile(profile)?;
        }
        let placeholder = self.tr("输入 HTTP(S) 地址", "Enter an HTTP(S) address");
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        self.browser.next_id += 1;
        let id = self.browser.next_id;
        let address_events = cx.subscribe(&address, move |shell, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { secondary: false }) {
                shell.navigate_browser(id, cx);
            }
        });
        let (changed, mut events) = tokio::sync::mpsc::channel(1);
        self.browser.items.push((
            id,
            Surface::new(profile, address.clone(), address_events, changed),
        ));
        cx.spawn(async move |this, cx| {
            while events.recv().await.is_some() {
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        self.show_project_tab(Tab::Browser(id), cx);
        if let Some(url) = url {
            self.reveal_inspector(window);
            address.update(cx, |input, cx| input.set_value(url, window, cx));
            self.navigate_browser(id, cx);
        } else {
            address.update(cx, |input, cx| input.focus(window, cx));
        }
        Ok(id)
    }

    #[cfg(not(target_os = "macos"))]
    fn navigate_browser(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some((_, surface)) = self.browser.items.iter().find(|(key, _)| *key == id) else {
            return;
        };
        if let Some(url) = safe_href(surface.address.read(cx).value().trim()) {
            if !system::can_embed() {
                if surface.profile() != Profile::Personal {
                    surface.hide();
                    surface.set_notice(Some(
                        self.tr(
                            "隔离容器需要内嵌浏览器。",
                            "Isolated profiles require an embedded browser.",
                        )
                        .into(),
                    ));
                    cx.notify();
                    return;
                }
                cx.open_url(&url);
                surface.navigate(url);
                cx.notify();
                return;
            }
            surface.navigate(url);
            #[cfg(target_os = "linux")]
            self.ensure_gtk_events(cx);
        } else {
            surface.hide();
            surface.set_notice(Some(
                self.tr(
                    "请输入完整的 HTTP(S) 地址。",
                    "Enter a complete HTTP(S) address.",
                )
                .into(),
            ));
        }
        cx.notify();
    }

    #[cfg(target_os = "linux")]
    pub(in crate::shell) fn ensure_gtk_events(&mut self, cx: &mut Context<Self>) {
        if self.browser.gtk_events.is_some() {
            return;
        }
        let timer = cx.background_executor().clone();
        self.browser.gtk_events = Some(cx.spawn(async move |_, _| {
            loop {
                timer.timer(std::time::Duration::from_millis(16)).await;
                if gtk::is_initialized_main_thread() {
                    for _ in 0..32 {
                        if !gtk::events_pending() {
                            break;
                        }
                        gtk::main_iteration_do(false);
                    }
                }
            }
        }));
    }

    pub(super) fn browser_surface_available(&self) -> bool {
        self.project_keyboard_enabled()
            && self.browser.tab_menu.is_none()
            && self.browser.profile_form.is_none()
            && self.browser.manager.is_none()
            && !self.composer.config.menu_open()
            && !self.plugin_ui.inspector_menu
            && !self.plugin_ui.view_menu
            && !self.node_share.is_background()
    }

    pub(super) fn browser_contents(&self, id: u64, cx: &Context<Self>) -> AnyElement {
        if !self.browser_surface_available() {
            return gpui::div().flex_1().into_any_element();
        }
        if self.browser.tiles.contains(&id) {
            return self.tiled_browser_contents(id, cx);
        }
        self.browser_page(id, cx)
    }

    fn browser_page(&self, id: u64, cx: &Context<Self>) -> AnyElement {
        let Some((_, surface)) = self.browser.items.iter().find(|(key, _)| *key == id) else {
            return gpui::div().into_any_element();
        };
        #[cfg(not(target_os = "macos"))]
        let page = self.system_browser_contents(id, surface, cx);
        #[cfg(target_os = "macos")]
        let page = {
            let dark = self.dark;
            let scope = self.navigation_revision;
            let annotatable = self.runtime.frame.is_some()
                && self.session.is_some()
                && self.selected_browser_tab() == Some(id);
            let surface = surface.clone();
            gpui::canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    // AppKit responder changes run after the GPUI element tree has been drawn.
                    window.defer(cx, move |window, _| {
                        surface.mount(window, bounds, dark, scope, annotatable)
                    });
                },
            )
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .into_any_element()
        };
        gpui::div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(page)
            .when(self.selected_browser_tab() == Some(id), |page| {
                page.children(self.browser_console_panel(id, cx))
            })
            .into_any_element()
    }

    #[cfg(not(target_os = "macos"))]
    fn system_browser_contents(
        &self,
        id: u64,
        surface: &Surface,
        cx: &Context<Self>,
    ) -> AnyElement {
        use gpui_component::input::Input;
        let address = surface.address.clone();
        let external = surface.clone();
        let mobile = surface.mobile();
        let preview = surface.clone();
        let notice = surface.notice().or_else(|| {
            (!system::can_embed()).then(|| {
                if surface.profile() == Profile::Personal {
                    self.tr(
                        "此会话中的网页在默认浏览器中打开。",
                        "Webpages open in the default browser in this session.",
                    )
                } else {
                    self.tr(
                        "隔离容器需要内嵌浏览器。",
                        "Isolated profiles require an embedded browser.",
                    )
                }
                .into()
            })
        });
        let failure = if surface.profile() != Profile::Personal {
            self.tr(
                "无法在此容器中显示此页。",
                "Could not show this page in the selected profile.",
            )
        } else {
            self.tr(
                "无法在右栏显示。可以用默认浏览器打开。",
                "Could not show the page here. You can open it in your default browser.",
            )
        };
        let palette = self.palette;
        let keyboard = self.project_keyboard_enabled();
        let control = |key, glyph, label| {
            self.navigation_tooltip(
                self.navigation_control(self.icon_button(key, glyph, 26.0), keyboard),
                label,
            )
        };
        gpui::div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                gpui::div()
                    .id(("webpage-address", id))
                    .flex()
                    .flex_none()
                    .items_center()
                    .flex_wrap()
                    .gap(px(3.0))
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(palette.line)
                    .when(system::can_embed(), |bar| {
                        bar.child(
                            control("web-back", "chevron-left", self.tr("后退", "Back")).on_click(
                                cx.listener(move |shell, _, _, _| {
                                    shell.browser_history(id, false);
                                }),
                            ),
                        )
                        .child(
                            control("web-forward", "chevron-right", self.tr("前进", "Forward"))
                                .on_click(cx.listener(move |shell, _, _, _| {
                                    shell.browser_history(id, true);
                                })),
                        )
                        .child(
                            control(
                                "web-reload",
                                "refresh-cw",
                                self.tr("刷新网页", "Reload Page"),
                            )
                            .on_click(cx.listener(
                                move |shell, _, _, _| {
                                    shell.reload_browser_tab(id);
                                },
                            )),
                        )
                    })
                    .child(
                        gpui::div()
                            .id("browser-address-input")
                            .key_context("BrowserAddress")
                            .flex_1()
                            .min_w(px(92.0))
                            .child(Input::new(&address)),
                    )
                    .when(system::can_embed(), |bar| {
                        let mode = if mobile {
                            self.tr("切换到自适应视口", "Use Full Width")
                        } else {
                            self.tr("切换到移动视口", "Use Mobile Width")
                        };
                        bar.child(
                            control(
                                "preview-webpage",
                                "arrow-right",
                                self.tr("打开地址", "Go to Address"),
                            )
                            .on_click(
                                cx.listener(move |shell, _, _, cx| shell.navigate_browser(id, cx)),
                            ),
                        )
                        .child(
                            control("web-viewport", "smartphone", mode)
                                .when(mobile, |button| button.bg(palette.subtle))
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    let _ = shell.set_browser_viewport(id, !mobile, cx);
                                })),
                        )
                    })
                    .child(
                        control(
                            "open-webpage-externally",
                            "arrow-up-right",
                            self.tr("在默认浏览器中打开", "Open in Default Browser"),
                        )
                        .on_click(move |_, _, cx| {
                            let entered = external.address.read(cx).value();
                            let url = external.external_url(Some(entered.as_ref()));
                            if let Some(url) = url {
                                cx.open_url(&url);
                            }
                        }),
                    ),
            )
            .child(if let Some(notice) = notice {
                gpui::div()
                    .p_3()
                    .text_size(px(12.))
                    .text_color(palette.muted)
                    .child(notice)
                    .into_any_element()
            } else {
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        window.defer(cx, move |window, _| preview.mount(window, bounds, failure));
                    },
                )
                .flex_1()
                .min_h_0()
                .w_full()
                .into_any_element()
            })
            .into_any_element()
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::Profile;
    use std::{
        ffi::{CStr, CString, c_char, c_void},
        ptr::NonNull,
        rc::Rc,
    };
    use tokio::sync::mpsc::Sender;

    use gpui::{Bounds, Pixels, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    type Completion = unsafe extern "C" fn(*mut c_void, bool, *const u8, usize);
    unsafe extern "C" {
        fn work_browser_supports_work_profile() -> bool;
        fn work_browser_create_profile(
            context: *const c_void,
            callback: unsafe extern "C" fn(*const c_void, u64, *const c_char),
            console_script: *const c_char,
            store_uuid: *const c_char,
        ) -> *mut c_void;
        fn work_browser_metadata(
            view: *mut c_void,
            title: bool,
            buffer: *mut u8,
            capacity: usize,
        ) -> usize;
        fn work_browser_page_operation(
            view: *mut c_void,
            script: *const c_char,
            context: *mut c_void,
            done: Completion,
        );
        fn work_browser_console(
            view: *mut c_void,
            script: *const c_char,
            context: *mut c_void,
            done: Completion,
        );
        fn work_browser_mount(
            view: *mut c_void,
            parent: *mut c_void,
            x: f64,
            y: f64,
            width: f64,
            height: f64,
            dark: bool,
            scope: u64,
            annotatable: bool,
        );
        fn work_browser_navigate(view: *mut c_void, url: *const c_char);
        fn work_browser_history(view: *mut c_void, forward: bool) -> bool;
        fn work_browser_reload(view: *mut c_void) -> bool;
        fn work_browser_set_mobile(view: *mut c_void, mobile: bool);
        fn work_browser_annotation(view: *mut c_void, enabled: bool, scope: u64) -> bool;
        fn work_browser_open_external(view: *mut c_void) -> bool;
        fn work_browser_page_size(view: *mut c_void, width: *mut u32, height: *mut u32) -> bool;
        fn work_browser_snapshot(view: *mut c_void, context: *mut c_void, done: Completion);
        fn work_browser_gesture(
            view: *mut c_void,
            script: *const c_char,
            context: *mut c_void,
            done: Completion,
        );
        fn work_browser_focus_page(view: *mut c_void) -> bool;
        fn work_browser_restore_focus(view: *mut c_void);
        fn work_browser_hide(view: *mut c_void);
        fn work_browser_destroy(view: *mut c_void);
    }

    pub(super) struct Selection {
        pub(super) scope: u64,
        pub(super) location: String,
    }

    unsafe extern "C" fn selected(context: *const c_void, scope: u64, location: *const c_char) {
        // SAFETY: WorkBrowser borrows the boxed sender until destroy, and the string for this call only.
        let sender = unsafe { &*context.cast::<Sender<Option<Selection>>>() };
        if location.is_null() {
            let _ = sender.try_send(None);
            return;
        }
        let location = unsafe { CStr::from_ptr(location) };
        if let Ok(location) = location.to_str() {
            let _ = sender.try_send(Some(Selection {
                scope,
                location: location.to_owned(),
            }));
        }
    }

    unsafe extern "C" fn completed(
        context: *mut c_void,
        success: bool,
        bytes: *const u8,
        len: usize,
    ) {
        // Each native operation calls this once. The byte slice is borrowed for the callback only.
        let tx = unsafe { Box::from_raw(context.cast::<super::interaction::Sender>()) };
        let result = if !success {
            Err("The webpage could not complete the operation".to_owned())
        } else if len == 0 {
            Ok(Vec::new())
        } else if bytes.is_null() || len > 40 * 1024 * 1024 {
            Err("Invalid browser snapshot size".to_owned())
        } else {
            Ok(unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec())
        };
        let _ = tx.send(result);
    }

    pub(super) fn check_work_profile() -> Result<(), &'static str> {
        unsafe { work_browser_supports_work_profile() }
            .then_some(())
            .ok_or("Isolated browser profiles require macOS 14 or later")
    }

    #[derive(Clone)]
    pub(super) struct Surface(Rc<View>);

    struct View {
        native: NonNull<c_void>,
        profile: Profile,
        _sender: Box<Sender<Option<Selection>>>,
    }

    impl Surface {
        pub(super) fn new(sender: Sender<Option<Selection>>, profile: Profile) -> Option<Self> {
            let sender = Box::new(sender);
            let script = CString::new(super::CONSOLE_SCRIPT).ok()?;
            let store_uuid = match profile {
                Profile::Personal => None,
                _ => Some(CString::new(profile.store_uuid()?).ok()?),
            };
            // SAFETY: GPUI invokes the click handler on the AppKit main thread. The allocation
            // stays live until View::drop clears the native callback.
            let native = NonNull::new(unsafe {
                work_browser_create_profile(
                    std::ptr::from_ref(&*sender).cast(),
                    selected,
                    script.as_ptr(),
                    store_uuid
                        .as_ref()
                        .map_or(std::ptr::null(), |uuid| uuid.as_ptr()),
                )
            })?;
            Some(Self(Rc::new(View {
                native,
                profile,
                _sender: sender,
            })))
        }

        pub(super) fn profile(&self) -> Profile {
            self.0.profile
        }

        pub(super) fn mount(
            &self,
            window: &Window,
            bounds: Bounds<Pixels>,
            dark: bool,
            scope: u64,
            annotatable: bool,
        ) {
            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return;
            };
            let RawWindowHandle::AppKit(host) = handle.as_raw() else {
                return;
            };
            if bounds.size.width <= gpui::px(0.0) || bounds.size.height <= gpui::px(0.0) {
                self.hide();
                return;
            }
            // SAFETY: The handle borrows the NSView from this live GPUI window. The surface
            // is owned by the Rc and all AppKit access is on the main thread.
            unsafe {
                work_browser_mount(
                    self.0.native.as_ptr(),
                    host.ns_view.as_ptr(),
                    bounds.origin.x.into(),
                    bounds.origin.y.into(),
                    bounds.size.width.into(),
                    bounds.size.height.into(),
                    dark,
                    scope,
                    annotatable,
                );
            }
        }

        pub(super) fn set_mobile(&self, mobile: bool) -> Result<(), String> {
            unsafe { work_browser_set_mobile(self.0.native.as_ptr(), mobile) };
            Ok(())
        }
        pub(super) fn set_annotation(&self, enabled: bool, scope: u64) -> bool {
            unsafe { work_browser_annotation(self.0.native.as_ptr(), enabled, scope) }
        }
        pub(super) fn open_external(&self) -> bool {
            unsafe { work_browser_open_external(self.0.native.as_ptr()) }
        }
        pub(super) fn page_size(&self) -> Option<(u32, u32)> {
            let (mut w, mut h) = (0, 0);
            unsafe { work_browser_page_size(self.0.native.as_ptr(), &mut w, &mut h) }
                .then_some((w, h))
        }
        fn metadata(&self, title: bool, buffer: &mut [u8]) -> usize {
            // The live AppKit view copies UTF-8 bytes into this buffer on the main thread.
            unsafe {
                work_browser_metadata(
                    self.0.native.as_ptr(),
                    title,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                )
            }
        }

        pub(super) fn title(&self) -> String {
            let mut buffer = [0; 2048];
            let len = self.metadata(true, &mut buffer);
            String::from_utf8_lossy(&buffer[..len]).into_owned()
        }

        pub(super) fn current_url(&self) -> Option<String> {
            let mut buffer = [0; 8192];
            let len = self.metadata(false, &mut buffer);
            super::safe_href(std::str::from_utf8(&buffer[..len]).ok()?)
        }

        pub(super) fn page_operation(
            &self,
            script: &str,
            tx: super::interaction::Sender,
        ) -> Result<(), String> {
            let script = CString::new(script).map_err(|_| "Invalid page operation")?;
            unsafe {
                work_browser_page_operation(
                    self.0.native.as_ptr(),
                    script.as_ptr(),
                    Box::into_raw(Box::new(tx)).cast(),
                    completed,
                )
            };
            Ok(())
        }

        pub(super) fn console(&self, tx: super::interaction::Sender) -> Result<(), String> {
            let script = CString::new(super::READ_CONSOLE).map_err(|_| "Invalid console reader")?;
            unsafe {
                work_browser_console(
                    self.0.native.as_ptr(),
                    script.as_ptr(),
                    Box::into_raw(Box::new(tx)).cast(),
                    completed,
                )
            };
            Ok(())
        }

        pub(super) fn screenshot(&self, tx: super::interaction::Sender) -> Result<(), String> {
            unsafe {
                work_browser_snapshot(
                    self.0.native.as_ptr(),
                    Box::into_raw(Box::new(tx)).cast(),
                    completed,
                )
            };
            Ok(())
        }
        pub(super) fn gesture(
            &self,
            script: &str,
            tx: super::interaction::Sender,
        ) -> Result<(), String> {
            let script = CString::new(script).map_err(|_| "Invalid browser interaction")?;
            unsafe {
                work_browser_gesture(
                    self.0.native.as_ptr(),
                    script.as_ptr(),
                    Box::into_raw(Box::new(tx)).cast(),
                    completed,
                )
            };
            Ok(())
        }
        pub(super) fn history(&self, forward: bool) -> bool {
            unsafe { work_browser_history(self.0.native.as_ptr(), forward) }
        }
        pub(super) fn reload(&self) -> bool {
            unsafe { work_browser_reload(self.0.native.as_ptr()) }
        }

        pub(super) fn navigate(&self, url: &str) {
            let Ok(url) = CString::new(url) else { return };
            // SAFETY: The surface is retained and AppKit copies the URL on the main thread.
            unsafe { work_browser_navigate(self.0.native.as_ptr(), url.as_ptr()) };
        }

        pub(super) fn focus_page(&self) -> Result<(), String> {
            // SAFETY: the surface owns the mounted AppKit view on this thread.
            unsafe { work_browser_focus_page(self.0.native.as_ptr()) }
                .then_some(())
                .ok_or_else(|| "Click the password field in the webpage to continue".into())
        }

        pub(super) fn restore_focus(&self) {
            // SAFETY: This surface is retained and focus changes run on AppKit's main thread.
            unsafe { work_browser_restore_focus(self.0.native.as_ptr()) };
        }

        pub(super) fn hide(&self) {
            // SAFETY: The Rc retains the AppKit view and its use stays on the main thread.
            unsafe { work_browser_hide(self.0.native.as_ptr()) };
        }
    }

    impl Drop for View {
        fn drop(&mut self) {
            // SAFETY: Only the final Rc drop releases the retained native view.
            unsafe { work_browser_destroy(self.native.as_ptr()) };
        }
    }
}
