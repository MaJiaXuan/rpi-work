//! Device-local plugin controls in Settings → Integrations.
use gpui::{Context, Div, FontWeight, SharedString, Window, div, prelude::*, px};
use work_host::plugins::{Preferences, Record};
use work_plugin_api::{Contribution, UiSlot};

use super::{HOST_VERSION, Shell};
use crate::shell::{desktop_plugins::PLUGIN_UI, resource_settings::ResourceTab};

impl Shell {
    pub(in crate::shell) fn plugin_management(&self, cx: &Context<Self>) -> Div {
        let catalog = &self.desktop_plugins;
        let records = catalog.archives.records();
        let palette = self.palette;
        let page = &self.resource_settings.plugins;
        let ready = page.pending.is_none();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.text(
                self.tr(
                    "隐藏只影响本机界面，保留插件设置、各入口的显示偏好和斜杠命令。",
                    "Hiding a plugin on this device preserves its settings, individual visibility choices and slash commands.",
                ),
                13.,
                palette.muted,
            ))
            .children(catalog.problems().map(|error| self.text(error.clone(), 13., palette.danger)))
            .children(self.plugin_preference_error().map(|error| self.text(error.to_owned(), 13., palette.danger)))
            .when_some(page.notice.as_ref().and_then(|notice| notice.as_ref().err()), |body, error| {
                body.child(self.text(error.clone(), 13., palette.danger))
            })
            .when(records.is_empty() && catalog.legacy().is_empty(), |body| {
                body.child(self.text(self.tr("尚未安装插件。", "No plugins installed."), 13., palette.muted))
            })
            .children(records.iter().map(|record| self.plugin_management_card(record, cx)))
            .children(catalog.legacy().iter().map(|plugin| {
                self.text(format!("{} · {}", plugin.name, self.tr("本机旧版清单", "Local legacy manifest")), 13., palette.muted)
            }))
            .child(div().flex().child(
                self.catalog_text_action("manage-installed-plugins", self.tr("查看已安装插件", "View installed plugins"), ready)
                    .when(ready, |button| button.on_click(cx.listener(|shell, _, window, cx| {
                        shell.show_installed_plugins("", window, cx);
                    }))),
            ))
    }

    fn plugin_management_card(&self, record: &Record, cx: &Context<Self>) -> Div {
        let manifest = &record.manifest;
        let id = &manifest.id;
        let palette = self.palette;
        let compatible = manifest.validate(HOST_VERSION).is_ok();
        let active = compatible && record.enabled;
        let ready = self.resource_settings.plugins.pending.is_none();
        let has_ui = manifest.navigation_icons.is_some()
            || manifest
                .contributions
                .iter()
                .any(|item| matches!(item, Contribution::Ui { .. }));
        let expanded = self.resource_settings.plugins.expanded_plugin.as_ref() == Some(id);
        let has_entries = active
            && manifest
                .contributions
                .iter()
                .any(|item| !matches!(item, Contribution::PromptTemplate { .. }));
        let mut actions = div().flex().flex_wrap().items_center().gap_2();
        if has_entries {
            let plugin = id.clone();
            let label = if expanded {
                self.tr("收起入口设置", "Collapse entry settings")
            } else {
                self.tr("入口设置", "Entry settings")
            };
            actions = actions.child(
                self.catalog_text_action(
                    SharedString::from(format!("manage-entries/{id}")),
                    label,
                    true,
                )
                .debug_selector(|| format!("manage-entries/{id}"))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.resource_settings.plugins.expanded_plugin =
                        (!expanded).then(|| plugin.clone());
                    cx.notify();
                })),
            );
        }
        if active {
            for item in &manifest.contributions {
                let Contribution::Ui {
                    id: section,
                    slot: UiSlot::SettingsSections,
                    title,
                    ..
                } = item
                else {
                    continue;
                };
                let target = self.resolve_plugin_target(
                    id.clone(),
                    section.clone(),
                    UiSlot::SettingsSections,
                );
                let button = self
                    .catalog_text_action(
                        SharedString::from(format!("manage-settings/{id}/{section}")),
                        &format!("{} · {title}", self.tr("设置", "Settings")),
                        target.is_some(),
                    )
                    .debug_selector(|| format!("manage-settings/{id}/{section}"));
                actions = actions.child(button.when_some(target, |button, surface| {
                    button.on_click(cx.listener(move |shell, _, window, cx| {
                        shell.open_plugin_settings(surface.clone(), window, cx);
                    }))
                }));
            }
        } else if compatible {
            let plugin = id.clone();
            actions = actions.child(
                self.catalog_text_action(
                    SharedString::from(format!("manage-enable/{id}")),
                    self.tr("启用", "Enable"),
                    ready,
                )
                .when(ready, |button| {
                    button.on_click(cx.listener(move |shell, _, _, cx| {
                        shell.set_plugin_enabled(plugin.clone(), true, cx);
                    }))
                }),
            );
        }
        let plugin = id.clone();
        actions = actions.child(
            self.catalog_text_action(
                SharedString::from(format!("manage-uninstall/{id}")),
                self.tr("前往卸载", "Go to uninstall"),
                ready,
            )
            .debug_selector(|| format!("manage-uninstall/{id}"))
            .when(ready, |button| {
                button.on_click(cx.listener(move |shell, _, window, cx| {
                    shell.show_installed_plugins(&plugin, window, cx);
                }))
            }),
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(palette.line)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                self.text(manifest.name.clone(), 15., palette.text)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(self.text(
                                format!("{id} · {}", manifest.version),
                                12.,
                                palette.muted,
                            )),
                    )
                    .when(active && has_ui, |row| {
                        row.child(self.plugin_visibility_switch(id, cx))
                    }),
            )
            .when(!active, |card| {
                let status = if compatible {
                    self.tr("已停用", "Disabled")
                } else {
                    self.tr(
                        "与此工作台版本不兼容",
                        "Incompatible with this Work version",
                    )
                };
                card.child(self.text(status, 13., palette.muted))
            })
            .child(actions)
            .when(has_entries && expanded, |card| {
                card.children(self.plugin_entry_settings(manifest, cx))
            })
    }

    fn plugin_visibility_switch(&self, id: &str, cx: &Context<Self>) -> Div {
        let hidden = self.desktop_plugins.ui_hidden(id);
        let toggle = self
            .setting_switch(SharedString::from(format!("manage-visible/{id}")), !hidden)
            .debug_selector(|| format!("manage-visible/{id}"));
        let toggle = if self.plugin_ui.saving {
            toggle.opacity(0.5).cursor_default().tab_stop(false)
        } else {
            let plugin = id.to_owned();
            toggle.on_click(cx.listener(move |shell, _, _, cx| {
                let plugin = plugin.clone();
                shell.save_plugin_preference(
                    move || Preferences::set_hidden(&plugin, PLUGIN_UI, !hidden),
                    cx,
                );
            }))
        };
        div()
            .flex()
            .items_center()
            .child(self.text(self.tr("显示插件", "Show plugin"), 13., self.palette.text))
            .child(toggle)
    }

    fn show_installed_plugins(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.resource_settings.plugins.preview = None;
        self.resource_search.clear();
        self.resource_search.buffer.replace(None, id);
        self.change_catalog_view(ResourceTab::Plugins, false, false, cx);
        self.open_discovery_settings(window, cx);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn hidden_plugin_settings_and_uninstall_destination(cx: &mut gpui::TestAppContext) {
    use crate::shell::{desktop_plugins::Store, workbench::Workbench};
    use serde_json::json;
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let manifest: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../../examples/work-plugin-ui/plugin.json"
    ))
    .unwrap();
    let store = Store(
        serde_json::from_value(json!({
            "records": [{"manifest": manifest, "enabled": true, "sha256": "a".repeat(64)}]
        }))
        .unwrap(),
    );
    let preferences = serde_json::from_value(json!({
        "plugins": {"review-workbench-ui": {"@ui": {"hidden": true}}}
    }))
    .unwrap();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut shell = Shell::new(
                crate::data::Snapshot::fixture(),
                None,
                window.appearance(),
                cx,
            );
            shell.desktop_plugins.set_archives(store);
            shell.desktop_plugins.set_preferences(preferences);
            // Keep the fixture offline when switching to the installed catalog.
            shell.resource_settings.plugins.index = Some(Err(String::new()));
            shell
        });
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1200.), px(800.)));
    cx.run_until_parked();
    let view = cx.update(|window, cx| {
        Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active()
    });
    for selector in [
        "manage-entries/review-workbench-ui",
        "manage-settings/review-workbench-ui/review-settings",
        "manage-uninstall/review-workbench-ui",
    ] {
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                assert_eq!(shell.plugin_settings_matches("").count(), 0);
                shell
                    .desktop_settings_section("settings-plugin-management", window, cx)
                    .unwrap();
            })
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("manage-visible/review-workbench-ui")
                .is_some()
        );
        let button = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(button.center(), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let shell = view.read(cx);
            if selector.starts_with("manage-entries/") {
                assert_eq!(
                    shell.resource_settings.plugins.expanded_plugin.as_deref(),
                    Some("review-workbench-ui")
                );
            } else if selector.starts_with("manage-settings/") {
                assert_eq!(
                    shell.plugin_settings_title().as_deref(),
                    Some("Review workbench preferences")
                );
            } else {
                assert!(shell.resource_tab == Some(ResourceTab::Plugins));
                assert!(shell.resource_settings.plugins.installed);
                assert_eq!(shell.resource_search.buffer.text, "review-workbench-ui");
                assert_eq!(shell.desktop_plugins.archives.records().len(), 1);
            }
        });
    }
}
