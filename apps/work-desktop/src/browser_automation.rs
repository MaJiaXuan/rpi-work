//! Browser automation policy is local to a workbench. Only the user can resume it.
use super::{Shell, Tabs, page_title};
use crate::shell::desktop_tools::Action;
use gpui::{Context, Div, Window, prelude::*};
use serde_json::{Value, json};

fn page_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}

fn needs_control(action: Action) -> bool {
    action.id().starts_with("browser.")
        && !matches!(
            action,
            Action::Info
                | Action::Permissions
                | Action::Tabs
                | Action::Profiles
                | Action::DownloadStatus
                | Action::UploadStatus
        )
}

impl Tabs {
    fn toggle_control(&mut self) {
        self.paused = !self.paused;
        self.automation_epoch = self.automation_epoch.wrapping_add(1);
        self.upload_grant = None;
        self.last_action = None;
    }
}

impl Shell {
    pub(in crate::shell) fn check_browser_automation(&self, action: Action) -> Result<(), String> {
        if action == Action::Download
            && self
                .preferences
                .disabled_desktop_actions
                .contains(Action::DownloadStatus.id())
        {
            return Err("Enable browser.download_status before downloading".into());
        }
        if self.browser.paused && needs_control(action) {
            return Err(
                "Browser automation paused. Wait for the user to resume in the browser toolbar."
                    .into(),
            );
        }
        Ok(())
    }

    pub(in crate::shell) fn record_browser_action(
        &mut self,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        if needs_control(action) {
            self.browser.last_action = Some(action.id());
            cx.notify();
        }
    }

    pub(in crate::shell) fn browser_page_info(
        &self,
        id: u64,
        window: &Window,
    ) -> Result<Value, String> {
        let surface = self.tool_surface(id)?;
        let url = self.browser_link(id).as_deref().and_then(page_url);
        let title = page_title(&surface.title(), url.as_deref());
        let visible = self.check_visible_browser(id, window).is_ok();
        let ready = visible && surface.page_size().is_some_and(|(w, h)| w > 0 && h > 0);
        Ok(
            json!({"id":id,"profile":surface.profile().id(),"url":url,"title":title,"visible":visible,"ready":ready,"paused":self.browser.paused}),
        )
    }

    pub(in crate::shell) fn browser_permissions(&self, id: u64) -> Result<Value, String> {
        self.tool_surface(id)?;
        let enabled: Vec<_> = Action::ALL
            .iter()
            .filter(|a| {
                a.id().starts_with("browser.")
                    && !self.preferences.disabled_desktop_actions.contains(a.id())
                    && self.check_browser_automation(**a).is_ok()
            })
            .map(|a| a.id())
            .collect();
        Ok(
            json!({"id":id,"paused":self.browser.paused,"lastAction":self.browser.last_action,"uploadGrant":self.active_upload_grant(id),"enabled":enabled}),
        )
    }

    pub(in crate::shell) fn browser_automation_control(
        &self,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let id = self.selected_browser_tab()?;
        let paused = self.browser.paused;
        let mut tooltip = if paused {
            self.tr(
                "已由你接管，点击恢复自动化",
                "Manual control. Click to resume automation",
            )
            .to_string()
        } else {
            self.tr(
                "接管浏览器，暂停自动化并撤销上传授权",
                "Take over, pause automation and revoke folder access",
            )
            .to_string()
        };
        if let Some(last) = self.browser.last_action {
            tooltip.push_str(&format!("\n{} {last}", self.tr("最近请求", "Last request")));
        }
        if let Some(grant) = self.active_upload_grant(id) {
            tooltip.push_str(&format!(
                "\n{} · {}",
                grant["origin"].as_str()?,
                grant["directory"].as_str()?
            ));
        }
        let transferring = self.browser_upload_status(id)["status"] == "pending"
            || self.browser_download_status(id)["status"] == "pending";
        let label = if paused {
            self.tr("恢复", "Resume")
        } else if transferring {
            self.tr("传输中 · 接管", "Transfer · Take over")
        } else {
            self.tr("接管", "Take over")
        };
        Some(
            self.navigation_tooltip(
                self.button("browser-automation-control", label)
                    .tab_stop(self.project_keyboard_enabled()),
                tooltip,
            )
            .on_click(cx.listener(move |shell, _, _, cx| {
                if shell.browser.paused == paused {
                    shell.browser.toggle_control();
                    cx.notify();
                }
            })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_control_invalidates_pending_requests_even_after_resume() {
        let mut tabs = Tabs::default();
        let initial = tabs.automation_epoch;
        tabs.toggle_control();
        assert!(tabs.paused);
        tabs.toggle_control();
        assert!(!tabs.paused && initial != tabs.automation_epoch);
        assert!(
            needs_control(Action::Press)
                && needs_control(Action::UploadFile)
                && needs_control(Action::Download)
        );
        assert!(!needs_control(Action::Permissions) && !needs_control(Action::DownloadStatus));
    }
    #[test]
    fn metadata_drops_login_parameters() {
        assert_eq!(
            page_url("https://example.org/a?code=private#fragment").as_deref(),
            Some("https://example.org/a")
        );
        assert!(page_url("https://user@example.org").is_none());
        assert!(page_url("file:///a").is_none());
    }
}
