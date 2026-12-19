//! Review a portable plugin before registering its UI and global resources.
#[path = "download.rs"]
mod download;
#[path = "extension_review.rs"]
mod extension_review;
#[path = "management.rs"]
mod management;

use std::{path::PathBuf, sync::Arc, time::Duration};

use download::{DownloadTarget, PluginDownload, download_preview};
use gpui::{
    ClipboardItem, Context, Div, FontWeight, PathPromptOptions, Pixels, Point, PromptButton,
    PromptLevel, Stateful, Task, Window, div, point, prelude::*, px,
};
use tokio::sync::watch;
use work_core::api::newer_resource_version;
use work_host::plugins::{ExportError, Preferences, Record, catalog};
use work_plugin_api::{
    Archive, Contribution, Manifest, NativeKind, Source, UiSlot, canonical_plugin_id, kind_name,
};
use work_update::native::gpui::NetworkSettings;

use super::Shell;
use crate::{
    data::Node,
    icons::icon,
    shell::{
        InstallFeedback,
        desktop_plugins::{DevicePreferences, HOST_VERSION, Store},
    },
};

const MAX_PLUGIN_INSTALLATIONS: usize = 4;
static PLUGIN_WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn matches_plugin_query(query: &str, fields: &[&str]) -> bool {
    query.split_whitespace().all(|word| {
        fields
            .iter()
            .any(|field| field.to_lowercase().contains(word))
    })
}

#[derive(Default)]
pub(super) struct Page {
    pub(super) installed: bool,
    expanded_plugin: Option<String>,
    portal_query: String,
    portal_page: u32,
    portal: Option<Result<catalog::PortalPage, String>>,
    portal_read: Option<Task<()>>,
    index: Option<Result<Arc<OfficialIndex>, String>>,
    index_read: Option<Task<()>>,
    development_status: Option<Result<(), String>>,
    pending: Option<Task<()>>,
    download: Option<PluginDownload>,
    preview: Option<Arc<Preview>>,
    list_offset: Point<Pixels>,
    details_open: bool,
    installations: Vec<Installation>,
    notice: Option<Result<Vec<String>, String>>,
}

fn same_plugin(plugin: &catalog::PortalPlugin, entry: &catalog::Entry) -> bool {
    canonical_plugin_id(&plugin.name) == canonical_plugin_id(&entry.id)
}

fn portal_download_key(plugin: &catalog::PortalPlugin) -> String {
    format!("portal:{}/{}", plugin.name, plugin.version)
}

struct Installation {
    preview: Arc<Preview>,
    stage: InstallationStage,
    task: Option<Task<()>>,
}

enum InstallationStage {
    Queued,
    Installing,
    Registering,
    Finished(Result<Vec<String>, String>),
}

impl InstallationStage {
    fn label(&self, shell: &Shell) -> &'static str {
        match self {
            Self::Queued => shell.tr("等待安装", "Waiting to install"),
            Self::Installing => shell.tr("正在安装插件资源", "Installing plugin resources"),
            Self::Registering => shell.tr("正在保存插件注册", "Registering the plugin"),
            Self::Finished(Ok(_)) => shell.tr("插件已安装", "Plugin installed"),
            Self::Finished(Err(_)) => shell.tr("安装失败", "Installation failed"),
        }
    }

    fn feedback(&self) -> InstallFeedback {
        match self {
            Self::Queued | Self::Installing | Self::Registering => InstallFeedback::Working,
            Self::Finished(Ok(_)) => InstallFeedback::Success,
            Self::Finished(Err(_)) => InstallFeedback::Failed,
        }
    }
}

impl Page {
    fn installation(&self, sha256: &str) -> Option<&Installation> {
        self.installations
            .iter()
            .rev()
            .find(|job| job.preview.archive.sha256() == sha256)
    }

    fn installing(&mut self, digest: Option<&str>) -> Option<&mut Installation> {
        let digest = digest?;
        self.installations
            .iter_mut()
            .find(|job| job.task.is_some() && job.preview.archive.sha256() == digest)
    }

    fn can_install(&self, archive: &Archive) -> bool {
        let id = canonical_plugin_id(&archive.manifest().id);
        self.pending.is_none()
            && self
                .installations
                .iter()
                .filter(|job| job.task.is_some())
                .count()
                < MAX_PLUGIN_INSTALLATIONS
            && !self.installations.iter().any(|job| {
                job.task.is_some() && canonical_plugin_id(&job.preview.archive.manifest().id) == id
            })
            && self
                .installation(archive.sha256())
                .is_none_or(|job| !matches!(job.stage, InstallationStage::Finished(Ok(_))))
    }
}

struct OfficialIndex {
    url: reqwest::Url,
    catalog: catalog::Catalog,
}

impl OfficialIndex {
    fn matching_release(&self, plugin: &catalog::PortalPlugin) -> Option<(usize, &catalog::Entry)> {
        if !plugin.has_official_release() {
            return None;
        }
        self.catalog
            .plugins
            .iter()
            .enumerate()
            .find(|(_, entry)| same_plugin(plugin, entry) && plugin.version == entry.version)
    }

    fn is_update(&self, record: &Record, entry: &catalog::Entry) -> bool {
        !record.development
            && record.source.as_deref().is_some_and(|source| {
                source == self.url.as_str() || catalog::is_official_source(source)
            })
            && (record.manifest.id == entry.id
                || canonical_plugin_id(&record.manifest.id) == entry.id)
            && newer_resource_version(&entry.version, &record.manifest.version)
    }

    fn update_for(&self, record: &Record) -> Option<(usize, &catalog::Entry)> {
        self.catalog
            .plugins
            .iter()
            .enumerate()
            .find(|(_, entry)| self.is_update(record, entry))
    }

    async fn preview(
        &self,
        position: usize,
        network: &NetworkSettings,
    ) -> Result<Arc<Preview>, String> {
        let entry = self
            .catalog
            .plugins
            .get(position)
            .ok_or("Plugin entry is unavailable")?;
        let (archive, bytes) = self
            .catalog
            .desktop_archive(
                &catalog::http_with_network(network)?,
                &self.url,
                entry,
                HOST_VERSION,
                network,
            )
            .await?;
        Ok(Arc::new(Preview {
            archive,
            bytes,
            source: Some(self.url.to_string()),
        }))
    }
}

struct Preview {
    archive: Archive,
    bytes: Vec<u8>,
    source: Option<String>,
}

fn plugin_resource_client(
    preview: &Preview,
    unavailable: &str,
) -> Result<Option<work_client::WorkspaceClient>, String> {
    if preview.archive.manifest().needs_local_resources() {
        work_host::client()
            .map(Some)
            .ok_or_else(|| unavailable.to_owned())
    } else {
        Ok(None)
    }
}

fn save_plugin_archive(
    preview: &Preview,
    previous: Option<&Record>,
    client: Option<work_client::WorkspaceClient>,
    reinstall: bool,
    registering: impl FnOnce(),
) -> Result<(Store, Vec<work_plugin_api::PluginResourceResult>), String> {
    let grants = preview
        .archive
        .inspector_bundle()
        .into_iter()
        .flat_map(|bundle| bundle.actions().values())
        .map(|action| action.capability.clone())
        .collect();
    let pending = if reinstall {
        work_host::plugins::Store::reinstall_local_archive(&preview.archive, previous, grants)?
    } else {
        work_host::plugins::Store::install_with_inspector_grants(
            &preview.archive,
            preview.source.clone(),
            previous,
            grants,
        )?
    };
    let resources = match client {
        Some(client) => Node::install_plugin_resources(
            client,
            preview.bytes.clone(),
            HOST_VERSION,
            pending.extension_changes(HOST_VERSION),
        )?,
        None => Vec::new(),
    };
    registering();
    let store = pending.commit_with_archive(&preview.bytes).map_err(|error| {
        format!("Could not save the workbench registration: {error}. Import the same archive to retry.")
    })?;
    Ok((Store(store), resources))
}

impl Shell {
    fn publish_plugin_store(&mut self, store: Store, cx: &mut Context<Self>) {
        if store.revision >= self.desktop_plugins.archives.revision
            && cx
                .try_global::<Store>()
                .is_none_or(|current| current.revision <= store.revision)
        {
            self.desktop_plugins.set_archives(store.clone());
            cx.set_global(store);
        }
    }
    pub(crate) fn refresh_plugin_registrations(&mut self, cx: &mut Context<Self>) {
        self.read_plugin_registrations(false, cx);
    }

    pub(super) fn refresh_plugin_page(&mut self, cx: &mut Context<Self>) {
        if self.resource_settings.plugins.pending.is_some() {
            return;
        }
        let page = &self.resource_settings.plugins;
        if page.installed {
            self.read_plugin_registrations(true, cx);
        } else {
            self.request_plugin_page(page.portal_page, cx);
        }
        self.read_official_plugins(cx);
    }

    pub(super) fn plugin_refresh_button(
        &self,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let page = &self.resource_settings.plugins;
        let enabled = page.pending.is_none() && (page.installed || page.portal_read.is_none());
        self.catalog_action_button("refresh-plugins", label, "refresh-cw", enabled)
            .when(enabled, |button| {
                button.on_click(cx.listener(|shell, _, _, cx| shell.refresh_plugin_page(cx)))
            })
    }

    pub(super) fn open_plugin_catalog(&mut self, cx: &mut Context<Self>) {
        let page = &self.resource_settings.plugins;
        let needs_index = page.index.is_none()
            && (!page.installed || !self.desktop_plugins.archives.records().is_empty());
        let query_changed = page.portal_query != self.resource_search.buffer.text.trim();
        if !page.installed
            && (query_changed || (page.portal.is_none() && page.portal_read.is_none()))
        {
            self.search_plugin_portal(cx);
        }
        if needs_index {
            self.read_official_plugins(cx);
        }
    }

    pub(super) fn search_plugin_portal(&mut self, cx: &mut Context<Self>) {
        if !self.resource_settings.plugins.installed && self.resource_search.buffer.is_committed() {
            self.read_plugin_portal(1, self.resource_search.buffer.text.trim().to_owned(), cx);
        }
    }

    fn request_plugin_page(&mut self, number: u32, cx: &mut Context<Self>) {
        if !self.resource_search.buffer.is_committed() {
            return;
        }
        let page = &self.resource_settings.plugins;
        let (number, text) = super::catalog_request(
            &page.portal_query,
            &self.resource_search.buffer.text,
            number,
        );
        self.read_plugin_portal(number, text, cx);
    }

    fn read_plugin_portal(&mut self, number: u32, query: String, cx: &mut Context<Self>) {
        let lang = self.tr("zh", "en");
        let network = self.download_network().clone();
        let background = cx.background_executor().clone();
        let page = &mut self.resource_settings.plugins;
        page.portal_page = number;
        page.portal_query.clone_from(&query);
        page.portal = None;
        page.portal_read = Some(cx.spawn(async move |this, cx| {
            let result = background
                .spawn(async move {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|error| error.to_string())?;
                    runtime.block_on(async {
                        let client = catalog::http_with_network(&network)?;
                        catalog::desktop_portal_page(&client, &query, number, lang, &network).await
                    })
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                let page = &mut shell.resource_settings.plugins;
                page.portal_read = None;
                page.portal = Some(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn read_plugin_registrations(&mut self, manual: bool, cx: &mut Context<Self>) {
        let background = cx.background_executor().clone();
        let task = cx.spawn(async move |this, cx| {
            let (archives, preferences, legacy) = background
                .spawn(async move {
                    (
                        work_host::plugins::Store::load(),
                        Preferences::load(),
                        manual.then(work_host::plugins::legacy_catalog),
                    )
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                let error = archives
                    .as_ref()
                    .err()
                    .or_else(|| preferences.as_ref().err());
                if manual {
                    let page = &mut shell.resource_settings.plugins;
                    page.pending = None;
                    page.notice = error.map(|error| Err(error.clone()));
                }
                if let Ok(store) = archives
                    && (store.revision > shell.desktop_plugins.archives.revision
                        || (manual && store.revision == shell.desktop_plugins.archives.revision))
                    && cx
                        .try_global::<Store>()
                        .is_none_or(|current| current.revision <= store.revision)
                {
                    let store = Store(store);
                    shell.desktop_plugins.set_archives(store.clone());
                    cx.set_global(store);
                }
                if let Ok(preferences) = preferences
                    && preferences.revision() > shell.desktop_plugins.preferences.revision()
                    && cx
                        .try_global::<DevicePreferences>()
                        .is_none_or(|current| current.0.revision() < preferences.revision())
                {
                    cx.set_global(DevicePreferences(preferences));
                }
                if let Some(legacy) = legacy {
                    shell.desktop_plugins.set_legacy(legacy);
                }
                cx.notify();
            });
        });
        if manual {
            self.resource_settings.plugins.pending = Some(task);
            cx.notify();
        } else {
            task.detach();
        }
    }

    pub(super) fn select_plugin_source(&mut self, official: bool, cx: &mut Context<Self>) {
        let page = &mut self.resource_settings.plugins;
        if page.pending.is_some() {
            return;
        }
        let installed = !official;
        if page.installed == installed {
            self.open_plugin_catalog(cx);
            return;
        }
        page.installed = installed;
        page.preview = None;
        page.notice = None;
        self.open_plugin_catalog(cx);
        self.resource_settings
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    fn read_official_plugins(&mut self, cx: &mut Context<Self>) {
        let network = self.download_network().clone();
        let page = &mut self.resource_settings.plugins;
        if page.index_read.is_some() {
            return;
        }
        let background = cx.background_executor().clone();
        page.index_read = Some(cx.spawn(async move |this, cx| {
            let index = background
                .spawn(async move {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|error| error.to_string())?;
                    runtime.block_on(async {
                        let client = catalog::http_with_network(&network)?;
                        let (url, catalog) =
                            catalog::desktop_index_with_network(&client, &network).await?;
                        Ok(Arc::new(OfficialIndex { url, catalog }))
                    })
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                let page = &mut shell.resource_settings.plugins;
                page.index_read = None;
                page.index = Some(index);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn watch_plugin_development_archive(&self, cx: &mut Context<Self>) {
        let Some(path) = std::env::var_os("RPI_WORK_PLUGIN_DEV_ARCHIVE").map(PathBuf::from) else {
            return;
        };
        let background = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let mut previous = None;
            loop {
                let path = path.clone();
                let last = previous;
                let update = background
                    .spawn(async move {
                        let stamp = std::fs::metadata(&path)
                            .and_then(|meta| Ok((meta.modified()?, meta.len())))
                            .ok();
                        if last == Some(stamp) {
                            return None;
                        }
                        Some((
                            stamp,
                            work_host::plugins::Store::reload_development_archive(
                                &path,
                                HOST_VERSION,
                            ),
                        ))
                    })
                    .await;
                if let Some((stamp, result)) = update {
                    previous = Some(stamp);
                    let observed = this.update(cx, |shell, cx| {
                        shell.resource_settings.plugins.development_status =
                            Some(result.map(|store| {
                                if cx
                                    .try_global::<Store>()
                                    .is_none_or(|current| current.revision < store.revision)
                                {
                                    cx.set_global(Store(store));
                                }
                            }));
                        cx.notify();
                    });
                    if observed.is_err() {
                        break;
                    }
                } else if this.upgrade().is_none() {
                    break;
                }
                background.timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    pub(super) fn installed_plugin_count(&self, query: &str) -> usize {
        let catalog = &self.desktop_plugins;
        catalog
            .archives
            .records()
            .iter()
            .filter(|record| Self::matches_installed_plugin(record, query))
            .count()
            + catalog
                .legacy()
                .iter()
                .filter(|plugin| matches_plugin_query(query, &[&plugin.name, &plugin.id]))
                .count()
    }

    fn matches_installed_plugin(record: &Record, query: &str) -> bool {
        let m = &record.manifest;
        matches_plugin_query(query, &[&m.name, &m.id, &m.version])
    }

    pub(super) fn plugin_update_all_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let page = &self.resource_settings.plugins;
        let query = self.resource_search.buffer.text.trim().to_lowercase();
        let count = page
            .index
            .as_ref()
            .and_then(|index| index.as_ref().ok())
            .map_or(0, |index| {
                self.desktop_plugins
                    .archives
                    .records()
                    .iter()
                    .filter(|record| {
                        Self::matches_installed_plugin(record, &query)
                            && index.update_for(record).is_some()
                    })
                    .count()
            });
        let enabled = count > 0
            && page.pending.is_none()
            && page.index_read.is_none()
            && !self.plugin_install_pending();
        Some(
            self.catalog_update_button(
                "update-all-plugins",
                page.download.as_ref().is_some_and(PluginDownload::batch),
                count,
                enabled,
            )?
            .when(enabled, |button| {
                button.on_click(
                    cx.listener(|shell, _, window, cx| shell.update_all_plugins(window, cx)),
                )
            }),
        )
    }

    fn update_all_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = &self.resource_settings.plugins;
        if page.pending.is_some() || page.index_read.is_some() || self.plugin_install_pending() {
            return;
        }
        let Some(Ok(index)) = page.index.clone() else {
            return;
        };
        let query = self.resource_search.buffer.text.trim().to_lowercase();
        let updates: Vec<_> = self
            .desktop_plugins
            .archives
            .records()
            .iter()
            .filter(|record| Self::matches_installed_plugin(record, &query))
            .filter_map(|record| {
                let (position, _) = index.update_for(record)?;
                Some((record.clone(), position))
            })
            .collect();
        if updates.is_empty() {
            return;
        }
        let detail = updates
            .iter()
            .map(|(record, position)| {
                format!(
                    "{}  v{} → v{}",
                    record.manifest.name,
                    record.manifest.version,
                    index.catalog.plugins[*position].version
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let warning = self.tr(
            "以下官方插件可能安装、复用本机全局资源或升级自己的全局扩展。原生扩展加载后拥有 rpi 进程的权限。",
            "These official plugins may install, reuse or upgrade their own global extensions. Native extensions run with the rpi process’s privileges when loaded.",
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            self.tr("信任并更新这些插件？", "Trust and update these plugins?"),
            Some(&format!("{warning}\n\n{detail}")),
            &[
                PromptButton::ok(self.tr("确认更新", "Update")),
                PromptButton::cancel(self.tr("取消", "Cancel")),
            ],
            cx,
        );
        let network = self.download_network().clone();
        let background = cx.background_executor().clone();
        let skipped = self.tr("已跳过面板授权", "Panel permissions skipped");
        let no_local_node = self.tr(
            "请启动本机 rpi 节点以安装或核验全局资源。",
            "Start the local rpi node to install or verify global resources.",
        );
        let page = &mut self.resource_settings.plugins;
        page.notice = None;
        page.pending = Some(cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                let _ = this.update(cx, |shell, cx| {
                    shell.resource_settings.plugins.pending = None;
                    cx.notify();
                });
                return;
            }
            let total = updates.len();
            let (cancel, cancelled) = watch::channel(false);
            let mut failures = Vec::new();
            let mut updated = 0;
            for (finished, (previous, position)) in updates.into_iter().enumerate() {
                if *cancelled.borrow() {
                    break;
                }
                let release = format!(
                    "{} v{}",
                    previous.manifest.name, index.catalog.plugins[position].version
                );
                if this
                    .update(cx, |shell, cx| {
                        shell.resource_settings.plugins.download = Some(PluginDownload {
                            target: DownloadTarget::Batch {
                                finished,
                                total,
                                release: release.clone(),
                                writing: false,
                            },
                            cancel: cancel.clone(),
                        });
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                let download_index = index.clone();
                let download_network = network.clone();
                let stop = cancelled.clone();
                let downloaded = background
                    .spawn(async move {
                        download_preview(stop, download_index.preview(position, &download_network))
                    })
                    .await;
                // The user can cancel after network completion but before this UI turn.
                if *cancelled.borrow() {
                    break;
                }
                let result = async {
                    let Some(preview) = downloaded? else {
                        return Ok(None);
                    };
                    if let Some(bundle) = preview
                        .archive
                        .inspector_bundle()
                        .filter(|bundle| !bundle.actions().is_empty())
                    {
                        let answer = cx
                            .update(|window, cx| {
                                this.update(cx, |shell, cx| {
                                    let permissions = bundle
                                        .actions()
                                        .iter()
                                        .map(|(action_id, action)| {
                                            let local = if action.local_only {
                                                shell.tr("（仅本机节点）", " (local node only)")
                                            } else {
                                                ""
                                            };
                                            format!("{action_id} → {}{local}", action.capability)
                                        })
                                        .collect::<Vec<_>>()
                                        .join("\n");
                                    let title = format!(
                                        "{} · {release}",
                                        shell.tr("授予面板权限？", "Grant panel permissions?")
                                    );
                                    window.prompt(
                                        PromptLevel::Warning,
                                        &title,
                                        Some(&permissions),
                                        &[
                                            PromptButton::ok(
                                                shell.tr("授权并更新", "Grant and Update"),
                                            ),
                                            PromptButton::cancel(shell.tr("跳过", "Skip")),
                                        ],
                                        cx,
                                    )
                                })
                            })
                            .map_err(|error| error.to_string())?
                            .map_err(|error| error.to_string())?;
                        let granted = answer.await == Ok(0);
                        if *cancelled.borrow() {
                            return Ok(None);
                        }
                        if !granted {
                            return Err(skipped.to_owned());
                        }
                    }
                    let client = plugin_resource_client(&preview, no_local_node)?;
                    // Once a registry write starts, only later items can be stopped.
                    this.update(cx, |shell, cx| {
                        if let Some(PluginDownload {
                            target: DownloadTarget::Batch { writing, .. },
                            ..
                        }) = shell.resource_settings.plugins.download.as_mut()
                        {
                            *writing = true;
                            cx.notify();
                        }
                    })
                    .map_err(|error| error.to_string())?;
                    let stop = cancelled.clone();
                    background
                        .spawn(async move {
                            let _registry = PLUGIN_WRITES.lock().await;
                            if *stop.borrow() {
                                return Ok(None);
                            }
                            save_plugin_archive(&preview, Some(&previous), client, false, || {})
                                .map(|(store, _)| Some(store))
                        })
                        .await
                }
                .await;
                if this
                    .update(cx, |shell, cx| {
                        match result {
                            Ok(Some(store)) => {
                                updated += 1;
                                shell.publish_plugin_store(store, cx);
                            }
                            Ok(None) => (),
                            Err(error) => failures.push(format!("{release} · {error}")),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |shell, cx| {
                let label = if *cancelled.borrow() {
                    shell.tr("已取消批量更新，已更新", "Batch cancelled. Updated")
                } else {
                    shell.tr("更新成功", "Updated")
                };
                let message = format!("{label} · {updated}/{total}");
                let page = &mut shell.resource_settings.plugins;
                page.pending = None;
                page.download = None;
                page.notice = Some(if failures.is_empty() {
                    Ok(vec![message])
                } else {
                    Err(format!("{message}\n{}", failures.join("\n")))
                });
                if shell.node.as_ref().is_some_and(Node::is_local) {
                    shell.resource_settings.pending = None;
                    shell.read_resource_catalog(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn plugin_page(&self, cx: &mut Context<Self>) -> Div {
        let page = &self.resource_settings.plugins;
        let busy = page.pending.is_some();
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(page.installed, |body| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            self.catalog_text_action(
                                "import-plugin-tar",
                                self.tr("导入插件 TAR", "Import plugin TAR"),
                                !busy,
                            )
                            .on_click(cx.listener(|shell, _, _, cx| shell.pick_plugin(cx))),
                        )
                        .children(self.plugin_update_all_button(cx))
                        .when(busy && page.download.is_none(), |row| {
                            row.child(self.text(
                                self.tr("正在处理…", "Working…"),
                                13.0,
                                palette.muted,
                            ))
                        }),
                )
                .children(
                    page.installations
                        .iter()
                        .rev()
                        .filter(|job| {
                            job.preview.source.is_none()
                                && !matches!(job.stage, InstallationStage::Finished(Ok(_)))
                        })
                        .map(|job| {
                            let manifest = job.preview.archive.manifest();
                            let preview = job.preview.clone();
                            self.catalog_card(
                                &manifest.name,
                                &manifest.version,
                                None,
                                None,
                                Some(
                                    self.plugin_stage_button(
                                        job,
                                        cx.listener(move |shell, _, _, cx| {
                                            shell.show_plugin_preview(
                                                preview.clone(),
                                                shell.resource_settings.scroll.offset(),
                                                cx,
                                            );
                                        }),
                                    )
                                    .into_any_element(),
                                ),
                            )
                        }),
                )
            })
            .when_some(
                page.download.as_ref().filter(|job| job.batch()),
                |body, job| body.child(self.plugin_download_controls(job, cx)),
            )
            .when_some(page.notice.as_ref(), |body, notice| match notice {
                Ok(lines) => body.children(
                    lines
                        .iter()
                        .map(|line| self.text(line.clone(), 13.0, palette.muted)),
                ),
                Err(error) => body.child(self.text(error.clone(), 13.0, palette.danger)),
            })
            .when(!page.installed, |body| {
                body.child(self.official_plugin_list(cx))
            })
            .when(page.installed, |body| {
                body.child(self.installed_plugin_list(cx))
            })
    }

    fn installed_plugin_list(&self, cx: &mut Context<Self>) -> Div {
        let page = &self.resource_settings.plugins;
        let catalog = &self.desktop_plugins;
        let busy = page.pending.is_some();
        let palette = self.palette;
        let query = self.resource_search.buffer.text.trim().to_lowercase();
        let mut records = catalog
            .archives
            .records()
            .iter()
            .filter(|record| Self::matches_installed_plugin(record, &query))
            .collect::<Vec<_>>();
        // A jump from Plugin Management must land on the requested ID before partial matches.
        if !query.is_empty() {
            records.sort_by_key(|record| !record.manifest.id.eq_ignore_ascii_case(&query));
        }
        let mut legacy = catalog
            .legacy()
            .iter()
            .filter(|plugin| matches_plugin_query(&query, &[&plugin.name, &plugin.id]))
            .peekable();
        let empty = records.is_empty() && legacy.peek().is_none();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(page.development_status.as_ref().map(|status| match status {
                Ok(()) => self.text(
                    self.tr(
                        "开发归档热重载已开启。",
                        "Development archive reload is active.",
                    ),
                    13.0,
                    palette.muted,
                ),
                Err(error) => self.text(error.clone(), 13.0, palette.danger),
            }))
            .children(
                catalog
                    .problems()
                    .map(|error| self.text(error.clone(), 13.0, palette.danger)),
            )
            .children(
                self.plugin_preference_error()
                    .map(|error| self.text(error.to_owned(), 13.0, palette.danger)),
            )
            .when(empty, |body| {
                let message = if query.is_empty() {
                    self.tr("尚未安装插件。", "No plugins installed.")
                } else {
                    self.tr("没有匹配的已安装插件。", "No installed plugins match.")
                };
                body.child(self.text(message, 13.0, palette.muted))
            })
            .children(records.into_iter().map(|record| {
                let manifest = &record.manifest;
                let compatible = manifest.validate(HOST_VERSION).is_ok();
                let id = manifest.id.clone();
                let enabled = record.enabled;
                let label = if !compatible {
                    self.tr(
                        "与此工作台版本不兼容",
                        "Incompatible with this Work version",
                    )
                } else if enabled {
                    self.tr("已启用", "Enabled")
                } else {
                    self.tr("已停用", "Disabled")
                };
                let update = page
                    .index
                    .as_ref()
                    .and_then(|index| index.as_ref().ok())
                    .and_then(|index| index.update_for(record));
                self.plugin_card(manifest, label)
                    .when_some(update, |card, (position, entry)| {
                        if let Some(job) = page
                            .download
                            .as_ref()
                            .filter(|job| job.matches(&entry.sha256))
                        {
                            return card.child(self.plugin_download_controls(job, cx));
                        }
                        if let Some(job) = page.installation(&entry.sha256) {
                            return card.child(div().flex().child(self.plugin_stage_button(
                                job,
                                cx.listener(move |shell, _, _, cx| {
                                    shell.preview_official_plugin(position, cx);
                                }),
                            )));
                        }
                        card.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(self.text(
                                    format!(
                                        "{} v{}",
                                        self.tr("可更新至", "Update available"),
                                        entry.version
                                    ),
                                    13.0,
                                    palette.info,
                                ))
                                .child(
                                    self.catalog_action_button(
                                        ("update-installed-plugin", position),
                                        self.tr("更新", "Update"),
                                        "arrow-up",
                                        !busy,
                                    )
                                    .when(!busy, |button| {
                                        button.on_click(cx.listener(move |shell, _, _, cx| {
                                            shell.preview_official_plugin(position, cx)
                                        }))
                                    }),
                                ),
                        )
                    })
                    .when(record.development, |card| {
                        card.child(self.text(
                            self.tr("开发归档", "Development archive"),
                            12.0,
                            palette.muted,
                        ))
                    })
                    .when(enabled && compatible, |card| {
                        let onboarding = manifest.onboarding.as_ref().filter(|_| {
                            !catalog.preferences.is_hidden(&manifest.id, "@onboarding")
                        });
                        card.when_some(onboarding, |card, onboarding| {
                            let id = manifest.id.clone();
                            let target = onboarding.settings.clone();
                            let dismiss_id = id.clone();
                            card.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .p_3()
                                    .bg(palette.subtle)
                                    .child(self.text(onboarding.text.clone(), 13.0, palette.text))
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(
                                                self.catalog_action_button(
                                                    gpui::SharedString::from(format!(
                                                        "setup-plugin-{id}"
                                                    )),
                                                    self.tr("配置插件", "Configure Plugin"),
                                                    "settings",
                                                    !busy,
                                                )
                                                .on_click(cx.listener(
                                                    move |shell, _, window, cx| {
                                                        if let Some(surface) = shell
                                                            .resolve_plugin_target(
                                                                id.clone(),
                                                                target.clone(),
                                                                UiSlot::SettingsSections,
                                                            )
                                                        {
                                                            shell.open_plugin_settings(
                                                                surface, window, cx,
                                                            );
                                                        }
                                                    },
                                                )),
                                            )
                                            .child(
                                                self.catalog_action_button(
                                                    gpui::SharedString::from(format!(
                                                        "dismiss-plugin-{dismiss_id}"
                                                    )),
                                                    self.tr("关闭引导", "Dismiss Setup"),
                                                    "x",
                                                    !busy,
                                                )
                                                .on_click(cx.listener(move |shell, _, _, cx| {
                                                    let id = dismiss_id.clone();
                                                    shell.save_plugin_preference(
                                                        move || {
                                                            Preferences::set_hidden(
                                                                &id,
                                                                "@onboarding",
                                                                true,
                                                            )
                                                        },
                                                        cx,
                                                    );
                                                })),
                                            ),
                                    ),
                            )
                        })
                    })
                    .when(enabled && compatible, |card| {
                        let entries = self.plugin_entry_settings(manifest, cx);
                        card.when(!entries.is_empty(), |card| {
                            card.child(
                                self.plugin_review_section(
                                    self.tr("工作台入口", "Workbench entries"),
                                )
                                .children(entries),
                            )
                        })
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                self.catalog_text_action(
                                    gpui::SharedString::from(format!("plugin-toggle-{id}")),
                                    if enabled {
                                        self.tr("停用插件", "Disable plugin")
                                    } else {
                                        self.tr("启用插件", "Enable plugin")
                                    },
                                    !busy && (enabled || compatible),
                                )
                                .on_click(cx.listener(
                                    move |shell, _, _, cx| {
                                        shell.set_plugin_enabled(id.clone(), !enabled, cx)
                                    },
                                )),
                            )
                            .when(!record.inspector_grants.is_empty(), |row| {
                                row.child(self.plugin_permissions_button(record, !busy, cx))
                            })
                            .child({
                                let record = record.clone();
                                self.catalog_text_action(
                                    gpui::SharedString::from(format!(
                                        "plugin-export-{}",
                                        manifest.id
                                    )),
                                    self.tr("导出插件归档", "Export plugin archive"),
                                    !busy,
                                )
                                .on_click(cx.listener(
                                    move |shell, _, _, cx| shell.export_plugin(record.clone(), cx),
                                ))
                            })
                            .child(self.plugin_remove_button(record, cx)),
                    )
            }))
            .children(legacy.map(|plugin| {
                div()
                    .p_3()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(palette.line)
                    .child(self.text(plugin.name.clone(), 14.0, palette.text))
                    .child(self.text(
                        format!(
                            "{} · {}",
                            plugin.id,
                            self.tr("本机旧版清单", "Local legacy manifest")
                        ),
                        12.0,
                        palette.muted,
                    ))
            }))
    }

    fn official_plugin_list(&self, cx: &mut Context<Self>) -> Div {
        let page = &self.resource_settings.plugins;
        let palette = self.palette;
        let body = div().flex().flex_col().gap_3();
        let index = page.index.as_ref().and_then(|result| result.as_ref().ok());
        let portal = page.portal.as_ref().and_then(|result| result.as_ref().ok());
        let query = page.portal_query.to_lowercase();
        let fallback = page.portal.as_ref().is_some_and(Result::is_err);
        body.when(page.portal_read.is_some(), |body| {
            body.child(self.install_feedback(
                "official-plugins-loading",
                self.tr("正在读取官方插件…", "Loading official plugins…"),
                InstallFeedback::Working,
            ))
        })
        .when_some(
            page.portal
                .as_ref()
                .and_then(|result| result.as_ref().err()),
            |body, error| body.child(self.text(error.clone(), 13.0, palette.danger)),
        )
        .when(
            page.index.as_ref().is_some_and(Result::is_err)
                || index.is_some_and(|index| index.catalog.desktop_partial),
            |body| {
                body.child(self.text(
                    self.tr(
                        "部分发布索引暂时无法读取。",
                        "Some release indexes are unavailable.",
                    ),
                    13.0,
                    palette.muted,
                ))
            },
        )
        .when(portal.is_some_and(|p| p.items.is_empty()), |body| {
            let message = if query.is_empty() {
                self.tr("暂无官方插件。", "No official plugins available.")
            } else {
                self.tr("没有匹配的官方插件。", "No official plugins match.")
            };
            body.child(self.text(message, 13.0, palette.muted))
        })
        .children(portal.into_iter().flat_map(|p| &p.items).map(|plugin| {
            let verified = index.and_then(|index| index.matching_release(plugin));
            if let Some((position, entry)) = verified
                && !page
                    .download
                    .as_ref()
                    .is_some_and(|job| job.matches(&portal_download_key(plugin)))
            {
                self.indexed_plugin_card(position, entry, Some(plugin), cx)
            } else {
                self.portal_plugin_card(plugin, cx)
            }
        }))
        .when(fallback, |body| {
            body.children(
                index
                    .into_iter()
                    .flat_map(|index| index.catalog.plugins.iter().enumerate())
                    .filter(|(_, entry)| matches_plugin_query(&query, &[&entry.id, &entry.version]))
                    .map(|(position, entry)| self.indexed_plugin_card(position, entry, None, cx)),
            )
        })
        .when_some(portal, |body, portal| {
            let number = portal.page();
            let pages = portal.pages();
            body.when(number > 1 || pages > 1, |body| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(number > 1, |bar| {
                            bar.child(self.plugin_portal_page_button(
                                "plugin-portal-prev",
                                self.tr("上一页", "Previous"),
                                "chevron-left",
                                number - 1,
                                cx,
                            ))
                        })
                        .child(self.text(format!("{number} / {pages}"), 13.0, palette.muted))
                        .when((number as usize) < pages && number < u32::MAX, |bar| {
                            bar.child(self.plugin_portal_page_button(
                                "plugin-portal-next",
                                self.tr("下一页", "Next"),
                                "chevron-right",
                                number + 1,
                                cx,
                            ))
                        }),
                )
            })
        })
    }

    fn indexed_plugin_card(
        &self,
        position: usize,
        entry: &catalog::Entry,
        portal: Option<&catalog::PortalPlugin>,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = &self.resource_settings.plugins;
        let installed = self
            .desktop_plugins
            .archives
            .records()
            .iter()
            .find(|record| {
                canonical_plugin_id(&record.manifest.id) == canonical_plugin_id(&entry.id)
            });
        let exact = installed.is_some_and(|record| record.sha256 == entry.sha256);
        let update = installed
            .is_some_and(|record| newer_resource_version(&entry.version, &record.manifest.version));
        let operation = page.installation(&entry.sha256);
        let progress = operation
            .filter(|job| !exact || job.task.is_some())
            .map(|job| {
                self.plugin_stage_button(
                    job,
                    cx.listener(move |shell, _, _, cx| {
                        shell.preview_official_plugin(position, cx);
                    }),
                )
            });
        let download = page
            .download
            .as_ref()
            .filter(|job| job.matches(&entry.sha256));
        let action = (!exact && operation.is_none() && download.is_none()).then(|| {
            let can_open = page.pending.is_none();
            let label = if update {
                self.tr("更新", "Update")
            } else {
                self.tr("安装", "Install")
            };
            self.catalog_action_button(
                ("preview-official-plugin", position),
                label,
                if update { "arrow-up" } else { "download" },
                can_open,
            )
            .when(can_open, |button| {
                button.on_click(cx.listener(move |shell, _, _, cx| {
                    shell.preview_official_plugin(position, cx);
                }))
            })
        });
        self.catalog_card(
            portal.map_or(entry.id.as_str(), |p| self.portal_plugin_title(p)),
            &entry.version,
            None,
            installed.map(|record| record.manifest.version.as_str()),
            Some(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .children(progress.or(action))
                    .children(portal.and_then(|p| self.plugin_website_button(p)))
                    .children(installed.map(|record| self.plugin_remove_button(record, cx)))
                    .into_any_element(),
            ),
        )
        .when_some(download, |card, job| {
            card.child(self.plugin_download_controls(job, cx))
        })
        .when_some(
            portal.and_then(|p| p.description(self.tr("zh", "en"))),
            |card, text| card.child(self.text(text.to_owned(), 12.0, self.palette.muted)),
        )
    }

    fn plugin_portal_page_button(
        &self,
        id: &'static str,
        label: &'static str,
        direction: &'static str,
        page: u32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.catalog_action_button(id, label, direction, true)
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell
                    .resource_settings
                    .scroll
                    .set_offset(point(px(0.0), px(0.0)));
                shell.request_plugin_page(page, cx);
            }))
    }

    fn portal_plugin_card(&self, entry: &catalog::PortalPlugin, cx: &mut Context<Self>) -> Div {
        let page = &self.resource_settings.plugins;
        let download = page
            .download
            .as_ref()
            .filter(|job| job.matches(&portal_download_key(entry)));
        let installed = self
            .desktop_plugins
            .archives
            .records()
            .iter()
            .find(|record| {
                canonical_plugin_id(&record.manifest.id) == canonical_plugin_id(&entry.name)
            });
        let can_open = page.pending.is_none();
        let update = installed
            .is_some_and(|record| newer_resource_version(&entry.version, &record.manifest.version));
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .when(
                entry.has_official_release()
                    && download.is_none()
                    && (installed.is_none() || update),
                |actions| {
                    let entry = entry.clone();
                    let id =
                        gpui::SharedString::from(format!("plugin-verify-release/{}", entry.name));
                    let label = if update {
                        self.tr("更新", "Update")
                    } else {
                        self.tr("安装", "Install")
                    };
                    let button = self.catalog_action_button(
                        id,
                        label,
                        if update { "arrow-up" } else { "download" },
                        can_open,
                    );
                    actions.child(button.when(can_open, |button| {
                        button.on_click(cx.listener(move |shell, _, _, cx| {
                            shell.preview_portal_plugin(entry.clone(), cx);
                        }))
                    }))
                },
            )
            .children(installed.map(|record| self.plugin_remove_button(record, cx)))
            .children(self.plugin_website_button(entry));
        self.catalog_card(
            self.portal_plugin_title(entry),
            &entry.version,
            None,
            installed.map(|r| r.manifest.version.as_str()),
            Some(actions.into_any_element()),
        )
        .when_some(entry.description(self.tr("zh", "en")), |card, text| {
            card.child(self.text(text.to_owned(), 12.0, self.palette.muted))
        })
        .when_some(download, |card, job| {
            card.child(self.plugin_download_controls(job, cx))
        })
    }

    fn portal_plugin_title<'a>(&self, entry: &'a catalog::PortalPlugin) -> &'a str {
        let title = if self.tr("zh", "en") == "zh" {
            &entry.name_zh
        } else {
            &entry.name_en
        };
        if title.is_empty() { &entry.name } else { title }
    }

    fn plugin_website_button(&self, entry: &catalog::PortalPlugin) -> Option<Stateful<Div>> {
        let url = entry.page.clone()?;
        Some(
            self.catalog_action_button(
                gpui::SharedString::from(format!("official-plugin-page/{}", entry.name)),
                self.tr("查看官网", "View on Website"),
                "arrow-up-right",
                true,
            )
            .on_click(move |_, _, cx| cx.open_url(url.as_str())),
        )
    }

    fn plugin_permissions_button(
        &self,
        record: &Record,
        can_revoke: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let record = record.clone();
        self.catalog_text_action(
            gpui::SharedString::from(format!("plugin-permissions-{}", record.manifest.id)),
            self.tr("查看面板权限", "View panel permissions"),
            true,
        )
        .on_click(cx.listener(move |shell, _, window, cx| {
            let title = format!(
                "{} · {}",
                record.manifest.name,
                shell.tr("面板权限", "Panel permissions"),
            );
            let grants = record
                .inspector_grants
                .iter()
                .map(|grant| format!("• {}", shell.plugin_permission_description(grant)))
                .collect::<Vec<_>>()
                .join("\n");
            let detail = format!(
                "{}\n\n{grants}",
                shell.tr(
                    "插件面板打开时可执行以下操作。",
                    "The plugin can perform these actions while its panel is open."
                ),
            );
            let mut buttons = vec![PromptButton::cancel(shell.tr("关闭", "Close"))];
            if can_revoke {
                buttons.push(PromptButton::new(
                    shell.tr("撤销全部面板权限", "Revoke all panel permissions"),
                ));
            }
            let answer = window.prompt(PromptLevel::Info, &title, Some(&detail), &buttons, cx);
            let record = record.clone();
            cx.spawn(async move |this, cx| {
                if answer.await == Ok(1) {
                    let _ =
                        this.update(cx, |shell, cx| shell.revoke_plugin_panel_grants(record, cx));
                }
            })
            .detach();
        }))
    }

    fn plugin_permission_description(&self, grant: &str) -> String {
        let (zh, en) = match grant {
            "desktop.usageNodes" => (
                "查看哪些节点提供用量统计",
                "List nodes that provide usage statistics",
            ),
            "desktop.queryUsage" => ("读取节点的用量汇总", "Read a node's usage totals"),
            "desktop.queryUsageEntries" => (
                "读取节点的逐条用量记录，包括模型、Token 数及已记录费用",
                "Read individual usage records, including models, token counts, and recorded costs",
            ),
            "desktop.storage.get" => (
                "读取此插件保存在本机的数据",
                "Read this plugin's locally stored data",
            ),
            "desktop.storage.set" => (
                "在本机保存或更新此插件的数据",
                "Save or update this plugin's local data",
            ),
            "desktop.storage.delete" => (
                "删除此插件保存在本机的数据",
                "Delete this plugin's locally stored data",
            ),
            "desktop.browser.observe" => (
                "查看工作台浏览器标签页及状态",
                "View workbench browser tabs and their state",
            ),
            "desktop.browser.read" => (
                "读取工作台浏览器中的网页内容",
                "Read web pages in the workbench browser",
            ),
            "desktop.browser.interact" => (
                "操作工作台浏览器中的网页控件",
                "Interact with page controls in the workbench browser",
            ),
            "desktop.browser.navigate" => (
                "控制工作台浏览器打开和切换页面",
                "Navigate pages in the workbench browser",
            ),
            "desktop.browser.capture" => (
                "截取工作台浏览器中的网页画面",
                "Capture web pages in the workbench browser",
            ),
            "desktop.browser.upload" => (
                "通过工作台浏览器上传文件",
                "Upload files through the workbench browser",
            ),
            "desktop.browser.download" => (
                "通过工作台浏览器下载文件",
                "Download files through the workbench browser",
            ),
            "desktop.files.list" => ("列出项目文件", "List project files"),
            "desktop.files.read" => ("读取项目文件", "Read project files"),
            "desktop.files.search" => ("搜索项目文件", "Search project files"),
            "desktop.files.save" => ("保存项目文件", "Save project files"),
            "desktop.git.status" => ("查看项目的 Git 状态", "View project Git status"),
            "desktop.git.diff" => ("查看项目的 Git 差异", "View project Git diffs"),
            "desktop.git.history" => ("查看项目的 Git 历史", "View project Git history"),
            "desktop.tasks.run" => ("运行项目任务", "Run project tasks"),
            "desktop.tasks.status" => ("查看项目任务状态", "View project task status"),
            "desktop.network.get" => ("发送网络读取请求", "Make network read requests"),
            "desktop.agent.run" => ("在项目中运行 Agent", "Run an agent in the project"),
            "desktop.insertDraft" => ("向会话输入框填入草稿", "Insert a conversation draft"),
            "desktop.notify" => ("显示桌面通知", "Show desktop notifications"),
            "desktop.observeTools" => ("查看会话工具调用状态", "View conversation tool activity"),
            "desktop.setComposerCompletions" => {
                ("设置输入框的补全建议", "Set composer suggestions")
            }
            "desktop.readSessionTrace" => ("读取会话运行追踪", "Read session traces"),
            "desktop.readLangfuseTrace" => ("读取 Langfuse 追踪", "Read Langfuse traces"),
            "desktop.setProjectEntries" => (
                "设置项目菜单中的插件入口",
                "Set plugin entries in project menus",
            ),
            "desktop.openProjectSession" => ("打开项目会话", "Open project conversations"),
            "desktop.listProjectModels" => ("查看项目可用的模型", "List available project models"),
            "desktop.observeSession" => ("查看当前会话状态", "View current session state"),
            "desktop.observeWorkspace" => ("查看当前工作区状态", "View current workspace state"),
            "desktop.observeChat" => ("查看当前会话消息", "View current conversation messages"),
            "desktop.observeInput" => ("查看会话输入框状态", "View composer state"),
            "desktop.observeTheme" => ("查看工作台主题", "View the workbench theme"),
            "desktop.startAgentFlow" => ("启动 Agent Flow", "Start an Agent Flow"),
            "desktop.controlAgentFlow" => ("控制 Agent Flow", "Control an Agent Flow"),
            "desktop.observeAgentFlow" => ("查看 Agent Flow 状态", "View Agent Flow state"),
            "desktop.openAgentFlowWorker" => (
                "打开 Agent Flow 子会话",
                "Open an Agent Flow worker conversation",
            ),
            _ => {
                return format!(
                    "{}（{grant}）",
                    self.tr("调用自定义能力", "Call a custom capability")
                );
            }
        };
        self.tr(zh, en).to_owned()
    }

    fn plugin_entry_location(&self, slot: UiSlot) -> &'static str {
        let (zh, en) = match slot {
            UiSlot::HomeCards => ("工作台首页", "Workbench home"),
            UiSlot::ProjectCreateActions => ("新建项目菜单", "New project menu"),
            UiSlot::ProjectTreeActions => ("项目文件树工具栏", "Project file tree toolbar"),
            UiSlot::ProjectRowMenu => ("侧栏项目菜单", "Sidebar project menu"),
            UiSlot::SidebarEntries => ("侧栏", "Sidebar"),
            UiSlot::SidebarRailActions => ("左侧图标栏", "Left icon bar"),
            UiSlot::SidebarFooterActions => ("侧栏底部", "Sidebar footer"),
            UiSlot::ConversationMessageActions => ("会话消息菜单", "Conversation message menu"),
            UiSlot::ConversationTurnAfter => ("会话回复下方", "Below conversation replies"),
            UiSlot::ConversationToolResult => ("工具结果区域", "Tool result area"),
            UiSlot::InspectorTabs => ("右侧面板标签栏", "Right panel tab bar"),
            UiSlot::BrowserMenu => ("浏览器菜单", "Browser menu"),
            UiSlot::BrowserToolbar => ("浏览器工具栏", "Browser toolbar"),
            UiSlot::ComposerActions => ("会话输入区操作栏", "Composer action bar"),
            UiSlot::ComposerCompletions => ("输入框补全列表", "Composer suggestions"),
            UiSlot::ComposerFooterItems => ("会话输入区底部", "Composer footer"),
            UiSlot::SettingsMenuItems => ("设置菜单", "Settings menu"),
            UiSlot::SettingsSections => ("设置页面", "Settings page"),
            UiSlot::NestedComponents => ("插件面板内", "Inside the plugin panel"),
            UiSlot::SessionRowMenu => ("侧栏会话菜单", "Sidebar conversation menu"),
            UiSlot::SessionTitleView => ("会话标题区域", "Conversation title area"),
            UiSlot::InspectorMenu => ("右侧面板菜单", "Right panel menu"),
            UiSlot::ComposerControls => ("会话输入区控件栏", "Composer controls"),
            UiSlot::MarkdownCodeBlock => ("会话代码块", "Conversation code blocks"),
            UiSlot::MarkdownCodeAfter => ("会话代码块下方", "Below conversation code blocks"),
        };
        self.tr(zh, en)
    }

    fn plugin_remove_button(&self, record: &Record, cx: &mut Context<Self>) -> Stateful<Div> {
        let enabled =
            self.resource_settings.plugins.pending.is_none() && !self.plugin_install_pending();
        let record = record.clone();
        self.catalog_text_action(
            gpui::SharedString::from(format!("remove-catalog-plugin/{}", record.manifest.id)),
            self.tr("卸载插件", "Uninstall plugin"),
            enabled,
        )
        .when(enabled, |button| {
            button.on_click(cx.listener(move |shell, _, window, cx| {
                shell.confirm_plugin_uninstall(record.clone(), window, cx);
            }))
        })
    }

    fn preview_official_plugin(&mut self, position: usize, cx: &mut Context<Self>) {
        let page = &self.resource_settings.plugins;
        let Some(Ok(index)) = &page.index else { return };
        let Some(entry) = index.catalog.plugins.get(position) else {
            return;
        };
        let offset = self.resource_settings.scroll.offset();
        if let Some(operation) = page.installation(&entry.sha256) {
            let preview = operation.preview.clone();
            self.show_plugin_preview(preview, offset, cx);
            return;
        }
        let index = index.clone();
        self.download_plugin_preview(
            entry.sha256.clone(),
            move |network| async move { index.preview(position, &network).await },
            cx,
        );
    }

    fn preview_portal_plugin(&mut self, entry: catalog::PortalPlugin, cx: &mut Context<Self>) {
        self.download_plugin_preview(
            portal_download_key(&entry),
            move |network| async move {
                let client = catalog::http_with_network(&network)?;
                let (url, archive, bytes) =
                    catalog::desktop_portal_archive(&client, &entry, HOST_VERSION, &network)
                        .await?;
                Ok(Arc::new(Preview {
                    archive,
                    bytes,
                    source: Some(url.to_string()),
                }))
            },
            cx,
        );
    }

    fn download_plugin_preview<F, Download>(
        &mut self,
        key: String,
        preview: Download,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = Result<Arc<Preview>, String>>,
        Download: FnOnce(NetworkSettings) -> F + Send + 'static,
    {
        let network = self.download_network().clone();
        let offset = self.resource_settings.scroll.offset();
        let page = &mut self.resource_settings.plugins;
        if page.pending.is_some() {
            return;
        }
        let (job, cancelled) = PluginDownload::start(DownloadTarget::Single(key));
        page.download = Some(job);
        page.preview = None;
        page.notice = None;
        let background = cx.background_executor().clone();
        page.pending = Some(cx.spawn(async move |this, cx| {
            let result =
                background
                    .spawn(async move {
                        download_preview(cancelled, async move { preview(network).await })
                    })
                    .await;
            let _ = this.update(cx, |shell, cx| {
                let cancelled = shell.tr("已取消下载", "Download cancelled");
                let page = &mut shell.resource_settings.plugins;
                match page.finish_download(result) {
                    Ok(Some(preview)) => shell.show_plugin_preview(preview, offset, cx),
                    Ok(None) => page.notice = Some(Ok(vec![cancelled.to_owned()])),
                    Err(error) => page.notice = Some(Err(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn plugin_entry_settings(&self, manifest: &Manifest, cx: &Context<Self>) -> Vec<Div> {
        let palette = self.palette;
        manifest
            .contributions
            .iter()
            .filter_map(|item| match item {
                Contribution::Ui {
                    id,
                    title,
                    slot,
                    order,
                    ..
                } => {
                    let location = self.plugin_entry_location(*slot);
                    Some(self.plugin_contribution_controls(
                        &manifest.id,
                        id,
                        title,
                        location,
                        *order,
                        cx,
                    ))
                }
                Contribution::SettingsPanel { title, fields, .. } => Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .bg(palette.subtle)
                        .rounded(px(6.0))
                        .child(self.text(title.clone(), 14., palette.text))
                        .children(fields.iter().map(|field| {
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(self.text(field.label.clone(), 12., palette.muted))
                                .child(self.text(field.text.clone(), 13., palette.text))
                        })),
                ),
                Contribution::PromptTemplate { .. } => None,
            })
            .collect()
    }

    fn plugin_contribution_controls(
        &self,
        plugin: &str,
        contribution: &str,
        title: &str,
        location: &str,
        default_order: i32,
        cx: &Context<Self>,
    ) -> Div {
        let prefs = &self.desktop_plugins.preferences;
        let hidden = prefs.is_hidden(plugin, contribution);
        let order = prefs.order(plugin, contribution).unwrap_or(default_order);
        let visibility_id =
            gpui::SharedString::from(format!("plugin-visibility/{plugin}/{contribution}"));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(self.text(title.to_owned(), 13.0, self.palette.text))
                    .child(self.text(location.to_owned(), 12.0, self.palette.muted)),
            )
            .child(
                self.catalog_text_action(
                    visibility_id,
                    if hidden {
                        self.tr("显示入口", "Show entry")
                    } else {
                        self.tr("隐藏入口", "Hide entry")
                    },
                    true,
                )
                .on_click(cx.listener({
                    let (plugin, contribution) = (plugin.to_owned(), contribution.to_owned());
                    move |shell, _, _, cx| {
                        let (plugin, contribution) = (plugin.clone(), contribution.clone());
                        shell.save_plugin_preference(
                            move || Preferences::set_hidden(&plugin, &contribution, !hidden),
                            cx,
                        );
                    }
                })),
            )
            .children([-1_i32, 1_i32].into_iter().map(|delta| {
                let (plugin, contribution) = (plugin.to_owned(), contribution.to_owned());
                let id = gpui::SharedString::from(format!(
                    "plugin-order/{plugin}/{contribution}/{delta}"
                ));
                let title = if delta < 0 {
                    self.tr("提前一档", "Move earlier")
                } else {
                    self.tr("延后一档", "Move later")
                };
                let help = format!(
                    "{} {order} · {}",
                    self.tr("当前顺序值", "Current order"),
                    self.tr(
                        "同一位置的入口按数值从小到大排列",
                        "Entries in the same location are ordered from lowest to highest"
                    ),
                );
                self.navigation_tooltip(self.catalog_text_action(id, title, true), help)
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        let (plugin, contribution) = (plugin.clone(), contribution.clone());
                        shell.save_plugin_preference(
                            move || {
                                Preferences::set_order(
                                    &plugin,
                                    &contribution,
                                    Some(order.saturating_add(delta)),
                                )
                            },
                            cx,
                        );
                    }))
            }))
    }

    fn plugin_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &str,
        enabled: bool,
    ) -> Stateful<Div> {
        self.button(id, label)
            .when(enabled, |button| button.tab_index(0))
            .when(!enabled, |button| button.opacity(0.55))
    }

    fn plugin_card(&self, manifest: &Manifest, status: &str) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.line)
            .child(
                self.text(manifest.name.clone(), 15.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(self.text(
                format!("v{} · {status}", manifest.version),
                12.0,
                palette.muted,
            ))
            .children(manifest.resources.iter().map(|resource| {
                let origin = match &resource.source {
                    Source::Global { .. } => self.tr("复用全局", "Reuse global"),
                    _ => self.tr("安装到本机全局", "Install globally on this device"),
                };
                self.text(
                    format!(
                        "{} {} {} · {origin}",
                        kind_name(resource.kind),
                        resource.name,
                        resource.version
                    ),
                    13.0,
                    palette.muted,
                )
            }))
            .children(manifest.dependencies.iter().map(|dependency| {
                let required = self.tr("依赖", "Requires");
                let kind = kind_name(dependency.kind);
                let label = format!(
                    "{required} {kind} {} · {}",
                    dependency.name, dependency.version
                );
                let label = match &dependency.sha256 {
                    Some(digest) => format!("{label} · SHA-256 {digest}"),
                    None => label,
                };
                self.text(label, 13.0, palette.muted)
            }))
            .children(manifest.contributions.iter().filter_map(|item| {
                let Contribution::PromptTemplate { command, label, .. } = item else {
                    return None;
                };
                Some(self.text(format!("/{command} · {label}"), 13.0, palette.muted))
            }))
    }

    pub(in crate::shell) fn plugin_install_pending(&self) -> bool {
        let page = &self.resource_settings.plugins;
        page.download.as_ref().is_some_and(PluginDownload::batch)
            || page.installations.iter().any(|job| job.task.is_some())
    }

    pub(in crate::shell) fn plugin_review_open(&self) -> bool {
        self.resource_tab == Some(super::ResourceTab::Plugins)
            && !self.resource_settings.downloads
            && self.resource_settings.plugins.preview.is_some()
    }

    fn show_plugin_preview(
        &mut self,
        preview: Arc<Preview>,
        offset: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        // A previous successful job does not prove the plugin is still installed.
        let registered = self
            .registered_plugin(preview.archive.manifest())
            .is_some_and(|record| record.sha256 == preview.archive.sha256());
        let page = &mut self.resource_settings.plugins;
        if !registered {
            page.installations.retain(|job| {
                job.preview.archive.sha256() != preview.archive.sha256()
                    || !matches!(job.stage, InstallationStage::Finished(Ok(_)))
            });
        }
        page.preview = Some(preview);
        page.details_open = false;
        page.list_offset = offset;
        self.resource_settings
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    pub(super) fn dismiss_plugin_preview(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.plugin_review_open() {
            return false;
        }
        let page = &mut self.resource_settings.plugins;
        page.preview = None;
        self.resource_settings.scroll.set_offset(page.list_offset);
        cx.notify();
        true
    }

    fn plugin_stage_button(
        &self,
        job: &Installation,
        click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> Stateful<Div> {
        let icon = match job.stage.feedback() {
            InstallFeedback::Success => "check",
            InstallFeedback::Failed => "circle-alert",
            _ => "chevron-right",
        };
        self.catalog_action_button(
            gpui::SharedString::from(format!("plugin-stage-{}", job.preview.archive.sha256())),
            job.stage.label(self),
            icon,
            true,
        )
        .on_click(click)
    }

    pub(super) fn plugin_task_count(&self) -> usize {
        let page = &self.resource_settings.plugins;
        usize::from(page.download.is_some())
            + page
                .installations
                .iter()
                .filter(|job| job.task.is_some())
                .count()
    }

    pub(super) fn plugin_tasks(&self, cx: &mut Context<Self>) -> Option<Div> {
        let page = &self.resource_settings.plugins;
        let preview = page.preview.as_ref().filter(|preview| {
            preview.source.is_some() && page.installation(preview.archive.sha256()).is_none()
        });
        if self.plugin_task_count() == 0 && preview.is_none() && page.installations.is_empty() {
            return None;
        }
        let mut body = div().flex().flex_col().gap_2();
        if let Some(job) = &page.download {
            body = body
                .child(self.plugin_download_controls(job, cx))
                .child(self.pending_download_bar("plugin-download-progress"));
        }
        if let Some(preview) = preview {
            let label = self.tr("检查插件权限", "Review permissions");
            body = body.child(
                self.button("review-plugin-download", label)
                    .child(self.text(
                        preview.archive.manifest().name.clone(),
                        13.,
                        self.palette.text,
                    ))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.resource_tab = Some(super::ResourceTab::Plugins);
                        shell.resource_settings.downloads = false;
                        shell.resource_settings.updates_only = false;
                        shell.focus_settings_title(window);
                        cx.notify();
                    })),
            );
        }
        Some(body.children(page.installations.iter().rev().map(|job| {
            let preview = job.preview.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(self.text(
                    preview.archive.manifest().name.clone(),
                    13.,
                    self.palette.text,
                ))
                .child(self.plugin_stage_button(
                    job,
                    cx.listener(move |shell, _, _, cx| {
                        shell.resource_tab = Some(super::ResourceTab::Plugins);
                        shell.resource_settings.downloads = false;
                        shell.resource_settings.updates_only = false;
                        shell.show_plugin_preview(
                            preview.clone(),
                            shell.resource_settings.scroll.offset(),
                            cx,
                        );
                    }),
                ))
        })))
    }

    pub(in crate::shell) fn plugin_review(&self, cx: &mut Context<Self>) -> (Div, Div) {
        let page = &self.resource_settings.plugins;
        let preview = page.preview.as_ref().expect("open plugin review");
        let archive = &preview.archive;
        let manifest = archive.manifest();
        let palette = self.palette;
        let stage = page.installation(archive.sha256()).map(|job| &job.stage);
        let installed = matches!(stage, Some(InstallationStage::Finished(Ok(_))));
        let working = stage.is_some_and(|stage| stage.feedback() == InstallFeedback::Working);
        let available = !manifest.needs_local_resources() || work_host::client().is_some();
        let can_install = page.can_install(archive) && available;
        let native_code = manifest
            .resources
            .iter()
            .any(|resource| resource.kind == NativeKind::Extension)
            || manifest
                .dependencies
                .iter()
                .any(|dependency| dependency.kind == NativeKind::Extension);
        let registered = self.registered_plugin(manifest);
        let prior =
            registered.filter(|r| newer_resource_version(&manifest.version, &r.manifest.version));
        let reinstall = extension_review::requires_confirmation(preview, registered, stage);
        let version = prior.filter(|_| !installed).map_or_else(
            || format!("v{}", manifest.version),
            |record| format!("v{} → v{}", record.manifest.version, manifest.version),
        );
        let panel = archive.inspector_bundle();
        let grants = panel.is_some_and(|panel| !panel.actions().is_empty());
        let confirm = match (prior.is_some(), grants) {
            _ if reinstall => self.tr("核对并重装", "Review Reinstall"),
            (true, true) => self.tr("信任、授权并更新", "Trust, Grant and Update"),
            (true, false) => self.tr("信任并更新", "Trust and Update"),
            (false, true) => self.tr("信任、授权并安装", "Trust, Grant and Install"),
            (false, false) => self.tr("信任并安装", "Trust and Install"),
        };
        let back = if installed {
            self.tr("完成", "Done")
        } else if working || stage.is_some() || !page.installed {
            self.tr("返回列表", "Back to list")
        } else {
            self.tr("取消", "Cancel")
        };
        let metadata = format!("{version} · {}", self.tr("此电脑", "This computer"));
        let header = div()
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(42.0))
                    .rounded(px(9.0))
                    .bg(palette.subtle)
                    .child(icon("blocks", 21.0, palette.info)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .child(
                        self.text(manifest.name.clone(), 23.0, palette.text)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(self.text(metadata, 13.0, palette.muted)),
            );
        let resources = manifest.resources.iter().map(|resource| {
            let action = match resource.source {
                Source::Global { .. } => self.tr("复用全局", "Reuse global"),
                Source::Prebuilt { .. } if reinstall => {
                    self.tr("核对后重装", "Review and reinstall")
                }
                Source::Prebuilt { .. } => {
                    self.tr("安装或升级全局扩展", "Install or upgrade globally")
                }
                _ => self.tr("安装到全局", "Install globally"),
            };
            let label = format!(
                "{} {} · {}",
                kind_name(resource.kind),
                resource.name,
                resource.version
            );
            self.plugin_review_row(label, action)
        });
        let dependencies = manifest.dependencies.iter().map(|resource| {
            let label = format!(
                "{} {} · {}",
                kind_name(resource.kind),
                resource.name,
                resource.version
            );
            self.plugin_review_row(label, self.tr("全局依赖", "Global dependency"))
        });
        let panel_permissions = panel.map(|panel| {
            if panel.actions().is_empty() {
                return self.text(self.tr("只读面板", "Read-only panel"), 13.0, palette.muted);
            }
            let explanation = self.tr(
                "面板打开时可调用下列能力。节点能力使用面板当前的连接权限。",
                "The open panel can use these capabilities with its current node connection permissions.",
            );
            div().flex().flex_col().gap_2()
                .child(self.text(explanation, 13.0, palette.muted))
                .children(panel.actions().iter().map(|(id, action)| {
                    let label = format!("{id} → {}", action.capability);
                    let scope = if action.local_only { self.tr("仅本机节点", "Local node only") } else { "" };
                    self.plugin_review_row(label, scope)
                }))
        });
        let entries = manifest.contributions.iter().map(|contribution| {
            let label = match contribution {
                Contribution::PromptTemplate { command, label, .. } => {
                    format!("/{command} · {label}")
                }
                Contribution::SettingsPanel { title, .. } | Contribution::Ui { title, .. } => {
                    title.clone()
                }
            };
            self.text(label, 13.0, palette.text)
        });
        let error = match stage {
            Some(InstallationStage::Finished(Err(error))) => Some(error),
            _ => None,
        };
        let body = div()
            .flex().flex_col().gap_4().min_w_0()
            .child(header)
            .when_some(error, |body, error| body.child(self.text(self.plugin_install_error(error), 13.0, palette.danger)))
            .when(!available && !installed && !working, |body| {
                let message = self.tr(
                    "启动本机 rpi 节点后即可安装或核验全局资源。",
                    "Start the local rpi node to install or verify global resources.",
                );
                body.child(self.text(message, 13.0, palette.danger))
            })
            .when(!manifest.resources.is_empty() || !manifest.dependencies.is_empty(), |body| {
                body.child(self.plugin_review_section(self.tr("本机资源", "Local resources"))
                    .children(resources).children(dependencies))
            })
            .when(native_code || panel_permissions.is_some(), |body| {
                let warning = self.tr(
                    "原生扩展加载后拥有 rpi 进程的权限。请确认来源可信。",
                    "Native extensions run with the rpi process’s privileges when loaded. Verify the source before trusting it.",
                );
                body.child(self.plugin_review_section(self.tr("权限", "Permissions"))
                    .when(native_code, |section| section.child(self.text(warning, 13.0, palette.danger)))
                    .children(panel_permissions))
            })
            .when(!manifest.contributions.is_empty(), |body| {
                body.child(self.plugin_review_section(self.tr("工作台入口", "Workbench entries")).children(entries))
            })
            .child(self.plugin_archive_details(preview, stage, cx));
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .when(
                error.is_some() && native_code && self.node.as_ref().is_some_and(Node::is_local),
                |bar| {
                    let name = extension_review::conflicting_extension(
                        manifest,
                        error.map(String::as_str).unwrap_or_default(),
                    );
                    bar.child(
                        self.dialog_button(
                            "show-plugin-extension",
                            self.tr("查看已安装扩展", "View installed extensions"),
                            true,
                            false,
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.dismiss_plugin_preview(cx);
                            shell.resource_search.clear();
                            shell.resource_search.buffer.replace(None, &name);
                            shell.change_catalog_view(
                                super::ResourceTab::Extensions,
                                false,
                                false,
                                cx,
                            );
                            shell.read_resource_catalog(cx);
                        })),
                    )
                },
            )
            .when_some(stage, |bar, stage| {
                bar.child(self.install_feedback(
                    "plugin-install-stage",
                    stage.label(self),
                    stage.feedback(),
                ))
            })
            .child(
                self.resource_form_actions()
                    .ml_auto()
                    .child(
                        self.dialog_button("cancel-plugin-preview", back, true, installed)
                            .h(px(44.0))
                            .px_4()
                            .text_sm()
                            .tab_index(0)
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.dismiss_plugin_preview(cx);
                            })),
                    )
                    .when(!working && !installed, |row| {
                        row.child(
                            self.resource_confirm_button(
                                "confirm-plugin-tar",
                                confirm,
                                can_install,
                            )
                            .when(can_install, |button| {
                                button.on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.review_plugin_install(reinstall, window, cx)
                                }))
                            }),
                        )
                    }),
            );
        (body, actions)
    }

    fn plugin_review_section(&self, title: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .border_t_1()
            .border_color(self.palette.line)
            .pt_3()
            .child(
                self.text(title.to_owned(), 14.0, self.palette.text)
                    .font_weight(FontWeight::SEMIBOLD),
            )
    }

    fn plugin_review_row(&self, label: String, action: &str) -> Div {
        div()
            .flex()
            .flex_wrap()
            .justify_between()
            .items_baseline()
            .gap_x_3()
            .gap_y_1()
            .min_w_0()
            .child(self.text(label, 13.0, self.palette.text).min_w_0())
            .when(!action.is_empty(), |row| {
                row.child(self.text(action.to_owned(), 12.0, self.palette.muted))
            })
    }

    fn plugin_archive_details(
        &self,
        preview: &Preview,
        stage: Option<&InstallationStage>,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let open = self.resource_settings.plugins.details_open;
        let archive = &preview.archive;
        let manifest = archive.manifest();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .border_t_1()
            .border_color(palette.line)
            .pt_2()
            .child(
                div().flex().child(
                    self.plugin_button(
                        "plugin-archive-details",
                        self.tr("归档详情", "Archive details"),
                        true,
                    )
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        13.0,
                        palette.muted,
                    ))
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let page = &mut shell.resource_settings.plugins;
                        page.details_open = !page.details_open;
                        cx.notify();
                    })),
                ),
            )
            .when(open, |body| {
                let digest = archive.sha256().to_owned();
                body.child(self.text(manifest.id.clone(), 12.0, palette.muted))
                    .child(
                        self.text(
                            preview
                                .source
                                .clone()
                                .unwrap_or_else(|| self.tr("本地 TAR", "Local TAR").into()),
                            12.0,
                            palette.muted,
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                self.text(format!("SHA-256 {digest}"), 12.0, palette.muted)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(
                                self.plugin_button(
                                    "copy-plugin-checksum",
                                    self.tr("复制校验值", "Copy checksum"),
                                    true,
                                )
                                .flex_none()
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(digest.clone()))
                                }),
                            ),
                    )
                    .children(manifest.dependencies.iter().filter_map(|item| {
                        let digest = item.sha256.as_deref()?;
                        Some(self.text(
                            format!("{} · SHA-256 {digest}", item.name),
                            12.0,
                            palette.muted,
                        ))
                    }))
                    .when_some(stage, |body, stage| match stage {
                        InstallationStage::Finished(Ok(lines)) => body.children(
                            lines
                                .iter()
                                .map(|line| self.text(line.clone(), 12.0, palette.muted)),
                        ),
                        _ => body,
                    })
            })
    }

    pub(in crate::shell) fn desktop_plugin_enabled(
        &mut self,
        id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        let record = self
            .desktop_plugins
            .archives
            .records()
            .iter()
            .find(|r| r.manifest.id == id)
            .ok_or("Unknown installed plugin")?;
        if record.enabled == enabled {
            return Ok(serde_json::json!({"status":"unchanged","enabled":enabled}));
        }
        if self.resource_settings.plugins.pending.is_some() {
            return Err("Another plugin operation is running".into());
        }
        self.set_plugin_enabled(id.into(), enabled, cx);
        Ok(serde_json::json!({"status":"change_requested","id":id,"enabled":enabled}))
    }
    pub(in crate::shell) fn desktop_plugin_action(
        &mut self,
        action: &str,
        name: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        if action == "resources.list" {
            self.select_plugin_source(false, cx);
            return Ok(
                serde_json::json!({"resources":self.desktop_plugins.archives.records().iter().map(|r|serde_json::json!({"id":r.manifest.id,"name":r.manifest.name,"version":r.manifest.version,"enabled":r.enabled})).collect::<Vec<_>>()}),
            );
        }
        if action == "resources.refresh" {
            self.select_plugin_source(true, cx);
            self.refresh_plugin_page(cx);
            return Ok(serde_json::json!({"status":"refresh_requested"}));
        }
        let term = name.unwrap_or_default().trim();
        if action == "resources.install" && term.is_empty() {
            return Err("Missing plugin id".into());
        }
        if self.resource_search.buffer.text.trim() != term {
            self.resource_search.clear();
            self.resource_search.buffer.replace(None, term);
        }
        self.select_plugin_source(true, cx);
        let page = &self.resource_settings.plugins;
        let index = page.index.as_ref().and_then(|index| index.as_ref().ok());
        let mut verified = index.into_iter().flat_map(|index| &index.catalog.plugins);
        let portal = page.portal.as_ref().and_then(|result| result.as_ref().ok());
        let mut portal_entries = portal.into_iter().flat_map(|portal| &portal.items);
        if action == "resources.search" {
            let query = term.to_lowercase();
            let mut seen = std::collections::HashSet::new();
            let resources: Vec<_> = portal_entries
                .map(|entry| (entry.name.as_str(), entry.version.as_str()))
                .chain(
                    verified
                        .filter(|_| page.portal.as_ref().is_some_and(Result::is_err))
                        .filter(|entry| matches_plugin_query(&query, &[&entry.id, &entry.version]))
                        .map(|entry| (entry.id.as_str(), entry.version.as_str())),
                )
                .filter(|(id, _)| seen.insert(canonical_plugin_id(id)))
                .map(|(id, version)| serde_json::json!({"id":id,"version":version}))
                .collect();
            let loading =
                page.portal_read.is_some() || (resources.is_empty() && page.index_read.is_some());
            if resources.is_empty()
                && !loading
                && let Some(Err(error)) = &page.portal
            {
                return Err(error.clone());
            }
            return Ok(serde_json::json!({"resources":resources,"loading":loading}));
        }
        if page.pending.is_some() {
            return Err("Another plugin operation is running".into());
        }
        let wanted = canonical_plugin_id(term);
        let portal_entry = portal_entries.find(|entry| canonical_plugin_id(&entry.name) == wanted);
        if let Some(position) = verified.position(|entry| {
            canonical_plugin_id(&entry.id) == wanted
                && portal_entry.is_none_or(|plugin| {
                    plugin.has_official_release() && plugin.version == entry.version
                })
        }) {
            self.preview_official_plugin(position, cx);
        } else if let Some(entry) = portal_entry.cloned() {
            if !entry.has_official_release() {
                return Err(
                    "No verified release is available for this plugin. See its catalog page."
                        .into(),
                );
            }
            self.preview_portal_plugin(entry, cx);
        } else if page.portal_read.is_some() || page.index_read.is_some() {
            return Ok(serde_json::json!({"status":"loading","retry":true}));
        } else {
            return Err("Unknown official plugin id".into());
        }
        Ok(serde_json::json!({"status":"preparing_trust_preview","id":term}))
    }

    pub(in crate::shell) fn desktop_archive_preview(
        &mut self,
        source: &str,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        let project = self
            .project
            .and_then(|i| self.snapshot.projects.get(i))
            .ok_or("No project selected")?;
        let root = std::path::Path::new(&project.path);
        let archive = root.join(super::super::desktop_tools::project_file(
            &project.path,
            source,
        )?);
        if self.resource_settings.plugins.pending.is_some() {
            return Err("Another plugin operation is running".into());
        }
        let offset = self.resource_settings.scroll.offset();
        let background = cx.background_executor().clone();
        self.resource_settings.plugins.pending = Some(cx.spawn(async move |this, cx| {
            let result = background
                .spawn(async move {
                    Archive::read(&archive, HOST_VERSION).map(|(archive, bytes)| {
                        Arc::new(Preview {
                            archive,
                            bytes,
                            source: None,
                        })
                    })
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.resource_settings.plugins.pending = None;
                match result {
                    Ok(preview) => shell.show_plugin_preview(preview, offset, cx),
                    Err(error) => shell.resource_settings.plugins.notice = Some(Err(error)),
                }
                cx.notify();
            });
        }));
        Ok(serde_json::json!({"status":"preparing_trust_preview"}))
    }
    fn pick_plugin(&mut self, cx: &mut Context<Self>) {
        let offset = self.resource_settings.scroll.offset();
        let page = &mut self.resource_settings.plugins;
        if page.pending.is_some() {
            return;
        }
        page.notice = None;
        page.preview = None;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(self.tr("选择插件 TAR", "Choose Plugin TAR").into()),
        });
        let background = cx.background_executor().clone();
        self.resource_settings.plugins.pending = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let selection = picker
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| error.to_string())?;
                let Some(path) = selection.and_then(|mut paths| paths.pop()) else {
                    return Ok(None);
                };
                background
                    .spawn(async move {
                        Archive::read(&path, HOST_VERSION).map(|(archive, bytes)| {
                            Some(Arc::new(Preview {
                                archive,
                                bytes,
                                source: None,
                            }))
                        })
                    })
                    .await
            }
            .await;
            let _ = this.update(cx, |shell, cx| {
                let page = &mut shell.resource_settings.plugins;
                page.pending = None;
                match result {
                    Ok(Some(preview)) => shell.show_plugin_preview(preview, offset, cx),
                    Ok(None) => {}
                    Err(error) => page.notice = Some(Err(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn export_plugin(&mut self, record: Record, cx: &mut Context<Self>) {
        let page = &mut self.resource_settings.plugins;
        if page.pending.is_some() {
            return;
        }
        page.notice = None;
        let filename = format!("{}-{}.tar", record.manifest.id, record.manifest.version);
        let directory = std::env::current_dir().unwrap_or_default();
        let picker = cx.prompt_for_new_path(&directory, Some(&filename));
        let pick_error = self.tr(
            "无法选择插件保存位置。",
            "Could not choose a location for the plugin.",
        );
        let missing = self.tr(
            "找不到原始归档。请重新导入原始 TAR 后再导出。",
            "The original archive is unavailable. Import the original TAR again to enable export.",
        );
        let exists = self.tr(
            "文件已存在，请选择新的文件名。",
            "The file already exists. Choose a new filename.",
        );
        let success = self.tr("插件 TAR 已导出。", "Plugin TAR exported.");
        let background = cx.background_executor().clone();
        self.resource_settings.plugins.pending = Some(cx.spawn(async move |this, cx| {
            let notice =
                match picker.await {
                    Ok(Ok(Some(path))) => Some(
                        match background
                            .spawn(async move {
                                work_host::plugins::Store::export_archive(&record, &path)
                            })
                            .await
                        {
                            Ok(()) => Ok(vec![success.to_owned()]),
                            Err(ExportError::MissingArchive) => Err(missing.to_owned()),
                            Err(ExportError::DestinationExists) => Err(exists.to_owned()),
                            Err(ExportError::Failed(error)) => Err(error),
                        },
                    ),
                    Ok(Ok(None)) => None,
                    _ => Some(Err(pick_error.to_owned())),
                };
            let _ = this.update(cx, |shell, cx| {
                let page = &mut shell.resource_settings.plugins;
                page.pending = None;
                page.notice = notice;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn install_plugin(
        &mut self,
        preview: Arc<Preview>,
        previous: Option<Record>,
        reinstall: bool,
        cx: &mut Context<Self>,
    ) {
        let page = &self.resource_settings.plugins;
        if !page.can_install(&preview.archive)
            || page
                .preview
                .as_ref()
                .is_none_or(|current| !Arc::ptr_eq(current, &preview))
        {
            return;
        }
        let Ok(client) = plugin_resource_client(&preview, "Local node unavailable") else {
            return;
        };
        let installed_resource = self.tr("已安装", "Installed");
        let reused_resource = self.tr("已复用", "Reused");
        let (registering, phase) = tokio::sync::oneshot::channel();
        self.run_plugin_write(Some((preview.clone(), phase)), cx, move || {
            let (store, resources) =
                save_plugin_archive(&preview, previous.as_ref(), client, reinstall, || {
                    let _ = registering.send(());
                })?;
            let notice = resources
                .into_iter()
                .map(|resource| {
                    let kind = kind_name(resource.kind);
                    let action = if resource.reused {
                        reused_resource
                    } else {
                        installed_resource
                    };
                    format!(
                        "{kind} {} · {action} · SHA-256 {}",
                        resource.name, resource.sha256
                    )
                })
                .collect();
            Ok((store, notice))
        });
    }

    fn revoke_plugin_panel_grants(
        &mut self,
        record: work_host::plugins::Record,
        cx: &mut Context<Self>,
    ) {
        if self.resource_settings.plugins.pending.is_some() {
            return;
        }
        let notice = self.tr(
            "已撤销面板授权。重新导入归档可再次授权。",
            "Panel grants revoked. Import the archive to grant access again.",
        );
        self.run_plugin_write(None, cx, move || {
            work_host::plugins::Store::revoke_inspector_grants(&record)
                .map(|store| (Store(store), vec![notice.to_owned()]))
        });
    }

    fn set_plugin_enabled(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        if self.resource_settings.plugins.pending.is_some() {
            return;
        }
        let message = if enabled {
            self.tr("已启用工作台插件。", "Workbench plugin enabled.")
        } else {
            self.tr("已停用工作台插件。", "Workbench plugin disabled.")
        };
        self.run_plugin_write(None, cx, move || {
            work_host::plugins::Store::change(&id, Some(enabled), HOST_VERSION)
                .map(|store| (Store(store), vec![message.to_owned()]))
        });
    }

    fn run_plugin_write(
        &mut self,
        installation: Option<(Arc<Preview>, tokio::sync::oneshot::Receiver<()>)>,
        cx: &mut Context<Self>,
        action: impl FnOnce() -> Result<(Store, Vec<String>), String> + Send + 'static,
    ) {
        let background = cx.background_executor().clone();
        let page = &mut self.resource_settings.plugins;
        page.notice = None;
        let (preview, phase) = match installation {
            Some((preview, phase)) => (Some(preview), Some(phase)),
            None => (None, None),
        };
        let digest = preview
            .as_ref()
            .map(|preview| preview.archive.sha256().to_owned());
        let task = cx.spawn(async move |this, cx| {
            let (started, start) = tokio::sync::oneshot::channel();
            let write = background.spawn(async move {
                let _registry = PLUGIN_WRITES.lock().await;
                let _ = started.send(());
                action()
            });
            if start.await.is_ok() && digest.is_some() {
                let _ = this.update(cx, |shell, cx| {
                    if let Some(job) = shell
                        .resource_settings
                        .plugins
                        .installing(digest.as_deref())
                    {
                        job.stage = InstallationStage::Installing;
                        cx.notify();
                    }
                });
            }
            if let Some(phase) = phase
                && phase.await.is_ok()
            {
                let _ = this.update(cx, |shell, cx| {
                    if let Some(job) = shell
                        .resource_settings
                        .plugins
                        .installing(digest.as_deref())
                    {
                        job.stage = InstallationStage::Registering;
                        cx.notify();
                    }
                });
            }
            let result = write.await;
            let _ = this.update(cx, |shell, cx| {
                let page = &mut shell.resource_settings.plugins;
                if let Some(job) = page.installing(digest.as_deref()) {
                    job.stage = InstallationStage::Finished(
                        result
                            .as_ref()
                            .map(|(_, notice)| notice.clone())
                            .map_err(Clone::clone),
                    );
                    job.task = None;
                } else if digest.is_none() {
                    page.pending = None;
                }
                match result {
                    Ok((store, notice)) => {
                        if digest.is_none() {
                            page.notice = Some(Ok(notice));
                        }
                        shell.publish_plugin_store(store, cx);
                    }
                    Err(error) if digest.is_none() => page.notice = Some(Err(error)),
                    Err(_) => {}
                }
                if digest.is_some() && shell.node.as_ref().is_some_and(Node::is_local) {
                    shell.resource_settings.pending = None;
                    shell.resource_settings.catalog = None;
                    shell.read_resource_catalog(cx);
                }
                cx.notify();
            });
        });
        if let Some(preview) = preview {
            page.installations
                .retain(|job| job.preview.archive.sha256() != preview.archive.sha256());
            if page.installations.len() >= MAX_PLUGIN_INSTALLATIONS
                && let Some(old) = page.installations.iter().position(|job| job.task.is_none())
            {
                page.installations.remove(old);
            }
            page.installations.push(Installation {
                preview,
                stage: InstallationStage::Queued,
                task: Some(task),
            });
        } else {
            page.pending = Some(task);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn official_update_recognizes_installed_legacy_id() {
        let url = reqwest::Url::parse("https://example.test/plugin-index.json").unwrap();
        let record: Record = serde_json::from_value(json!({
            "manifest":{"schemaVersion":1,"id":"pi-rust.review-workbench","version":"1.0.0","name":"Review","engines":{"work":"*"}},
            "source":url.as_str(),"sha256":"a".repeat(64),"enabled":true
        })).unwrap();
        let index = OfficialIndex { url, catalog: serde_json::from_value(json!({
            "schemaVersion":1,"plugins":[{"id":"review-workbench","version":"1.1.0","sha256":"b".repeat(64),"size":512}]
        })).unwrap() };
        assert!(index.update_for(&record).is_some());
    }
}
