//! Manage named accounts and arrange their existing native views without moving site data.
use super::{Profile, Shell, Tab, Tabs, profiles};
use crate::icons::icon;
use gpui::{AnyElement, Context, Corner, Div, Window, anchored, deferred, div, prelude::*, px};

#[path = "browser_cleanup.rs"]
mod cleanup;
use cleanup::Confirmation;
use profiles::Operation;

pub(in crate::shell) const MAX_TILES: usize = 9;

pub(in crate::shell) fn tile_columns(count: usize) -> usize {
    match count {
        0..=1 => 1,
        2..=4 => 2,
        _ => 3,
    }
}

// Ordinary and legacy tabs can participate in a layout while open. Only
// user-created accounts stay in the list after their last tab closes.
fn listed_profiles(
    named: &[(Profile, String)],
    open: impl Iterator<Item = Profile>,
) -> Vec<Profile> {
    let mut profiles: Vec<_> = named.iter().map(|(profile, _)| *profile).collect();
    for profile in open {
        if !matches!(profile, Profile::Named(_)) && !profiles.contains(&profile) {
            profiles.push(profile);
        }
    }
    profiles
}

#[derive(Default)]
pub(super) struct Manager {
    selected: Vec<Profile>,
    confirm: Option<Confirmation>,
    notice: Option<String>,
    error: Option<String>,
}

impl Manager {
    fn toggle(&mut self, profile: Profile) {
        if self.selected.contains(&profile) {
            self.selected.retain(|p| *p != profile);
        } else if self.selected.len() < MAX_TILES {
            self.selected.push(profile);
        }
    }
}

impl Tabs {
    pub(in crate::shell) fn dismiss_manager(&mut self) -> bool {
        self.manager.take().is_some()
    }

    pub(super) fn visible_in_layout(&self, active: u64, id: u64) -> bool {
        active == id || (self.tiles.contains(&active) && self.tiles.contains(&id))
    }
}

impl Shell {
    pub(super) fn managed_profiles(&self) -> Vec<Profile> {
        let named = if Profile::Work.check().is_ok() {
            self.browser.named_profiles.as_slice()
        } else {
            &[]
        };
        listed_profiles(
            named,
            self.browser.items.iter().map(|(_, tab)| tab.profile()),
        )
    }

    pub(super) fn start_browser_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.refresh_browser_profiles() {
            self.browser_open_error(&error, window, cx);
            return;
        }
        self.browser.profile_form = None;
        let selected = self
            .browser
            .tiles
            .iter()
            .filter_map(|&id| self.tool_surface(id).ok().map(|s| s.profile()))
            .collect();
        self.browser.manager = Some(Manager {
            selected,
            ..Default::default()
        });
        self.layout.inspector_focus.focus(window);
        cx.notify();
    }

    fn tile_containers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(manager) = &self.browser.manager else {
            return;
        };
        if !(2..=MAX_TILES).contains(&manager.selected.len()) {
            return;
        }
        if let Err(error) = self.apply_browser_layout(&manager.selected.clone(), window, cx)
            && let Some(manager) = &mut self.browser.manager
        {
            manager.error = Some(error);
            cx.notify();
        }
    }

    pub(in crate::shell) fn tile_browser_profiles(
        &mut self,
        count: usize,
        requested: Option<&[String]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Vec<u64>, String> {
        if !self.browser_surface_available() {
            return Err("Close browser menus and dialogs before tiling".into());
        }
        let mut selected = Vec::with_capacity(count);
        if let Some(ids) = requested {
            self.refresh_browser_profiles()?;
            // Resolve every ID before creating any blank tabs or changing the layout.
            for id in ids {
                let profile = match id.as_str() {
                    "default" => Profile::Personal,
                    "work" => Profile::Work,
                    _ => self
                        .browser
                        .named_profiles
                        .iter()
                        .find(|(p, _)| p.id() == *id)
                        .map(|(p, _)| *p)
                        .ok_or("Unknown browser profile")?,
                };
                profile.check()?;
                if self
                    .preferences
                    .disabled_desktop_actions
                    .contains("browser.open")
                    && !self
                        .browser
                        .items
                        .iter()
                        .any(|(_, s)| s.profile() == profile)
                {
                    return Err("Open the requested containers first. Desktop action browser.open is disabled".into());
                }
                selected.push(profile);
            }
        } else {
            // Count-only calls never open a different saved account implicitly.
            for id in self
                .selected_browser_tab()
                .into_iter()
                .chain(self.browser.tiles.iter().copied())
                .chain(self.browser.items.iter().map(|(id, _)| *id))
            {
                let profile = self.tool_surface(id)?.profile();
                if !selected.contains(&profile) {
                    selected.push(profile);
                }
                if selected.len() == count {
                    break;
                }
            }
        }
        if selected.len() != count {
            return Err(format!(
                "Only {} distinct containers are open. Open more or pass {count} profile IDs",
                selected.len()
            ));
        }
        self.apply_browser_layout(&selected, window, cx)
    }

    fn apply_browser_layout(
        &mut self,
        selected: &[Profile],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Vec<u64>, String> {
        if !self.browser.cleaning.is_empty() {
            return Err(profiles::BUSY.into());
        }
        let active = self.selected_browser_tab();
        let mut ids = Vec::with_capacity(selected.len());
        for &profile in selected {
            let existing = self
                .browser
                .items
                .iter()
                .filter(|(_, surface)| surface.profile() == profile)
                .map(|(id, _)| *id)
                .max_by_key(|id| (Some(*id) == active, self.browser.tiles.contains(id), *id));
            // Never copy URLs or session-specific query parameters across accounts.
            ids.push(match existing {
                Some(id) => id,
                None => self.open_browser_profile(None, &profile.id(), window, cx)?,
            });
        }
        self.browser.manager = None;
        self.reveal_inspector(window);
        self.show_project_tab(
            Tab::Browser(active.filter(|id| ids.contains(id)).unwrap_or(ids[0])),
            cx,
        );
        self.browser.tiles.clear();
        if ids.len() > 1 {
            self.browser.tiles.extend_from_slice(&ids);
        }
        cx.notify();
        Ok(ids)
    }

    pub(in crate::shell) fn browser_manager_control(
        &self,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if self.browser.manager.is_none() && self.selected_browser_tab().is_none() {
            return None;
        }
        let active = self
            .selected_browser_tab()
            .is_some_and(|id| self.browser.tiles.contains(&id));
        let control = self
            .icon_button("manage-browser-containers", "grid-2x2", 26.)
            .when(self.browser.manager.is_none(), |button| {
                self.navigation_tooltip(
                    button,
                    self.tr("管理容器与并排查看", "Manage and Tile Containers"),
                )
            })
            .relative()
            .tab_index(0)
            .tab_stop(self.project_keyboard_enabled())
            .when(active, |button| button.bg(self.palette.subtle))
            .on_click(cx.listener(|shell, _, window, cx| shell.start_browser_manager(window, cx)));
        Some(
            control.when_some(self.browser.manager.as_ref(), |button, manager| {
                button.child(
                    div().absolute().right_0().top_full().child(
                        deferred(
                            anchored()
                                .anchor(Corner::TopRight)
                                .snap_to_window_with_margin(px(8.))
                                .child(self.container_manager(manager, cx)),
                        )
                        .with_priority(5),
                    ),
                )
            }),
        )
    }

    fn container_manager(&self, manager: &Manager, cx: &Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let panel = div()
            .id("browser-manager")
            .occlude()
            .cursor_default()
            .w(px(324.))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(9.))
            .bg(p.bg)
            .border_1()
            .border_color(p.line)
            .shadow_md()
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                shell.browser.manager = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        self.text(self.tr("管理容器", "Manage Containers"), 14., p.text)
                            .flex_1(),
                    )
                    .when(
                        manager.confirm.is_none()
                            && self.browser.cleaning.is_empty()
                            && Profile::Work.check().is_ok(),
                        |header| {
                            header.child(
                                self.button("new-managed-profile", "")
                                    .gap_1()
                                    .child(icon("plus", 14., p.muted))
                                    .child(self.text(
                                        self.tr("新建容器", "New Container"),
                                        12.,
                                        p.text,
                                    ))
                                    .on_click(cx.listener(|shell, _, window, cx| {
                                        shell.browser.manager = None;
                                        shell.start_browser_profile_form(window, cx);
                                        cx.stop_propagation();
                                    })),
                            )
                        },
                    )
                    .child(
                        self.icon_button("dismiss-container-manager", "x", 24.)
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.browser.manager = None;
                                cx.notify();
                                cx.stop_propagation();
                            })),
                    ),
            );
        if !self.browser.cleaning.is_empty() {
            return panel.child(self.text(
                self.tr("正在清理网页数据…", "Clearing browsing data…"),
                12.,
                p.muted,
            ));
        }
        if let Some(request) = &manager.confirm {
            return panel.child(self.cleanup_confirmation(request, cx));
        }
        let profiles = self.managed_profiles();
        let empty = profiles.is_empty();
        let can_tile = profiles.len() >= 2;
        let count = manager.selected.len();
        let list = div()
            .id("container-list")
            .overflow_y_scroll()
            .max_h(px(260.))
            .children(profiles.into_iter().enumerate().map(|(index, profile)| {
                let position = manager.selected.iter().position(|p| *p == profile);
                let name = self.browser_profile_name(profile);
                let enabled = position.is_some() || count < MAX_TILES;
                let name = self.text(name, 13., p.text).flex_1().min_w_0().truncate();
                let row = if !can_tile {
                    name.px_2().into_any_element()
                } else {
                    self.button(("tile-container", index), "")
                        .flex_1()
                        .min_w_0()
                        .justify_start()
                        .gap_2()
                        .h(px(34.))
                        .when(!enabled, |button| button.opacity(0.5).cursor_default())
                        .child(
                            div()
                                .flex_none()
                                .size(px(17.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(p.strong_line)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when_some(position, |box_, i| {
                                    box_.bg(p.text)
                                        .child(self.text((i + 1).to_string(), 11., p.bg))
                                }),
                        )
                        .child(name)
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if let Some(m) = &mut shell.browser.manager {
                                m.toggle(profile);
                                m.notice = None;
                                m.error = None;
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                };
                div()
                    .flex()
                    .items_center()
                    .child(row)
                    .child(self.cleanup_button(index, profile, Operation::Clear, cx))
                    .when(matches!(profile, Profile::Named(_)), |row| {
                        row.child(self.cleanup_button(index, profile, Operation::Delete, cx))
                    })
            }));
        let label = match count {
            0..=2 => self.tr("左右并排", "Side by Side"),
            3..=4 => self.tr("四宫格 2×2", "Tile 2×2"),
            5..=6 => self.tr("六宫格 3×2", "Tile 3×2"),
            _ => self.tr("九宫格 3×3", "Tile 3×3"),
        };
        panel
            .when(can_tile, |panel| {
                panel.child(self.text(
                    self.tr(
                        "按顺序勾选 2 至 9 个容器",
                        "Select 2 to 9 containers in display order",
                    ),
                    12.,
                    p.muted,
                ))
            })
            .when(empty, |panel| {
                panel.child(self.text(
                    self.tr("还没有创建容器。", "No saved containers yet."),
                    12.,
                    p.muted,
                ))
            })
            .when(!empty, |panel| panel.child(list))
            .child(self.cleanup_controls(cx))
            .when_some(
                manager.notice.as_ref().filter(|_| manager.error.is_none()),
                |panel, message| {
                    panel.child(self.text(message.clone(), 12., p.muted).whitespace_normal())
                },
            )
            .when_some(manager.error.as_ref(), |panel, error| {
                panel.child(self.text(error.clone(), 12., p.danger).whitespace_normal())
            })
            .when(can_tile || !self.browser.tiles.is_empty(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .when(!self.browser.tiles.is_empty(), |row| {
                            row.child(
                                self.dialog_button(
                                    "end-tiling",
                                    self.tr("退出并排", "Stop Tiling"),
                                    true,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |shell, _, _, cx| {
                                        shell.browser.tiles.clear();
                                        shell.browser.manager = None;
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .child(
                            self.dialog_button("apply-tiling", label, count >= 2, true)
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    shell.tile_containers(window, cx)
                                })),
                        ),
                )
            })
    }

    pub(super) fn tiled_browser_contents(&self, active: u64, cx: &Context<Self>) -> AnyElement {
        let p = self.palette;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap(px(2.))
            .bg(p.line)
            .children(
                self.browser
                    .tiles
                    .chunks(tile_columns(self.browser.tiles.len()))
                    .map(|ids| {
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .gap(px(2.))
                            .children(ids.iter().map(|&id| {
                                let profile = self
                                    .tool_surface(id)
                                    .map(|s| self.browser_profile_name(s.profile()))
                                    .unwrap_or_default();
                                let header = div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_1()
                                    .px_1()
                                    .bg(if id == active { p.subtle } else { p.bg })
                                    .child(
                                        self.button(("select-tile", id), "")
                                            .flex_1()
                                            .min_w_0()
                                            .justify_start()
                                            .gap_2()
                                            .child(icon(
                                                if id == active { "check" } else { "globe" },
                                                13.,
                                                p.muted,
                                            ))
                                            .child(self.text(profile, 12., p.text).truncate())
                                            .on_click(cx.listener(move |shell, _, _, cx| {
                                                shell.show_project_tab(Tab::Browser(id), cx)
                                            })),
                                    )
                                    .child(
                                        self.navigation_tooltip(
                                            self.button(("expand-tile", id), "")
                                                .child(icon("maximize", 13., p.muted)),
                                            self.tr("单独查看", "Show Only This Page"),
                                        )
                                        .on_click(
                                            cx.listener(move |shell, _, _, cx| {
                                                shell.browser.tiles.clear();
                                                shell.show_project_tab(Tab::Browser(id), cx);
                                                cx.notify();
                                            }),
                                        ),
                                    );
                                div()
                                    .id(("browser-tile", id))
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .bg(p.bg)
                                    .overflow_hidden()
                                    .child(header)
                                    .child(self.browser_page(id, cx))
                            }))
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_named_accounts_stay_listed_after_tabs_close() {
        assert!(listed_profiles(&[], std::iter::empty()).is_empty());
        let account = Profile::Named(uuid::Uuid::new_v4());
        let saved = [(account, "工作".to_owned())];
        let open = [Profile::Personal, account, Profile::Work, Profile::Personal];
        assert_eq!(
            listed_profiles(&saved, open.into_iter()),
            [account, Profile::Personal, Profile::Work]
        );
        assert_eq!(listed_profiles(&saved, std::iter::empty()), [account]);
    }

    #[test]
    fn tiles_follow_selection_order_without_duplicates_or_overflow() {
        let mut manager = Manager::default();
        let mut expected: Vec<_> = (0..9)
            .map(|_| Profile::Named(uuid::Uuid::new_v4()))
            .collect();
        for &p in &expected {
            manager.toggle(p);
        }
        manager.toggle(Profile::Personal);
        assert_eq!(manager.selected, expected);
        manager.toggle(expected.remove(3));
        manager.toggle(Profile::Personal);
        expected.push(Profile::Personal);
        assert_eq!(manager.selected, expected);
    }

    #[test]
    fn layout_expands_to_three_columns_after_four_pages() {
        assert_eq!(
            (1..=MAX_TILES)
                .map(|n| n.div_ceil(tile_columns(n)))
                .collect::<Vec<_>>(),
            [1, 1, 2, 2, 2, 2, 3, 3, 3]
        );
        assert_eq!(tile_columns(MAX_TILES), 3);
    }
    #[test]
    fn only_tile_members_stay_mounted_when_a_tile_is_selected() {
        let tabs = Tabs {
            tiles: vec![3, 5, 2, 8],
            ..Tabs::default()
        };
        assert!(tabs.visible_in_layout(2, 3));
        assert!(tabs.visible_in_layout(8, 8));
        assert!(!tabs.visible_in_layout(8, 6));
        assert!(!tabs.visible_in_layout(6, 8));
        assert!(tabs.visible_in_layout(6, 6));
    }
}
