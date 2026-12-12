//! Compact view of the same draft and save rules used in Resource Configuration.
use super::*;

fn no_choices(catalog: &NativeCatalog, draft: &NativeSelection) -> bool {
    draft.main_package.is_empty()
        && draft.skills.is_empty()
        && draft.extensions.is_empty()
        && !catalog.resources.iter().any(selectable)
}

const ROW_HEIGHT: f32 = 36.;
const ROW_GAP: f32 = 4.;

// Keep the tabs and footer fixed when switching between uneven lists.
fn choice_height(counts: [usize; 3]) -> f32 {
    let rows = counts.into_iter().max().unwrap_or(0).clamp(1, 5);
    rows as f32 * (ROW_HEIGHT + ROW_GAP) - ROW_GAP
}

impl Shell {
    pub(in crate::shell) fn quick_resource_dialog(
        &self,
        (width, height): (f32, f32),
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let panel = &self.resource_settings;
        let Some(editor) = panel.editor.as_ref() else {
            return div();
        };
        let p = self.palette;
        let project = self
            .snapshot
            .projects
            .iter()
            .find(|project| project.id == editor.target().project);
        let project_name = project.map_or(editor.target().project.as_str(), |project| {
            project_label(&project.name, &project.path, &project.id)
        });
        let (name, scope, shape, busy, draft, block, apply) = match editor {
            Editor::Project(form) => (
                project_name,
                self.tr(
                    "项目默认资源 · 仅影响新建会话",
                    "Project defaults · New conversations only",
                )
                .to_owned(),
                project.map_or("folder", |p| self.project_icon(p)),
                form.pending.is_some() || panel.project_default_writes.contains_key(&form.target),
                &form.draft,
                self.project_resource_save_block(form),
                self.tr("保存为项目默认", "Save defaults"),
            ),
            Editor::Session(form) => (
                form.name.as_str(),
                format!(
                    "{} · {project_name}",
                    if form.capabilities.visible {
                        self.tr("当前会话能力", "Conversation capabilities")
                    } else {
                        self.tr("仅此会话", "This conversation")
                    }
                ),
                self.snapshot
                    .sessions
                    .iter()
                    .find(|s| s.id == form.session)
                    .map_or("message-circle", |s| self.session_icon(s)),
                form.pending.is_some()
                    || panel.configuration.pending.contains_key(&form.key())
                    || panel.configuration.importing.is_some(),
                &form.draft,
                self.session_resource_save_block(form, self.configuration_catalog()),
                self.tr("应用到此会话", "Apply to conversation"),
            ),
        };
        let overview = editor
            .session()
            .is_some_and(|form| form.capabilities.visible);
        let busy = busy || panel.pending.is_some();
        let dirty = !busy && editor.baseline().is_some_and(|(_, saved)| saved != *draft);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                div()
                    .size(px(36.))
                    .flex_none()
                    .rounded_lg()
                    .bg(p.subtle)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(shape, 19., p.text)),
            )
            .child(
                self.navigation_tooltip(
                    div()
                        .id("quick-resource-target")
                        .flex_1()
                        .min_w_0()
                        .child(
                            self.text(name.to_owned(), 16., p.text)
                                .w_full()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate(),
                        )
                        .child(self.text(scope.clone(), 12., p.muted).w_full().truncate()),
                    format!("{name}\n{scope}"),
                ),
            )
            .when(!busy, |row| {
                row.child(
                    self.navigation_tooltip(
                        self.icon_button("refresh-quick-resources", "refresh-cw", 28.)
                            .tab_index(0)
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.focus_settings_title(window);
                                match shell.resource_settings.editor {
                                    Some(Editor::Project(_)) => {
                                        shell.read_project_resource_defaults(cx)
                                    }
                                    Some(Editor::Session(_)) => {
                                        shell.read_resource_configuration(cx)
                                    }
                                    None => return,
                                }
                                shell.read_resource_catalog(cx);
                            })),
                        self.tr("刷新资源", "Refresh resources"),
                    ),
                )
            })
            .child(
                self.navigation_tooltip(
                    self.icon_button("close-quick-resources", "x", 28.)
                        .tab_index(0)
                        .on_click(
                            cx.listener(|shell, _, window, cx| shell.close_settings(window, cx)),
                        ),
                    if dirty {
                        self.tr("关闭并保留草稿", "Close and keep draft")
                    } else {
                        self.tr("关闭", "Close")
                    },
                ),
            );
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .flex_wrap()
            .min_h(px(49.))
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(p.line)
            .child(
                self.button(
                    "full-resource-editor",
                    self.tr("完整配置", "Full configuration"),
                )
                .gap_1()
                .child(icon("arrow-up-right", 13., p.muted))
                .tab_index(0)
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.resource_settings.quick = false;
                    shell.focus_settings_title(window);
                    cx.notify();
                })),
            )
            .when(editor.session().is_some() && !busy, |row| {
                row.child(
                    self.button(
                        "quick-capabilities",
                        self.tr("当前会话能力", "Capabilities"),
                    )
                    .tab_index(0)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.show_capability_overview(true, window, cx)
                    })),
                )
            })
            .child(div().flex_1())
            .when(dirty, |row| {
                row.child(
                    self.button("undo-resource-edit", self.tr("撤销修改", "Revert"))
                        .tab_index(0)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            // Reverting removes the focused button from the dialog.
                            shell.focus_settings_title(window);
                            if let Some(editor) = &mut shell.resource_settings.editor
                                && let Some((_, saved)) = editor.baseline()
                            {
                                *editor.draft_mut() = saved;
                                cx.notify();
                            }
                        })),
                )
                .child(
                    self.dialog_button("save-quick-resources", apply, block.is_none(), true)
                        .h(px(32.))
                        .px_3()
                        .when(block.is_none(), |button| {
                            button
                                .tab_index(0)
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    match shell.resource_settings.editor {
                                        Some(Editor::Project(_)) => {
                                            shell.save_project_resources(window, cx)
                                        }
                                        Some(Editor::Session(_)) => {
                                            shell.save_resource_configuration(window, cx)
                                        }
                                        None => (),
                                    }
                                }))
                        }),
                )
            })
            .when(
                !dirty
                    && !busy
                    && self
                        .configuration_catalog()
                        .is_some_and(|catalog| no_choices(catalog, draft)),
                |row| {
                    row.children(
                        [
                            (NativeKind::Skill, self.tr("浏览技能", "Browse skills")),
                            (
                                NativeKind::Extension,
                                self.tr("浏览扩展", "Browse extensions"),
                            ),
                        ]
                        .map(|(kind, title)| {
                            self.button(title, title).tab_index(0).on_click(cx.listener(
                                move |shell, _, window, cx| {
                                    shell.discover_resources(kind, window, cx)
                                },
                            ))
                        }),
                    )
                },
            );
        let w = (width - 32.).clamp(0., 456.);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(if self.dark { 0x00000070 } else { 0x00000028 }))
            .flex()
            .justify_center()
            .items_center()
            .child(
                div()
                    .id("quick-resource-settings")
                    .track_focus(focus)
                    .tab_group()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_hidden()
                    .w(px(w))
                    .max_h(px((height - 32.).clamp(0., 580.)))
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.line)
                    .rounded(px(14.))
                    .shadow_lg()
                    .child(header)
                    .child(
                        div()
                            .id("quick-resource-scroll")
                            .overflow_y_scroll()
                            .min_h_0()
                            .min_w_0()
                            .px_4()
                            .py_3()
                            .child(self.project_resources_settings((w - 32.).max(0.), window, cx)),
                    )
                    .when(!overview, |dialog| dialog.child(footer)),
            )
    }

    pub(super) fn quick_resource_choices(
        &self,
        catalog: &NativeCatalog,
        draft: &NativeSelection,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        if no_choices(catalog, draft) {
            let note = if catalog.resources.is_empty() {
                self.tr(
                    "先安装主包，再按需添加技能和扩展。",
                    "Install a package first, then add skills and extensions.",
                )
            } else {
                self.tr(
                    "已有资源暂不可选，请在已安装列表中检查。",
                    "Check unavailable resources in the installed list.",
                )
            };
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .py_3()
                .child(
                    div()
                        .size(px(44.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(12.))
                        .bg(p.info.opacity(0.10))
                        .child(icon("layers", 23., p.info)),
                )
                .child(
                    self.text(
                        self.tr("暂无可选资源", "No resources available"),
                        16.,
                        p.text,
                    )
                    .font_weight(FontWeight::SEMIBOLD),
                )
                .child(self.text(note, 13., p.muted).text_center())
                .child(
                    self.dialog_button(
                        "browse-main-package",
                        self.tr("浏览主包", "Browse packages"),
                        true,
                        true,
                    )
                    .mt_2()
                    .h(px(32.))
                    .px_4()
                    .tab_index(0)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.discover_resources(NativeKind::Package, window, cx)
                    })),
                );
        }
        let kind = match &self.resource_settings.editor {
            Some(Editor::Session(f)) => f.kind,
            Some(Editor::Project(f)) => f.kind,
            None => return div(),
        };
        let counts = RESOURCE_KINDS.map(|category| {
            catalog
                .resources
                .iter()
                .filter(|entry| entry.kind == category && selectable(entry))
                .count()
        });
        let available = RESOURCE_KINDS
            .into_iter()
            .zip(counts)
            .any(|(category, count)| category == kind && count > 0);
        let (hint, action) = match kind {
            NativeKind::Package => (
                self.tr("选择一个主包", "Choose one package"),
                self.tr("浏览主包", "Browse packages"),
            ),
            NativeKind::Skill => (
                self.tr("可选择多个技能", "Select any skills"),
                self.tr("浏览技能", "Browse skills"),
            ),
            NativeKind::Extension => (
                self.tr("可选择多个扩展", "Select any extensions"),
                self.tr("浏览扩展", "Browse extensions"),
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(self.resource_selection_preview(catalog, draft))
            .child(
                self.configuration_kind_tabs(kind, draft, cx)
                    .bg(p.subtle)
                    .p_1()
                    .rounded_lg()
                    .gap_1(),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(self.text(
                        if available {
                            hint
                        } else {
                            self.tr("暂无可选项", "No available items")
                        },
                        12.,
                        p.muted,
                    ))
                    .child(
                        self.button("browse-resource-kind", action)
                            .tab_index(0)
                            .gap_1()
                            .child(icon("arrow-up-right", 13., p.muted))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.discover_resources(kind, window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id(("quick-choice-list", kind as usize))
                    .h(px(choice_height(counts)))
                    .flex_none()
                    .overflow_y_scroll()
                    .child(self.configuration_choices(catalog, kind, draft, cx)),
            )
    }

    pub(super) fn quick_choice_row(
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
                .h(px(ROW_HEIGHT))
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
                        .max_w(px(132.))
                        .truncate(),
                ),
            format!("{name} · {caption}"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn choice_area_reserves_the_largest_tab_up_to_five_rows() {
        assert_eq!(choice_height([0, 0, 0]), ROW_HEIGHT);
        assert_eq!(choice_height([1, 3, 2]), 116.);
        assert_eq!(choice_height([37, 2, 0]), 196.);
    }

    #[test]
    fn placeholder_project_names_use_the_directory_or_project_id() {
        assert_eq!(project_label("…", "/Users/dev/demo/", "id"), "demo");
        assert_eq!(project_label("...", r"C:\work\demo", "id"), "demo");
        assert_eq!(project_label("My project", "/demo", "id"), "My project");
        assert_eq!(project_label("", "/", "id"), "id");
    }

    #[test]
    fn missing_selections_are_not_hidden_by_the_first_use_view() {
        let catalog = NativeCatalog {
            protects_saved_references: true,
            manages_global_resources: true,
            profile: serde_json::Value::Null,
            resources: vec![],
            diagnostics: vec![],
        };
        let mut draft = empty_selection();
        assert!(no_choices(&catalog, &draft));
        draft.skills.push("old".into());
        assert!(!no_choices(&catalog, &draft));
    }
}
