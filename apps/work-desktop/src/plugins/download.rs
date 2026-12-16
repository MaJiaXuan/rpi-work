//! One cancellable transfer per plugin page. Installation writes finish once started.
use super::{InstallFeedback, Page, Shell};
use gpui::{Context, Div, div, prelude::*};
use tokio::sync::watch;

pub(super) struct PluginDownload {
    pub(super) target: DownloadTarget,
    pub(super) cancel: watch::Sender<bool>,
}

pub(super) enum DownloadTarget {
    Single(String),
    Batch {
        finished: usize,
        total: usize,
        release: String,
        writing: bool,
    },
}

impl PluginDownload {
    pub(super) fn start(target: DownloadTarget) -> (Self, watch::Receiver<bool>) {
        let (cancel, cancelled) = watch::channel(false);
        (Self { target, cancel }, cancelled)
    }

    pub(super) fn matches(&self, key: &str) -> bool {
        matches!(&self.target, DownloadTarget::Single(active) if active == key)
    }

    pub(super) fn batch(&self) -> bool {
        matches!(self.target, DownloadTarget::Batch { .. })
    }

    fn can_cancel(&self) -> bool {
        if *self.cancel.borrow() {
            return false;
        }
        match self.target {
            DownloadTarget::Batch {
                finished,
                total,
                writing: true,
                ..
            } => finished + 1 < total,
            _ => true,
        }
    }
}

// Drop the HTTP future, including retries, when cancelled or the page is released.
pub(super) fn download_preview<T>(
    mut cancelled: watch::Receiver<bool>,
    download: impl Future<Output = Result<T, String>>,
) -> Result<Option<T>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(async {
        tokio::select! {
            biased;
            _ = cancelled.wait_for(|stop| *stop) => Ok(None),
            result = download => result.map(Some),
        }
    })
}

impl Page {
    // A click can arrive while the completed HTTP result is waiting for the UI.
    pub(super) fn finish_download<T>(
        &mut self,
        result: Result<Option<T>, String>,
    ) -> Result<Option<T>, String> {
        self.pending = None;
        if self.download.take().is_some_and(|job| *job.cancel.borrow()) {
            Ok(None)
        } else {
            result
        }
    }
}

impl Shell {
    pub(super) fn plugin_download_controls(
        &self,
        job: &PluginDownload,
        cx: &mut Context<Self>,
    ) -> Div {
        let cancelling = *job.cancel.borrow();
        let (status, label) = match &job.target {
            DownloadTarget::Single(_) => (
                self.tr("正在下载插件…", "Downloading plugin…").to_owned(),
                self.tr("取消下载", "Cancel Download"),
            ),
            DownloadTarget::Batch {
                finished,
                total,
                release,
                writing,
            } => {
                let stage = if *writing {
                    self.tr("正在安装", "Installing")
                } else {
                    self.tr("正在下载", "Downloading")
                };
                let label = if *writing {
                    self.tr("取消剩余更新", "Cancel Remaining")
                } else {
                    self.tr("取消批量更新", "Cancel Batch")
                };
                (
                    format!("{stage} · {}/{total} · {release}", finished + 1),
                    label,
                )
            }
        };
        let status = if cancelling {
            self.tr("正在取消…", "Cancelling…").to_owned()
        } else {
            status
        };
        let cancel = job.cancel.clone();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(self.install_feedback("plugin-download-stage", status, InstallFeedback::Working))
            .when(job.can_cancel(), |row| {
                row.child(
                    self.catalog_text_action("cancel-plugin-download", label, true)
                        .debug_selector(|| "cancel-plugin-download".into())
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if let Some(job) = &shell.resource_settings.plugins.download
                                && job.cancel.same_channel(&cancel)
                                && job.can_cancel()
                            {
                                job.cancel.send_replace(true);
                                cx.notify();
                            }
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Task;
    use std::time::Duration;
    #[cfg(feature = "ui-tests")]
    use {crate::data::Node, gpui::px, serde_json::json};
    #[test]
    fn plugin_download_cancellation_interrupts_transfer_and_beats_ready_results() {
        let (job, stop) = PluginDownload::start(DownloadTarget::Single("id".into()));
        let (started, ready) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            download_preview(stop, async move {
                started.send(()).unwrap();
                tokio::time::sleep(Duration::from_secs(4)).await;
                Ok(1)
            })
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        job.cancel.send_replace(true);
        assert_eq!(worker.join().unwrap().unwrap(), None);
        assert!(!job.can_cancel());
        assert_eq!(
            download_preview(job.cancel.subscribe(), async { Ok(2) }).unwrap(),
            None
        );
        let (next, stop) = PluginDownload::start(DownloadTarget::Single("id".into()));
        assert!(next.can_cancel());
        assert!(!next.cancel.same_channel(&job.cancel));
        assert_eq!(download_preview(stop, async { Ok(3) }).unwrap(), Some(3));
    }

    #[test]
    fn plugin_download_cancellation_discards_late_success_and_allows_retry() {
        let mut page = Page::default();
        let (first, _) = PluginDownload::start(DownloadTarget::Single("file".into()));
        first.cancel.send_replace(true);
        page.download = Some(first);
        page.pending = Some(Task::ready(()));
        assert_eq!(page.finish_download(Ok(Some(1))), Ok(None));
        assert!(page.download.is_none() && page.pending.is_none());
        let (next, _) = PluginDownload::start(DownloadTarget::Single("file".into()));
        page.download = Some(next);
        assert_eq!(page.finish_download(Ok(Some(2))), Ok(Some(2)));
    }

    #[test]
    fn plugin_batch_only_offers_to_cancel_remaining_items_during_writes() {
        for (finished, writing, expected) in [
            (0, false, true),
            (0, true, true),
            (1, false, true),
            (1, true, false),
        ] {
            let (job, _) = PluginDownload::start(DownloadTarget::Batch {
                finished,
                total: 2,
                writing,
                release: "Test v1".into(),
            });
            assert!(job.batch());
            assert_eq!(job.can_cancel(), expected);
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn plugin_download_cancel_button_is_visible_and_stops_the_selected_job(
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
                    Some(Node::column_test_node()),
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
            Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active()
        });
        for (downloads, target) in [
            (false, DownloadTarget::Single("portal:fixture/1.0.0".into())),
            (true, DownloadTarget::Single("id".into())),
            (
                false,
                DownloadTarget::Batch {
                    finished: 0,
                    total: 2,
                    release: "Test v1".into(),
                    writing: false,
                },
            ),
            (
                true,
                DownloadTarget::Batch {
                    finished: 0,
                    total: 2,
                    release: "Test v1".into(),
                    writing: false,
                },
            ),
        ] {
            let (job, stop) = PluginDownload::start(target);
            cx.update(|window, cx| {
                view.update(cx, |shell, cx| {
                    let page = &mut shell.resource_settings.plugins;
                    page.installed = job.batch();
                    page.index = Some(Err(String::new()));
                    page.portal = Some(Ok(serde_json::from_value(json!({
                        "meta":{"total":1,"page":1,"perPage":20},
                        "items":[{"name":"fixture","type":"plugin","version":"1.0.0"}]
                    }))
                    .unwrap()));
                    page.download = Some(job);
                    page.pending = Some(Task::ready(()));
                    assert_eq!(shell.plugin_task_count(), 1);
                    shell.open_resource_downloads(window, cx);
                    shell.resource_tab = Some(super::super::super::ResourceTab::Plugins);
                    shell.resource_settings.downloads = downloads;
                    cx.notify();
                })
            });
            cx.run_until_parked();
            let button = cx.debug_bounds("cancel-plugin-download").unwrap();
            assert!(
                button.size.width > px(48.)
                    && button.right() <= viewport.width
                    && button.bottom() <= viewport.height,
                "{button:?}"
            );
            cx.simulate_click(button.center(), Default::default());
            cx.run_until_parked();
            assert!(*stop.borrow());
        }
    }
}
