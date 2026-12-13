//! Browse online resources and manage node-wide and project installations.

use std::collections::{HashMap, HashSet};

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, FontWeight, ScrollHandle, Task, Window, div,
    point, prelude::*, px,
};
use gpui_component::{
    button::Button,
    menu::{DropdownMenu, PopupMenuItem},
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
    Packages,
    Extensions,
    Skills,
    Plugins,
}

impl ResourceTab {
    fn kind(self) -> Option<NativeKind> {
        match self {
            Self::Packages => Some(NativeKind::Package),
            Self::Extensions => Some(NativeKind::Extension),
            Self::Skills => Some(NativeKind::Skill),
            Self::Plugins => None,
        }
    }

    pub(super) fn includes_installed(self, resource: &NativeResource) -> bool {
        self.kind() == Some(resource.kind)
            || (self == Self::Skills && portal::is_skill_bundle(resource))
    }
}

#[derive(Default)]
pub(super) struct Panel {
    pending: Option<Task<()>>,
    catalog: Option<Result<NativeCatalog, ()>>,
    detail: Option<Detail>,
    scroll: ScrollHandle,
    more_actions: bool,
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
    browsing_for: Option<configuration::EditTarget>,
    downloads: bool,
    updates_only: bool,
    global_only: bool,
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
            self.resource_tab = Some(ResourceTab::Packages);
            self.read_resource_catalog(cx);
            self.set_portal_mode(online, cx);
        } else if self.resource_settings.catalog.is_none() {
            self.read_resource_catalog(cx);
        }
    }

    pub(super) fn prepare_resource_configuration(&mut self, scroll: ScrollHandle) {
        self.resource_settings.scroll = scroll;
        self.resource_tab.get_or_insert(ResourceTab::Packages);
    }

    fn resource_project_target(&self) -> Option<ProjectTarget> {
        self.node.as_ref()?;
        let panel = &self.resource_settings;
        let node = self.navigation_node_key();
        if let Some(editor) = &panel.editor {
            return (editor.target().node == node).then(|| editor.target().clone());
        }
        if let Some(origin) = &panel.browsing_for {
            return (origin.project.node == node).then(|| origin.project.clone());
        }
        if panel.global_only {
            return None;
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

    pub(super) fn confirmed_extension(&self, name: &str) -> bool {
        self.resource_settings
            .catalog
            .as_ref()
            .is_some_and(|result| {
                result.as_ref().is_ok_and(|catalog| {
                    feature_entries::installation(catalog, name) == Installation::Installed
                })
            })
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
        if self.resource_inspect_focus.is_focused(window) {
            scroll.scroll_to_bottom();
        } else if self.resource_search.focus.is_focused(window)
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
        [
            ResourceTab::Packages,
            ResourceTab::Skills,
            ResourceTab::Extensions,
        ]
        .into_iter()
        .find(|tab| {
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
            button.child(icon("spinner", 20.0, color).with_animation(
                "catalog-progress-spin",
                Animation::new(std::time::Duration::from_millis(900)).repeat(),
                |ring, progress| {
                    ring.with_transformation(gpui::Transformation::rotate(gpui::radians(
                        progress * std::f32::consts::TAU,
                    )))
                },
            ))
        };
        self.navigation_tooltip(button, label)
    }

    fn catalog_action_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &str,
        shape: &'static str,
        enabled: bool,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let color = match (enabled, shape) {
            (true, "trash") => palette.danger,
            (true, "plus" | "arrow-up") => palette.info,
            (true, _) => palette.text,
            (false, _) => palette.muted,
        };
        let button = self
            .button_frame(id)
            .size(px(32.0))
            .px_0()
            .rounded_full()
            .border_1()
            .border_color(palette.line)
            .bg(palette.bg)
            .when(enabled, |button| {
                button
                    .tab_index(0)
                    .focus(|button| button.border_color(color))
                    .hover(|button| button.bg(palette.hover).border_color(palette.strong_line))
            })
            .when(!enabled, |button| button.cursor_default())
            .child(icon(shape, 15.0, color));
        self.navigation_tooltip(button, label.to_owned())
    }

    fn catalog_update_button(
        &self,
        id: &'static str,
        busy: bool,
        count: usize,
        enabled: bool,
    ) -> Option<gpui::Stateful<Div>> {
        if !busy && count == 0 {
            return None;
        }
        let label = if busy {
            self.tr("正在更新…", "Updating…").to_owned()
        } else {
            format!("{} ({count})", self.tr("更新全部", "Update all"))
        };
        Some(
            self.dialog_button(id, &label, enabled, false)
                .h(Self::FORM_ACTION_HEIGHT)
                .when(enabled, |b| b.tab_index(0)),
        )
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

    fn resource_navigation(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.resource_settings;
        let plugin = self.resource_tab == Some(ResourceTab::Plugins);
        let online = if plugin {
            !panel.plugins.installed
        } else {
            self.portal_open()
        };
        let counted = |label: &str, n: usize| {
            if n > 0 {
                format!("{label} ({n})")
            } else {
                label.to_owned()
            }
        };
        let installed = self
            .resource_tab
            .filter(|_| !plugin)
            .zip(
                panel
                    .catalog
                    .as_ref()
                    .and_then(|result| result.as_ref().ok()),
            )
            .map_or_else(Vec::new, |(tab, catalog)| {
                installed_catalog_rows(catalog, tab)
            });
        let updates = installed
            .iter()
            .filter(|r| self.resource_update_offer(r).is_some())
            .count();
        let tabs = [
            ("online", self.tr("发现资源", "Discover").to_owned(), online),
            (
                "installed",
                counted(self.tr("已安装", "Installed"), installed.len()),
                !online && !panel.updates_only,
            ),
            (
                "updates",
                counted(self.tr("可更新", "Updates"), updates),
                panel.updates_only,
            ),
            (
                "downloads",
                counted(
                    self.tr("下载任务", "Downloads"),
                    self.resource_download_count(),
                ),
                false,
            ),
        ];
        let nav = div().flex().flex_wrap().gap_1().mb_3().children(
            tabs.into_iter()
                .filter(|(id, _, _)| !plugin || *id != "updates")
                .map(|(id, label, active)| {
                    self.resource_segment(
                        id,
                        &label,
                        if panel.downloads {
                            id == "downloads"
                        } else {
                            active
                        },
                    )
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if id == "downloads" {
                            shell.show_resource_downloads(window, cx);
                            return;
                        }
                        let panel = &mut shell.resource_settings;
                        panel.downloads = false;
                        panel.scroll.set_offset(point(px(0.), px(0.)));
                        panel.updates_only = id == "updates";
                        if plugin {
                            shell.select_plugin_source(id == "online", cx);
                        } else {
                            shell.switch_portal_tab(id == "online", window, cx);
                        }
                        cx.notify();
                    }))
                }),
        );
        if let Some(origin) = panel.browsing_for.clone()
            && let Some(label) = origin.label(self)
        {
            return div()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .mb_2()
                        .child(
                            self.text(label, 13., self.palette.text)
                                .min_w_0()
                                .truncate(),
                        )
                        .child(
                            self.button(
                                "resume-quick",
                                self.tr("返回快捷设置", "Back to quick settings"),
                            )
                            .tab_index(0)
                            .on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    shell.resume_resource_editor(origin.clone(), window, cx)
                                },
                            )),
                        ),
                )
                .child(nav);
        }
        nav
    }

    fn reload_resource_scope(&mut self, global_only: bool, cx: &mut Context<Self>) {
        let panel = &mut self.resource_settings;
        panel.global_only = global_only;
        panel.pending = None;
        panel.installed_page = (String::new(), 0);
        panel.reset_resource_offers();
        panel.more_actions = false;
        self.read_resource_catalog(cx);
    }

    fn resource_filter_menu<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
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
        Button::new(id)
            .dropdown_caret(true)
            .h(Self::FORM_ACTION_HEIGHT)
            .child(
                self.text(label, 13., self.palette.text)
                    .max_w(px(216.))
                    .truncate(),
            )
            .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |menu, _, _| {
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
            })
    }

    fn resource_scope_picker(&self, cx: &mut Context<Self>) -> Div {
        let project = self
            .project
            .and_then(|i| self.snapshot.projects.get(i))
            .filter(|p| !p.removed);
        let row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .mb_3()
            .child(self.text(self.tr("作用范围", "Scope"), 13., self.palette.muted));
        let row = if let Some(project) = project {
            let project = project_label(&project.name, &project.path, &project.id);
            let options = vec![
                (
                    false,
                    format!("{} · {project}", self.tr("项目与全局", "Project + global")),
                ),
                (true, self.tr("仅节点全局", "Global only").to_owned()),
            ];
            row.child(self.resource_filter_menu(
                "catalog-scope",
                options,
                self.resource_settings.global_only,
                |shell, global_only, cx| {
                    if shell.resource_settings.global_only != global_only {
                        shell.reload_resource_scope(global_only, cx);
                    }
                },
                cx,
            ))
        } else {
            row.child(self.text(self.tr("节点全局", "Node global"), 13., self.palette.text))
        };
        row.child(
            self.text(self.navigation_node_label(), 13., self.palette.muted)
                .min_w_0()
                .truncate(),
        )
    }

    fn resource_page_body(
        &self,
        tab: ResourceTab,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let body = div().child(self.resource_navigation(cx));
        if self.resource_settings.downloads {
            return body.child(self.resource_downloads(cx));
        }
        let body = body
            .when(
                tab != ResourceTab::Plugins
                    && self.node.is_some()
                    && self.resource_settings.browsing_for.is_none(),
                |body| body.child(self.resource_scope_picker(cx)),
            )
            .child(self.resource_toolbar(tab, width, window, cx));
        let Some(kind) = tab.kind() else {
            return body.child(self.plugin_page(cx));
        };
        body.children(self.resource_batch_notice(tab))
            .children(self.resource_install_notice(Some(kind)))
            .children(self.portal_install_notice(cx))
            .child(if self.portal_open() {
                self.portal_catalog(width, cx)
            } else {
                self.resource_page_content(tab, width < 640.0, cx)
            })
            .when(self.node.is_some() && !self.portal_open(), |body| {
                body.child(self.resource_more_actions(kind, cx))
            })
    }

    fn resource_more_actions(&self, kind: NativeKind, cx: &mut Context<Self>) -> Div {
        let expanded = self.resource_settings.more_actions;
        let label = if expanded {
            self.tr("收起更多操作", "Hide more actions")
        } else {
            self.tr("更多操作", "More actions")
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .mt_2()
            .child(
                self.catalog_action_button("resource-more-actions", label, "ellipsis", true)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.resource_settings.more_actions =
                            !shell.resource_settings.more_actions;
                        cx.notify();
                    })),
            )
            .when(expanded, |section| {
                section.child(
                    div().flex().flex_wrap().gap_2().children(
                        [
                            self.resource_configuration_button(cx),
                            self.resource_install_button(kind, cx),
                        ]
                        .into_iter()
                        .flatten(),
                    ),
                )
            })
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

    fn resource_toolbar(
        &self,
        tab: ResourceTab,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let plugins = tab == ResourceTab::Plugins;
        let online = if plugins {
            !self.resource_settings.plugins.installed
        } else {
            self.portal_open()
        };
        let kinds = self.resource_segments(
            [
                (ResourceTab::Packages, self.tr("软件包", "Packages")),
                (ResourceTab::Extensions, self.tr("扩展", "Extensions")),
                (ResourceTab::Skills, self.tr("技能", "Skills")),
                (ResourceTab::Plugins, self.tr("插件", "Plugins")),
            ]
            .map(|(entry, label)| {
                self.resource_segment(("resource-tab", entry as usize), label, tab == entry)
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if shell.resource_tab != Some(entry) {
                            shell.resource_tab = Some(entry);
                            if entry == ResourceTab::Plugins {
                                shell.resource_settings.updates_only = false;
                            }
                            shell.switch_portal_tab(online, window, cx);
                            if entry == ResourceTab::Plugins {
                                shell.select_plugin_source(online, cx);
                            }
                        }
                    }))
            }),
        );
        let filters = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(kinds)
            .when(online && !plugins, |row| {
                row.children(self.portal_category_picker(cx))
            });
        let refresh_label = if online {
            self.tr("刷新目录", "Refresh Catalog")
        } else {
            self.tr("刷新已安装", "Refresh Installed")
        };
        let refresh = if plugins {
            Some(self.plugin_refresh_button(refresh_label, cx))
        } else {
            self.node
                .as_ref()
                .map(|_| self.resource_refresh(refresh_label, cx))
        };
        let update = if plugins {
            self.plugin_update_all_button(cx)
        } else {
            self.resource_update_all_button(tab, cx)
        };
        let search = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_1()
            .min_w_0()
            .h(px(34.0))
            .pl_2()
            .border_1()
            .border_color(if self.resource_search.focus.is_focused(window) {
                palette.strong_line
            } else {
                palette.line
            })
            .rounded(px(7.0))
            .when(!online, |search| {
                search.child(icon("search", 14.0, palette.muted))
            })
            .child(self.resource_search_input(cx))
            .when(online, |search| {
                search.child(
                    self.navigation_tooltip(
                        self.icon_button(
                            "search-resources",
                            "search",
                            Self::FORM_ACTION_HEIGHT.into(),
                        )
                        .h(Self::FORM_ACTION_HEIGHT)
                        .tab_index(0)
                        .focus(|b| b.bg(palette.hover))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.resource_search.focus.focus(window);
                            shell.search_portal(cx);
                        })),
                        self.tr("搜索", "Search"),
                    ),
                )
            });
        let has_actions = refresh.is_some() || update.is_some();
        let stacked = width < 1040.;
        let separate_actions = update.is_some() && width < 396.;
        let controls = div()
            .flex()
            .items_center()
            .gap_2()
            .when(stacked, |row| row.w_full())
            .when(!stacked, |row| row.w(px(412.)).flex_none())
            .when(separate_actions, |row| row.flex_col().items_end())
            .child(search.when(separate_actions, |s| s.flex_none().w_full()))
            .when(has_actions, |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_none()
                        .gap_2()
                        .children(refresh)
                        .children(update),
                )
            });
        div()
            .flex()
            .gap_2()
            .mb_3()
            .when(stacked, |toolbar| toolbar.flex_col())
            .when(!stacked, |toolbar| toolbar.items_center().justify_between())
            .child(filters)
            .child(controls)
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
                && matches_installed_search(resource, self.resource_description(resource), &query)
        });
        let pages = matching.clone().count().div_ceil(PAGE_SIZE);
        let (page_query, requested) = &self.resource_settings.installed_page;
        let page = if page_query == &query {
            (*requested).min(pages.saturating_sub(1))
        } else {
            0
        };
        let visible = matching.skip(page * PAGE_SIZE).take(PAGE_SIZE);
        let detail = self.resource_settings.detail.as_ref();
        let selected = detail
            .and_then(|detail| {
                visible
                    .clone()
                    .find(|resource| resource.reference == detail.reference)
            })
            .or_else(|| visible.clone().next());
        let Some(selected) = selected else {
            let message = if self.resource_settings.updates_only && query.is_empty() {
                if self.resource_settings.offer_read.is_some() {
                    self.tr("正在检查更新…", "Checking updates…")
                } else if matches!(self.resource_settings.resource_offers, Some(Err(_))) {
                    self.tr(
                        "检查更新失败，请刷新。",
                        "Update check failed. Refresh to retry.",
                    )
                } else {
                    self.tr("此类别没有可用更新。", "No updates in this category.")
                }
            } else if query.is_empty() {
                "节点未报告此类型的已安装资源。"
            } else {
                "没有匹配的资源。"
            };
            return div().child(self.text(message, 14.0, palette.muted));
        };
        let inspection = detail
            .filter(|detail| detail.reference == selected.reference)
            .map_or(&Inspection::Ready, |detail| &detail.inspection);
        let layout = div()
            .flex()
            .items_start()
            .gap_3()
            .when(stacked, |layout| layout.flex_col())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .when(stacked, |list| list.w_full())
                    .when(!stacked, |list| list.flex_1())
                    .children(visible.map(|resource| {
                        self.resource_page_row(
                            resource,
                            resource.reference == selected.reference,
                            cx,
                        )
                    })),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_none()
                    .border_color(palette.line)
                    .when(stacked, |detail| detail.border_t_1().w_full().pt_3())
                    .when(!stacked, |detail| detail.border_l_1().w(px(300.0)).pl_3())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(self.resource_mark(34.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .child(
                                        self.text(display_name(&selected.name), 16.0, palette.text)
                                            .font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .child(self.text(
                                        installed_scope_caption(selected),
                                        12.0,
                                        palette.muted,
                                    )),
                            ),
                    )
                    .child(self.resource_detail(selected, inspection, false, cx)),
            );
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
            .when(pages > 1, |body| body.child(pager))
            .child(layout)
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
                shell.clear_resource_detail();
                cx.notify();
            }))
    }

    fn resource_page_row(
        &self,
        resource: &NativeResource,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        let reference = resource.reference.clone();
        let remove = self.resource_remove_button(resource, cx);
        let update = self.resource_update_button(resource, cx);
        let select = self
            .button("select-installed-resource", "")
            .h_auto()
            .w_full()
            .min_h(px(42.0))
            .py_1()
            .px_2()
            .rounded(px(7.0))
            .gap_2()
            .justify_start()
            .tab_index(0)
            .border_1()
            .border_color(gpui::transparent_black())
            .when(selected, |row| {
                row.bg(palette.subtle).border_color(palette.line)
            })
            .focus(|row| row.border_color(palette.strong_line))
            .child(self.resource_mark(28.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap_2()
                            .child(
                                self.text(display_name(&resource.name), 14.0, palette.text)
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate(),
                            )
                            .child(
                                self.text(installed_scope_caption(resource), 12.0, palette.muted)
                                    .truncate(),
                            ),
                    )
                    .when_some(self.resource_update_offer(resource), |row, offer| {
                        row.child(self.text(
                            format!(
                                "{} v{}",
                                self.tr("可更新至", "Update available"),
                                offer.version
                            ),
                            12.0,
                            palette.info,
                        ))
                    })
                    .when_some(self.resource_description(resource), |row, description| {
                        row.child(
                            self.text(description.to_owned(), 13.0, palette.muted)
                                .truncate(),
                        )
                    }),
            )
            .on_click(cx.listener({
                let reference = reference.clone();
                move |shell, _, _, cx| {
                    shell.select_resource(reference.clone());
                    cx.notify();
                }
            }));
        div()
            .id(gpui::SharedString::from(reference))
            .flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(select.flex_1().min_w_0())
            .children(update)
            .children(remove)
    }

    fn resource_mark(&self, size: f32) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .flex_none()
            .size(px(size))
            .items_center()
            .justify_center()
            .rounded(px(9.0))
            .border_1()
            .border_color(palette.strong_line)
            .bg(palette.bg)
            .child(icon("blocks", size * 0.46, palette.muted))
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
                        let selection = &mut shell.resource_settings.detail;
                        *selection = (!selection
                            .as_ref()
                            .is_some_and(|item| item.reference == reference))
                        .then(|| Detail {
                            reference: reference.clone(),
                            inspection: Inspection::Ready,
                        });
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
        show_remove: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let pending = matches!(inspection, Inspection::Pending { .. });
        let reference = resource.reference.clone();
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .p_3()
            .mt_2()
            .rounded(px(8.0))
            .bg(palette.subtle)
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
            .when(
                self.resource_project_target().is_some()
                    || self
                        .resource_settings
                        .catalog
                        .as_ref()
                        .is_some_and(|catalog| {
                            catalog
                                .as_ref()
                                .is_ok_and(|catalog| catalog.manages_global_resources)
                        }),
                |body| {
                    body.child(
                        self.catalog_action_button(
                            "inspect-native-resource",
                            self.tr("从节点检查", "Inspect on Node"),
                            "search",
                            true,
                        )
                        .when(self.resource_tab.is_some(), |button| {
                            button.track_focus(&self.resource_inspect_focus)
                        })
                        .when(pending, |button| button.opacity(0.6))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.inspect_resource(reference.clone(), cx);
                        })),
                    )
                },
            )
            .when(show_remove, |detail| {
                detail.children(self.resource_update_button(resource, cx))
            })
            .children(self.resource_change_buttons(resource, show_remove, cx))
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
            })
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

fn installed_scope_caption(resource: &NativeResource) -> String {
    let origin = match resource.scope {
        NativeScope::Project => "项目安装",
        NativeScope::Global => "节点全局",
    };
    caption_with_version(resource, origin)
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
