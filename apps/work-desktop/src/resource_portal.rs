use super::{
    ManagementTarget, ResourceTab, Shell, install::resource_install_rejected,
    installed_catalog_rows,
};
use crate::shell::InstallFeedback;
use crate::shell::feature_entries::matches_extension_name;
use gpui::prelude::*;
use gpui::{
    Context, Div, FocusHandle, FontWeight, Pixels, Point, PromptButton, PromptLevel, Task, Window,
    div, point, px,
};
use work_core::api::{
    NativeCatalog, NativeCopySource, NativeKind, NativeResource, NativeScope, PortalCatalog,
    PortalDownloadCancel, PortalDownloadProgress as Progress, PortalInstall, PortalOrigin,
    PortalPackage, PortalQuery, PortalUpdate, newer_resource_version,
};

fn acquisition_detail(error: &work_client::ClientError, chinese: bool) -> String {
    use work_client::{ClientError, LocalError};
    use work_core::api::portal_failure as failure;

    let reason = match error {
        ClientError::PortalAcquisitionFailed(message) => message.as_str(),
        ClientError::Local(LocalError::PortalUnavailable(message)) => *message,
        _ => return error.to_string(),
    };
    if !chinese {
        return reason.to_owned();
    }
    match reason {
        failure::CATALOG_INTERNAL => "资源目录服务异常（HTTP 500），请稍后刷新目录。",
        failure::CATALOG_UNAVAILABLE => "资源目录服务暂时不可用，请稍后刷新目录。",
        work_host::download_tls::REJECTED => "已拒绝连接。服务器证书校验失败，可能存在 HTTPS 拦截或中间人攻击。请核对指定的 CA、主机名和证书有效期。",
        work_host::download_tls::EXTERNAL_DOWNLOAD => "已阻止下载。外部安装程序无法保证只信任指定的 CA。",
        "Exclusive TLS trust requires HTTPS" => "已拒绝明文连接。仅信任指定 CA 时必须使用 HTTPS。",
        "Exclusive TLS trust requires RPI_CA_BUNDLE_FILE" => "已阻止连接。请在节点的「工作协同 → 登录与安全」中选择 CA 证书，或配置 RPI_CA_BUNDLE_FILE。",
        "portal TLS certificate verification failed" => {
            "资源目录证书校验失败。请检查节点系统信任的根证书或配置 RPI_CA_BUNDLE_FILE。"
        }
        "portal TLS handshake failed" => "与资源目录的 TLS 握手失败。请检查节点网络和代理设置。",
        "portal unavailable" => "无法连接资源目录，请检查节点网络后重试。",
        "portal returned an unsuccessful status; refresh the catalog" => {
            "资源目录请求失败，请稍后刷新目录。"
        }
        failure::MANIFEST_MISSING => "找不到此版本的发行清单（HTTP 404）。请刷新目录后核对版本。",
        failure::ARCHIVE_MISSING => "找不到此平台的安装包（HTTP 404）。请核对该版本的发布文件。",
        failure::MIRROR_MISS_TIMEOUT => {
            "镜像缺少发布文件（HTTP 404），备用下载也已超时。请检查节点的「工作协同」设置后重试。"
        }
        failure::MIRROR_MISS_NETWORK => {
            "镜像缺少发布文件（HTTP 404），备用源也无法连接。请检查节点的代理设置。"
        }
        failure::TIMEOUT => "资源下载超时。请检查节点的「工作协同」设置后重试。",
        failure::NETWORK => "无法连接下载源。请检查节点的网络和代理设置。",
        failure::INTEGRITY => "安装包校验失败，已停止安装。请核对发布文件或更换下载源。",
        failure::TARGET => "此版本没有适用于当前节点平台的安装包。请选择兼容的版本。",
        failure::DENIED => "下载源拒绝访问（HTTP 401/403）。请检查节点的下载设置。",
        failure::INVALID_RELEASE => "发行清单无效或与所选资源不匹配。请刷新目录后核对版本。",
        failure::UNKNOWN => {
            "获取资源失败，尚未安装。请查看节点 artifacts/portal 目录中本次下载的 installer.log。"
        }
        _ if reason.starts_with("prebuilt acquisition failed (") => {
            "节点未能获取安装包。请查看节点 artifacts/portal 目录中本次下载的 installer.log。"
        }
        _ => reason,
    }
    .to_owned()
}

#[derive(Default)]
pub(super) struct Panel {
    online: bool,
    query: PortalQuery,
    categories: std::collections::BTreeSet<String>,
    catalog: Option<Result<PortalCatalog, String>>,
    read: Option<Task<()>>,
    pub(super) form: Option<Review>,
}

#[derive(Default)]
pub(super) struct Install {
    pending: Vec<Download>,
    unread: bool,
    results: Vec<(InstallTarget, InstallFeedback, String)>,
    batches: Vec<BatchUpdate>,
}

struct BatchUpdate {
    target: ManagementTarget,
    tab: ResourceTab,
    total: usize,
    finished: usize,
    failures: Vec<String>,
}

impl BatchUpdate {
    fn running(&self) -> bool {
        self.finished < self.total
    }
}

struct Download {
    id: String,
    target: InstallTarget,
    client: work_client::WorkspaceClient,
    // None means the node replied and the desktop is reading the catalog back.
    phase: Option<Progress>,
    cancelling: bool,
    cancel_message: Option<String>,
    _task: Task<()>,
}

impl Download {
    fn cancellable(&self) -> bool {
        !self.target.copying
            && !matches!(
                self.phase,
                None | Some(Progress::Installing | Progress::Cancelled)
            )
    }
}

fn transfer_percent(phase: Option<Progress>) -> Option<u64> {
    match phase? {
        Progress::Transferring { received, total } if total > 0 && received <= total => {
            Some(((u128::from(received) * 100) / u128::from(total)) as u64)
        }
        _ => None,
    }
}

impl Install {
    pub(super) fn in_progress(&self, node: Option<&str>) -> bool {
        let matches_node = |target: &str| node.is_none_or(|node| target == node);
        self.pending
            .iter()
            .any(|job| matches_node(&job.target.node))
            || self
                .batches
                .iter()
                .any(|batch| matches_node(&batch.target.node) && batch.running())
    }

    fn active(&self, entry: &PortalPackage) -> Option<&Download> {
        self.pending
            .iter()
            .rev()
            .find(|job| job.target.matches(entry))
    }

    fn result(&self, entry: &PortalPackage) -> Option<&(InstallTarget, InstallFeedback, String)> {
        self.results
            .iter()
            .rev()
            .find(|(target, _, _)| target.matches(entry))
    }
}

#[derive(Clone)]
struct InstallTarget {
    origin: Option<super::configuration::BrowseOrigin>,
    installed_choice: Option<InstalledChoice>,
    node: String,
    project: Option<String>,
    scope: NativeScope,
    kind: NativeKind,
    entry: PortalPackage,
    destination: String,
    update: Option<PortalUpdate>,
    copying: bool,
}

// References include the project ID, even for global resources. Resolve the
// exact verified installation again in the originating project's catalog.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct InstalledChoice {
    scope: NativeScope,
    kind: NativeKind,
    name: String,
    version: String,
    digest: String,
    repository: String,
    source_kind: NativeKind,
}

impl InstalledChoice {
    fn from_resource(resource: &NativeResource) -> Option<Self> {
        let origin = portal_origin(resource)?;
        Some(Self {
            scope: resource.scope,
            kind: resource.kind,
            name: resource.name.clone(),
            version: resource.facts["version"].as_str()?.into(),
            digest: resource.facts["recordedDigest"].as_str()?.into(),
            repository: origin.repository,
            source_kind: origin.kind,
        })
    }

    pub(super) fn resolve<'a>(&self, catalog: &'a NativeCatalog) -> Option<&'a NativeResource> {
        catalog.resources.iter().find(|resource| {
            resource.kind == self.kind
                && resource.scope == self.scope
                && resource.name == self.name
                && Self::from_resource(resource).as_ref() == Some(self)
        })
    }
}

impl InstallTarget {
    fn matches(&self, entry: &PortalPackage) -> bool {
        self.entry.kind == entry.kind
            && self.entry.name == entry.name
            && self.entry.version == entry.version
            && self.entry.repository == entry.repository
    }

    fn release(&self) -> String {
        format!("{} v{}", self.entry.name, self.entry.version)
    }

    fn visible_from(&self, shell: &Shell) -> bool {
        self.node == shell.navigation_node_key()
            && self.project.as_ref().is_none_or(|project| {
                shell
                    .resource_project_target()
                    .is_some_and(|selected| selected.project == *project)
            })
    }
}

pub(super) struct Review {
    entry: PortalPackage,
    back: FocusHandle,
    kind: NativeKind,
    scope: NativeScope,
    state: ReviewState,
    update: Option<(ManagementTarget, PortalUpdate)>,
    list_offset: Point<Pixels>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReviewState {
    Ready,
    Submitted,
    Retry,
}

impl ResourceTab {
    fn entry_kind(self, kind: &str) -> Option<NativeKind> {
        let entry_tab = match kind {
            "package" => Self::Packages,
            "extension" => Self::Extensions,
            "skill" => Self::Skills,
            _ => return None,
        };
        if self != Self::All && self != entry_tab {
            return None;
        }
        entry_tab.kind()
    }

    fn portal_kind(self) -> Option<&'static str> {
        match self {
            Self::All => Some(""),
            Self::Packages => Some("package"),
            Self::Extensions => Some("extension"),
            Self::Skills => Some("skill"),
            Self::Plugins => None,
        }
    }
}

// Only a unique prebuilt extension with this exact name may open its trust review.
// An unavailable or ambiguous result stays in the ordinary, filtered catalog.
fn guided_extension<'a>(entries: &'a [PortalPackage], name: &str) -> Option<&'a PortalPackage> {
    let mut matching = entries
        .iter()
        .filter(|entry| entry.kind == "extension" && entry.name == name);
    let entry = matching.next()?;
    (entry.build_mode == "prebuilt" && matching.next().is_none()).then_some(entry)
}

impl Shell {
    pub(in crate::shell) fn open_extension_catalog(
        &mut self,
        name: &'static str,
        scroll: gpui::ScrollHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.resource_tab = Some(ResourceTab::Extensions);
        self.resource_settings.scroll = scroll;
        self.resource_search.set_value(name);
        self.resource_settings.portal = Panel {
            online: true,
            ..Panel::default()
        };
        self.read_resource_catalog(cx);
        if self.extension_downloading(name) {
            self.resource_settings.downloads = true;
            self.resource_settings.portal_install.unread = false;
        } else {
            self.read_portal(1, name.to_owned(), Some(window.window_handle()), cx);
        }
    }

    pub(crate) fn portal_open(&self) -> bool {
        self.resource_settings.portal.online && self.resource_tab.is_some()
    }

    pub(super) fn set_portal_mode(&mut self, online: bool, cx: &mut Context<Self>) {
        self.resource_search.clear();
        self.switch_portal_tab(online, cx);
    }

    // Changing a user-facing filter keeps the search term. External entry points
    // use set_portal_mode to begin a new search.
    pub(super) fn switch_portal_tab(&mut self, online: bool, cx: &mut Context<Self>) {
        self.resource_settings.portal = Panel {
            online,
            ..Panel::default()
        };
        self.resource_settings.reset_resource_offers();
        self.resource_settings.installed_page = (String::new(), 0);
        self.clear_resource_detail();
        self.resource_settings
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        if self.resource_tab == Some(ResourceTab::Plugins) {
            self.select_plugin_source(online, cx);
        } else if online {
            self.search_portal(cx);
        }
        self.read_resource_offers(cx);
        cx.notify();
    }

    // Keep only the last confirmed update hint per scope. A sidebar render
    // should never need to query the registry or another node.
    pub(super) fn remember_available_updates(&mut self) {
        let (Some(target), Some(tab), Some(Ok(catalog)), Some(Ok(offers))) = (
            self.resource_management_target(),
            self.resource_tab,
            &self.resource_settings.catalog,
            &self.resource_settings.resource_offers,
        ) else {
            return;
        };
        for kind in ResourceTab::NATIVE_TYPES {
            if tab != ResourceTab::All && tab != kind {
                continue;
            }
            let key = (target.clone(), kind);
            if available_updates(catalog, kind, offers).next().is_some() {
                self.resource_settings.known_updates.insert(key);
            } else {
                self.resource_settings.known_updates.remove(&key);
            }
        }
    }

    pub(super) fn read_resource_offers(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.resource_settings;
        if panel.editor.is_some() || !panel.needs_resource_offers() {
            return;
        }
        let Some(node) = &self.node else { return };
        let kinds = match (self.resource_tab, panel.catalog.as_ref()) {
            (Some(ResourceTab::Extensions), _) => vec!["extension"],
            (Some(ResourceTab::Skills), Some(Ok(catalog)))
                if catalog.resources.iter().any(is_skill_bundle) =>
            {
                vec!["skill"]
            }
            (Some(tab @ (ResourceTab::All | ResourceTab::Packages)), Some(Ok(catalog))) => {
                let mut kinds = Vec::new();
                for resource in &catalog.resources {
                    if let Some(origin) = portal_origin(resource).filter(|origin| {
                        tab == ResourceTab::All || origin.installed_kind() == NativeKind::Package
                    }) && !kinds.contains(&origin.catalog_kind())
                    {
                        kinds.push(origin.catalog_kind());
                    }
                }
                kinds
            }
            _ => return,
        };
        if kinds.is_empty() {
            panel.resource_offers = Some(Ok(Vec::new()));
            self.remember_available_updates();
            return;
        }
        let read = node.read_resource_offers(kinds);
        let cancel = crate::data::AbortRead(read.abort_handle());
        panel.offer_read = Some(cx.spawn(async move |this, cx| {
            let _cancel = cancel;
            let entries = read.await.ok().and_then(Result::ok).ok_or(());
            let _ = this.update(cx, |shell, cx| {
                shell.resource_settings.offer_read = None;
                shell.resource_settings.resource_offers = Some(entries);
                shell.remember_available_updates();
                cx.notify();
            });
        }));
    }

    pub(super) fn resource_description<'a>(
        &'a self,
        resource: &'a NativeResource,
    ) -> Option<&'a str> {
        resource_description(
            resource,
            self.resource_settings.offers(),
            self.tr("zh", "en") == "zh",
        )
    }

    pub(crate) fn search_portal(&mut self, cx: &mut Context<Self>) {
        if !self.resource_search.buffer.is_committed() {
            return;
        }
        self.resource_settings
            .scroll
            .set_offset(point(px(0.), px(0.)));
        if self.resource_tab == Some(ResourceTab::Plugins) {
            self.search_plugin_portal(cx);
            return;
        }
        if !self.portal_open() || self.resource_settings.portal.form.is_some() {
            return;
        }
        self.read_portal(
            1,
            self.resource_search.buffer.text.trim().to_owned(),
            None,
            cx,
        );
    }

    pub(super) fn portal_read_pending(&self) -> bool {
        self.resource_settings.portal.read.is_some()
    }

    pub(super) fn refresh_portal_catalog(&mut self, cx: &mut Context<Self>) {
        self.request_portal_page(self.resource_settings.portal.query.page, cx);
    }

    fn request_portal_page(&mut self, page: u32, cx: &mut Context<Self>) {
        if !self.resource_search.buffer.is_committed() {
            return;
        }
        let previous = &self.resource_settings.portal.query.q;
        let (page, text) =
            super::catalog_request(previous, &self.resource_search.buffer.text, page);
        self.read_portal(page, text, None, cx);
    }

    fn read_portal(
        &mut self,
        page: u32,
        text: String,
        review_window: Option<gpui::AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.resource_tab.and_then(ResourceTab::portal_kind) else {
            return;
        };
        let lang = self.tr("zh", "en");
        let Some(node) = &self.node else { return };
        let review =
            review_window.and_then(|window| Some((window, self.resource_management_target()?)));
        let panel = &mut self.resource_settings.portal;
        panel.query = PortalQuery {
            kind: kind.into(),
            category: panel.query.category.clone(),
            q: text,
            page,
            lang: lang.into(),
            ..PortalQuery::default()
        };
        panel.catalog = None;
        let read = node.read_portal_catalog(panel.query.clone());
        let cancel = crate::data::AbortRead(read.abort_handle());
        panel.read = Some(cx.spawn(async move |this, cx| {
            let _cancel = cancel;
            let catalog = match read.await {
                Ok(result) => result.map_err(|error| acquisition_detail(&error, lang == "zh")),
                Err(_) => Err(if lang == "zh" {
                    "读取资源目录失败"
                } else {
                    "Could not read the resource catalog"
                }
                .into()),
            };
            let _ = this.update(cx, |shell, cx| {
                let panel = &mut shell.resource_settings.portal;
                panel.read = None;
                if let Ok(page) = &catalog {
                    panel.categories.extend(
                        page.items
                            .iter()
                            .map(|item| item.category.clone())
                            .filter(|v| {
                                !v.is_empty() && v.len() <= 96 && !v.chars().any(char::is_control)
                            }),
                    );
                }
                panel.catalog = Some(catalog);
                cx.notify();
            });
            if let Some((handle, target)) = review {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        shell.review_guided_extension(&target, window, cx)
                    });
                });
            }
        }));
        cx.notify();
    }

    fn review_guided_extension(
        &mut self,
        target: &ManagementTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &self.resource_settings.portal;
        if self.resource_management_target().as_ref() != Some(target)
            || !self.guided_review_visible(&panel.query.q)
            || self.resource_search.buffer.text != panel.query.q
            || self.resource_catalog_form_open()
            || self.resource_settings.downloads
        {
            return;
        }
        if let Some(Ok(page)) = &panel.catalog
            && let Some(entry) = guided_extension(&page.items, &panel.query.q)
        {
            self.review_portal(entry.clone(), false, window, cx);
        }
    }

    pub(super) fn portal_category_picker(
        &self,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + 'static> {
        let panel = &self.resource_settings.portal;
        if panel.categories.is_empty() {
            return None;
        }
        let mut options = vec![(
            String::new(),
            self.tr("全部分类", "All categories").to_owned(),
        )];
        options.extend(
            panel
                .categories
                .iter()
                .map(|name| (name.clone(), name.clone())),
        );
        Some(self.resource_filter_menu(
            "portal-category",
            self.tr("分类", "Category"),
            options,
            panel.query.category.clone(),
            |shell, category, cx| {
                if shell.resource_settings.portal.query.category != category {
                    shell.resource_settings.portal.query.category = category;
                    shell.search_portal(cx);
                }
            },
            cx,
        ))
    }

    pub(super) fn portal_catalog(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let panel = &self.resource_settings.portal;
        let palette = self.palette;
        let mut body = div().flex().flex_col().gap_2().min_w_0();
        if self.node.is_none() {
            return body.child(self.text("连接节点后可查询官网目录。", 14.0, palette.muted));
        }
        let Some(catalog) = &panel.catalog else {
            return body.child(self.text("正在读取官网目录…", 14.0, palette.muted));
        };
        let catalog = match catalog {
            Ok(catalog) => catalog,
            Err(error) => return body.child(self.text(error.clone(), 14.0, palette.danger)),
        };
        let page = catalog.meta.page;
        let pages = catalog
            .meta
            .total
            .div_ceil(u64::from(catalog.meta.per_page.max(1)))
            .max(1);
        if catalog.items.is_empty() {
            body = body.child(self.text("官网目录没有匹配的资源。", 14.0, palette.muted));
        }
        body.when(self.resource_project_target().is_some(), |body| match &self
            .resource_settings
            .catalog
        {
            None => body.child(self.text("正在核对已安装资源…", 13.0, palette.muted)),
            Some(Err(())) => body.child(self.text("无法确认已安装资源。", 13.0, palette.danger)),
            Some(Ok(_)) => body,
        })
        .child({
            let columns = (width / 510.0).floor().clamp(1.0, 3.0);
            let gap = 8.0;
            let card_width = ((width - gap * (columns - 1.0)) / columns).floor();
            div()
                .flex()
                .flex_wrap()
                .gap(px(gap))
                .children(catalog.items.iter().map(|entry| {
                    div()
                        .id(gpui::SharedString::from(format!(
                            "{}:{}",
                            entry.kind, entry.name
                        )))
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(self.portal_row(entry, cx).flex_grow())
                        .when(columns == 1.0, |card| card.w_full())
                        .when(columns > 1.0, |card| card.w(px(card_width)))
                }))
        })
        .when(pages > 1 || page > 1, |body| {
            body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(page > 1, |bar| {
                        bar.child(self.portal_page_button(
                            "portal-prev",
                            "上一页",
                            "chevron-left",
                            page - 1,
                            cx,
                        ))
                    })
                    .child(self.text(format!("第 {page} / {pages} 页"), 13.0, palette.muted))
                    .when(u64::from(page) < pages && page < 10_000, |bar| {
                        bar.child(self.portal_page_button(
                            "portal-next",
                            "下一页",
                            "chevron-right",
                            page + 1,
                            cx,
                        ))
                    }),
            )
        })
    }

    fn portal_page_button(
        &self,
        id: &'static str,
        label: &'static str,
        direction: &'static str,
        page: u32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        self.catalog_action_button(id, label, direction, true)
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell
                    .resource_settings
                    .scroll
                    .set_offset(point(px(0.0), px(0.0)));
                shell.request_portal_page(page, cx);
            }))
    }

    pub(super) fn portal_install_pending_on(&self, node: &str) -> bool {
        self.resource_settings
            .portal_install
            .in_progress(Some(node))
    }

    fn portal_install_ready(&self) -> bool {
        let install = &self.resource_settings.portal_install;
        self.resource_tab.is_some()
            && self.node.is_some()
            && install.pending.len() < 16
            && !install
                .batches
                .iter()
                .any(|batch| batch.running() && batch.target.node == self.navigation_node_key())
    }

    fn resource_batch(&self, tab: ResourceTab) -> Option<&BatchUpdate> {
        let target = self.resource_management_target()?;
        self.resource_settings
            .portal_install
            .batches
            .iter()
            .find(|batch| batch.tab == tab && batch.target == target)
    }

    fn resource_batch_updates(
        &self,
        tab: ResourceTab,
        target: &ManagementTarget,
    ) -> impl Iterator<Item = (&NativeResource, &PortalPackage)> {
        let catalog = self.resource_settings.catalog.as_ref().and_then(|catalog| {
            catalog
                .as_ref()
                .ok()
                .filter(|catalog| target.project.is_some() || catalog.manages_global_resources)
        });
        let offers = self.resource_settings.offers();
        let query = self.resource_search.buffer.text.trim().to_lowercase();
        catalog
            .into_iter()
            .flat_map(move |catalog| available_updates(catalog, tab, offers))
            .filter(move |(resource, _)| self.matches_catalog_query(resource, &query))
    }

    pub(super) fn resource_update_all_button(
        &self,
        tab: ResourceTab,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let busy = self.resource_batch(tab).is_some_and(BatchUpdate::running);
        let target = self.resource_management_target();
        let count = target
            .as_ref()
            .map_or(0, |target| self.resource_batch_updates(tab, target).count());
        let enabled =
            count > 0 && target.is_some_and(|target| !self.portal_install_pending_on(&target.node));
        Some(
            self.catalog_update_button("update-all-resources", busy, count, enabled)?
                .when(enabled, |button| {
                    button.on_click(cx.listener(move |shell, _, window, cx| {
                        shell.confirm_resource_batch(tab, window, cx)
                    }))
                }),
        )
    }

    fn confirm_resource_batch(
        &mut self,
        tab: ResourceTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.resource_management_target() else {
            return;
        };
        if self.portal_install_pending_on(&target.node) {
            return;
        }
        let updates: Vec<_> = self
            .resource_batch_updates(tab, &target)
            .filter_map(|(resource, entry)| {
                Some(InstallTarget {
                    origin: None,
                    installed_choice: None,
                    node: target.node.clone(),
                    project: target.project.clone(),
                    scope: resource.scope,
                    kind: portal_origin(resource)?.kind,
                    entry: entry.clone(),
                    destination: self.portal_update_location(resource.scope),
                    update: Some(PortalUpdate {
                        reference: resource.reference.clone(),
                        version: resource.facts["version"].as_str()?.to_owned(),
                    }),
                    copying: false,
                })
            })
            .collect();
        if updates.is_empty() {
            return;
        }
        let detail = if self.tr("zh", "en") == "zh" {
            format!(
                "将在 {} 更新 {} 项资源，各资源将保留原安装位置。",
                self.navigation_node_label(),
                updates.len()
            )
        } else {
            format!(
                "Update {} resources on {} in their current installation locations.",
                updates.len(),
                self.navigation_node_label()
            )
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            self.tr("信任并更新这些资源？", "Trust and update these resources?"),
            Some(&detail),
            &[
                PromptButton::ok(self.tr("确认更新", "Update")),
                PromptButton::cancel(self.tr("取消", "Cancel")),
            ],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let project = &target;
            let batch_started = this.update(cx, |shell, cx| {
                if shell.resource_management_target().as_ref() != Some(project)
                    || shell.portal_install_pending_on(&project.node)
                {
                    return false;
                }
                let batches = &mut shell.resource_settings.portal_install.batches;
                batches.retain(|batch| batch.running());
                batches.push(BatchUpdate {
                    target: project.clone(),
                    tab,
                    total: updates.len(),
                    finished: 0,
                    failures: Vec::new(),
                });
                cx.notify();
                true
            });
            if !matches!(batch_started, Ok(true)) {
                return;
            }
            for update in updates {
                let release = update.release();
                let write = this
                    .update(cx, |shell, cx| {
                        if shell.navigation_node_key() != target.node {
                            return None;
                        }
                        let client = shell.node.as_ref()?.resource_client();
                        shell
                            .start_portal_install(update, client, None, None, cx)
                            .ok()
                    })
                    .ok()
                    .flatten();
                let result = match write {
                    Some(write) => write.await.ok(),
                    None => None,
                };
                if this
                    .update(cx, |shell, cx| {
                        let unavailable = shell.tr(
                            "节点不可用，更新未确认。",
                            "Node unavailable. Update unconfirmed.",
                        );
                        if let Some(batch) = shell
                            .resource_settings
                            .portal_install
                            .batches
                            .iter_mut()
                            .find(|batch| batch.target == target && batch.tab == tab)
                        {
                            batch.finished += 1;
                            match result {
                                Some((InstallFeedback::Success, _)) => {}
                                Some((_, message)) => batch.failures.push(message),
                                None => batch.failures.push(format!("{release} · {unavailable}")),
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn resource_batch_notice(&self, tab: ResourceTab) -> Option<Div> {
        let batch = self.resource_batch(tab)?;
        let (message, feedback) = if batch.running() {
            (
                format!(
                    "{} · {}/{}",
                    self.tr("正在更新", "Updating"),
                    batch.finished,
                    batch.total
                ),
                InstallFeedback::Working,
            )
        } else {
            (
                format!(
                    "{} · {}/{}",
                    self.tr("更新成功", "Updated"),
                    batch.total - batch.failures.len(),
                    batch.total
                ),
                if batch.failures.is_empty() {
                    InstallFeedback::Success
                } else {
                    InstallFeedback::Failed
                },
            )
        };
        Some(
            self.install_feedback("resource-batch-update", message, feedback)
                .mb_3()
                .children(
                    batch
                        .failures
                        .iter()
                        .map(|message| self.text(message.clone(), 13.0, self.palette.danger)),
                ),
        )
    }

    pub(super) fn resource_update_offer(
        &self,
        resource: &NativeResource,
    ) -> Option<&PortalPackage> {
        self.resource_settings
            .offers()
            .iter()
            .find(|entry| can_update(resource, entry))
    }

    fn portal_update_target(&self, scope: NativeScope) -> Option<ManagementTarget> {
        let target = self.resource_management_target()?;
        (target.project.is_some()
            || scope == NativeScope::Global
                && matches!(&self.resource_settings.catalog, Some(Ok(catalog)) if catalog.manages_global_resources))
        .then_some(target)
    }

    pub(super) fn resource_update_button(
        &self,
        resource: &NativeResource,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let entry = self.resource_update_offer(resource)?;
        Some(self.portal_update_action(entry, resource, cx))
    }

    fn portal_update_action(
        &self,
        entry: &PortalPackage,
        resource: &NativeResource,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let enabled = self.portal_install_ready()
            && self.portal_update_target(resource.scope).is_some()
            && self
                .resource_settings
                .portal_install
                .active(entry)
                .is_none();
        let entry = entry.clone();
        let resource = resource.clone();
        self.catalog_action_button(
            "update-installed-resource",
            &format!(
                "{} {} → v{}",
                self.tr("更新", "Update"),
                entry.name,
                entry.version
            ),
            "arrow-up",
            enabled,
        )
        .when(enabled, |button| {
            button.on_click(cx.listener(move |shell, _, window, cx| {
                shell.review_portal_update(entry.clone(), &resource, window, cx);
            }))
        })
    }

    fn review_portal_update(
        &mut self,
        entry: PortalPackage,
        resource: &NativeResource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.portal_update_target(resource.scope) else {
            return;
        };
        let Some(origin) = portal_origin(resource).filter(|_| can_update(resource, &entry)) else {
            return;
        };
        if !self.portal_install_ready() {
            return;
        }
        let back = cx.focus_handle();
        back.focus(window);
        self.resource_settings.portal.form = Some(Review {
            entry,
            back,
            kind: origin.kind,
            scope: resource.scope,
            state: ReviewState::Ready,
            update: Some((
                target,
                PortalUpdate {
                    reference: resource.reference.clone(),
                    version: resource.facts["version"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                },
            )),
            list_offset: self.resource_settings.scroll.offset(),
        });
        self.resource_settings
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    fn portal_installed(
        &self,
        entry: &PortalPackage,
        kind: NativeKind,
        scope: Option<NativeScope>,
    ) -> Option<&NativeResource> {
        let Some(Ok(catalog)) = &self.resource_settings.catalog else {
            return None;
        };
        installed_offer(catalog, entry, kind, scope)
    }

    fn portal_row(&self, entry: &PortalPackage, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let description = portal_description(entry, self.tr("zh", "en") == "zh");
        let install_kind = self
            .resource_tab
            .and_then(|tab| tab.entry_kind(&entry.kind));
        let plugin = entry.kind == "plugin" && self.resource_tab == Some(ResourceTab::All);
        let installed = install_kind.and_then(|kind| self.portal_installed(entry, kind, None));
        let available = entry.build_mode == "prebuilt" && install_kind.is_some();
        let update = self
            .resource_settings
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.as_ref().ok())
            .and_then(|catalog| {
                catalog
                    .resources
                    .iter()
                    .filter(|resource| can_update(resource, entry))
                    .max_by_key(|resource| resource.scope == NativeScope::Project)
            });
        let installed = update.or(installed);
        let can_install = self.portal_install_ready();
        let install = &self.resource_settings.portal_install;
        let active = install.active(entry);
        let feedback = if active.is_some() {
            Some(InstallFeedback::Working)
        } else {
            install.result(entry).map(|(_, feedback, _)| *feedback)
        };
        let show_entry_actions = available && active.is_none();
        let update_action = update
            .filter(|_| show_entry_actions)
            .map(|resource| self.portal_update_action(entry, resource, cx));
        let install_action = if plugin {
            let name = entry.name.clone();
            Some(
                self.catalog_action_button(
                    "open-plugin",
                    self.tr("查看插件", "View plugin"),
                    "arrow-right",
                    true,
                )
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.resource_search.set_value(&name);
                    shell.change_catalog_view(ResourceTab::Plugins, true, false, cx);
                })),
            )
        } else {
            show_entry_actions.then(|| {
                let label = if installed.is_some() {
                    self.tr("安装位置", "Locations")
                } else {
                    self.tr("安装", "Install")
                };
                let entry = entry.clone();
                self.catalog_action_button(
                    "portal-install",
                    label,
                    if installed.is_some() {
                        "layers"
                    } else {
                        "download"
                    },
                    can_install,
                )
                .when(can_install, |button| {
                    button.on_click(cx.listener(move |shell, _, window, cx| {
                        shell.review_portal(entry.clone(), false, window, cx);
                    }))
                })
            })
        };
        let progress = feedback.map(|feedback| {
            let entry = entry.clone();
            self.catalog_progress_button(
                "portal-progress",
                feedback,
                active.is_some_and(|job| job.phase.is_none()),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.review_portal(entry.clone(), true, window, cx);
            }))
        });
        let cancel = active.and_then(|job| self.portal_cancel_button(job, cx));
        let actions = (update_action.is_some()
            || install_action.is_some()
            || progress.is_some()
            || cancel.is_some())
        .then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .children(progress)
                .children(cancel)
                .children(update_action)
                .children(install_action)
                .into_any_element()
        });
        let kind = match entry.kind.as_str() {
            "extension" => self.tr("扩展", "Extension"),
            "skill" => self.tr("技能", "Skill"),
            "package" => self.tr("软件包", "Package"),
            "plugin" => self.tr("插件", "Plugin"),
            _ => entry.kind.as_str(),
        };
        self.catalog_card(
            &entry.name,
            &entry.version,
            Some(kind),
            installed.map(|resource| resource.facts["version"].as_str().unwrap_or_default()),
            actions,
        )
        .when_some(active, |card, job| {
            card.child(self.portal_progress(job, "card"))
        })
        .when_some(description, |card, description| {
            card.child(
                self.navigation_tooltip(
                    div().id("catalog-description").child(
                        self.text(description.to_owned(), 13.0, palette.muted)
                            .line_height(px(19.0))
                            .line_clamp(2),
                    ),
                    description.to_owned(),
                ),
            )
        })
        .when(!available && !plugin && installed.is_none(), |card| {
            card.child(self.text(
                self.tr("无在线安装包", "No online release"),
                12.0,
                palette.muted,
            ))
        })
    }

    pub(in crate::shell) fn desktop_resources(
        &mut self,
        action: &str,
        kind: &str,
        name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        let tab = match kind {
            "extension" => ResourceTab::Extensions,
            "package" => ResourceTab::Packages,
            "skill" => ResourceTab::Skills,
            "plugin" => ResourceTab::Plugins,
            _ => return Err("Unknown resource kind".into()),
        };
        self.desktop_settings_section("settings-resource-catalog", window, cx)?;
        if tab == ResourceTab::Plugins {
            self.resource_tab = Some(tab);
            return self.desktop_plugin_action(action, name, cx);
        }
        let online = action != "resources.list";
        if self.resource_tab != Some(tab) || self.portal_open() != online {
            self.resource_tab = Some(tab);
            self.set_portal_mode(online, cx);
        }
        if action == "resources.list" {
            let bundled: &[&str] = if tab == ResourceTab::Extensions {
                &["desktop-tools"]
            } else {
                &[]
            };
            let Some(catalog) = &self.resource_settings.catalog else {
                self.read_resource_catalog(cx);
                return Ok(serde_json::json!({"status":"loading", "bundled":bundled}));
            };
            let list = catalog
                .as_ref()
                .map_err(|_| "Could not read resource catalog")?;
            let resources: Vec<_> = installed_catalog_rows(list, tab)
                .into_iter()
                .map(|resource| {
                    serde_json::json!({
                        "name": resource.name,
                        "reference": resource.reference,
                        "scope": resource.scope,
                        "installed": true
                    })
                })
                .collect();
            return Ok(serde_json::json!({"bundled": bundled, "resources": resources}));
        }
        if action == "resources.refresh" {
            self.refresh_resource_catalogs(cx);
            return Ok(serde_json::json!({"status":"refresh_requested"}));
        }
        let term = name.unwrap_or_default().trim();
        if action == "resources.install" && term.is_empty() {
            return Err("Missing resource name".into());
        }
        if self.resource_settings.portal.query.q != term {
            self.resource_search.clear();
            self.resource_search.buffer.replace(None, term);
            self.read_portal(1, term.to_owned(), None, cx);
        }
        self.read_resource_offers(cx);
        let portal = &self.resource_settings.portal;
        let page = portal
            .catalog
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let loading = self.resource_settings.offer_read.is_some() || self.portal_read_pending();
        let search = action == "resources.search";
        let query = term.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        let matches: Vec<_> = page
            .into_iter()
            .flat_map(|page| &page.items)
            .chain(self.resource_settings.offers())
            .filter(|entry| Some(entry.kind.as_str()) == tab.portal_kind())
            .filter(|entry| {
                if search {
                    entry.name.to_lowercase().contains(&query)
                } else {
                    entry.name == term
                }
            })
            .filter(|entry| seen.insert(&entry.name))
            .collect();
        if matches.is_empty()
            && !loading
            && let Some(Err(error)) = &portal.catalog
        {
            return Err(error.clone());
        }
        if search {
            let results: Vec<_> = matches.into_iter()
                .map(|entry| serde_json::json!({"name": entry.name, "version": entry.version, "kind": entry.kind}))
                .collect();
            return Ok(serde_json::json!({"resources": results, "loading": loading}));
        }
        let Some(entry) = matches.into_iter().next().cloned() else {
            if loading {
                return Ok(serde_json::json!({"status":"loading","retry":true}));
            }
            return Err("Resource not found in the official catalog".into());
        };
        self.review_portal(entry, false, window, cx);
        if self.resource_settings.portal.form.is_none() {
            return Err(
                "This resource cannot be installed from the current project or platform".into(),
            );
        }
        Ok(serde_json::json!({"status":"awaiting_trust","name":term}))
    }
    fn review_portal(
        &mut self,
        entry: PortalPackage,
        details: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.resource_tab else {
            return;
        };
        let Some(kind) = tab.entry_kind(&entry.kind) else {
            return;
        };
        let install = &self.resource_settings.portal_install;
        let target = install
            .active(&entry)
            .map(|job| &job.target)
            .or_else(|| install.result(&entry).map(|(target, _, _)| target));
        let update = if details {
            target.and_then(|target| {
                Some((
                    ManagementTarget {
                        node: target.node.clone(),
                        project: target.project.clone(),
                    },
                    target.update.clone()?,
                ))
            })
        } else {
            None
        };
        let scope = if details {
            let Some(target) = target else { return };
            target.scope
        } else {
            if entry.build_mode != "prebuilt" || !self.portal_install_ready() {
                return;
            }
            let scope = match kind {
                NativeKind::Extension if self.resource_project_target().is_some() => {
                    NativeScope::Project
                }
                _ => NativeScope::Global,
            };
            self.begin_resource_destination_for(scope, window, cx);
            scope
        };
        let back = cx.focus_handle();
        back.focus(window);
        self.resource_settings.portal.form = Some(Review {
            entry,
            back,
            kind,
            scope,
            state: if details {
                ReviewState::Submitted
            } else {
                ReviewState::Ready
            },
            update,
            list_offset: self.resource_settings.scroll.offset(),
        });
        self.resource_settings
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    pub(super) fn cancel_portal_install(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(form) = self.resource_settings.portal.form.take() else {
            return false;
        };
        self.resource_settings.destination = None;
        self.resource_settings.scroll.set_offset(form.list_offset);
        self.resource_search.focus.focus(window);
        cx.notify();
        true
    }

    fn portal_copy_source(
        &self,
        review: &Review,
        target: &super::destination::PortalTarget<'_>,
    ) -> Option<NativeCopySource> {
        if review.update.is_some() {
            return None;
        }
        if let Some(reference) = copy_offer(target.catalog, &review.entry, review.kind) {
            return Some(NativeCopySource {
                project: target.project.map(str::to_owned),
                reference,
            });
        }
        let current = self
            .resource_project_target()
            .filter(|current| current.node == target.node)?;
        let catalog = self.resource_settings.catalog.as_ref()?.as_ref().ok()?;
        let reference = copy_offer(catalog, &review.entry, review.kind)?;
        Some(NativeCopySource {
            project: Some(current.project),
            reference,
        })
    }

    pub(super) fn portal_install_form(&self, cx: &mut Context<Self>) -> (Div, Div) {
        let form = self.resource_settings.portal.form.as_ref().unwrap();
        let palette = self.palette;
        let target = self
            .resource_settings
            .destination
            .as_ref()
            .and_then(|picker| picker.portal_target(form.scope));
        let installed = target.as_ref().is_some_and(|target| {
            installed_offer(target.catalog, &form.entry, form.kind, Some(form.scope)).is_some()
        });
        let updating = form.update.is_some();
        let copying = target
            .as_ref()
            .and_then(|target| self.portal_copy_source(form, target))
            .is_some();
        let destination_ready = if let Some((project, _)) = &form.update {
            self.portal_update_target(form.scope).as_ref() == Some(project)
        } else {
            target.is_some() && !installed
        };
        let editing = form.state != ReviewState::Submitted;
        let can_install = editing
            && self.portal_install_ready()
            && destination_ready
            && self
                .resource_settings
                .portal_install
                .active(&form.entry)
                .is_none();
        let form_kind = form.kind;
        let title = if updating {
            self.tr("更新", "Update")
        } else if copying && !installed {
            self.tr("复制", "Copy")
        } else {
            self.tr("安装", "Install")
        };
        let version = form.update.as_ref().map_or_else(
            || format!("v{}", form.entry.version),
            |(_, update)| format!("v{} → v{}", update.version, form.entry.version),
        );
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .min_w_0()
            .child(
                self.text(format!("{title} {}", form.entry.name), 23.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(div().flex().flex_wrap().items_center().gap_3()
                .child(self.text(version, 14.0, palette.text))
                .when(!form.entry.author.trim().is_empty(), |row| {
                    row.child(self.text(format!("{} · {}", self.tr("作者", "Author"), form.entry.author.trim()), 13., palette.muted))
                }))
            .when_some(portal_description(&form.entry, self.tr("zh", "en") == "zh"), |body, description| {
                body.child(self.text(description.to_owned(), 14., palette.text).line_clamp(3))
            })
            .child(self.text(form.entry.repository.clone(), 14.0, palette.muted))
            .when(updating && editing, |body| {
                body.child(self.text(self.portal_update_location(form.scope), 13.0, palette.muted))
            })
            .when(editing && !updating, |body| {
                let scope_control = div().flex().items_center().gap_2()
                    .child(self.text(self.tr("作用范围", "Install scope"), 13.0, palette.text).w(px(100.0)).flex_none())
                    .child(self.resource_segments([
                        (NativeScope::Project, self.tr("所选项目", "Selected Project")),
                        (NativeScope::Global, self.tr("节点全局", "Node Global")),
                    ].map(|(scope, label)| {
                        self.resource_segment(label, label, form.scope == scope)
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                if let Some(review) = &mut shell.resource_settings.portal.form {
                                    review.scope = scope;
                                    shell.set_destination_scope(scope, cx);
                                    cx.notify();
                                }
                            }))
                    })));
                let returns_to_editor = self.resource_settings.browsing_for.as_ref().is_some_and(|origin| {
                    target.as_ref().is_some_and(|t| origin.target.accepts_install(t.node,t.project))
                });
                let note = match (form.scope, returns_to_editor) {
                    (NativeScope::Global, false) => self.tr("此节点的所有项目都可选用。安装后不会自动修改项目或会话配置。", "Available to all projects on this node. Installing leaves project and conversation settings unchanged."),
                    (NativeScope::Global, true) => self.tr("此节点的所有项目都可选用。安装后回到原配置确认是否使用。", "Available to all projects on this node. Return to the original configuration to select it."),
                    (NativeScope::Project, _) => self.tr("仅安装在所选项目中。已有会话的配置保持不变。", "Installed only in the selected project. Existing conversations keep their settings."),
                };
                body.children(self.resource_destination_with_scope(Some(scope_control),self.tr("目标项目","Target project"), cx))
                    .child(self.text(note,13.,palette.muted))
            })
            .when(form.state != ReviewState::Ready, |body| {
                body.children(self.portal_install_status(|target| target.matches(&form.entry), cx))
            })
            .when(installed, |form| {
                form.child(self.text("此安装位置已有同名资源。", 13.0, palette.success))
            })
            .when(can_install, |form| {
                let guidance = if updating {
                    self.tr("节点将下载新版，并更新此安装位置。", "The node will download the new release and update this installation.")
                } else if copying {
                    self.tr("节点将从已有的同版本安装复制文件。", "The node will copy the files from its installed version.")
                } else { match form_kind {
                    NativeKind::Extension => "确认信任此来源后，节点将下载并安装该版本。安装可能重新连接空闲会话，旧版运行时未保存的模型和思考等级可能恢复为默认值。",
                    NativeKind::Skill => self.tr(
                        "节点将下载并安装此技能包。安装后可在「已安装 → 技能」管理。",
                        "The node will download and install this skill bundle. Manage it under Installed → Skills.",
                    ),
                    NativeKind::Package => "确认信任此来源后，节点将下载并安装该版本。",
                }};
                form.child(self.text(guidance, 13.0, palette.muted))
            });
        let actions = self
            .resource_form_actions()
            .when(editing && !updating, |row| {
                row.children(self.resource_action_target(form.scope))
            })
            .child(
                self.dialog_button(
                    "portal-back",
                    if self.portal_open() {
                        self.tr("返回官网目录", "Back to Online Catalog")
                    } else if self.resource_settings.updates_only {
                        self.tr("返回可更新列表", "Back to Updates")
                    } else {
                        self.tr("返回已安装", "Back to Installed")
                    },
                    true,
                    false,
                )
                .h(px(32.0))
                .px_3()
                .track_focus(&form.back)
                .tab_index(0)
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.cancel_portal_install(window, cx);
                })),
            )
            .child(
                self.resource_confirm_button(
                    "portal-confirm",
                    if form.state == ReviewState::Retry {
                        self.tr("重试", "Retry")
                    } else if updating {
                        self.tr("信任并更新", "Trust and Update")
                    } else if copying && !installed {
                        self.tr("确认复制", "Confirm Copy")
                    } else {
                        self.tr("信任并安装", "Trust and Install")
                    },
                    can_install,
                )
                .h(px(32.0))
                .px_3()
                .text_xs()
                .when(can_install, |button| {
                    button.on_click(cx.listener(move |shell, _, window, cx| {
                        shell.submit_portal_install(copying, window, cx);
                    }))
                }),
            );
        (body, actions)
    }

    fn portal_update_location(&self, scope: NativeScope) -> String {
        let target = self.navigation_node_label();
        if scope == NativeScope::Global {
            format!("{target} · {}", self.tr("节点全局", "Node Global"))
        } else {
            self.resource_project_target()
                .and_then(|key| self.snapshot.projects.iter().find(|p| p.id == key.project))
                .map_or(target.clone(), |project| {
                    format!("{target} · {}", project.name)
                })
        }
    }

    fn submit_portal_install(
        &mut self,
        reviewed_copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.portal_install_ready() {
            return;
        }
        let panel = &self.resource_settings;
        let (Some(node), Some(review)) = (&self.node, panel.portal.form.as_ref()) else {
            return;
        };
        if review.state == ReviewState::Submitted
            || panel.portal_install.active(&review.entry).is_some()
        {
            return;
        }
        let (project, node_key, client, destination, update, copy) =
            if let Some((target, update)) = &review.update {
                if self.portal_update_target(review.scope).as_ref() != Some(target)
                    || !panel
                        .catalog
                        .as_ref()
                        .and_then(|catalog| catalog.as_ref().ok())
                        .is_some_and(|catalog| {
                            catalog.resources.iter().any(|resource| {
                                resource.reference == update.reference
                                    && resource.scope == review.scope
                                    && resource.facts["version"] == update.version
                                    && can_update(resource, &review.entry)
                            })
                        })
                {
                    return;
                }
                (
                    target.project.clone(),
                    target.node.clone(),
                    node.resource_client(),
                    self.portal_update_location(review.scope),
                    Some(update.clone()),
                    None,
                )
            } else {
                let Some(selected) = panel
                    .destination
                    .as_ref()
                    .and_then(|picker| picker.portal_target(review.scope))
                else {
                    return;
                };
                if installed_offer(
                    selected.catalog,
                    &review.entry,
                    review.kind,
                    Some(review.scope),
                )
                .is_some()
                {
                    return;
                }
                (
                    selected.project.map(str::to_owned),
                    selected.node.to_owned(),
                    selected.client.clone(),
                    selected.label.clone(),
                    None,
                    self.portal_copy_source(review, &selected),
                )
            };
        if reviewed_copy && copy.is_none() {
            cx.notify();
            return;
        }
        let target = InstallTarget {
            origin: panel.browsing_for.clone().filter(|origin| {
                update.is_none() && origin.target.accepts_install(&node_key, project.as_deref())
            }),
            installed_choice: None,
            node: node_key,
            project,
            scope: review.scope,
            kind: review.kind,
            entry: review.entry.clone(),
            destination,
            update,
            copying: copy.is_some(),
        };
        let review_focus = review.back.clone();
        if self
            .start_portal_install(target, client, copy, Some(review_focus.clone()), cx)
            .is_ok()
        {
            if let Some(review) = &mut self.resource_settings.portal.form {
                review.state = ReviewState::Submitted;
            }
            if self
                .resource_settings
                .portal
                .form
                .as_ref()
                .is_some_and(|review| review.update.is_none())
            {
                self.cancel_portal_install(window, cx);
                self.show_resource_downloads(window, cx);
            }
        }
    }

    fn start_portal_install(
        &mut self,
        target: InstallTarget,
        client: work_client::WorkspaceClient,
        copy: Option<NativeCopySource>,
        review_focus: Option<FocusHandle>,
        cx: &mut Context<Self>,
    ) -> Result<tokio::sync::oneshot::Receiver<(InstallFeedback, String)>, String> {
        let node = self.node.as_ref().ok_or("Node unavailable")?;
        let id = work_host::http::random_secret().map_err(|error| error.to_string())?;
        let kind = target.kind;
        let scope = target.scope;
        let name = target.entry.name.clone();
        let version = target.entry.version.clone();
        let initial = Some(if target.copying {
            Progress::Installing
        } else {
            Progress::Downloading
        });
        let (progress, mut phase) = tokio::sync::watch::channel(initial);
        let (complete, result) = tokio::sync::oneshot::channel();
        let write = node.install_portal_resource(
            client.clone(),
            target.project.clone(),
            PortalInstall {
                name: name.clone(),
                version: version.clone(),
                repository: target.entry.repository.clone(),
                scope,
                kind: (kind != NativeKind::Extension).then_some(kind),
                trusted: true,
                update: target.update.clone(),
                copy,
            },
            id.clone(),
            progress,
        );
        let pending_target = target.clone();
        let mut target = target;
        let finish_id = id.clone();
        let chinese = self.tr("zh", "en") == "zh";
        let task = cx.spawn(async move |this, cx| {
            while phase.changed().await.is_ok() {
                let next = *phase.borrow_and_update();
                let _ = this.update(cx, |shell, cx| {
                    if let Some(job) = shell
                        .resource_settings
                        .portal_install
                        .pending
                        .iter_mut()
                        .find(|job| job.id == finish_id)
                    {
                        job.phase = next;
                        cx.notify();
                    }
                });
            }
            let (receipt, observed) = match write.await {
                Ok((receipt, observed)) => (Some(receipt), observed),
                Err(_) => (None, None),
            };
            let release = target.release();
            let verb = if target.copying {
                "复制"
            } else if target.update.is_some() {
                "更新"
            } else {
                "安装"
            };
            let in_use = matches!(receipt.as_ref(), Some(Ok(Some(receipt))) if portal_install_in_use(&receipt.native));
            let cancelled = match receipt.as_ref() {
                Some(Ok(None)) => true,
                Some(Ok(Some(receipt))) => portal_install_cancelled(&receipt.native),
                _ => false,
            };
            let (feedback, message) = match receipt.as_ref() {
                _ if cancelled => (
                    InstallFeedback::Unconfirmed,
                    format!(
                        "{} · {release}",
                        if chinese {
                            "已取消下载"
                        } else {
                            "Download cancelled"
                        }
                    ),
                ),
                _ if in_use => (
                    InstallFeedback::Failed,
                    if chinese {
                        format!("{verb}未完成 · {release}\n资源目录仍被占用。请等任务结束，退出使用该目录的终端或编辑器中的 RPI 会话后重试。")
                    } else {
                        format!("{release} · Installation incomplete\nThe resource directory is still in use. Wait for tasks to finish and close any RPI sessions using it in terminals or editors before retrying.")
                    },
                ),
                Some(Ok(Some(receipt)))
                    if !receipt.native.success
                        && receipt.native.observation["data"]["outcome"] != "unconfirmed" =>
                {
                    let detail = receipt.native.observation["error"]
                        .as_str()
                        .filter(|detail| !detail.trim().is_empty())
                        .unwrap_or(receipt.native.diagnostics.trim());
                    let message = if detail.is_empty() {
                        format!("{verb}失败 · {release}。节点拒绝了此操作。")
                    } else {
                        format!("{verb}失败 · {release}\n{detail}")
                    };
                    (InstallFeedback::Failed, message)
                }
                Some(Ok(Some(receipt)))
                    if receipt.native.success
                        && observed.as_ref().is_some_and(|catalog| {
                            catalog.resources.iter().any(|resource| {
                                resource.scope == scope
                                    && matches_release(
                                        resource,
                                        installed_kind(kind),
                                        &name,
                                        &version,
                                    )
                                    && ((target.update.is_none() && !target.copying)
                                        || portal_origin(resource).is_some_and(|origin| {
                                            origin.catalog_kind() == target.entry.kind
                                                && origin.repository == target.entry.repository
                                        }))
                            })
                        }) =>
                {
                    (InstallFeedback::Success, format!("{verb}成功 · {release}"))
                }
                Some(Err(error)) if resource_install_rejected(error) => {
                    let title = if chinese {
                        format!("{verb}失败")
                    } else if target.copying {
                        "Copy failed".to_owned()
                    } else if target.update.is_some() {
                        "Update failed".to_owned()
                    } else {
                        "Installation failed".to_owned()
                    };
                    let detail = acquisition_detail(error, chinese);
                    (InstallFeedback::Failed, format!("{title} · {release}\n{detail}"))
                }
                _ => (
                    InstallFeedback::Unconfirmed,
                    format!("{verb}结果待确认 · {release}。请刷新已安装目录。"),
                ),
            };
            if feedback == InstallFeedback::Success && target.origin.is_some() {
                target.installed_choice = observed.as_ref().and_then(|catalog| {
                    catalog.resources.iter().find(|resource| resource.scope == scope
                        && matches_release(resource, installed_kind(kind), &name, &version)
                        && portal_origin(resource).is_some_and(|origin| origin.repository == target.entry.repository
                            && origin.catalog_kind() == target.entry.kind))
                        .and_then(InstalledChoice::from_resource)
                });
            }
            let _ = this.update(cx, |shell, cx| {
                let active = target.visible_from(shell);
                let released = receipt
                    .as_ref()
                    .and_then(|receipt| receipt.as_ref().ok())
                    .and_then(Option::as_ref);
                if target.node == shell.navigation_node_key()
                    && released.is_some_and(|receipt| {
                        shell.resource_receipt_released_session(&receipt.native)
                    })
                {
                    shell.rebind_session(cx);
                }
                if feedback == InstallFeedback::Success && target.update.is_some() {
                    shell.resource_settings.known_updates.retain(|(scope, _)| {
                        scope.node != target.node || (target.scope == NativeScope::Project && scope.project != target.project)
                    });
                }
                let install = &mut shell.resource_settings.portal_install;
                install.pending.retain(|job| job.id != finish_id);
                if review_focus.is_some() {
                    install.unread = !shell.resource_settings.downloads;
                    install.results.push((target, feedback, message.clone()));
                    if install.results.len() > 16 {
                        install.results.remove(0);
                    }
                }
                if let Some(review) = shell.resource_settings.portal.form.as_mut()
                    && review_focus.as_ref() == Some(&review.back)
                {
                    if in_use {
                        review.state = ReviewState::Retry;
                        if review.update.is_none() {
                            shell.read_destination_catalog(cx);
                        }
                    } else {
                        shell.resource_settings.destination = None;
                    }
                }
                if active && !cancelled && (shell.resource_tab.is_some() || shell.integration_page_open()) {
                    // Refresh the current scope again so overlapping installs cannot publish old snapshots.
                    shell.resource_settings.pending = None;
                    shell.read_resource_catalog(cx);
                }
                cx.notify();
            });
            let _ = complete.send((feedback, message));
        });
        self.resource_settings
            .portal_install
            .pending
            .push(Download {
                id,
                phase: initial,
                target: pending_target,
                client,
                cancelling: false,
                cancel_message: None,
                _task: task,
            });
        cx.notify();
        Ok(result)
    }

    pub(in crate::shell) fn extension_downloading(&self, name: &str) -> bool {
        self.resource_settings
            .portal_install
            .pending
            .iter()
            .any(|job| {
                job.target.kind == NativeKind::Extension
                    && job.target.entry.name == name
                    && job.target.visible_from(self)
            })
    }

    pub(in crate::shell) fn extension_download_progress(
        &self,
        name: &str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        self.portal_install_status(
            |target| {
                target.kind == NativeKind::Extension
                    && target.entry.name == name
                    && target.visible_from(self)
            },
            cx,
        )
    }

    pub(in crate::shell) fn resource_download_count(&self) -> usize {
        let install = &self.resource_settings.portal_install;
        install.pending.len() + self.plugin_task_count()
    }

    pub(in crate::shell) fn has_new_resource_result(&self) -> bool {
        self.resource_settings.portal_install.unread
    }

    pub(super) fn show_resource_downloads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.resource_settings;
        panel.portal_install.unread = false;
        panel.downloads = true;
        panel.scroll.set_offset(point(px(0.), px(0.)));
        self.focus_settings_title(window);
        cx.notify();
    }

    pub(super) fn resource_downloads(&self, cx: &mut Context<Self>) -> Div {
        let install = &self.resource_settings.portal_install;
        let mut body = div().flex().flex_col().gap_3();
        let plugin_tasks = self.plugin_tasks(cx);
        if plugin_tasks.is_none() && install.pending.is_empty() && install.results.is_empty() {
            return body.child(self.text(
                self.tr("暂无下载任务。", "No downloads yet."),
                13.,
                self.palette.muted,
            ));
        }
        body = body.children(plugin_tasks);
        for job in &install.pending {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                self.text(
                                    format!(
                                        "{} · {}",
                                        job.target.release(),
                                        self.download_stage(job)
                                    ),
                                    14.,
                                    self.palette.text,
                                )
                                .flex_1(),
                            )
                            .children(self.portal_cancel_button(job, cx)),
                    )
                    .child(self.portal_progress(job, "task"))
                    .child(self.text(job.target.destination.clone(), 12., self.palette.muted))
                    .when_some(job.cancel_message.as_ref(), |row, message| {
                        row.child(self.text(message.clone(), 12., self.palette.danger))
                    }),
            );
        }
        for (index, (target, feedback, message)) in install.results.iter().enumerate().rev() {
            let color = match feedback {
                InstallFeedback::Success => self.palette.success,
                InstallFeedback::Failed => self.palette.danger,
                _ => self.palette.muted,
            };
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .border_t_1()
                .border_color(self.palette.line)
                .pt_2()
                .child(self.text(message.clone(), 14., color))
                .child(self.text(target.destination.clone(), 12., self.palette.muted));
            let mut actions = div().flex().flex_wrap().gap_2();
            if *feedback == InstallFeedback::Success
                && let Some(origin) = target.origin.clone()
                && let Some(label) = origin.target.label(self)
            {
                let kind = installed_kind(target.kind);
                let choice = target.installed_choice.clone();
                row = row.child(self.text(label, 13., self.palette.text));
                let action = if choice.is_none() {
                    origin.return_label(self)
                } else if kind == NativeKind::Package {
                    self.tr("选为主包并核对", "Review as main package")
                } else {
                    self.tr("添加扩展并核对", "Review with extension")
                };
                actions = actions.child(
                    self.button(("configure-download", index), action)
                        .tab_index(0)
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            if origin.target.label(shell).is_none() {
                                return;
                            }
                            shell.resume_resource_editor(origin.clone(), window, cx);
                            shell.resource_settings.suggested = choice.clone();
                        })),
                );
            }
            if *feedback == InstallFeedback::Success
                && target.origin.is_none()
                && target.scope == NativeScope::Global
                && target.node == self.navigation_node_key()
                && self.resource_settings.browsing_for.is_none()
            {
                let name = target.entry.name.clone();
                let kind = target.kind;
                let node = target.node.clone();
                actions = actions.child(
                    self.button(
                        ("view-global-install", index),
                        self.tr("查看全局安装", "View global installation"),
                    )
                    .tab_index(0)
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if shell.navigation_node_key() != node {
                            return;
                        }
                        shell.resource_settings.downloads = false;
                        shell.resource_settings.updates_only = false;
                        shell.resource_tab = Some(match kind {
                            NativeKind::Package => ResourceTab::Packages,
                            NativeKind::Skill => ResourceTab::Skills,
                            NativeKind::Extension => ResourceTab::Extensions,
                        });
                        shell.read_resource_catalog(cx);
                        shell.set_portal_mode(false, cx);
                        shell.resource_search.buffer.replace(None, &name);
                        shell.focus_settings_title(window);
                    })),
                );
            }
            if *feedback == InstallFeedback::Failed
                && target.update.is_none()
                && target.visible_from(self)
            {
                let entry = target.entry.clone();
                let kind = target.kind;
                let origin = target.origin.clone();
                actions = actions.child(
                    self.button(
                        ("retry-portal", index),
                        self.tr("重新检查安装", "Review installation"),
                    )
                    .tab_index(0)
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.resource_settings.downloads = false;
                        shell.resource_settings.updates_only = false;
                        shell.resource_settings.browsing_for = origin.clone();
                        shell.resource_tab = Some(match kind {
                            NativeKind::Package => ResourceTab::Packages,
                            NativeKind::Skill => ResourceTab::Skills,
                            NativeKind::Extension => ResourceTab::Extensions,
                        });
                        shell.set_portal_mode(true, cx);
                        shell.review_portal(entry.clone(), false, window, cx);
                    })),
                );
            }
            actions = actions.child(
                self.button(("dismiss-download", index), self.tr("移除记录", "Dismiss"))
                    .tab_index(0)
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        let results = &mut shell.resource_settings.portal_install.results;
                        if index < results.len() {
                            results.remove(index);
                        }
                        cx.notify();
                    })),
            );
            row = row.child(actions);
            body = body.child(row);
        }
        body
    }

    fn download_stage(&self, job: &Download) -> &'static str {
        let Some(phase) = job.phase else {
            return self.tr("正在核对安装结果", "Checking installation");
        };
        if job.cancelling {
            return self.tr("正在取消", "Cancelling");
        }
        if job.target.copying {
            return self.tr("正在复制", "Copying");
        }
        match phase {
            Progress::Queued => self.tr("排队中", "Queued"),
            Progress::Resolving => self.tr("正在核对版本", "Checking release"),
            Progress::Downloading | Progress::Transferring { .. } => {
                self.tr("正在下载", "Downloading")
            }
            Progress::Verifying => self.tr("正在校验", "Verifying"),
            Progress::WaitingForInstall => self.tr("等待安装", "Waiting to install"),
            Progress::WaitingForScope => {
                self.tr("已下载，等待安装", "Downloaded, waiting to install")
            }
            Progress::Installing => self.tr("正在安装", "Installing"),
            Progress::Cancelled => self.tr("正在取消", "Cancelling"),
        }
    }

    fn portal_progress(&self, job: &Download, surface: &'static str) -> Div {
        let id = gpui::SharedString::from(format!("portal-{surface}-{}", job.id));
        let waiting = job.phase == Some(Progress::WaitingForScope) && !job.cancelling;
        let bar = if let Some(percent) = transfer_percent(job.phase) {
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(self.install_progress_bar(percent).flex_1())
                .child(self.text(format!("{percent}%"), 12., self.palette.muted))
        } else if waiting {
            self.install_progress_bar(100)
        } else {
            self.pending_download_bar(id)
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .child(bar.debug_selector(|| format!("portal-{surface}-bar-{}", job.id)));
        if !waiting {
            return body;
        }
        let hint = if job.target.scope == NativeScope::Project {
            self.tr(
                "项目资源目录被占用。请等任务结束，并退出终端或编辑器中使用该项目的 RPI 会话。",
                "Project resources are busy. Finish active tasks and close RPI sessions using this project in terminals or editors.",
            )
        } else {
            self.tr(
                "全局资源目录被占用。请等任务结束，并退出此节点上其他终端或编辑器中的 RPI 会话。",
                "Global resources are busy. Finish active tasks and close other RPI sessions in terminals or editors on this node.",
            )
        };
        let retry = self.tr(
            "两分钟内自动重试安装，无需重新下载。",
            "Installation retries for up to two minutes without downloading again.",
        );
        body.child(
            self.text(format!("{hint} {retry}"), 12., self.palette.warning)
                .debug_selector(|| format!("portal-{surface}-wait-{}", job.id)),
        )
    }

    pub(super) fn portal_install_notice(&self, cx: &Context<Self>) -> Option<Div> {
        self.portal_install_status(
            |target| {
                (self.resource_tab == Some(ResourceTab::All)
                    || self
                        .resource_tab
                        .and_then(ResourceTab::kind)
                        .is_some_and(|kind| {
                            kind == target.kind
                                || target.update.is_some() && kind == installed_kind(target.kind)
                        }))
                    && (!self.portal_open()
                        || !self
                            .resource_settings
                            .portal
                            .catalog
                            .as_ref()
                            .and_then(|catalog| catalog.as_ref().ok())
                            .is_some_and(|catalog| {
                                catalog.items.iter().any(|entry| target.matches(entry))
                            }))
            },
            cx,
        )
        .map(|notice| notice.mb_3())
    }

    fn portal_cancel_button(
        &self,
        job: &Download,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if !job.cancellable() {
            return None;
        }
        let id = job.id.clone();
        Some(
            self.catalog_action_button(
                gpui::SharedString::from(format!("cancel-download-{id}")),
                if job.cancelling {
                    self.tr("正在取消…", "Cancelling…")
                } else if job.phase == Some(Progress::WaitingForScope) {
                    self.tr("取消等待", "Cancel waiting")
                } else {
                    self.tr("取消下载", "Cancel Download")
                },
                "x",
                !job.cancelling,
            )
            .debug_selector(|| format!("cancel-download-{id}"))
            .when(!job.cancelling, |button| {
                button.on_click(
                    cx.listener(move |shell, _, _, cx| shell.stop_portal_download(&id, cx)),
                )
            }),
        )
    }

    fn stop_portal_download(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(node) = &self.node else { return };
        let Some(job) = self
            .resource_settings
            .portal_install
            .pending
            .iter_mut()
            .find(|job| job.id == id && job.cancellable() && !job.cancelling)
        else {
            return;
        };
        job.cancelling = true;
        job.cancel_message = None;
        let id = id.to_owned();
        let task = node.cancel_portal_download(job.client.clone(), id.clone());
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |shell, cx| {
                let Some(job) = shell
                    .resource_settings
                    .portal_install
                    .pending
                    .iter_mut()
                    .find(|job| job.id == id)
                else {
                    return;
                };
                match result {
                    Ok(Ok(PortalDownloadCancel::Cancelled)) => {}
                    Ok(Ok(PortalDownloadCancel::Installing)) => {
                        if job.phase.is_some() {
                            job.phase = Some(Progress::Installing);
                        }
                        job.cancelling = false;
                    }
                    _ => {
                        job.cancelling = false;
                        job.cancel_message = Some("节点未确认取消，请稍后重试。".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn portal_install_status(
        &self,
        matches: impl Fn(&InstallTarget) -> bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let install = &self.resource_settings.portal_install;
        if let Some(job) = install
            .pending
            .iter()
            .rev()
            .find(|job| matches(&job.target))
        {
            let stage = self.download_stage(job);
            let body = self.install_feedback(
                "portal-install-status",
                format!(
                    "{stage} · {}\n{}",
                    job.target.release(),
                    job.target.destination
                ),
                InstallFeedback::Working,
            );
            return Some(
                body.child(self.portal_progress(job, "notice").mt_2())
                    .children(self.portal_cancel_button(job, cx))
                    .when_some(job.cancel_message.as_ref(), |body, message| {
                        body.child(self.text(message.clone(), 12.0, self.palette.muted))
                    }),
            );
        }
        let (target, feedback, message) = install
            .results
            .iter()
            .rev()
            .find(|(target, _, _)| matches(target))?;
        Some(self.install_feedback(
            "portal-install-status",
            format!("{message}\n{}", target.destination),
            *feedback,
        ))
    }
}

fn portal_install_cancelled(receipt: &work_core::api::NativeReceipt) -> bool {
    !receipt.success && receipt.observation["data"]["outcome"] == "cancelled"
}

fn portal_install_in_use(receipt: &work_core::api::NativeReceipt) -> bool {
    !receipt.success
        && (receipt.observation["data"]["outcome"] == "inUse"
            || (receipt.observation["data"]["outcome"].is_null()
                && receipt.observation["error"]
                    .as_str()
                    .is_some_and(|error| error.starts_with("resource scope is in use"))))
}

fn portal_origin(resource: &NativeResource) -> Option<PortalOrigin> {
    serde_json::from_value(resource.facts.get("portal")?.clone()).ok()
}

pub(super) fn is_skill_bundle(resource: &NativeResource) -> bool {
    resource.kind == NativeKind::Package
        && portal_origin(resource).is_some_and(|origin| origin.kind == NativeKind::Skill)
}

fn available_updates<'a>(
    catalog: &'a NativeCatalog,
    tab: ResourceTab,
    offers: &'a [PortalPackage],
) -> impl Iterator<Item = (&'a NativeResource, &'a PortalPackage)> {
    installed_catalog_rows(catalog, tab)
        .into_iter()
        .filter_map(|resource| {
            let entry = offers.iter().find(|entry| can_update(resource, entry))?;
            Some((resource, entry))
        })
}

fn can_update(resource: &NativeResource, entry: &PortalPackage) -> bool {
    resource.facts["installed"] == true
        && entry.build_mode == "prebuilt"
        && resource.portal_name() == Some(entry.name.as_str())
        && portal_origin(resource).is_some_and(|origin| {
            resource.kind == origin.installed_kind()
                && origin.catalog_kind() == entry.kind
                && origin.repository == entry.repository
        })
        && resource.facts["version"]
            .as_str()
            .is_some_and(|version| newer_resource_version(&entry.version, version))
}

fn resource_description<'a>(
    resource: &'a NativeResource,
    entries: &'a [PortalPackage],
    chinese: bool,
) -> Option<&'a str> {
    resource.facts["description"]
        .as_str()
        .map(str::trim)
        .filter(|description| !description.is_empty())
        .or_else(|| {
            let origin = portal_origin(resource)?;
            entries
                .iter()
                .find(|entry| {
                    entry.name == resource.name
                        && entry.kind == origin.catalog_kind()
                        && entry.repository == origin.repository
                })
                .and_then(|entry| portal_description(entry, chinese))
        })
        .or_else(|| {
            if resource.kind != NativeKind::Extension {
                return None;
            }
            let mut extensions = entries.iter().filter(|entry| entry.kind == "extension");
            extensions
                .clone()
                .find(|entry| resource.name.eq_ignore_ascii_case(&entry.name))
                .or_else(|| {
                    extensions.find(|entry| {
                        matches_extension_name(
                            resource,
                            &entry.name.replace('_', "-").to_ascii_lowercase(),
                        )
                    })
                })
                .and_then(|entry| portal_description(entry, chinese))
        })
}

fn portal_description(entry: &PortalPackage, chinese: bool) -> Option<&str> {
    let (preferred, alternate) = if chinese {
        (&entry.description_zh, &entry.description_en)
    } else {
        (&entry.description_en, &entry.description_zh)
    };
    [preferred, &entry.description, alternate]
        .into_iter()
        .map(|description| description.trim())
        .find(|description| !description.is_empty())
}

fn installed_kind(kind: NativeKind) -> NativeKind {
    match kind {
        NativeKind::Skill | NativeKind::Package => NativeKind::Package,
        NativeKind::Extension => NativeKind::Extension,
    }
}

fn installed_offer<'a>(
    catalog: &'a NativeCatalog,
    entry: &PortalPackage,
    kind: NativeKind,
    scope: Option<NativeScope>,
) -> Option<&'a NativeResource> {
    let kind = installed_kind(kind);
    let normalized_name = entry.name.replace('_', "-").to_ascii_lowercase();
    catalog.resources.iter().find(|resource| {
        resource.kind == kind
            && scope.is_none_or(|scope| resource.scope == scope)
            && resource.facts["installed"] == true
            && (resource.name.eq_ignore_ascii_case(&entry.name)
                || resource.facts["ownership"] == "legacy-native"
                    && (resource.portal_name() == Some(entry.name.as_str())
                        || matches_extension_name(resource, &normalized_name)))
    })
}

fn copy_offer(catalog: &NativeCatalog, entry: &PortalPackage, kind: NativeKind) -> Option<String> {
    catalog
        .resources
        .iter()
        .find(|resource| {
            resource.facts["copySupported"] == true
                && resource.facts["ownership"] == "resource"
                && matches_release(resource, installed_kind(kind), &entry.name, &entry.version)
                && resource.copy_name() == Some(entry.name.as_str())
                && portal_origin(resource).is_some_and(|origin| {
                    origin.catalog_kind() == entry.kind && origin.repository == entry.repository
                })
        })
        .map(|resource| resource.reference.clone())
}

fn matches_release(
    resource: &work_core::api::NativeResource,
    kind: NativeKind,
    name: &str,
    version: &str,
) -> bool {
    resource.kind == kind
        && resource
            .portal_name()
            .is_some_and(|installed| installed.eq_ignore_ascii_case(name))
        && resource.facts["installed"] == true
        && resource.facts["version"] == version
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn transfer_percent_requires_real_byte_counts() {
        assert_eq!(transfer_percent(Some(Progress::Downloading)), None);
        for (received, total, expected) in [
            (0, 0, None),
            (4, 3, None),
            (1, 4, Some(25)),
            (u64::MAX, u64::MAX, Some(100)),
        ] {
            assert_eq!(
                transfer_percent(Some(Progress::Transferring { received, total })),
                expected
            );
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn downloads_show_progress_and_stop_cancellation_during_native_write(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::shell::workbench::Workbench;
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                Shell::new(
                    crate::data::Snapshot::fixture(),
                    Some(crate::data::Node::column_test_node()),
                    window.appearance(),
                    cx,
                )
            });
            crate::prepare_node_view(&view, window, cx, false);
            Workbench::root(view, window, cx)
        });
        let viewport = gpui::size(px(940.), px(700.));
        cx.simulate_resize(viewport);
        cx.run_until_parked();
        let view = cx.update(|window, cx| {
            let view = Workbench::from_window(window, cx).unwrap().read(cx).active();
            view.update(cx, |shell, cx| {
                let job = Download {
                    id: "test".into(),
                    target: InstallTarget {
                        origin: None, installed_choice: None, node: shell.navigation_node_key(),
                        project: Some("claims".into()), scope: NativeScope::Project,
                        kind: NativeKind::Extension, update: None, copying: false,
                        entry: serde_json::from_value(json!({
                            "name":"rpi-mcp-adapter","type":"extension","version":"0.2.17",
                            "repository":"https://github.com/pi-rust/rpi-extension","buildMode":"prebuilt"
                        })).unwrap(),
                        destination: "Local / claims".into(),
                    },
                    client: shell.node.as_ref().unwrap().resource_client(),
                    phase: Some(Progress::Downloading), cancelling: false, cancel_message: None,
                    _task: Task::ready(()),
                };
                shell.resource_settings.portal_install.pending.push(job);
                shell.open_resource_downloads(window, cx);
            });
            view
        });
        for (phase, cancel) in [
            (Some(Progress::Downloading), true),
            (
                Some(Progress::Transferring {
                    received: 1,
                    total: 3,
                }),
                true,
            ),
            (Some(Progress::WaitingForScope), true),
            (Some(Progress::Installing), false),
            (None, false),
        ] {
            cx.update(|_, cx| {
                view.update(cx, |shell, cx| {
                    shell.resource_settings.portal_install.pending[0].phase = phase;
                    let job = &shell.resource_settings.portal_install.pending[0];
                    assert_eq!(shell.portal_cancel_button(job, cx).is_some(), cancel);
                    cx.notify();
                })
            });
            cx.run_until_parked();
            let bar = cx.debug_bounds("portal-task-bar-test").unwrap();
            assert!(
                bar.size.width > px(180.) && bar.size.height >= px(5.),
                "{bar:?}"
            );
            assert!(bar.bottom() < viewport.height && bar.right() <= viewport.width);
            // GPUI retains previous frame selectors. Inspect the actual control
            // above for absence and the rendered geometry here for visibility.
            if cancel {
                let button = cx.debug_bounds("cancel-download-test").unwrap();
                assert!(button.size.width >= px(24.) && button.right() <= viewport.width);
            }
            if phase == Some(Progress::WaitingForScope) {
                let hint = cx.debug_bounds("portal-task-wait-test").unwrap();
                assert!(hint.bottom() < viewport.height && hint.top() >= bar.bottom());
            }
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn guided_review_round_trip(cx: &mut gpui::TestAppContext) {
        use crate::shell::{feature_entries::Entry, workbench::Workbench};
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(
                    crate::data::Snapshot::fixture(),
                    Some(crate::data::Node::column_test_node()),
                    window.appearance(),
                    cx,
                );
                if !shell.preferences.entries.shows(Entry::Goal) {
                    shell.preferences.entries.toggle(Entry::Goal);
                }
                shell
            });
            crate::prepare_node_view(&view, window, cx, false);
            Workbench::root(view, window, cx)
        });
        let viewport = gpui::size(px(1080.), px(820.));
        cx.simulate_resize(viewport);
        cx.run_until_parked();
        let view = cx.update(|window, cx| {
            let view = Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active();
            view.update(cx, |shell, cx| {
                shell.open_feature_settings(window, cx);
                shell.resource_settings.pending = None;
                shell.resource_settings.catalog = Some(Err(()));
            });
            view
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("integration-install-rpi-goal").is_none());
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                shell.resource_settings.catalog = Some(Ok(serde_json::from_value(json!({
                    "protectsSavedReferences": true,
                    "managesGlobalResources": true,
                    "profile": null,
                    "resources": [],
                    "diagnostics": []
                }))
                .unwrap()));
                cx.notify();
            })
        });
        cx.run_until_parked();
        let install = cx
            .debug_bounds("integration-install-rpi-goal")
            .unwrap()
            .center();
        assert!(
            install.y > px(0.) && install.y < viewport.height,
            "Goal Mode should reveal the installation action, found {install:?}"
        );
        cx.simulate_click(install, Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                assert!(shell.resource_tab == Some(ResourceTab::Extensions));
                assert_eq!(shell.resource_search.buffer.text, "rpi-goal");
                let target = shell.resource_management_target().unwrap();
                let portal = &mut shell.resource_settings.portal;
                portal.read = None;
                portal.catalog = Some(Ok(serde_json::from_value(json!({
                    "items": [{"name":"rpi-goal", "type":"extension", "version":"1.0.0",
                    "repository":"https://github.com/example/extension", "buildMode":"prebuilt"}],
                    "meta":{"page":1,"perPage":24,"total":1}
                }))
                .unwrap()));
                // Do not steal focus if the user has started another catalog search.
                shell.resource_search.set_value("other");
                shell.review_guided_extension(&target, window, cx);
                assert!(!shell.resource_catalog_form_open());
                shell.resource_search.set_value("rpi-goal");
                shell.review_guided_extension(&target, window, cx);
                let review = shell.resource_settings.portal.form.as_ref().unwrap();
                assert_eq!(review.entry.name, "rpi-goal");
                assert!(review.state == ReviewState::Ready);
                assert_eq!(shell.resource_download_count(), 0);
            });
        });
        cx.run_until_parked();
        let back = cx.debug_bounds("integration-return").unwrap().center();
        cx.simulate_click(back, Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let shell = view.read(cx);
            assert!(shell.integration_page_open());
            assert!(shell.resource_tab.is_none());
            assert!(!shell.resource_catalog_form_open());
            assert_eq!(shell.resource_download_count(), 0);
        });
        // Switching tabs on a remote node must not offer to install a local MCP dependency.
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell
                    .desktop_settings_section("settings-desktop-tools", window, cx)
                    .unwrap();
                assert!(!shell.integration_page_open());
            });
        });
        cx.run_until_parked();
        let mcp = cx.debug_bounds("tools-mcp").unwrap().center();
        cx.simulate_click(mcp, Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).integration_page_open()));
        assert!(cx.debug_bounds("mcp-requires-local").is_some());
        assert!(
            cx.debug_bounds("integration-install-rpi-mcp-adapter")
                .is_none()
        );
    }

    #[test]
    fn extension_guides_require_one_exact_prebuilt_release() {
        let make = |name: &str, kind: &str, mode: &str| -> PortalPackage {
            serde_json::from_value(json!({
                "name": name, "type": kind, "buildMode": mode,
                "version": "1.0.0", "repository": "https://github.com/example/extension",
            }))
            .unwrap()
        };
        let name = "rpi-goal";
        let mut entries = vec![
            make(name, "package", "prebuilt"),
            make("rpi-goal-tools", "extension", "prebuilt"),
        ];
        assert!(guided_extension(&entries, name).is_none());
        entries.push(make(name, "extension", "source"));
        assert!(guided_extension(&entries, name).is_none());
        entries[2].build_mode = "prebuilt".into();
        assert_eq!(guided_extension(&entries, name), Some(&entries[2]));
        entries.push(entries[2].clone());
        assert!(guided_extension(&entries, name).is_none());
    }

    #[test]
    fn local_and_remote_acquisition_failures_explain_both_download_attempts() {
        use work_client::{ClientError, LocalError};
        use work_core::api::portal_failure;
        let service = ClientError::PortalAcquisitionFailed(portal_failure::CATALOG_INTERNAL.into());
        let detail = acquisition_detail(&service, true);
        assert!(detail.contains("目录服务") && detail.contains("500"));
        let rejected = work_host::download_tls::REJECTED;
        for error in [
            ClientError::PortalAcquisitionFailed(rejected.into()),
            ClientError::Local(LocalError::PortalUnavailable(rejected)),
        ] {
            let detail = acquisition_detail(&error, true);
            assert!(
                detail.contains("拒绝连接")
                    && detail.contains("可能存在")
                    && detail.contains("中间人")
            );
            assert_eq!(acquisition_detail(&error, false), rejected);
        }
        let reason = portal_failure::MIRROR_MISS_TIMEOUT;
        for error in [
            ClientError::PortalAcquisitionFailed(reason.into()),
            ClientError::Local(LocalError::PortalUnavailable(reason)),
        ] {
            let detail = acquisition_detail(&error, true);
            assert!(
                detail.contains("404") && detail.contains("备用下载") && detail.contains("超时")
            );
            assert_eq!(acquisition_detail(&error, false), reason);
        }
    }

    #[test]
    fn batch_activity_is_pending_until_every_release_is_finished() {
        let mut install = Install::default();
        assert!(!install.in_progress(None));
        install.batches.push(BatchUpdate {
            target: ManagementTarget {
                node: "local".into(),
                project: None,
            },
            tab: ResourceTab::Extensions,
            total: 2,
            finished: 1,
            failures: Vec::new(),
        });
        assert!(install.in_progress(None));
        assert!(install.in_progress(Some("local")));
        assert!(!install.in_progress(Some("other")));
        install.batches[0].finished = 2;
        assert!(!install.in_progress(None));
    }

    #[test]
    fn only_confirmed_scope_conflicts_offer_retry() {
        let mut receipt = work_core::api::NativeReceipt {
            success: false,
            observation: json!({"data": {"outcome": "inUse"}}),
            diagnostics: String::new(),
        };
        assert!(portal_install_in_use(&receipt));
        receipt.observation = json!({"error": "resource scope is in use (host or mutation lease)"});
        assert!(portal_install_in_use(&receipt));
        receipt.observation =
            json!({"data": {"outcome": "unconfirmed"}, "error": "resource scope is in use"});
        assert!(!portal_install_in_use(&receipt));
        receipt.observation =
            json!({"data": {"outcome":"cancelled"}, "releasedSessions":["active"]});
        assert!(portal_install_cancelled(&receipt));
        assert!(!portal_install_in_use(&receipt));
        receipt.success = true;
        assert!(!portal_install_cancelled(&receipt));
        receipt.observation = json!({"data": {"outcome": "inUse"}});
        assert!(!portal_install_in_use(&receipt));
    }

    #[test]
    fn only_a_newer_prebuilt_release_from_the_same_catalog_origin_is_an_update() {
        let mut entry: PortalPackage = serde_json::from_value(json!({
            "name": "review-skills", "version": "1.10.0", "type": "skill",
            "repository": "https://github.com/example/skills", "buildMode": "prebuilt"
        }))
        .unwrap();
        let mut resource = NativeResource {
            reference: "owned-skill-bundle".into(),
            scope: NativeScope::Global,
            kind: NativeKind::Package,
            name: entry.name.clone(),
            facts: json!({"version": "1.9.0", "installed": true}),
        };
        assert!(!can_update(&resource, &entry));
        resource.facts["portal"] = json!({"kind": "skill", "repository": entry.repository});
        assert!(can_update(&resource, &entry));
        entry.version = "1.9.0+build".into();
        assert!(!can_update(&resource, &entry));
        entry.version = "1.10.0".into();
        entry.repository = "https://github.com/example/other".into();
        assert!(!can_update(&resource, &entry));
    }

    #[test]
    fn registered_extension_uses_its_package_name_for_updates_and_readback() {
        let mut entry: PortalPackage = serde_json::from_value(json!({
            "name": "rpi-acp", "version": "0.2.28", "type": "extension",
            "repository": "https://github.com/pi-rust/rpi-extension", "buildMode": "prebuilt"
        }))
        .unwrap();
        let mut resource = NativeResource {
            reference: "registered-extension".into(),
            scope: NativeScope::Global,
            kind: NativeKind::Extension,
            name: "rpi_acp-v0.2.26-8152483f2be441659c95bd70b7dfb870".into(),
            facts: json!({
                "ownership": "legacy-native", "installed": true, "version": "0.2.26",
                "uninstallPackage": "rpi-acp", "copySupported": true,
                "portal": {"kind": "extension", "repository": entry.repository}
            }),
        };
        assert!(can_update(&resource, &entry));
        entry.repository = "https://github.com/example/other".into();
        assert!(!can_update(&resource, &entry));
        resource.facts["version"] = json!("0.2.28");
        assert!(matches_release(
            &resource,
            NativeKind::Extension,
            "rpi-acp",
            "0.2.28"
        ));
        resource.facts["uninstallPackage"] = json!("other-package");
        assert!(!matches_release(
            &resource,
            NativeKind::Extension,
            "rpi-acp",
            "0.2.28"
        ));
    }

    #[test]
    fn global_install_resolves_the_project_reference_only_for_the_same_release() {
        let mut package = NativeResource {
            reference: "global-list".into(),
            scope: NativeScope::Global,
            kind: NativeKind::Package,
            name: "review".into(),
            facts: json!({"version": "1.0.0", "recordedDigest":"original",
                "portal":{"kind":"package", "repository":"https://github.com/example/review"}}),
        };
        let installed = InstalledChoice::from_resource(&package).unwrap();
        package.reference = "in-project".into();
        let mut catalog = NativeCatalog {
            protects_saved_references: true,
            manages_global_resources: true,
            profile: json!({}),
            diagnostics: vec![],
            resources: vec![package],
        };
        assert_eq!(installed.resolve(&catalog).unwrap().reference, "in-project");
        catalog.resources[0].scope = NativeScope::Project;
        assert!(installed.resolve(&catalog).is_none());
        catalog.resources[0].scope = NativeScope::Global;
        catalog.resources[0].facts["recordedDigest"] = json!("changed");
        assert!(installed.resolve(&catalog).is_none());
    }

    #[test]
    fn mixed_catalog_uses_the_entry_type_and_rejects_unsupported_installations() {
        let all = ResourceTab::All;
        assert_eq!(all.portal_kind(), Some(""));
        assert_eq!(all.entry_kind("package"), Some(NativeKind::Package));
        assert_eq!(all.entry_kind("extension"), Some(NativeKind::Extension));
        assert_eq!(all.entry_kind("skill"), Some(NativeKind::Skill));
        assert_eq!(all.entry_kind("plugin"), None);
        assert_eq!(all.entry_kind("unknown"), None);
        assert_eq!(ResourceTab::Packages.entry_kind("extension"), None);
        assert_eq!(ResourceTab::Plugins.entry_kind("package"), None);
    }

    #[test]
    fn batch_updates_each_installed_scope_in_the_selected_tab() {
        let repository = "https://github.com/example/review-skills";
        let offer: PortalPackage = serde_json::from_value(json!({
            "name": "review-skills", "version": "2.0.0", "type": "skill",
            "repository": repository, "buildMode": "prebuilt"
        }))
        .unwrap();
        let resources = [
            (NativeScope::Project, "project-bundle", repository),
            (NativeScope::Global, "global-bundle", repository),
            (NativeScope::Global, "other-source", "https://github.com/example/other"),
        ].map(|(scope, reference, repository)| NativeResource {
            reference: reference.into(),
            scope,
            kind: NativeKind::Package,
            name: offer.name.clone(),
            facts: json!({"version": "1.0.0", "installed": true, "portal": {"kind": "skill", "repository": repository}}),
        });
        let catalog = NativeCatalog {
            protects_saved_references: true,
            manages_global_resources: true,
            profile: json!({}),
            diagnostics: vec![],
            resources: resources.to_vec(),
        };
        let offers = [offer];
        let references: Vec<_> = available_updates(&catalog, ResourceTab::Skills, &offers)
            .map(|(resource, _)| resource.reference.as_str())
            .collect();
        assert_eq!(references, ["project-bundle", "global-bundle"]);
        assert_eq!(
            available_updates(&catalog, ResourceTab::All, &offers).count(),
            2
        );
        assert!(
            available_updates(&catalog, ResourceTab::Extensions, &offers)
                .next()
                .is_none()
        );
    }

    #[test]
    fn installed_skill_tab_includes_portal_bundles_and_standalone_skills() {
        let mut resource = NativeResource {
            reference: "global-bundle".into(),
            scope: NativeScope::Global,
            kind: NativeKind::Package,
            name: "rpi-skills-rust".into(),
            facts: json!({"installed": true, "ownership": "resource"}),
        };
        assert!(!ResourceTab::Skills.includes_installed(&resource));
        resource.facts["portal"] = json!({
            "kind": "skill", "repository": "https://github.com/pi-rust/rpi-skills"
        });
        assert!(ResourceTab::Skills.includes_installed(&resource));
        assert!(ResourceTab::Packages.includes_installed(&resource));
        assert!(!ResourceTab::Extensions.includes_installed(&resource));

        resource.kind = NativeKind::Skill;
        resource.facts.as_object_mut().unwrap().remove("portal");
        assert!(ResourceTab::Skills.includes_installed(&resource));
        assert!(!ResourceTab::Packages.includes_installed(&resource));
    }

    #[test]
    fn skill_offer_matches_an_installed_bundle_in_the_selected_scope() {
        let entry: PortalPackage = serde_json::from_value(json!({
            "name": "rpi-skills-rust",
            "version": "0.1.4",
            "type": "skill",
            "repository": "https://github.com/pi-rust/rpi-skills"
        }))
        .unwrap();
        let mut catalog = NativeCatalog {
            protects_saved_references: true,
            manages_global_resources: false,
            profile: json!({}),
            diagnostics: vec![],
            resources: vec![NativeResource {
                reference: "bundle".into(),
                scope: NativeScope::Global,
                kind: NativeKind::Package,
                name: entry.name.clone(),
                facts: json!({"installed": true, "version": entry.version}),
            }],
        };
        assert!(
            installed_offer(
                &catalog,
                &entry,
                NativeKind::Skill,
                Some(NativeScope::Global)
            )
            .is_some()
        );
        assert!(
            installed_offer(
                &catalog,
                &entry,
                NativeKind::Skill,
                Some(NativeScope::Project)
            )
            .is_none()
        );
        catalog.resources[0].kind = NativeKind::Skill;
        assert!(installed_offer(&catalog, &entry, NativeKind::Skill, None).is_none());
    }

    #[test]
    fn installed_extension_description_prefers_node_copy_and_matches_legacy_names() {
        let entry = serde_json::from_value(json!({
            "name": "rpi-web",
            "version": "0.1.100",
            "type": "extension",
            "repository": "https://github.com/pi-rust/rpi-extension",
            "descriptionZh": "网页工作台",
            "descriptionEn": "Browser workbench"
        }))
        .unwrap();
        let entries = [entry];
        let mut resource = NativeResource {
            reference: "fixture".into(),
            scope: NativeScope::Global,
            kind: NativeKind::Extension,
            name: "librpi_web_extension-v0.1.99".into(),
            facts: json!({ "description": "  " }),
        };
        assert_eq!(
            resource_description(&resource, &entries, true),
            Some("网页工作台")
        );
        assert_eq!(
            resource_description(&resource, &entries, false),
            Some("Browser workbench")
        );
        resource.facts["description"] = json!(" Node description ");
        assert_eq!(
            resource_description(&resource, &entries, true),
            Some("Node description")
        );
        resource.facts = json!({});
        resource.name = "local-only-extension".into();
        assert_eq!(resource_description(&resource, &entries, true), None);
    }
}
