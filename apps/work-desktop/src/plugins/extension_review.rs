//! Local TAR reinstallation and optional cleanup are separate user decisions.
use super::{
    Context, HOST_VERSION, InstallationStage, Manifest, Node, Preview, PromptButton, PromptLevel,
    Record, Shell, Source, Store, Window, canonical_plugin_id,
};
use work_host::plugins::Store as Registry;

fn prebuilt(manifest: &Manifest) -> impl Iterator<Item = &str> {
    manifest
        .resources
        .iter()
        .filter(|r| matches!(r.source, Source::Prebuilt { .. }))
        .map(|r| r.name.as_str())
}

pub(super) fn requires_confirmation(
    preview: &Preview,
    record: Option<&Record>,
    stage: Option<&InstallationStage>,
) -> bool {
    let manifest = preview.archive.manifest();
    if preview.source.is_some()
        || record.is_some_and(|r| r.source.is_some())
        || prebuilt(manifest).next().is_none()
    {
        return false;
    }
    record.is_some_and(|r| {
        r.manifest.version == manifest.version && r.sha256 != preview.archive.sha256()
    }) || matches!(stage,Some(InstallationStage::Finished(Err(error))) if error.contains("requires explicit reinstall confirmation"))
}

pub(super) fn conflicting_extension(manifest: &Manifest, error: &str) -> String {
    let mut names = prebuilt(manifest);
    let first = names.next().unwrap_or_default();
    names
        .find(|name| error.contains(&format!("Extension {name} ")))
        .unwrap_or(first)
        .to_owned()
}

impl Shell {
    pub(super) fn registered_plugin(&self, manifest: &Manifest) -> Option<&Record> {
        self.desktop_plugins
            .archives
            .records()
            .iter()
            .find(|record| {
                canonical_plugin_id(&record.manifest.id) == canonical_plugin_id(&manifest.id)
            })
    }

    pub(super) fn plugin_install_error(&self, error: &str) -> String {
        let reasons = [
            (
                "another plugin references",
                "其他插件也依赖这个扩展，已阻止替换。",
            ),
            (
                "saved project configuration",
                "项目默认配置仍在使用该扩展，请先检查项目引用。",
            ),
            (
                "saved session configuration",
                "已有会话配置仍在使用该扩展，请先检查会话引用。",
            ),
            (
                "installed content modified",
                "扩展文件与安装记录的摘要不一致，已保留现有文件。",
            ),
            (
                "requires explicit reinstall confirmation",
                "扩展版本相同但构建内容不同。请核对来源后重装，或使用新版本。",
            ),
            ("cannot downgrade", "已安装版本更高，无法降级。"),
            (
                "installed version",
                "全局版本不匹配，无法确认可替换。请检查已安装版本和引用。",
            ),
            (
                "different installation source",
                "扩展的来源或构建不同，无法确认归属。请检查已安装扩展。",
            ),
            (
                "differs from the previous plugin archive",
                "已安装扩展与原插件归档不符，已阻止替换。",
            ),
            (
                "managed by a different installer",
                "该扩展由其他安装器管理，请先核对来源。",
            ),
            (
                "different archive SHA-256",
                "已登记的同版插件与此归档内容不同，请核对发布版本。",
            ),
        ];
        let detail = reasons
            .iter()
            .find(|(key, _)| error.contains(key))
            .map_or("", |(_, zh)| self.tr(zh, ""));
        if detail.is_empty() {
            error.to_owned()
        } else {
            format!("{detail}\n{error}")
        }
    }

    pub(super) fn review_plugin_install(
        &mut self,
        reinstall: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self.resource_settings.plugins.preview.clone() else {
            return;
        };
        let manifest = preview.archive.manifest();
        let previous = self.registered_plugin(manifest).cloned();
        if !reinstall {
            self.install_plugin(preview, previous, false, cx);
            return;
        }
        let warning=self.tr(
            "此本地归档与原构建不同。重装将重新授予列出的面板权限，并替换可核验且未被共享的扩展。",
            "This local build differs. Reinstalling grants the listed panel permissions and replaces verified, unshared extensions.",
        );
        let names = prebuilt(manifest).collect::<Vec<_>>().join(", ");
        let detail = format!(
            "{} {}\n{names}\n{warning}\nSHA-256 {}",
            manifest.name,
            manifest.version,
            preview.archive.sha256()
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            self.tr(
                "信任并重装本地插件？",
                "Trust and reinstall this local plugin?",
            ),
            Some(&detail),
            &[
                PromptButton::ok(self.tr("信任并重装", "Trust and Reinstall")),
                PromptButton::cancel(self.tr("取消", "Cancel")),
            ],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |shell, cx| {
                    shell.install_plugin(preview, previous, true, cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn confirm_plugin_uninstall(
        &mut self,
        record: Record,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.resource_settings.plugins.pending.is_some() {
            return;
        }
        let names = prebuilt(&record.manifest).collect::<Vec<_>>();
        let client = work_host::client().filter(|c| c.is_local() && !names.is_empty());
        let title = format!(
            "{} {}?",
            self.tr("卸载工作台插件", "Uninstall workbench plugin"),
            record.manifest.name
        );
        let mut buttons = vec![PromptButton::ok(
            self.tr("仅卸载插件", "Remove Plugin Only"),
        )];
        let detail = if client.is_some() {
            buttons.push(PromptButton::ok(
                self.tr("同时清理独占扩展", "Also Remove Exclusive Extensions"),
            ));
            let warning=self.tr(
                "可同时清理下列随包扩展。共享、被引用或无法核验的扩展会保留。",
                "Optionally remove these bundled extensions. Shared, referenced or unverifiable extensions will be kept.",
            );
            format!("{warning}\n{}", names.join(", "))
        } else {
            self.tr(
                "全局资源将保留，可在资源目录中管理。",
                "Global resources will remain available in the resource catalog.",
            )
            .to_owned()
        };
        buttons.push(PromptButton::cancel(self.tr("取消", "Cancel")));
        let answer = window.prompt(PromptLevel::Warning, &title, Some(&detail), &buttons, cx);
        let message = self.tr("已卸载工作台插件。", "Workbench plugin uninstalled.");
        let kept = self.tr(
            "已保留或未确认移除的扩展",
            "Extensions retained or removal unconfirmed",
        );
        let removed = self.tr("已移除扩展", "Removed extension");
        cx.spawn(async move |this, cx| {
            let cleanup = match answer.await {
                Ok(0) => None,
                Ok(1) if client.is_some() => client,
                _ => return,
            };
            let _ = this.update(cx, |shell, cx| {
                if shell.resource_settings.plugins.pending.is_some() {
                    return;
                }
                shell.run_plugin_write(None, cx, move || {
                    let mut messages = vec![message.to_owned()];
                    let (store, ()) =
                        Registry::uninstall_reviewed(&record, HOST_VERSION, |identities| {
                            let Some(client) = cleanup else {
                                return;
                            };
                            for name in prebuilt(&record.manifest)
                                .filter(|name| !identities.contains_key(*name))
                            {
                                messages.push(format!("{kept} · {name}"));
                            }
                            if identities.is_empty() {
                                return;
                            }
                            match Node::remove_plugin_extensions(&client, identities) {
                                Ok(results) => {
                                    for (name, result) in results {
                                        messages.push(match result {
                                            Ok(()) => format!("{removed} · {name}"),
                                            Err(error) => format!("{kept} · {name} · {error}"),
                                        });
                                    }
                                }
                                Err(error) => messages.push(format!("{kept} · {error}")),
                            }
                        })?;
                    Ok((Store(store), messages))
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
#[test]
#[ignore = "run via tests/e2e/plugin-extensions.py in a temporary local node"]
fn local_extension_lifecycle() {
    use super::{Archive, save_plugin_archive};
    let root = std::path::PathBuf::from(std::env::var_os("WORK_EXTENSION_FIXTURE").unwrap());
    for (key, dir) in [
        ("RPI_CODING_AGENT_DIR", "agent"),
        ("RPI_WORK_CONFIG_DIR", "config"),
        ("RPI_WORK_DATA_DIR", "data"),
    ] {
        assert_eq!(std::env::var_os(key).unwrap(), root.join(dir));
    }
    let load = |name: &str| {
        let (archive, bytes) =
            Archive::read(&root.join(format!("{name}.tar")), HOST_VERSION).unwrap();
        Preview {
            archive,
            bytes,
            source: None,
        }
    };
    let _owner = work_host::plugins::start_resource_owner().unwrap();
    let client = work_host::client().unwrap();
    let install = |preview: &Preview, prior: Option<&Record>, reinstall: bool| {
        save_plugin_archive(preview, prior, Some(client.clone()), reinstall, || {})
    };
    let original = load("old");
    let (store, first) = install(&original, None, false).unwrap();
    assert!(!first[0].reused);
    let old = &store.records()[0];
    let (_, repeat) = install(&original, Some(old), false).unwrap();
    assert!(repeat[0].reused);
    let current = load("new");
    let (store, upgrade) = install(&current, Some(old), false).unwrap();
    assert!(!upgrade[0].reused);
    let registered = &store.records()[0];
    let rebuilt = load("rebuilt");
    assert!(requires_confirmation(&rebuilt, Some(registered), None));
    assert!(install(&rebuilt, Some(registered), false).is_err());
    let (store, replacement) = install(&rebuilt, Some(registered), true).unwrap();
    assert_ne!(replacement[0].sha256, upgrade[0].sha256);
    let registered = &store.records()[0];
    let (shared, _) = install(&load("consumer"), None, false).unwrap();
    let failure = install(&current, Some(registered), true).err().unwrap();
    assert!(failure.contains("another plugin references"), "{failure}");
    let consumer = shared
        .records()
        .iter()
        .find(|r| r.manifest.id == "consumer")
        .unwrap();
    Registry::uninstall_retaining_extensions(consumer, HOST_VERSION).unwrap();
    Registry::uninstall_retaining_extensions(registered, HOST_VERSION).unwrap();
    let (store, upgrade) = install(&load("latest"), None, false).unwrap();
    assert!(!upgrade[0].reused);
    let (_, removed) =
        Registry::uninstall_reviewed(&store.records()[0], HOST_VERSION, |identities| {
            Node::remove_plugin_extensions(&client, identities).unwrap()
        })
        .unwrap();
    assert_eq!(removed, [("test-extension".to_owned(), Ok(()))]);
    assert!(!install(&original, None, false).unwrap().1[0].reused);
}
