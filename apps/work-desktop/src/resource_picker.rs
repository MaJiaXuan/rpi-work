//! Resource categories, catalog search and selection rows shared by both editors.
use super::*;

fn matching_choices<'a>(
    catalog: &'a NativeCatalog,
    kind: NativeKind,
    query: &str,
    description: impl Fn(&'a NativeResource) -> Option<&'a str>,
) -> Vec<&'a NativeResource> {
    let query = query.trim().to_lowercase();
    catalog
        .resources
        .iter()
        .filter(|entry| {
            entry.kind == kind
                && entry.is_selectable()
                && (query.is_empty()
                    || super::super::matches_installed_search(entry, description(entry), &query))
        })
        .collect()
}

impl Shell {
    pub(super) fn resource_selection_preview(
        &self,
        catalog: &NativeCatalog,
        draft: &NativeSelection,
    ) -> Option<Div> {
        use crate::shell::navigation::IconTarget;
        let editor = self.resource_settings.editor.as_ref()?;
        let (target, id) = match editor {
            Editor::Session(form) => (IconTarget::Session, &form.session),
            Editor::Project(form) => (IconTarget::Project, &form.target.project),
        };
        let package = catalog
            .resources
            .iter()
            .find(|entry| {
                entry.kind == NativeKind::Package
                    && entry.reference == draft.main_package
                    && entry.is_selectable()
            })
            .map(|entry| work_core::api::PackageAppearance {
                package: entry.name.clone(),
                icons: serde_json::from_value(entry.facts["navigationIcons"].clone())
                    .unwrap_or_default(),
            });
        let (shape, manual) = self.resource_icon_preview(target, id, package.as_ref());
        let has_icon = package.as_ref().is_some_and(|package| match target {
            IconTarget::Session => package.icons.session.is_some(),
            IconTarget::Project => package.icons.project.is_some(),
        });
        let caption = if manual {
            self.tr("保留自定义图标", "Custom icon kept")
        } else if has_icon {
            self.tr("跟随主包图标", "Follow package icon")
        } else {
            self.tr("默认图标", "Default icon")
        };
        let name = package.as_ref().map_or_else(
            || {
                if draft.main_package.is_empty() {
                    self.tr("尚未选择主包", "No package selected")
                } else {
                    self.tr("原主包不可用", "Saved package unavailable")
                }
                .to_owned()
            },
            |package| display_name(&package.package),
        );
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(self.palette.subtle)
                .child(icon(shape, 16., self.palette.text))
                .child(
                    self.text(name, 13., self.palette.text)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(self.text(caption, 12., self.palette.muted)),
        )
    }

    pub(super) fn configuration_kind_tabs(
        &self,
        active: NativeKind,
        draft: &NativeSelection,
        cx: &mut Context<Self>,
    ) -> Div {
        let labels = [
            self.tr("主包", "Package"),
            self.tr("技能", "Skills"),
            self.tr("扩展", "Extensions"),
        ];
        self.resource_segments(RESOURCE_KINDS.into_iter().zip(labels).map(|(kind, label)| {
            let count = selected_references(draft, kind)
                .iter()
                .filter(|reference| !reference.is_empty())
                .count();
            let title = if count == 0 {
                label.to_owned()
            } else {
                format!("{label} ({count})")
            };
            self.resource_segment(
                ("configuration-kind", kind as usize),
                &title,
                active == kind,
            )
            .flex_1()
            .min_w_0()
            .px_1()
            .on_click(cx.listener(move |shell, _, _, cx| {
                if let Some(editor) = &mut shell.resource_settings.editor {
                    editor.set_kind(kind);
                    if shell.resource_settings.uninstall_return.is_none() {
                        shell.resource_search.clear();
                    }
                    cx.notify();
                }
            }))
        }))
    }

    pub(super) fn browse_resources_button(
        &self,
        kind: NativeKind,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let action = match kind {
            NativeKind::Package => self.tr("浏览主包", "Browse packages"),
            NativeKind::Skill => self.tr("浏览技能", "Browse skills"),
            NativeKind::Extension => self.tr("浏览扩展", "Browse extensions"),
        };
        self.button("browse-resource-kind", action)
            .tab_index(0)
            .gap_1()
            .child(icon("arrow-up-right", 13., self.palette.muted))
            .on_click(
                cx.listener(move |shell, _, window, cx| shell.discover_resources(kind, window, cx)),
            )
    }

    pub(super) fn configuration_picker(
        &self,
        catalog: &NativeCatalog,
        kind: NativeKind,
        draft: &NativeSelection,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let available = catalog
            .resources
            .iter()
            .any(|entry| entry.kind == kind && entry.is_selectable());
        let hint = match kind {
            NativeKind::Package => self.tr(
                "选择一个主包，可再添加技能和扩展。",
                "Choose one package, then add optional skills and extensions.",
            ),
            NativeKind::Skill => self.tr(
                "技能可多选，再次点击可移除。",
                "Choose any skills. Click again to remove.",
            ),
            NativeKind::Extension => self.tr(
                "扩展可多选，再次点击可移除。",
                "Choose any extensions. Click again to remove.",
            ),
        };
        let browse = self.resource_settings.uninstall_return.is_none();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(self.configuration_kind_tabs(kind, draft, cx))
            .when(!draft.main_package.is_empty(), |body| {
                body.children(self.resource_selection_preview(catalog, draft))
            })
            .when(available, |body| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1()
                        .child(self.text(hint, 12., p.muted).flex_1().min_w(px(160.)))
                        .when(browse, |row| {
                            row.child(self.browse_resources_button(kind, cx))
                        }),
                )
            })
            .when(available && browse, |body| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(px(34.))
                        .px_2()
                        .border_1()
                        .border_color(p.line)
                        .rounded_md()
                        .child(icon("search", 14., p.muted))
                        .child(self.resource_search_input(cx))
                        .when(!self.resource_search.buffer.text.is_empty(), |bar| {
                            bar.child(
                                self.navigation_tooltip(
                                    self.icon_button("clear-configuration-search", "x", 24.)
                                        .tab_index(0)
                                        .on_click(cx.listener(|shell, _, window, cx| {
                                            shell.resource_search.clear();
                                            shell.resource_search.focus.focus(window);
                                            cx.notify();
                                        })),
                                    self.tr("清除搜索", "Clear search"),
                                ),
                            )
                        }),
                )
            })
            .when(!available, |body| {
                let (shape, title) = match kind {
                    NativeKind::Package => {
                        ("layers", self.tr("暂无可选主包", "No packages available"))
                    }
                    NativeKind::Skill => {
                        ("sparkles", self.tr("暂无可选技能", "No skills available"))
                    }
                    NativeKind::Extension => {
                        ("blocks", self.tr("暂无可选扩展", "No extensions available"))
                    }
                };
                let note = if catalog
                    .resources
                    .iter()
                    .any(|entry| entry.kind == kind && entry.facts["installed"] == true)
                {
                    self.tr(
                        "已安装的资源暂不可选，请在资源目录中检查安装状态和范围。",
                        "Check the installation and scope of these resources in the catalog.",
                    )
                } else if kind == NativeKind::Package {
                    self.tr(
                        "要自定义资源，请先在当前节点或项目中安装主包。",
                        "Install a package on this node or in this project to customize resources.",
                    )
                } else {
                    self.tr(
                        "可按需安装到当前节点或项目。",
                        "Install optional resources on this node or in this project.",
                    )
                };
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_4()
                        .rounded_lg()
                        .border_1()
                        .border_color(p.line)
                        .child(icon(shape, 22., p.muted))
                        .child(
                            self.text(title, 14., p.text)
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(self.text(note, 13., p.muted).text_center())
                        .when(browse, |panel| {
                            panel.child(self.browse_resources_button(kind, cx).bg(p.subtle))
                        }),
                )
            })
            .child(
                div()
                    .id(("configuration-list", kind as usize))
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .child(self.configuration_choices(catalog, kind, draft, cx)),
            )
    }

    pub(super) fn configuration_choices(
        &self,
        catalog: &NativeCatalog,
        kind: NativeKind,
        draft: &NativeSelection,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let selected = selected_references(draft, kind);
        let query =
            if self.quick_resources_open() || self.resource_settings.uninstall_return.is_some() {
                ""
            } else {
                self.resource_search.buffer.text.trim()
            };
        let entries = matching_choices(catalog, kind, query, |entry| {
            self.resource_description(entry)
        });
        // A filtered-out selection is still valid. Check missing references against the entire catalog.
        let missing = selected
            .iter()
            .filter(|reference| !reference.is_empty() && !available(catalog, kind, reference));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(
                !query.is_empty()
                    && entries.is_empty()
                    && catalog
                        .resources
                        .iter()
                        .any(|entry| entry.kind == kind && entry.is_selectable()),
                |list| {
                    list.child(
                        self.text(
                            self.tr(
                                "没有匹配的资源，请更换关键词。",
                                "No matches. Try another keyword.",
                            ),
                            13.,
                            palette.muted,
                        )
                        .py_2(),
                    )
                },
            )
            .children(entries.into_iter().map(|entry| {
                let checked = selected.contains(&entry.reference);
                let mut caption = self.configuration_resource_caption(entry);
                if let Some(Editor::Session(form)) = &self.resource_settings.editor {
                    caption.push_str(" · ");
                    caption.push_str(self.resource_choice_status(
                        form,
                        kind,
                        &entry.reference,
                        checked,
                    ));
                }
                self.configuration_row(
                    kind,
                    entry.reference.clone(),
                    display_name(&entry.name),
                    caption,
                    checked,
                    cx,
                )
            }))
            .children(missing.map(|reference| {
                if kind == NativeKind::Package {
                    self.text(
                        self.tr(
                            "原主包不可用，请重新选择。",
                            "The saved package is unavailable. Choose an installed package.",
                        ),
                        13.0,
                        palette.danger,
                    )
                    .into_any_element()
                } else {
                    let label = reference.strip_prefix("unresolved:").unwrap_or(reference);
                    let short: String = label.chars().take(160).collect();
                    self.configuration_row(
                        kind,
                        reference.clone(),
                        self.tr("已保存的资源不可用", "Saved resource unavailable")
                            .into(),
                        short,
                        true,
                        cx,
                    )
                    .into_any_element()
                }
            }))
    }

    fn configuration_resource_caption(&self, resource: &NativeResource) -> String {
        let scope = match resource.scope {
            NativeScope::Project => self.tr("项目", "Project"),
            NativeScope::Global => self.tr("全局", "Global"),
        };
        resource.facts["version"]
            .as_str()
            .filter(|version| !version.is_empty())
            .map_or_else(
                || scope.to_owned(),
                |version| format!("{scope} · {version}"),
            )
    }

    fn configuration_row(
        &self,
        kind: NativeKind,
        reference: String,
        name: String,
        caption: String,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let row = self.resource_choice_row(&reference, kind, name, caption, selected);
        row.on_click(cx.listener(move |shell, _, _, cx| {
            match &mut shell.resource_settings.editor {
                Some(Editor::Project(form)) => {
                    let saved = form
                        .saved
                        .as_ref()
                        .and_then(|state| state.selection.as_ref());
                    choose_resource(&mut form.draft, saved, kind, &reference);
                    form.notice = None;
                }
                Some(Editor::Session(form)) => {
                    let saved = form.baseline.as_ref().and_then(saved_selection);
                    choose_resource(&mut form.draft, saved.as_ref(), kind, &reference);
                    form.notice = None;
                }
                None => return,
            }
            cx.notify();
        }))
    }

    fn resource_choice_row(
        &self,
        reference: &str,
        kind: NativeKind,
        name: String,
        caption: String,
        selected: bool,
    ) -> Stateful<Div> {
        let p = self.palette;
        let radio = kind == NativeKind::Package;
        let mark = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(15.))
            .border_1()
            .border_color(if selected { p.info } else { p.strong_line })
            .rounded(px(if radio { 8. } else { 4. }))
            .when(selected && radio, |m| {
                m.child(div().size(px(8.)).bg(p.info).rounded_full())
            })
            .when(selected && !radio, |m| {
                m.bg(p.info).child(icon("check", 12., p.bg))
            });
        self.navigation_tooltip(
            self.button(gpui::SharedString::from(reference.to_owned()), "")
                .w_full()
                .h(px(super::quick::ROW_HEIGHT))
                .when(!self.quick_resources_open(), |row| row.h(px(42.)).px_3())
                .gap_2()
                .tab_index(0)
                .justify_start()
                .when(selected, |row| row.bg(p.info.opacity(0.08)))
                .focus(|row| row.bg(p.hover))
                .child(mark)
                .child(
                    self.text(name.clone(), 13., p.text)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(
                    self.text(caption.clone(), 12., p.muted)
                        .max_w(px(if self.quick_resources_open() {
                            132.
                        } else {
                            200.
                        }))
                        .truncate(),
                ),
            format!("{name} · {caption}"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_respects_kind_and_verification_without_hiding_saved_references_from_validation() {
        let verified = "a".repeat(64);
        let changed = "b".repeat(64);
        let entry = |name: &str, kind, digest: &str| NativeResource {
            reference: name.into(),
            scope: NativeScope::Project,
            kind,
            name: name.into(),
            facts: json!({
                "installed":true, "ownership":"resource", "recordedDigest":verified,
                "observed":{"sha256":digest},
                "selectable":{"main_package":{},"skills":["SKILL.md"],"extensions":["lib"]}
            }),
        };
        let catalog = NativeCatalog {
            protects_saved_references: true,
            manages_global_resources: true,
            profile: json!(null),
            resources: vec![
                entry("docs", NativeKind::Package, &verified),
                entry("review", NativeKind::Skill, &verified),
                entry("docs-check", NativeKind::Skill, &verified),
                entry("docs-old", NativeKind::Skill, &changed),
            ],
            diagnostics: vec![],
        };
        let matches = matching_choices(&catalog, NativeKind::Skill, " DOCS ", |_| None);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].name, "docs-check");
        let mut draft = empty_selection();
        draft.main_package = "docs".into();
        draft.skills.push("review".into());
        assert!(selection_available(&catalog, &draft));
        assert!(matching_choices(&catalog, NativeKind::Skill, "missing", |_| None).is_empty());
        assert_eq!(
            matching_choices(&catalog, NativeKind::Skill, "", |_| None).len(),
            2
        );
    }
}
