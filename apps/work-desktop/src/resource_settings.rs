//! Browse online resources and manage node-wide and project installations.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::{
    AnyElement, Context, Div, Focusable, FontWeight, ScrollHandle, Task, Window, div, point,
    prelude::*, px,
};
use gpui_component::{
    button::Button,
    menu::{PopupMenu, PopupMenuItem},
};
use work_core::api::{NativeCatalog, NativeKind, NativeResource, NativeScope, PortalPackage};
use work_viewmodel::resources::catalog::{display_name, installation_origin, installed_resources};

use super::{
    InstallFeedback, Shell,
    feature_entries::{self, Installation},
};
use crate::icons::icon;

#[path = "resource_configuration.rs"]
mod configuration;
#[path = "resource_destination.rs"]
mod destination;
#[path = "resource_install.rs"]
mod install;
#[path = "plugins/page.rs"]
mod plugins;
#[path = "resource_portal.rs"]
mod portal;

fn batch_update_tool(
    busy: bool,
    count: usize,
    query: &str,
    locale: super::settings::Locale,
) -> Option<(&'static str, String)> {
    if busy {
        return Some(("clock", locale.text("正在更新…", "Updating…").to_owned()));
    }
    if count < 2 {
        return None;
    }
    let label = if query.trim().is_empty() {
        locale.text("更新全部", "Update all")
    } else {
        locale.text("更新匹配项", "Update matches")
    };
    Some(("chevrons-up", format!("{label} ({count})")))
}

fn catalog_request(last_query: &str, typed: &str, requested_page: u32) -> (u32, String) {
    let typed = typed.trim();
    let page = if last_query == typed {
        requested_page.max(1)
    } else {
        1
    };
    (page, typed.to_owned())
}

fn project_label<'a>(name: &'a str, path: &'a str, fallback: &'a str) -> &'a str {
    let usable = |s: &&str| !matches!(*s, "" | "." | ".." | "..." | "…");
    [
        name.trim(),
        path.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default(),
    ]
    .into_iter()
    .find(usable)
    .unwrap_or(fallback)
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum ResourceTab {
    All,
    Packages,
    Extensions,
    Skills,
    Plugins,
}

impl ResourceTab {
    const NATIVE_TYPES: [Self; 3] = [Self::Packages, Self::Skills, Self::Extensions];

    fn kind(self) -> Option<NativeKind> {
        match self {
            Self::Packages => Some(NativeKind::Package),
            Self::Extensions => Some(NativeKind::Extension),
            Self::Skills => Some(NativeKind::Skill),
            Self::All | Self::Plugins => None,
        }
    }

    pub(super) fn includes_installed(self, resource: &NativeResource) -> bool {
        self == Self::All
            || self.kind() == Some(resource.kind)
            || (self == Self::Skills && portal::is_skill_bundle(resource))
    }
}

struct CatalogMenu {
    anchor: gpui::Bounds<gpui::Pixels>,
    view: gpui::Entity<PopupMenu>,
    _dismiss: gpui::Subscription,
}

#[derive(Default)]
pub(super) struct Panel {
    menu: Option<CatalogMenu>,
    pending: Option<Task<()>>,
    catalog: Option<Result<NativeCatalog, ()>>,
    detail: Option<Detail>,
    scroll: ScrollHandle,
    installed_page: (String, usize),
    install_form: Option<install::Form>,
    uninstall_return: Option<install::Form>,
    destination: Option<destination::Destination>,
    destination_catalogs: HashMap<destination::CatalogTarget, NativeCatalog>,
    install: install::Activity,
    configuration: configuration::Activity,
    expanded_configuration_projects: HashSet<ProjectTarget>,
    editor: Option<configuration::Editor>,
    quick: bool,
    suggested: Option<portal::InstalledChoice>,
    browsing_for: Option<configuration::BrowseOrigin>,
    downloads: bool,
    updates_only: bool,
    known_updates: HashSet<(ManagementTarget, ResourceTab)>,
    project_default_writes: HashMap<ProjectTarget, Task<()>>,
    portal: portal::Panel,
    portal_install: portal::Install,
    resource_offers: Option<Result<Vec<PortalPackage>, ()>>,
    offer_read: Option<Task<()>>,
    plugins: plugins::Page,
}

impl Panel {
    fn needs_resource_offers(&self) -> bool {
        self.resource_offers.is_none() && self.offer_read.is_none()
    }

    fn reset_resource_offers(&mut self) {
        self.offer_read = None;
        self.resource_offers = None;
    }

    fn offers(&self) -> &[PortalPackage] {
        self.resource_offers
            .as_ref()
            .and_then(|result| result.as_deref().ok())
            .unwrap_or_default()
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct ProjectTarget {
    node: String,
    project: String,
}

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct ManagementTarget {
    pub(super) node: String,
    pub(super) project: Option<String>,
}

struct Detail {
    reference: String,
    inspection: Inspection,
}

enum Inspection {
    Ready,
    Pending { _task: Task<()> },
    Finished(bool),
}

impl Shell {
    pub(super) fn open_resource_catalog(
        &mut self,
        scroll: Option<ScrollHandle>,
        online: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(scroll) = scroll {
            self.resource_settings.scroll = scroll;
        }
        if self.resource_tab.is_none() {
            self.resource_tab = Some(ResourceTab::All);
            self.read_resource_catalog(cx);
            self.set_portal_mode(online, cx);
        } else if self.resource_settings.catalog.is_none() {
            self.read_resource_catalog(cx);
        }
    }

    pub(super) fn prepare_resource_configuration(&mut self, scroll: ScrollHandle) {
        self.resource_settings.scroll = scroll;
        self.resource_tab.get_or_insert(ResourceTab::All);
    }

    fn resource_project_target(&self) -> Option<ProjectTarget> {
        self.node.as_ref()?;
        let panel = &self.resource_settings;
        let node = self.navigation_node_key();
        if let Some(editor) = &panel.editor {
            return (editor.target().node == node).then(|| editor.target().clone());
        }
        if let Some(origin) = &panel.browsing_for {
            return (origin.target.project.node == node).then(|| origin.target.project.clone());
        }
        let project = self
            .snapshot
            .projects
            .get(self.project?)
            .filter(|p| !p.removed)?;
        Some(ProjectTarget {
            node,
            project: project.id.clone(),
        })
    }

    pub(super) fn resource_management_target(&self) -> Option<ManagementTarget> {
        self.node.as_ref()?;
        Some(ManagementTarget {
            node: self.navigation_node_key(),
            project: self.resource_project_target().map(|target| target.project),
        })
    }

    pub(super) fn extension_status(&self, name: &str) -> &'static str {
        if self.node.is_none() {
            return self.tr("连接节点后检查。", "Connect to a node to check.");
        }
        if self.resource_settings.pending.is_some() {
            return self.tr("正在检查节点目录…", "Checking the node catalog…");
        }
        match &self.resource_settings.catalog {
            Some(Ok(catalog)) => match feature_entries::installation(catalog, name) {
                Installation::Installed => {
                    self.tr("节点目录已确认安装。", "Installed on the current node.")
                }
                Installation::Unverified => self.tr(
                    "节点发现了对应的库文件，安装状态待确认。",
                    "The node found the library. Its installation status is unverified.",
                ),
                Installation::Missing if self.project.is_none() => self.tr(
                    "节点全局目录中未找到。",
                    "Not found in the node’s global catalog.",
                ),
                Installation::Missing => self.tr(
                    "当前项目和节点全局目录中未找到。",
                    "Not found in the project or node’s global catalog.",
                ),
            },
            Some(Err(())) => self.tr(
                "无法读取节点目录，安装状态未知。",
                "Could not read the node catalog. Installation status is unknown.",
            ),
            None => self.tr(
                "尚未检查节点目录。",
                "The node catalog has not been checked yet.",
            ),
        }
    }

    pub(super) fn extension_installation(&self, name: &str) -> Option<Installation> {
        if self.node.is_none() || self.resource_settings.pending.is_some() {
            return None;
        }
        self.resource_settings
            .catalog
            .as_ref()?
            .as_ref()
            .ok()
            .map(|catalog| feature_entries::installation(catalog, name))
    }

    pub(super) fn close_resource_catalog(&mut self) -> bool {
        if self.resource_tab.take().is_none() {
            return false;
        }
        self.reset_resource_catalog();
        self.composer.inputs.end_drag();
        true
    }

    pub(super) fn dismiss_resource_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.cancel_portal_install(window, cx)
            || self.cancel_resource_install(window, cx)
            || self.dismiss_plugin_preview(cx)
            || self.return_to_resource_sessions(window, cx)
    }

    pub(super) fn reveal_resource_focus(&self, window: &Window) {
        if self.resource_tab.is_none() {
            return;
        }
        let scroll = &self.resource_settings.scroll;
        if self.resource_search.focus.is_focused(window)
            && self.resource_settings.install_form.is_none()
        {
            scroll.set_offset(point(px(0.0), px(0.0)));
        }
    }

    pub(super) fn read_resource_catalog(&mut self, cx: &mut Context<Self>) {
        if self.resource_settings.pending.is_some() {
            return;
        }
        let (Some(node), Some(target)) = (&self.node, self.resource_management_target()) else {
            return;
        };
        let read = node.read_native_catalog(target.project.clone());
        let cancel = crate::data::AbortRead(read.abort_handle());
        self.resource_settings.catalog = None;
        self.resource_settings.detail = None;
        self.resource_settings.pending = Some(cx.spawn(async move |this, cx| {
            let _cancel = cancel;
            let result = read.await.ok().and_then(Result::ok).ok_or(());
            let _ = this.update(cx, |shell, cx| {
                shell.resource_settings.pending = None;
                if shell.resource_management_target().as_ref() == Some(&target) {
                    shell.accept_resource_catalog(result);
                    shell.restore_resource_choices();
                    shell.read_resource_offers(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn reset_resource_catalog(&mut self) {
        self.remember_resource_choices();
        self.resource_search.clear();
        self.resource_settings = Panel {
            known_updates: std::mem::take(&mut self.resource_settings.known_updates),
            install: std::mem::take(&mut self.resource_settings.install),
            portal_install: std::mem::take(&mut self.resource_settings.portal_install),
            destination_catalogs: std::mem::take(&mut self.resource_settings.destination_catalogs),
            plugins: std::mem::take(&mut self.resource_settings.plugins),
            configuration: std::mem::take(&mut self.resource_settings.configuration),
            expanded_configuration_projects: std::mem::take(
                &mut self.resource_settings.expanded_configuration_projects,
            ),
            project_default_writes: std::mem::take(
                &mut self.resource_settings.project_default_writes,
            ),
            ..Panel::default()
        };
    }

    pub(super) fn clear_resource_detail(&mut self) {
        self.resource_settings.detail = None;
    }

    fn select_resource(&mut self, reference: String) {
        let selection = &mut self.resource_settings.detail;
        if selection
            .as_ref()
            .is_none_or(|detail| detail.reference != reference)
        {
            *selection = Some(Detail {
                reference,
                inspection: Inspection::Ready,
            });
        }
    }

    fn inspect_resource(&mut self, reference: String, cx: &mut Context<Self>) {
        self.select_resource(reference);
        let target = self.resource_management_target();
        let (Some(node), Some(target), Some(detail)) =
            (&self.node, target, &mut self.resource_settings.detail)
        else {
            return;
        };
        if matches!(detail.inspection, Inspection::Pending { .. }) {
            return;
        }
        let reference = detail.reference.clone();
        let read = node.inspect_native_resource(target.project.clone(), reference.clone());
        detail.inspection = Inspection::Pending {
            _task: cx.spawn(async move |this, cx| {
                let checked = matches!(read.await, Ok(Ok(receipt)) if receipt.success);
                let _ = this.update(cx, |shell, cx| {
                    if shell.resource_management_target().as_ref() == Some(&target)
                        && let Some(detail) = &mut shell.resource_settings.detail
                        && detail.reference == reference
                    {
                        detail.inspection = Inspection::Finished(checked);
                        cx.notify();
                    }
                });
            }),
        };
        cx.notify();
    }

    pub(super) fn resource_catalog_settings(
        &self,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(tab) = self.resource_tab else {
            return div();
        };
        let (body, actions) = self.resource_content(tab, width, window, cx);
        div()
            .children(self.extension_return_link(cx))
            .child(body)
            .children(actions.map(|actions| actions.mt_4()))
    }

    pub(super) fn resource_entry_label(&self) -> &'static str {
        if self.resource_download_count() > 0 {
            self.tr("资源目录 · 下载中", "Resource Catalog · Downloading")
        } else if self.has_new_resource_result() {
            self.tr(
                "资源目录 · 查看下载结果",
                "Resource Catalog · Download results",
            )
        } else if self.known_resource_update().is_some() {
            self.tr("资源目录 · 有更新", "Resource Catalog · Updates available")
        } else {
            self.tr("资源目录", "Resource Catalog")
        }
    }

    pub(super) fn known_resource_update(&self) -> Option<ResourceTab> {
        let target = self.resource_management_target()?;
        ResourceTab::NATIVE_TYPES.into_iter().find(|tab| {
            self.resource_settings
                .known_updates
                .contains(&(target.clone(), *tab))
        })
    }

    pub(super) fn open_resource_downloads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_resource_catalog_settings(window, cx);
        if !self.settings.open {
            return;
        }
        if self.resource_download_count() > 0 || self.has_new_resource_result() {
            self.show_resource_downloads(window, cx);
        } else if let Some(tab) = self.known_resource_update() {
            self.resource_tab = Some(tab);
            self.resource_settings.updates_only = true;
            self.set_portal_mode(false, cx);
        }
        cx.notify();
    }

    pub(super) fn resource_catalog_form_open(&self) -> bool {
        self.resource_settings.install_form.is_some()
            || self.resource_settings.uninstall_return.is_some()
            || self.resource_settings.editor.is_some()
            || self.resource_settings.portal.form.is_some()
            || self.plugin_review_open()
    }

    pub(super) fn project_resources_settings(
        &self,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.resource_settings.editor.is_some() {
            self.resource_catalog_settings(width, window, cx)
        } else {
            self.resource_session_list(cx)
        }
    }

    fn resource_content(
        &self,
        tab: ResourceTab,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, Option<Div>) {
        if let Some(form) = &self.resource_settings.install_form {
            let (body, actions) = self.resource_install_form(form, cx);
            return (body, Some(actions));
        }
        if let Some(editor) = &self.resource_settings.editor {
            let body = match editor {
                configuration::Editor::Project(form) => self.project_resource_form(form, cx),
                configuration::Editor::Session(form) => self.resource_configuration_form(form, cx),
            };
            return (body, None);
        }
        if self.resource_settings.portal.form.is_some() {
            let (body, actions) = self.portal_install_form(cx);
            return (body, Some(actions));
        }
        (self.resource_page_body(tab, width, window, cx), None)
    }

    fn resource_action_target(&self, scope: NativeScope) -> Option<gpui::Stateful<Div>> {
        let global = self.tr("节点全局", "Node Global");
        let label = if let Some(picker) = &self.resource_settings.destination {
            picker.display_label(scope, global)?
        } else {
            match scope {
                NativeScope::Global => format!("{} / {global}", self.navigation_node_label()),
                NativeScope::Project => {
                    self.project_target_label(&self.resource_project_target()?.project)
                }
            }
        };
        Some(
            self.target_caption("resource-action-target", label)
                .flex_1()
                .min_w(px(110.))
                .max_w(px(380.)),
        )
    }

    fn resource_form_actions(&self) -> Div {
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap_2()
    }

    fn catalog_card(
        &self,
        name: &str,
        version: &str,
        kind: Option<&str>,
        installed_version: Option<&str>,
        action: Option<AnyElement>,
    ) -> Div {
        let palette = self.palette;
        let installed = installed_version.map(|installed| {
            let label = self.tr("已安装", "Installed");
            if installed.is_empty() || installed == version {
                label.to_owned()
            } else {
                format!("{label} v{installed}")
            }
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .px_3()
            .py_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                self.text(name.to_owned(), 14.0, palette.text)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate(),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_x_2()
                                    .when_some(kind, |row, kind| {
                                        row.child(self.text(kind.to_owned(), 12., palette.muted))
                                    })
                                    .child(self.text(format!("v{version}"), 12.0, palette.muted))
                                    .when_some(installed, |metadata, label| {
                                        metadata.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(icon("check", 12.0, palette.success))
                                                .child(self.text(label, 12.0, palette.success)),
                                        )
                                    }),
                            ),
                    )
                    .children(action),
            )
    }

    fn catalog_progress_button(
        &self,
        id: impl Into<gpui::ElementId>,
        feedback: InstallFeedback,
        checking: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let (label, mark, color) = match feedback {
            InstallFeedback::Working if checking => (
                self.tr("正在核对安装结果", "Checking installation"),
                None,
                palette.info,
            ),
            InstallFeedback::Working => (self.tr("查看进度", "View progress"), None, palette.info),
            InstallFeedback::Success => (
                self.tr("安装完成", "Installed"),
                Some("check"),
                palette.success,
            ),
            InstallFeedback::Failed => (
                self.tr("安装失败 · 查看详情", "Installation failed · View details"),
                Some("x"),
                palette.danger,
            ),
            _ => (
                self.tr("结果待确认 · 查看详情", "Result unconfirmed · View details"),
                Some("info"),
                palette.warning,
            ),
        };
        let button = self
            .button_frame(id)
            .size(px(32.0))
            .px_0()
            .rounded_full()
            .tab_index(0)
            .hover(move |style| style.bg(palette.hover))
            .focus(|style| style.bg(palette.hover));
        let button = if let Some(mark) = mark {
            button.child(
                div()
                    .size(px(19.0))
                    .rounded_full()
                    .border_1()
                    .border_color(color.opacity(0.55))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(mark, 12.0, color)),
            )
        } else {
            button.child(self.status_spinner(
                "catalog-progress-spin",
                std::time::Duration::from_millis(900),
                icon("spinner", 20.0, color),
            ))
        };
        self.navigation_tooltip(button, label)
    }

    fn catalog_text_action(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &str,
        enabled: bool,
    ) -> gpui::Stateful<Div> {
        self.dialog_button(id, label, enabled, false)
            .h(Self::FORM_ACTION_HEIGHT)
            .px_3()
            .when(enabled, |button| button.tab_index(0))
    }

    fn catalog_action_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &str,
        shape: &'static str,
        enabled: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let primary = matches!(shape, "arrow-up" | "chevrons-up" | "download");
        let color = if !enabled {
            palette.muted
        } else if primary {
            palette.info
        } else if shape == "trash" {
            palette.danger
        } else {
            palette.muted
        };
        let button = self
            .button_frame(id)
            .size(Self::FORM_ACTION_HEIGHT)
            .px_0()
            .border_1()
            .border_color(gpui::transparent_black())
            .when(primary && enabled, |b| b.bg(palette.info.opacity(0.09)))
            .when(enabled, |button| {
                button
                    .tab_index(0)
                    .hover(|b| {
                        b.bg(if primary || shape == "trash" {
                            color.opacity(0.16)
                        } else {
                            palette.hover
                        })
                    })
                    .focus(|b| b.border_color(color))
            })
            .when(!enabled, |button| button.opacity(0.48).cursor_default())
            .child(icon(shape, 16., color));
        self.navigation_tooltip(button, label.to_owned())
    }

    fn catalog_update_button(
        &self,
        id: &'static str,
        busy: bool,
        count: usize,
        enabled: bool,
    ) -> Option<gpui::Stateful<Div>> {
        let (shape, label) = batch_update_tool(
            busy,
            count,
            &self.resource_search.buffer.text,
            self.preferences.locale,
        )?;
        Some(self.catalog_action_button(id, &label, shape, enabled && !busy))
    }

    fn resource_confirm_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &str,
        enabled: bool,
    ) -> gpui::Stateful<Div> {
        self.dialog_button(id, label, enabled, true)
            .h(px(44.0))
            .px_4()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .when(enabled, |button| button.tab_index(0))
            .when(!enabled, |button| {
                button
                    .opacity(1.0)
                    .bg(self.palette.subtle)
                    .border_color(self.palette.line)
                    .text_color(self.palette.muted)
            })
    }

    fn browsing_online(&self) -> bool {
        if self.resource_tab == Some(ResourceTab::Plugins) {
            !self.resource_settings.plugins.installed
        } else {
            self.portal_open()
        }
    }

    fn change_catalog_view(
        &mut self,
        tab: ResourceTab,
        online: bool,
        updates: bool,
        cx: &mut Context<Self>,
    ) {
        let same_source = self.resource_tab == Some(tab) && self.browsing_online() == online;
        let updates = !online && updates && tab != ResourceTab::Plugins;
        self.resource_settings.downloads = false;
        self.resource_settings
            .scroll
            .set_offset(point(px(0.), px(0.)));
        if !same_source {
            self.resource_tab = Some(tab);
            self.resource_settings.updates_only = updates;
            self.switch_portal_tab(online, cx);
        } else if self.resource_settings.updates_only != updates {
            self.resource_settings.updates_only = updates;
            self.resource_settings.installed_page = Default::default();
            self.clear_resource_detail();
        }
        cx.notify();
    }

    fn catalog_tools(&self, tab: ResourceTab, cx: &mut Context<Self>) -> Div {
        let panel = &self.resource_settings;
        let plugin = tab == ResourceTab::Plugins;
        let refresh_label = self.tr("刷新", "Refresh");
        let refresh = if plugin {
            Some(self.plugin_refresh_button(refresh_label, cx))
        } else {
            self.node
                .as_ref()
                .map(|_| self.resource_refresh(refresh_label, cx))
        };
        let manage = !self.browsing_online() && !plugin && self.node.is_some();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .when(manage && !panel.updates_only, |bar| {
                bar.children(self.resource_configuration_button(cx))
                    .children(self.resource_local_install(tab, cx))
            })
            .when(manage, |bar| {
                bar.children(self.resource_update_all_button(tab, cx))
            })
            .children(refresh)
    }

    fn resource_navigation(
        &self,
        tab: ResourceTab,
        tools: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let panel = &self.resource_settings;
        let plugin = tab == ResourceTab::Plugins;
        let online = self.browsing_online();
        let query = if online {
            String::new()
        } else {
            self.resource_search.buffer.text.trim().to_lowercase()
        };
        let mut installed = 0;
        let mut updates = 0;
        if let Some(Ok(catalog)) = &panel.catalog {
            for resource in &catalog.resources {
                if resource.facts["installed"] == true
                    && tab.includes_installed(resource)
                    && self.matches_catalog_query(resource, &query)
                {
                    installed += 1;
                    updates += usize::from(self.resource_update_offer(resource).is_some());
                }
            }
        }
        if matches!(tab, ResourceTab::All | ResourceTab::Plugins) {
            installed += self.installed_plugin_count(&query);
        }
        let tabs = [
            ("online", self.tr("发现资源", "Discover"), 0, online),
            (
                "installed",
                self.tr("已安装", "Installed"),
                installed,
                !online && !panel.updates_only,
            ),
            (
                "updates",
                self.tr("可更新", "Updates"),
                updates,
                panel.updates_only,
            ),
            (
                "downloads",
                self.tr("下载任务", "Downloads"),
                self.resource_download_count(),
                false,
            ),
        ];
        let palette = self.palette;
        let links = div().flex().flex_wrap().items_center().gap_x_3().children(
            tabs.into_iter()
                .filter(|(id, _, _, _)| !plugin || *id != "updates")
                .map(|(id, label, n, selected)| {
                    let active = if panel.downloads {
                        id == "downloads"
                    } else {
                        selected
                    };
                    self.button(id, "")
                        .h(px(36.))
                        .px_1()
                        .rounded_none()
                        .gap_1()
                        .tab_index(0)
                        .border_b_2()
                        .border_color(if active {
                            palette.text
                        } else {
                            gpui::transparent_black()
                        })
                        .focus(|b| b.bg(palette.hover))
                        .child(
                            self.text(
                                label,
                                13.,
                                if active { palette.text } else { palette.muted },
                            )
                            .when(active, |t| t.font_weight(FontWeight::SEMIBOLD)),
                        )
                        .when(n > 0, |b| {
                            b.child(self.text(n.to_string(), 12., palette.muted))
                        })
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            if id == "downloads" {
                                shell.show_resource_downloads(window, cx);
                            } else {
                                shell.change_catalog_view(tab, id == "online", id == "updates", cx);
                            }
                        }))
                }),
        );
        let nav = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap_x_2()
            .mb_3()
            .border_b_1()
            .border_color(palette.line)
            .child(links)
            .children(tools);
        if let Some(origin) = panel.browsing_for.clone()
            && let Some(label) = origin.target.label(self)
        {
            return div()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .mb_2()
                        .child(self.text(label, 13., palette.text).min_w_0().truncate())
                        .child(
                            self.button("resume-quick", origin.return_label(self))
                                .tab_index(0)
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.resume_resource_editor(origin.clone(), window, cx)
                                })),
                        ),
                )
                .child(nav);
        }
        nav
    }

    // Settings already draws in a deferred layer. A component dropdown would
    // defer a second time, which GPUI rejects. Mount the menu on the scrim.
    pub(super) fn catalog_menu_overlay(&self) -> Option<Div> {
        let menu = self.resource_settings.menu.as_ref()?;
        // A second click on the trigger should only dismiss the menu. Without
        // this hitbox the button opens it again on mouse-up.
        let trigger = div()
            .absolute()
            .left(menu.anchor.origin.x)
            .top(menu.anchor.origin.y)
            .w(menu.anchor.size.width)
            .h(menu.anchor.size.height)
            .occlude()
            .cursor_pointer();
        Some(
            div().absolute().inset_0().child(trigger).child(
                gpui::anchored()
                    .position(menu.anchor.bottom_left())
                    .offset(point(px(0.), px(4.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(div().occlude().child(menu.view.clone())),
            ),
        )
    }

    pub(super) fn dismiss_catalog_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.resource_settings.menu.take() else {
            return false;
        };
        if menu.view.focus_handle(cx).is_focused(window) {
            self.focus_settings_title(window);
        }
        cx.notify();
        true
    }

    fn resource_menu_button(
        &self,
        button: Button,
        items: impl Fn(PopupMenu) -> PopupMenu + 'static,
        cx: &Context<Self>,
    ) -> Div {
        let bounds = Rc::new(Cell::new(None));
        div()
            .flex_none()
            .on_children_prepainted({
                let bounds = bounds.clone();
                move |children, _, _| bounds.set(children.first().copied())
            })
            .child(button.on_click(cx.listener(move |shell, _, window, cx| {
                let Some(anchor) = bounds.get() else {
                    return;
                };
                let view = PopupMenu::build(window, cx, |menu, _, _| {
                    items(
                        menu.min_w(anchor.size.width)
                            .scrollable(true)
                            .max_h(px(320.)),
                    )
                });
                let dismiss = cx.subscribe_in(
                    &view,
                    window,
                    |shell, view, _: &gpui::DismissEvent, window, cx| {
                        if shell
                            .resource_settings
                            .menu
                            .as_ref()
                            .is_some_and(|menu| menu.view == *view)
                        {
                            shell.dismiss_catalog_menu(window, cx);
                        }
                    },
                );
                view.focus_handle(cx).focus(window);
                shell.resource_settings.menu = Some(CatalogMenu {
                    anchor,
                    view,
                    _dismiss: dismiss,
                });
                cx.notify();
            })))
    }

    fn resource_local_install(
        &self,
        tab: ResourceTab,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(kind) = tab.kind() {
            return self.can_install_resource().then(|| {
                self.catalog_action_button(
                    "install-resource",
                    self.tr("手动安装", "Manual install"),
                    "plus",
                    true,
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.begin_resource_install(kind, window, cx)
                }))
                .into_any_element()
            });
        }
        if tab != ResourceTab::All || !self.can_install_resource() {
            return None;
        }
        let shell = cx.weak_entity();
        let labels = [
            (NativeKind::Package, self.tr("软件包", "Package")),
            (NativeKind::Extension, self.tr("扩展", "Extension")),
            (NativeKind::Skill, self.tr("技能", "Skill")),
        ];
        Some(
            self.resource_menu_button(
                Button::new("catalog-local-install")
                    .when(self.resource_settings.menu.is_none(), |button| {
                        button.tooltip(self.tr("手动安装", "Manual install"))
                    })
                    .size(Self::FORM_ACTION_HEIGHT)
                    .px_0()
                    .bg(self.palette.bg)
                    .border_color(gpui::transparent_black())
                    .child(icon("plus", 16., self.palette.muted)),
                move |menu| {
                    labels.into_iter().fold(menu, |menu, (kind, label)| {
                        let shell = shell.clone();
                        menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            let _ = shell.update(cx, |shell, cx| {
                                shell.begin_resource_install(kind, window, cx)
                            });
                        }))
                    })
                },
                cx,
            )
            .into_any_element(),
        )
    }

    fn resource_filter_menu<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
        caption: &'static str,
        options: Vec<(T, String)>,
        current: T,
        apply: impl Fn(&mut Shell, T, &mut Context<Self>) + Copy + 'static,
        cx: &Context<Self>,
    ) -> impl IntoElement + 'static {
        let label = options
            .iter()
            .find(|(value, _)| value == &current)
            .map(|(_, label)| label.clone())
            .unwrap_or_default();
        let shell = cx.weak_entity();
        self.resource_menu_button(
            Button::new(id)
                .dropdown_caret(true)
                .h(px(40.))
                .px_3()
                .border_1()
                .border_color(self.palette.line)
                .bg(self.palette.bg)
                .child(self.text(caption, 12., self.palette.muted).mr_1())
                .child(
                    self.text(label, 13., self.palette.text)
                        .max_w(px(112.))
                        .truncate(),
                ),
            move |menu| {
                options.iter().fold(menu, |menu, (value, label)| {
                    let shell = shell.clone();
                    let value = value.clone();
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(value == current)
                            .on_click(move |_, _, cx| {
                                let _ =
                                    shell.update(cx, |shell, cx| apply(shell, value.clone(), cx));
                            }),
                    )
                })
            },
            cx,
        )
    }

    fn resource_page_body(
        &self,
        tab: ResourceTab,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let downloads = self.resource_settings.downloads;
        let tools = (!downloads).then(|| self.catalog_tools(tab, cx));
        let compact = width < 560.;
        let body = div()
            .when(!downloads, |body| {
                body.child(self.resource_category_tabs(tab, cx))
            })
            .child(self.resource_navigation(tab, tools, cx))
            .when(!downloads, |body| {
                body.child(self.resource_toolbar(tab, width, window, cx))
            });
        if self.resource_settings.downloads {
            return body.child(self.resource_downloads(cx));
        }
        if tab == ResourceTab::Plugins {
            return body.child(self.plugin_page(cx));
        }
        let body = body
            .children(self.resource_batch_notice(tab))
            .children(self.resource_install_notice(tab.kind()))
            .children(self.portal_install_notice(cx));
        if self.portal_open() {
            return body.child(self.portal_catalog(width, cx));
        }
        let plugins = if tab == ResourceTab::All && !self.resource_settings.updates_only {
            self.installed_plugin_count(&self.resource_search.buffer.text.trim().to_lowercase())
        } else {
            0
        };
        body.when(plugins > 0, |body| {
            let label = format!(
                "{} ({plugins})",
                self.tr("管理已安装的桌面插件", "Manage installed desktop plugins")
            );
            body.child(
                self.catalog_text_action("catalog-installed-plugins", &label, true)
                    .gap_2()
                    .mb_2()
                    .child(icon("chevron-right", 14., self.palette.muted))
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.change_catalog_view(ResourceTab::Plugins, false, false, cx)
                    })),
            )
        })
        .child(self.resource_page_content(tab, compact, cx))
    }

    fn resource_category_tabs(&self, selected: ResourceTab, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let categories = [
            (
                ResourceTab::All,
                "catalog-type-all",
                "list",
                self.tr("全部", "All"),
            ),
            (
                ResourceTab::Packages,
                "catalog-type-packages",
                "package",
                self.tr("软件包", "Packages"),
            ),
            (
                ResourceTab::Extensions,
                "catalog-type-extensions",
                "blocks",
                self.tr("扩展", "Extensions"),
            ),
            (
                ResourceTab::Skills,
                "catalog-type-skills",
                "sparkles",
                self.tr("技能", "Skills"),
            ),
            (
                ResourceTab::Plugins,
                "catalog-type-plugins",
                "grid-2x2",
                self.tr("插件", "Plugins"),
            ),
        ];
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .mb_2()
            .children(categories.into_iter().map(|(tab, id, mark, label)| {
                let active = tab == selected;
                self.button_frame(id)
                    .debug_selector(|| id.into())
                    .flex_1()
                    .min_w(px(108.))
                    .h(px(48.))
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if active { palette.info } else { palette.line })
                    .bg(if active {
                        palette.info.opacity(0.10)
                    } else {
                        palette.subtle
                    })
                    .when(!active, |button| button.hover(|b| b.bg(palette.hover)))
                    .focus(|button| button.border_color(palette.info))
                    .tab_index(0)
                    .child(icon(
                        mark,
                        16.,
                        if active { palette.info } else { palette.muted },
                    ))
                    .child(
                        self.text(label, 14., palette.text)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.change_catalog_view(
                            tab,
                            shell.browsing_online(),
                            shell.resource_settings.updates_only,
                            cx,
                        );
                    }))
            }))
    }

    fn resource_segments(&self, buttons: impl IntoIterator<Item = gpui::Stateful<Div>>) -> Div {
        div()
            .flex()
            .flex_none()
            .gap(px(3.0))
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(self.palette.subtle)
            .children(buttons)
    }

    fn resource_segment(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &str,
        selected: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.button_frame(id)
            .px_3()
            .tab_index(0)
            .border_1()
            .border_color(gpui::transparent_black())
            .when(selected, |button| {
                button
                    .bg(palette.bg)
                    .border_color(palette.strong_line)
                    .shadow_sm()
            })
            .when(!selected, |button| {
                button.hover(|style| style.bg(palette.hover))
            })
            .focus(|button| button.border_color(palette.strong_line))
            .child(self.text(
                label.to_owned(),
                13.0,
                if selected {
                    palette.text
                } else {
                    palette.muted
                },
            ))
    }

    pub(super) fn resource_search_placeholder(&self) -> &'static str {
        if self.resource_tab == Some(ResourceTab::Plugins) {
            self.tr("搜索插件", "Search plugins")
        } else if self.portal_open() {
            self.tr(
                "搜索资源名称、描述或作者",
                "Search by resource name, description or author",
            )
        } else if self.resource_settings.updates_only {
            self.tr("筛选可更新资源", "Filter available updates")
        } else {
            self.tr("筛选已安装资源", "Filter installed resources")
        }
    }

    fn resource_toolbar(
        &self,
        tab: ResourceTab,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let online = self.browsing_online();
        let filter = if online && tab != ResourceTab::Plugins {
            self.portal_category_picker(cx)
        } else {
            None
        };
        let search = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_1()
            .min_w_0()
            .h(px(40.))
            .px_3()
            .border_1()
            .border_color(if self.resource_search.focus.is_focused(window) {
                palette.strong_line
            } else {
                palette.line
            })
            .rounded(px(7.))
            .child(icon("search", 16., palette.muted))
            .child(self.resource_search_input(cx))
            .when(!self.resource_search.buffer.text.is_empty(), |row| {
                row.child(
                    self.navigation_tooltip(
                        self.icon_button("clear-resource-search", "x", 24.)
                            .tab_index(0)
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.clear_catalog_search(window, cx)
                            })),
                        self.tr("清空搜索", "Clear search"),
                    ),
                )
            });
        let stacked = filter.is_some() && width < 720.;
        let query = div()
            .flex()
            .min_w_0()
            .gap_2()
            .when(stacked, |row| row.w_full())
            .when(!stacked, |row| row.flex_1())
            .child(search)
            .when(online, |row| {
                row.child(
                    self.dialog_button("search-resources", self.tr("查询", "Search"), true, true)
                        .h(px(40.))
                        .px_5()
                        .tab_index(0)
                        .text_size(px(14.))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.resource_search.focus.focus(window);
                            shell.search_portal(cx);
                        })),
                )
            });
        div()
            .flex()
            .gap_2()
            .mb_2()
            .when(stacked, |bar| bar.flex_col())
            .child(query)
            .children(filter)
    }

    pub(super) fn clear_catalog_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resource_search.clear();
        self.resource_settings.installed_page = Default::default();
        self.resource_settings
            .scroll
            .set_offset(point(px(0.), px(0.)));
        self.clear_resource_detail();
        self.resource_search.focus.focus(window);
        if self.browsing_online() {
            self.search_portal(cx);
        }
        cx.notify();
    }

    fn resource_page_content(
        &self,
        tab: ResourceTab,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let message = match &self.resource_settings.catalog {
            _ if self.node.is_none() => "连接节点后可查看资源。",
            None => "正在读取节点资源目录…",
            Some(Err(())) => {
                return div().child(self.text(
                    "当前节点无法提供资源目录。可刷新重试。",
                    14.0,
                    self.palette.danger,
                ));
            }
            Some(Ok(catalog)) => {
                return div()
                    .when(!catalog.protects_saved_references, |body| {
                        body.child(
                            self.text(
                                self.tr(
                                    "当前节点不支持卸载前的引用检查。请更新节点后刷新资源目录。",
                                    "This node cannot check resource references before uninstalling. Update the node and refresh the catalog.",
                                ),
                                13.0,
                                self.palette.muted,
                            )
                            .mb_2(),
                        )
                    })
                    .when(catalog.protects_saved_references && self.resource_project_target().is_none() && !catalog.manages_global_resources, |body| {
                        body.child(
                            self.text(
                                self.tr(
                                    "此节点版本需要先选择项目，才能检查或卸载全局资源。",
                                    "This node version requires a project to inspect or uninstall global resources.",
                                ),
                                13.0,
                                self.palette.muted,
                            )
                            .mb_2(),
                        )
                    })
                    .child(self.resource_page_catalog(tab, catalog, stacked, cx));
            }
        };
        div().child(self.text(message, 14.0, self.palette.muted))
    }

    fn matches_catalog_query(&self, resource: &NativeResource, query: &str) -> bool {
        query.is_empty()
            || matches_installed_search(resource, self.resource_description(resource), query)
    }

    fn resource_page_catalog(
        &self,
        tab: ResourceTab,
        catalog: &NativeCatalog,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let query = self.resource_search.buffer.text.trim().to_lowercase();
        let resources = installed_catalog_rows(catalog, tab);
        const PAGE_SIZE: usize = 10;
        let matching = resources.into_iter().filter(|resource| {
            (!self.resource_settings.updates_only || self.resource_update_offer(resource).is_some())
                && self.matches_catalog_query(resource, &query)
        });
        let pages = matching.clone().count().div_ceil(PAGE_SIZE);
        let (page_query, requested) = &self.resource_settings.installed_page;
        let page = if page_query == &query {
            (*requested).min(pages.saturating_sub(1))
        } else {
            0
        };
        let visible = matching.skip(page * PAGE_SIZE).take(PAGE_SIZE);
        if pages == 0 {
            let message = if self.resource_settings.updates_only {
                if self.resource_settings.offer_read.is_some() {
                    self.tr("正在检查更新…", "Checking updates…")
                } else if matches!(self.resource_settings.resource_offers, Some(Err(_))) {
                    self.tr(
                        "检查更新失败，请刷新。",
                        "Update check failed. Refresh to retry.",
                    )
                } else if !query.is_empty() {
                    self.tr("没有匹配的更新。", "No matching updates.")
                } else {
                    self.tr("此类别没有可用更新。", "No updates in this category.")
                }
            } else if tab == ResourceTab::All && self.installed_plugin_count(&query) > 0 {
                return div();
            } else if query.is_empty() {
                "节点未报告此类型的已安装资源。"
            } else {
                "没有匹配的资源。"
            };
            return div().child(self.text(message, 14.0, palette.muted));
        };
        let layout = div()
            .flex()
            .flex_col()
            .min_w_0()
            .border_1()
            .border_color(palette.line)
            .rounded(px(10.))
            .children(visible.enumerate().map(|(i, resource)| {
                self.resource_page_row(resource, stacked, cx)
                    .when(i > 0, |row| row.border_t_1().border_color(palette.line))
            }));
        let pager = div()
            .flex()
            .items_center()
            .gap_2()
            .when(page > 0, |bar| {
                bar.child(self.installed_page_button(
                    "installed-prev",
                    "上一页",
                    "chevron-left",
                    page - 1,
                    query.clone(),
                    cx,
                ))
            })
            .child(self.text(format!("第 {} / {pages} 页", page + 1), 13.0, palette.muted))
            .when(page + 1 < pages, |bar| {
                bar.child(self.installed_page_button(
                    "installed-next",
                    "下一页",
                    "chevron-right",
                    page + 1,
                    query,
                    cx,
                ))
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(layout)
            .when(pages > 1, |body| body.child(pager.justify_center()))
    }

    fn installed_page_button(
        &self,
        id: &'static str,
        label: &str,
        direction: &'static str,
        page: usize,
        query: String,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        self.catalog_action_button(id, label, direction, true)
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.resource_settings.installed_page = (query.clone(), page);
                shell
                    .resource_settings
                    .scroll
                    .set_offset(point(px(0.), px(0.)));
                shell.clear_resource_detail();
                cx.notify();
            }))
    }

    fn resource_page_row(
        &self,
        resource: &NativeResource,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let reference = resource.reference.clone();
        let expanded = self
            .resource_settings
            .detail
            .as_ref()
            .filter(|item| item.reference == reference);
        let open = expanded.is_some();
        let offer = self.resource_update_offer(resource);
        let (mark, kind) = match resource.kind {
            NativeKind::Package if !portal::is_skill_bundle(resource) => {
                ("package", self.tr("软件包", "Package"))
            }
            NativeKind::Extension => ("blocks", self.tr("扩展", "Extension")),
            _ => ("sparkles", self.tr("技能", "Skill")),
        };
        let scope = match resource.scope {
            NativeScope::Project => self.tr("项目安装", "Project"),
            NativeScope::Global => self.tr("节点全局", "Node global"),
        };
        let version = resource.facts["version"].as_str().filter(|v| !v.is_empty());
        let versions = || {
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .when_some(version, |line, v| {
                    line.child(self.text(format!("v{v}"), 12., palette.muted).truncate())
                })
                .when_some(offer, |line, update| {
                    line.child(icon("arrow-right", 14., palette.muted)).child(
                        self.text(format!("v{}", update.version), 12., palette.info)
                            .font_weight(FontWeight::MEDIUM)
                            .truncate(),
                    )
                })
        };
        let caption = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .flex_1()
            .child(
                self.text(display_name(&resource.name), 14., palette.text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate(),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .when(compact, |line| line.flex_wrap().gap_y_1())
                    .gap_x_2()
                    .min_w_0()
                    .child(
                        self.text(format!("{kind} · {scope}"), 12., palette.muted)
                            .flex_none(),
                    )
                    .when(compact, |line| line.child(versions()))
                    .when(!compact && !open, |line| {
                        line.when_some(self.resource_description(resource), |line, text| {
                            line.child(
                                self.text(format!("·  {text}"), 12., palette.muted)
                                    .min_w_0()
                                    .truncate(),
                            )
                        })
                    }),
            );
        let select = self
            .button("select-installed-resource", "")
            .flex_1()
            .min_w_0()
            .h_auto()
            .py_2()
            .px_2()
            .gap_3()
            .justify_start()
            .tab_index(0)
            .focus(|row| row.bg(palette.hover))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(34.))
                    .rounded(px(8.))
                    .bg(palette.subtle)
                    .child(icon(mark, 18., palette.text)),
            )
            .child(caption)
            .when(!compact, |row| row.child(versions().max_w(px(216.))))
            .when(resource.name.chars().count() > 24, |row| {
                self.navigation_tooltip(row, resource.name.clone())
            })
            .on_click(cx.listener({
                let reference = reference.clone();
                move |shell, _, _, cx| {
                    shell.toggle_resource_detail(&reference);
                    cx.notify();
                }
            }));
        let toggle = self
            .catalog_action_button(
                if open {
                    "collapse-resource"
                } else {
                    "expand-resource"
                },
                if open {
                    self.tr("收起详情", "Collapse details")
                } else {
                    self.tr("展开详情", "Show details")
                },
                if open { "chevron-up" } else { "chevron-down" },
                true,
            )
            .on_click(cx.listener({
                let reference = reference.clone();
                move |shell, _, _, cx| {
                    shell.toggle_resource_detail(&reference);
                    cx.notify();
                }
            }));
        div()
            .id(gpui::SharedString::from(reference))
            .min_w_0()
            .px_2()
            .py_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .child(select)
                    .children(self.resource_update_button(resource, cx))
                    .child(toggle),
            )
            .when_some(expanded, |row, detail| {
                row.child(
                    self.resource_detail(resource, &detail.inspection, false, cx)
                        .mt_0()
                        .mb_1(),
                )
            })
    }

    fn toggle_resource_detail(&mut self, reference: &str) {
        if self
            .resource_settings
            .detail
            .as_ref()
            .is_some_and(|detail| detail.reference == reference)
        {
            self.clear_resource_detail();
        } else {
            self.select_resource(reference.to_owned());
        }
    }

    fn resource_refresh(&self, label: &str, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        self.catalog_action_button("refresh-native-catalog", label, "refresh-cw", true)
            .when(
                self.resource_settings.pending.is_some() || self.portal_read_pending(),
                |button| button.opacity(0.6),
            )
            .on_click(cx.listener(|shell, _, _, cx| shell.refresh_resource_catalogs(cx)))
    }

    fn refresh_resource_catalogs(&mut self, cx: &mut Context<Self>) {
        self.read_resource_catalog(cx);
        if self.portal_open() {
            self.refresh_portal_catalog(cx);
        }
        self.resource_settings.reset_resource_offers();
        self.read_resource_offers(cx);
    }

    pub(super) fn resource_settings(&self, kinds: &[NativeKind], cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let Some(project) = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
        else {
            return div().child(self.text("请先在工作台选择项目。", 13.0, palette.muted));
        };
        if self.node.is_none() {
            return div().child(self.text("连接节点后可查看资源。", 13.0, palette.muted));
        }
        let pending = self.resource_settings.pending.is_some();
        let body = div().flex().flex_col().gap_3().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    self.text(project.name.clone(), 14.0, palette.text)
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(self.resource_refresh("刷新", cx)),
        );
        match &self.resource_settings.catalog {
            None if pending => body.child(self.text("正在读取节点资源目录…", 13.0, palette.muted)),
            None => body,
            Some(Err(())) => body.child(self.text(
                "当前节点无法提供资源目录。可刷新重试。",
                13.0,
                palette.danger,
            )),
            Some(Ok(catalog)) => {
                let resources = installed_resources(catalog, false);
                body.children(kinds.iter().map(|&kind| {
                    let mut rows = resources
                        .iter()
                        .filter(|resource| resource.kind == kind)
                        .peekable();
                    let (label, empty) = match kind {
                        NativeKind::Extension => ("扩展", "节点未报告已安装的扩展。"),
                        NativeKind::Skill => ("技能", "节点未报告已安装的技能。"),
                        NativeKind::Package => {
                            (self.tr("软件包", "Packages"), "节点未报告已安装的软件包。")
                        }
                    };
                    div()
                        .when(kinds.len() > 1, |group| {
                            group.child(
                                self.text(label, 15.0, palette.text)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .mb_2(),
                            )
                        })
                        .when(rows.peek().is_none(), |group| {
                            group.child(self.text(empty, 13.0, palette.muted))
                        })
                        .children(rows.map(|resource| self.resource_row(resource, catalog, cx)))
                }))
            }
        }
    }

    fn resource_row(
        &self,
        resource: &NativeResource,
        catalog: &NativeCatalog,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let caption = resource_caption(resource, catalog);
        let reference = resource.reference.clone();
        let expanded = self
            .resource_settings
            .detail
            .as_ref()
            .filter(|detail| detail.reference == reference);
        div()
            .id(gpui::SharedString::from(reference.clone()))
            .border_t_1()
            .border_color(palette.line)
            .py_2()
            .child(
                self.button("resource-detail", "")
                    .w_full()
                    .h_auto()
                    .min_h(px(44.0))
                    .px_0()
                    .justify_between()
                    .tab_index(0)
                    .focus(|button| button.bg(palette.subtle))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.text(display_name(&resource.name), 14.0, palette.text))
                            .child(self.text(caption, 12.0, palette.muted)),
                    )
                    .child(crate::icons::icon(
                        if expanded.is_some() {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        14.0,
                        palette.muted,
                    ))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.toggle_resource_detail(&reference);
                        cx.notify();
                    })),
            )
            .when_some(expanded, |row, detail| {
                row.child(self.resource_detail(resource, &detail.inspection, true, cx))
            })
    }

    fn resource_detail(
        &self,
        resource: &NativeResource,
        inspection: &Inspection,
        show_update: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let pending = matches!(inspection, Inspection::Pending { .. });
        let reference = resource.reference.clone();
        let can_inspect = self.resource_project_target().is_some()
            || matches!(&self.resource_settings.catalog, Some(Ok(catalog)) if catalog.manages_global_resources);
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .when(can_inspect, |bar| {
                bar.child(
                    self.catalog_action_button(
                        "inspect-native-resource",
                        self.tr("检查资源", "Inspect resource"),
                        "list-checks",
                        !pending,
                    )
                    .when(!pending, |button| {
                        button.on_click(cx.listener(move |shell, _, _, cx| {
                            shell.inspect_resource(reference.clone(), cx);
                        }))
                    }),
                )
            })
            .when(show_update, |bar| {
                bar.children(self.resource_update_button(resource, cx))
            })
            .children(self.resource_change_buttons(resource, cx));
        let info = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(160.))
            .gap_1()
            .when_some(
                resource.facts["source"]
                    .as_str()
                    .filter(|source| !source.trim().is_empty()),
                |body, source| {
                    body.child(self.text(format!("节点来源 · {source}"), 12.0, palette.muted))
                },
            )
            .when_some(self.resource_description(resource), |body, description| {
                body.child(self.text(description.to_owned(), 13.0, palette.text))
            })
            .children(match inspection {
                Inspection::Ready => None,
                Inspection::Pending { .. } => {
                    Some(self.text("正在检查已安装资源…", 13.0, palette.muted))
                }
                Inspection::Finished(true) => {
                    Some(self.text("节点已完成检查。", 13.0, palette.text))
                }
                Inspection::Finished(false) => {
                    Some(self.text("节点未确认检查结果。可重新检查。", 13.0, palette.danger))
                }
            });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_2()
            .mt_2()
            .rounded(px(8.))
            .bg(palette.subtle)
            .child(info)
            .child(actions)
    }
}

fn installed_catalog_rows(catalog: &NativeCatalog, tab: ResourceTab) -> Vec<&NativeResource> {
    let mut rows: Vec<_> = catalog
        .resources
        .iter()
        .filter(|resource| resource.facts["installed"] == true && tab.includes_installed(resource))
        .collect();
    rows.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| (a.scope == NativeScope::Global).cmp(&(b.scope == NativeScope::Global)))
            .then_with(|| a.reference.cmp(&b.reference))
    });
    rows
}

fn matches_installed_search(
    resource: &NativeResource,
    description: Option<&str>,
    query: &str,
) -> bool {
    query.is_empty()
        || resource.name.to_lowercase().contains(query)
        || description.is_some_and(|description| description.to_lowercase().contains(query))
        || (resource.kind == NativeKind::Extension && {
            let query = query.replace('_', "-");
            display_name(&resource.name)
                .replace('_', "-")
                .to_ascii_lowercase()
                .contains(&query)
                || resource.facts["uninstallPackage"]
                    .as_str()
                    .is_some_and(|name| {
                        name.replace('_', "-").to_ascii_lowercase().contains(&query)
                    })
                || feature_entries::matches_extension_name(resource, &query)
        })
}

fn resource_caption(resource: &NativeResource, catalog: &NativeCatalog) -> String {
    caption_with_version(resource, installation_origin(resource, catalog))
}

fn caption_with_version(resource: &NativeResource, origin: &str) -> String {
    resource.facts["version"]
        .as_str()
        .filter(|version| !version.is_empty())
        .map_or_else(
            || origin.to_owned(),
            |version| format!("{origin} · {version}"),
        )
}

#[cfg(test)]
mod installed_catalog_tests {
    use super::*;
    use serde_json::json;
    use work_core::api::NativeScope;

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn resource_categories_are_visible_and_clickable_in_narrow_settings(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                Shell::new(
                    crate::data::Snapshot::fixture(),
                    None,
                    window.appearance(),
                    cx,
                )
            });
            crate::prepare_node_view(&view, window, cx, false);
            crate::Workbench::root(view, window, cx)
        });
        let shell = cx.update(|window, cx| {
            let view = crate::Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            view.update(cx, |shell, cx| {
                shell.open_resource_catalog_settings(window, cx);
                shell.change_catalog_view(ResourceTab::All, false, false, cx);
                shell.resource_search.set_value("review");
            });
            view
        });
        cx.simulate_resize(gpui::size(px(1200.), px(840.)));
        cx.run_until_parked();
        let first = cx.debug_bounds("catalog-type-all").unwrap();
        let last = cx.debug_bounds("catalog-type-plugins").unwrap();
        assert_eq!(first.top(), last.top());

        cx.simulate_resize(gpui::size(px(520.), px(840.)));
        cx.run_until_parked();
        let first = cx.debug_bounds("catalog-type-all").unwrap();
        let last = cx.debug_bounds("catalog-type-plugins").unwrap();
        assert!(last.top() > first.top());
        for (selector, expected) in [
            ("catalog-type-extensions", ResourceTab::Extensions),
            ("catalog-type-skills", ResourceTab::Skills),
            ("catalog-type-plugins", ResourceTab::Plugins),
        ] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.right() <= px(520.));
            cx.simulate_click(bounds.center(), Default::default());
            cx.run_until_parked();
            cx.update(|_, cx| {
                let shell = shell.read(cx);
                assert!(shell.resource_tab == Some(expected));
                assert!(!shell.browsing_online());
                assert_eq!(shell.resource_search.buffer.text, "review");
            });
        }
    }

    #[test]
    fn batch_tool_never_duplicates_a_single_update_or_loses_running_status() {
        use crate::shell::settings::Locale;
        for count in [0, 1] {
            assert!(batch_update_tool(false, count, "review", Locale::ZhCn).is_none());
        }
        assert_eq!(
            batch_update_tool(false, 3, "  ", Locale::ZhCn).unwrap().1,
            "更新全部 (3)"
        );
        assert_eq!(
            batch_update_tool(false, 2, "review", Locale::ZhCn)
                .unwrap()
                .1,
            "更新匹配项 (2)"
        );
        assert_eq!(
            batch_update_tool(true, 0, "review", Locale::EnUs)
                .unwrap()
                .1,
            "Updating…"
        );
    }

    #[test]
    fn refreshing_or_paging_applies_pending_search_from_the_first_page() {
        assert_eq!(catalog_request("", "  review ", 3), (1, "review".into()));
        assert_eq!(
            catalog_request("review", "review ", 3),
            (3, "review".into())
        );
        assert_eq!(catalog_request("review", " ", 3), (1, String::new()));
        assert_eq!(catalog_request("", "", 0), (1, String::new()));
    }

    #[test]
    fn failed_offer_reads_stay_finished_until_the_catalog_is_refreshed() {
        let mut panel = Panel::default();
        assert!(panel.needs_resource_offers());
        panel.resource_offers = Some(Err(()));
        assert!(!panel.needs_resource_offers());
        assert!(panel.offers().is_empty());
        panel.reset_resource_offers();
        assert!(panel.needs_resource_offers());
    }

    #[test]
    fn management_keeps_identical_installations_in_both_scopes() {
        let project = NativeResource {
            reference: "project".into(),
            scope: NativeScope::Project,
            kind: NativeKind::Package,
            name: "skills-bundle".into(),
            facts: json!({"installed": true, "recordedDigest": "same", "version": "1.0.0",
                "portal": {"kind": "skill", "repository": "https://github.com/example/skills"}}),
        };
        let global = NativeResource {
            reference: "global".into(),
            scope: NativeScope::Global,
            ..project.clone()
        };
        let mut missing = project.clone();
        missing.reference = "missing".into();
        missing.facts["installed"] = json!(false);
        let catalog = NativeCatalog {
            protects_saved_references: true,
            manages_global_resources: true,
            profile: json!({}),
            diagnostics: vec![],
            resources: vec![global, missing, project],
        };
        let rows = installed_catalog_rows(&catalog, ResourceTab::Skills);
        assert_eq!(installed_catalog_rows(&catalog, ResourceTab::All).len(), 2);
        assert_eq!(
            rows.iter()
                .map(|row| row.reference.as_str())
                .collect::<Vec<_>>(),
            ["project", "global"]
        );
    }

    #[test]
    fn searches_for_registered_extension_names_and_aliases() {
        let mut resource = NativeResource {
            reference: "web".into(),
            scope: NativeScope::Global,
            kind: NativeKind::Extension,
            name: "librpi_web_extension-v0.1.114-753d494ce6514139983395f0a4d6f8f4".into(),
            facts: json!({"uninstallPackage": "rpi-web"}),
        };
        assert!(matches_installed_search(&resource, None, "rpi-web"));
        assert!(matches_installed_search(&resource, None, "rpi_web"));
        assert!(matches_installed_search(&resource, None, "web-ext"));
        assert!(!matches_installed_search(&resource, None, "rpi-host"));
        resource.facts = json!({});
        assert!(matches_installed_search(&resource, None, "rpi-web"));
    }
}
