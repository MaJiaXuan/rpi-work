//! The user confirms a snapshot of the target accounts. New profiles added later are unaffected.
use super::{Operation, Profile, Shell, profiles};
use crate::icons::icon;
use gpui::{Context, Div, PromptButton, PromptLevel, Window, div, prelude::*, px};

pub(super) struct Confirmation {
    targets: Vec<(Profile, String)>,
    operation: Operation,
}

impl Shell {
    // Clear all also covers data left by closed tabs, independent of the visible list.
    fn cleanup_profiles(&self) -> Vec<Profile> {
        let mut targets = vec![Profile::Personal];
        if Profile::Work.check().is_ok() {
            if profiles::has_legacy_work_store() {
                targets.push(Profile::Work);
            }
            targets.extend(self.browser.named_profiles.iter().map(|(p, _)| *p));
        }
        targets
    }

    fn request_cleanup(
        &mut self,
        profile: Option<Profile>,
        operation: Operation,
        cx: &mut Context<Self>,
    ) {
        let profiles = match (profile, operation) {
            (Some(p @ Profile::Named(_)), _) | (Some(p), Operation::Clear) => vec![p],
            (None, Operation::Clear) => self.cleanup_profiles(),
            _ => return,
        };
        let targets = profiles
            .into_iter()
            .map(|p| (p, self.browser_profile_name(p)))
            .collect();
        if let Some(manager) = &mut self.browser.manager {
            manager.confirm = Some(Confirmation { targets, operation });
            manager.error = None;
            manager.notice = None;
            cx.notify();
        }
    }

    fn confirm_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.browser.cleaning.is_empty() {
            return;
        }
        let Some(Confirmation { targets, operation }) =
            self.browser.manager.as_mut().and_then(|m| m.confirm.take())
        else {
            return;
        };
        self.browser
            .cleaning
            .extend(targets.iter().map(|(p, _)| *p));
        let tabs: Vec<_> = self
            .browser
            .items
            .iter()
            .filter(|(_, s)| self.browser.cleaning.contains(&s.profile()))
            .map(|(id, _)| *id)
            .collect();
        self.browser
            .closed
            .retain(|(p, _)| !self.browser.cleaning.contains(p));
        for id in tabs {
            self.close_browser_tab(id, window, cx);
        }
        cx.notify();
        // Wait for deferred unmounts before attempting an exclusive storage lease.
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            executor.timer(std::time::Duration::from_millis(200)).await;
            let mut failures = Vec::new();
            for (profile, name) in &targets {
                if let Err(error) = profiles::clean(*profile, name, operation).await {
                    failures.push((name.clone(), error));
                }
            }
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |shell, cx| {
                    shell.browser.cleaning.clear();
                    if operation == Operation::Delete && failures.is_empty() {
                        if let Some(manager) = &mut shell.browser.manager {
                            manager.selected.retain(|p| *p != targets[0].0);
                        }
                        if let Err(error) = shell.refresh_browser_profiles() {
                            failures.push((targets[0].1.clone(), error));
                        }
                    }
                    let notice = if operation == Operation::Delete {
                        shell.tr("已删除容器。", "Container deleted.")
                    } else {
                        shell.tr(
                            "已清空网站数据，容器已保留。",
                            "Website data cleared. Containers kept.",
                        )
                    };
                    let error = failures.first().map(|(name, reason)| {
                        let detail = if reason == profiles::BUSY {
                            shell.tr("请关闭其他窗口中的该容器，稍后再试。", profiles::BUSY)
                        } else {
                            reason.as_str()
                        };
                        format!(
                            "{} {}/{} · {name}\n{detail}",
                            shell.tr("清理失败", "Failed"),
                            failures.len(),
                            targets.len()
                        )
                    });
                    if let Some(manager) = &mut shell.browser.manager {
                        manager.error = error;
                        manager.notice = Some(notice.to_owned());
                    } else if let Some(error) = error {
                        let _answer = window.prompt(
                            PromptLevel::Warning,
                            shell.tr(
                                "未能清空全部数据",
                                "Some browsing data could not be cleared",
                            ),
                            Some(&error),
                            &[PromptButton::ok(shell.tr("确定", "OK"))],
                            cx,
                        );
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn cleanup_button(
        &self,
        index: usize,
        profile: Profile,
        operation: Operation,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let (id, glyph, label) = match operation {
            Operation::Clear => (
                "clear-site-data",
                "eraser",
                self.tr(
                    "清空网站数据，保留容器。网站需重新登录。",
                    "Clear website data and keep the container. You’ll need to sign in again.",
                ),
            ),
            Operation::Delete => (
                "remove-profile",
                "trash",
                self.tr("删除容器和网站数据…", "Delete Container and Website Data…"),
            ),
        };
        self.navigation_tooltip(
            self.button((id, index), "").w(px(28.)).px_0().child(icon(
                glyph,
                15.,
                self.palette.muted,
            )),
            label,
        )
        .on_click(
            cx.listener(move |shell, _, _, cx| shell.request_cleanup(Some(profile), operation, cx)),
        )
    }

    pub(super) fn cleanup_confirmation(&self, request: &Confirmation, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let count = self
            .browser
            .items
            .iter()
            .filter(|(_, s)| {
                request
                    .targets
                    .iter()
                    .any(|(profile, _)| *profile == s.profile())
            })
            .count();
        let title = if request.targets.len() == 1 {
            request.targets[0].1.clone()
        } else {
            format!(
                "{} ({})",
                self.tr("全部网页和容器", "All tabs and containers"),
                request.targets.len()
            )
        };
        let (description,confirm)=match request.operation {
            Operation::Delete => (self.tr("将永久删除此容器和它的网页记录、缓存、Cookie 及本地数据。此操作无法撤销。","This permanently deletes the container and its browsing history, cookies, cache and local data."),self.tr("永久删除","Delete Permanently")),
            Operation::Clear => (self.tr("保留容器，清除网页记录、缓存、Cookie 和网站本地数据。网站需要重新登录，此操作无法撤销。","Containers will be kept. History, cookies, cache and local site data will be permanently cleared. You will need to sign in again."),self.tr("清空数据","Clear Data")),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.text(title, 14., p.danger).whitespace_normal())
            .child(self.text(
                format!("{} {count}", self.tr("将关闭的标签数", "Tabs to close")),
                12.,
                p.muted,
            ))
            .child(self.text(description, 12., p.text).whitespace_normal())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        self.dialog_button(
                            "cancel-cleanup",
                            self.tr("取消", "Cancel"),
                            true,
                            false,
                        )
                        .on_click(cx.listener(|shell, _, _, cx| {
                            if let Some(manager) = &mut shell.browser.manager {
                                manager.confirm = None;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        self.dialog_button("confirm-cleanup", confirm, true, true)
                            .bg(p.danger)
                            .border_color(p.danger)
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.confirm_cleanup(window, cx)
                            })),
                    ),
            )
    }

    pub(super) fn cleanup_controls(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let forget = self.preferences.forget_closed_webpages;
        let recent = self.browser.closed.len();
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(p.line)
            .pt_1()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        self.button("forget-closed", "")
                            .gap_1()
                            .child(icon("clock", 13., p.muted))
                            .child(self.text(
                                format!(
                                    "{} ({recent})",
                                    self.tr("清空最近关闭", "Clear Recent Tabs")
                                ),
                                12.,
                                p.text,
                            ))
                            .when(recent == 0, |button| button.opacity(0.5).cursor_default())
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.browser.forget_closed_pages();
                                cx.notify();
                            })),
                    )
                    .child(
                        self.button("clear-all-sites", "")
                            .child(self.text(
                                self.tr("清空全部网站数据…", "Clear All Site Data…"),
                                12.,
                                p.danger,
                            ))
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.request_cleanup(None, Operation::Clear, cx)
                            })),
                    ),
            )
            .child(
                self.button("auto-forget-closed", "")
                    .justify_start()
                    .gap_2()
                    .child(
                        div()
                            .size(px(15.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(p.strong_line)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(forget, |check| {
                                check.bg(p.text).child(icon("check", 12., p.bg))
                            }),
                    )
                    .child(self.text(
                        self.tr(
                            "关闭标签后不留记录，保留登录状态",
                            "Forget closed tabs and keep logins",
                        ),
                        12.,
                        p.text,
                    ))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.preferences.forget_closed_webpages = !forget;
                        shell.save_device_preferences();
                        if shell.device_preferences_save_failed() {
                            shell.preferences.forget_closed_webpages = forget;
                            let error = shell
                                .tr("无法保存清理偏好。", "Could not save history setting.")
                                .to_owned();
                            if let Some(manager) = &mut shell.browser.manager {
                                manager.error = Some(error);
                            }
                        }
                        cx.notify();
                    })),
            )
    }
}
