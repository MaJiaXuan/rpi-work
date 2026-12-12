//! Session-scoped observations. Historical snapshots are never treated as live.
use super::*;
use crate::shell::mcp_config;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Overview {
    pub(super) visible: bool,
    details: bool,
    confirming: bool,
    read: Option<Task<()>>,
    defaults: Option<NativeProjectResources>,
    model: Option<String>,
    active_tools: Option<Vec<Value>>,
    mcp: Option<usize>,
}

impl Overview {
    pub(super) fn clear_observation(&mut self) {
        *self = Self {
            visible: self.visible,
            details: self.details,
            ..Default::default()
        };
    }
}

fn live_state(form: &Form) -> Option<&NativeSessionResources> {
    form.baseline.as_ref().filter(|_| !form.readback_failed)
}

fn default_selection(defaults: Option<&NativeProjectResources>) -> Option<&NativeSelection> {
    defaults
        .filter(|d| d.diagnostic.is_none())?
        .selection
        .as_ref()
}

fn restore_matches(
    expected: &NativeProjectResources,
    observed: Option<&NativeProjectResources>,
) -> bool {
    default_selection(Some(expected)).is_some() && Some(expected) == observed
}

#[derive(PartialEq, Eq, Debug)]
enum ChoiceState {
    Installed,
    Selected,
    Pending,
    Applied,
}

fn choice_state(
    base: Option<&NativeSessionResources>,
    kind: NativeKind,
    reference: &str,
    selected: bool,
) -> ChoiceState {
    let matches = |r: &NativeReference| r.reference.as_deref() == Some(reference);
    let saved = base
        .and_then(|s| s.configuration.as_ref())
        .is_some_and(|c| match kind {
            NativeKind::Package => c.desired.main_package.as_ref().is_some_and(matches),
            NativeKind::Skill => c.desired.skills.iter().any(matches),
            NativeKind::Extension => c.desired.extensions.iter().any(matches),
        });
    if base.is_some() && selected != saved {
        ChoiceState::Pending
    } else if !selected {
        ChoiceState::Installed
    } else if base.is_some_and(|s| s.readiness == NativeReadiness::Verified && s.actual.is_some()) {
        ChoiceState::Applied
    } else {
        ChoiceState::Selected
    }
}

fn effective_tools<'a>(
    state: Option<&'a NativeSessionResources>,
    active: Option<&'a [Value]>,
) -> Option<&'a [Value]> {
    state?
        .actual
        .as_ref()
        .and_then(|v| v["modelEffectiveTools"].as_array())
        .map(Vec::as_slice)
        .or(active)
}

fn visible_skills(items: &[Value]) -> Option<usize> {
    items.iter().try_fold(0, |count, skill| {
        Some(count + usize::from(skill["modelVisible"].as_bool()?))
    })
}

fn capability_names(items: &[Value], field: &str) -> String {
    items
        .iter()
        .filter_map(|item| item.as_str().or_else(|| item[field].as_str()))
        .map(|name| name.chars().take(96).collect::<String>())
        .collect::<Vec<_>>()
        .join(" · ")
}

impl Shell {
    pub(in crate::shell) fn open_session_capabilities(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_quick_session_resources(id, window, cx);
        if self.quick_resources_open()
            && let Some(Editor::Session(form)) = &mut self.resource_settings.editor
            && form.session == id
        {
            form.capabilities.visible = true;
            cx.notify();
        }
    }

    pub(super) fn show_capability_overview(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Editor::Session(form)) = &mut self.resource_settings.editor else {
            return;
        };
        form.capabilities.visible = visible;
        form.capabilities.confirming = false;
        self.resource_settings
            .scroll
            .set_offset(point(px(0.), px(0.)));
        self.focus_settings_title(window);
        if visible {
            self.read_resource_configuration(cx);
        }
        cx.notify();
    }

    pub(super) fn read_capability_details(&mut self, cx: &mut Context<Self>) {
        let node_key = self.navigation_node_key();
        let online_session = self
            .config_observation_target()
            .map(|(_, id)| id.to_owned());
        let (Some(Editor::Session(form)), Some(node)) =
            (&mut self.resource_settings.editor, &self.node)
        else {
            return;
        };
        if !form.capabilities.visible || form.target.node != node_key {
            return;
        }
        let focus = form.back.clone();
        let defaults = node.read_project_resources(form.target.project.clone());
        let cancel = AbortRead(defaults.abort_handle());
        // A passive overview must not start a closed host just to obtain the model.
        let live = live_state(form).is_some_and(|s| {
            s.actual.is_some()
                || (s.readiness == NativeReadiness::Legacy
                    && online_session.as_ref() == Some(&form.session))
        });
        let model = live.then(|| node.read_runtime_state(form.session.clone(), true, false));
        let cancel_model = model.as_ref().map(|read| AbortRead(read.abort_handle()));
        form.capabilities.mcp = node
            .is_local()
            .then(|| {
                let config = mcp_config::load(&mcp_config::config_path().ok()?).ok()?;
                Some(config["mcpServers"].as_object()?.len())
            })
            .flatten();
        form.capabilities.read = Some(cx.spawn(async move |this, cx| {
            let _cancel = (cancel, cancel_model);
            let defaults = defaults.await.ok().and_then(Result::ok);
            let runtime = match model {
                Some(read) => read.await.ok().and_then(Result::ok),
                None => None,
            };
            let _ = this.update(cx, |shell, cx| {
                if shell.navigation_node_key() != node_key {
                    return;
                }
                let Some(Editor::Session(form)) = &mut shell.resource_settings.editor else {
                    return;
                };
                if form.back != focus {
                    return;
                }
                form.capabilities.read = None;
                form.capabilities.defaults = defaults;
                // Older get_state responses may omit activeTools; the typed fallback
                // cannot distinguish an absent list from an explicitly empty one.
                form.capabilities.active_tools = runtime
                    .as_ref()
                    .filter(|r| !r.active_tools.is_empty())
                    .map(|r| r.active_tools.iter().cloned().map(Value::String).collect());
                form.capabilities.model = runtime.and_then(|runtime| {
                    let model = runtime.model_id?;
                    Some(match runtime.provider {
                        Some(p) => format!("{p} · {model}"),
                        None => model,
                    })
                });
                cx.notify();
            });
        }));
    }

    fn restore_block(&self, form: &Form) -> Option<&'static str> {
        let panel = &self.resource_settings;
        let view = &form.capabilities;
        if view.read.is_some()
            || panel.project_default_writes.contains_key(&form.target)
            || panel.pending.is_some()
        {
            return Some(self.tr("正在核对项目默认资源…", "Checking project defaults…"));
        }
        if self.resource_project_target().as_ref() != Some(&form.target)
            || !self
                .snapshot
                .sessions
                .iter()
                .any(|s| s.id == form.session && s.project_id == form.target.project && s.visible())
            || panel.configuration.uncertain.contains_key(&form.key())
        {
            return Some(self.tr(
                "请刷新并核对会话状态。",
                "Refresh to verify the conversation.",
            ));
        }
        if let Some(reason) = self.session_resource_write_block(form) {
            return Some(reason);
        }
        let Some(saved) = live_state(form).and_then(saved_selection) else {
            return Some(self.tr(
                "无法核对会话资源，请刷新。",
                "Could not verify session resources. Refresh to retry.",
            ));
        };
        let Some(defaults) = &view.defaults else {
            return Some(self.tr("未能读取项目默认资源。", "Project defaults unavailable."));
        };
        if defaults.diagnostic.is_some() {
            return Some(self.tr(
                "请先修复项目默认资源。",
                "Resolve the project defaults first.",
            ));
        }
        let Some(target) = &defaults.selection else {
            return Some(self.tr(
                "此项目尚未设置默认资源。",
                "No project defaults configured.",
            ));
        };
        if saved != form.draft {
            return Some(self.tr(
                "请先应用或放弃待应用的修改。",
                "Apply or discard pending changes first.",
            ));
        }
        if &saved == target
            && live_state(form).is_some_and(|s| s.readiness != NativeReadiness::Blocked)
        {
            return Some(self.tr(
                "会话配置已与项目默认一致。",
                "Already matches project defaults.",
            ));
        }
        self.selection_save_block(self.configuration_catalog(), target)
    }

    fn restore_session_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Editor::Session(form)) = &self.resource_settings.editor else {
            return;
        };
        if !form.capabilities.visible
            || !form.capabilities.confirming
            || self.restore_block(form).is_some()
        {
            return;
        }
        let (Some(node), Some(expected), Some(base)) = (
            &self.node,
            form.capabilities.defaults.clone(),
            live_state(form),
        ) else {
            return;
        };
        let Some(target) = default_selection(Some(&expected)) else {
            return;
        };
        let request = session_request(base, target.clone());
        let read = node.read_project_resources(form.target.project.clone());
        let cancel = AbortRead(read.abort_handle());
        let focus = form.back.clone();
        let key = form.key();
        let Some(Editor::Session(form)) = &mut self.resource_settings.editor else {
            return;
        };
        form.capabilities.confirming = false;
        form.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let _cancel = cancel;
            let current = read.await.ok().and_then(Result::ok);
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |shell, cx| {
                    let changed = shell.tr(
                        "项目默认资源已变化或无法核对，请刷新后重试。",
                        "Project defaults changed or could not be verified. Refresh and try again.",
                    );
                    if shell.navigation_node_key() != key.0 {
                        return;
                    }
                    let Some(Editor::Session(form)) = &mut shell.resource_settings.editor else {
                        return;
                    };
                    if form.back != focus || form.key() != key {
                        return;
                    }
                    form.pending = None;
                    cx.notify();
                    if !restore_matches(&expected, current.as_ref()) {
                        form.capabilities.defaults = current;
                        form.notice = Some((false, changed.into()));
                        return;
                    }
                    let Some(Editor::Session(form)) = &shell.resource_settings.editor else {
                        return;
                    };
                    if !form.capabilities.visible
                        || shell.restore_block(form).is_some()
                        || !live_state(form)
                            .is_some_and(|base| revision(base) == request.expected_revision)
                    {
                        return;
                    }
                    shell.apply_resource_configuration(request, window, cx);
                });
            });
        }));
        cx.notify();
    }

    pub(super) fn resource_choice_status(
        &self,
        form: &Form,
        kind: NativeKind,
        reference: &str,
        selected: bool,
    ) -> &'static str {
        match choice_state(live_state(form), kind, reference, selected) {
            ChoiceState::Installed => self.tr("已安装", "Installed"),
            ChoiceState::Pending => self.tr("待应用", "Pending"),
            ChoiceState::Applied => self.tr("已生效", "Applied"),
            ChoiceState::Selected => self.tr("已选择", "Selected"),
        }
    }

    fn capability_row(&self, label: &'static str, value: String) -> Div {
        div()
            .flex()
            .gap_2()
            .py_1()
            .items_center()
            .child(
                self.text(label, 13., self.palette.muted)
                    .w(px(64.))
                    .flex_none(),
            )
            .child(self.text(value, 13., self.palette.text).flex_1().min_w_0())
    }

    pub(super) fn capability_overview(
        &self,
        form: &Form,
        catalog: Option<&NativeCatalog>,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = &form.capabilities;
        let state = live_state(form);
        let saved = state.and_then(saved_selection);
        let actual = state.and_then(|s| s.actual.as_ref());
        let list = |key: &str| actual.and_then(|a| a[key].as_array()).map(Vec::as_slice);
        let skills = list("loadedSkills");
        let tools = effective_tools(state, view.active_tools.as_deref());
        let extensions = list("loadedExtensions");
        let unknown = self.tr("未回报", "Not reported");
        let palette = self.palette;
        let selected = |n: usize| format!("{n} {}", self.tr("个已选择", "selected"));
        let loaded = |n: usize| format!("{n} {}", self.tr("个已加载", "loaded"));
        let defaults = default_selection(view.defaults.as_ref());
        let package = actual
            .and_then(|a| a["selection"]["main_package"]["name"].as_str())
            .map(display_name)
            .or_else(|| {
                let package = state?
                    .configuration
                    .as_ref()?
                    .desired
                    .main_package
                    .as_ref()?;
                Some(format!(
                    "{} · {}",
                    display_name(&package.identity),
                    self.tr("已选择", "Selected")
                ))
            })
            .unwrap_or_else(|| unknown.to_owned());
        let skills_text = match skills {
            Some(items) => match visible_skills(items) {
                Some(n) if n != items.len() => format!(
                    "{} · {n} {}",
                    loaded(items.len()),
                    self.tr("个可供模型调用", "visible to model")
                ),
                _ => loaded(items.len()),
            },
            None => saved
                .as_ref()
                .filter(|_| state.is_some_and(|s| s.configuration.is_some()))
                .map(|s| selected(s.skills.len()))
                .unwrap_or_else(|| unknown.into()),
        };
        let extensions_text = extensions
            .map(|items| loaded(items.len()))
            .or_else(|| {
                state?
                    .configuration
                    .as_ref()
                    .map(|s| selected(s.desired.extensions.len()))
            })
            .unwrap_or_else(|| unknown.into());
        let tools_text = tools
            .map(|items| format!("{} {}", items.len(), self.tr("个可用", "available")))
            .unwrap_or_else(|| unknown.into());
        let mcp = match view.mcp {
            Some(n) => format!(
                "{n} {}",
                self.tr("个已配置 · 连接状态未知", "configured · connection unknown")
            ),
            None => self.tr("连接状态未知", "Connection unknown").into(),
        };
        let model = view.model.as_deref().unwrap_or_else(|| {
            if view.read.is_some() {
                self.tr("读取中…", "Loading…")
            } else {
                unknown
            }
        });
        let source = match (saved.as_ref(), defaults) {
            _ if view.read.is_some() => self.tr("核对中…", "Checking…"),
            _ if state.is_some_and(|s| s.configuration.is_none()) => {
                self.tr("沿用原会话资源", "Original session resources")
            }
            (Some(s), Some(d)) if s == d => self.tr("与项目默认一致", "Matches project defaults"),
            (Some(_), Some(_)) => self.tr(
                "本会话配置 · 与项目默认不同",
                "Session selection · differs from project",
            ),
            (Some(_), None) => self.tr("本会话配置", "Session selection"),
            _ => unknown,
        };
        let status = match state.map(|s| s.readiness) {
            Some(NativeReadiness::Verified) if actual.is_some() => self.tr("已生效", "Applied"),
            Some(NativeReadiness::Blocked) => self.tr(
                "加载失败 · 上次应用受阻",
                "Load failed · last apply blocked",
            ),
            Some(NativeReadiness::Applying) => self.tr("待应用 · 正在加载", "Pending · applying"),
            Some(NativeReadiness::Closed) => self.tr(
                "宿主已关闭 · 仅显示已保存的选择",
                "Host closed · saved choices only",
            ),
            Some(NativeReadiness::Legacy) => {
                self.tr("沿用原会话资源", "Original session resources")
            }
            _ => self.tr("加载状态待核对", "Load status unverified"),
        };
        let dirty = state.is_some_and(|s| form.changed(s));
        let card = div()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(palette.line)
            .px_3()
            .py_2()
            .child(self.capability_row(self.tr("主包", "Package"), package))
            .child(self.capability_row(self.tr("模型", "Model"), model.to_owned()))
            .child(self.capability_row(self.tr("技能", "Skills"), skills_text))
            .child(self.capability_row(self.tr("工具", "Tools"), tools_text))
            .child(self.capability_row("MCP", mcp))
            .child(self.capability_row(self.tr("扩展", "Extensions"), extensions_text))
            .child(self.capability_row(self.tr("资源来源", "Source"), source.into()))
            .when(actual.is_some() || tools.is_some(), |body| {
                body.child(
                    div().flex().mt_1().child(
                        self.setting_choice(
                            "capability-details",
                            if view.details {
                                self.tr("收起明细", "Hide details")
                            } else {
                                self.tr("查看已加载项", "Show loaded items")
                            },
                            view.details,
                        )
                        .on_click(cx.listener(|shell, _, _, cx| {
                            if let Some(Editor::Session(f)) = &mut shell.resource_settings.editor {
                                f.capabilities.details = !f.capabilities.details;
                                cx.notify();
                            }
                        })),
                    ),
                )
            })
            .when(view.details, |body| {
                body.children(
                    [
                        (self.tr("技能", "Skills"), skills, "name"),
                        (self.tr("可用工具", "Tools"), tools, "name"),
                        (self.tr("扩展", "Extensions"), extensions, "identity"),
                    ]
                    .into_iter()
                    .filter_map(|(label, items, key)| {
                        let names = capability_names(items?, key);
                        (!names.is_empty()).then(|| self.capability_row(label, names))
                    }),
                )
            });
        let blocked = self.restore_block(form);
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.text(
                status,
                13.,
                match state.map(|s| s.readiness) {
                    Some(NativeReadiness::Verified) if actual.is_some() => palette.success,
                    Some(NativeReadiness::Blocked) => palette.danger,
                    _ => palette.muted,
                },
            ))
            .child(card)
            .when(dirty, |b| {
                b.child(self.text(
                    self.tr(
                        "有待应用的修改，概览仍显示节点回读结果。",
                        "Pending changes. The overview shows the node's last readback.",
                    ),
                    12.,
                    palette.muted,
                ))
            });
        if view.confirming
            && blocked.is_none()
            && let Some(target) = defaults
        {
            let package = catalog
                .and_then(|c| {
                    c.resources.iter().find(|r| {
                        r.kind == NativeKind::Package && r.reference == target.main_package
                    })
                })
                .map(|r| display_name(&r.name))
                .unwrap_or_default();
            let summary = format!(
                "{} {package} · {} {} · {} {}",
                self.tr("恢复为", "Restore"),
                target.skills.len(),
                self.tr("个技能", "skills"),
                target.extensions.len(),
                self.tr("个扩展", "extensions")
            );
            let impact = self.tr(
                "将替换本会话的主包、技能、扩展、工具策略和指引。模型、思考等级及其他会话保持不变。",
                "Replaces this session’s package, skills, extensions, tool policy and instructions. Model, thinking level and other sessions stay unchanged.",
            );
            let cancel = self
                .configuration_button("cancel-restore", self.tr("取消恢复", "Cancel restore"))
                .on_click(cx.listener(|shell, _, _, cx| {
                    if let Some(Editor::Session(f)) = &mut shell.resource_settings.editor {
                        f.capabilities.confirming = false;
                        cx.notify();
                    }
                }));
            let confirm = self
                .resource_confirm_button(
                    "confirm-restore",
                    self.tr("确认恢复", "Confirm restore"),
                    true,
                )
                .on_click(
                    cx.listener(|shell, _, window, cx| shell.restore_session_defaults(window, cx)),
                );
            return body
                .child(self.text(summary, 13., palette.text))
                .child(self.text(impact, 12., palette.muted))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(cancel)
                        .child(confirm),
                );
        }
        body.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(
                    self.resource_confirm_button(
                        "manage-capabilities",
                        self.tr("管理能力", "Manage capabilities"),
                        true,
                    )
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.show_capability_overview(false, window, cx)
                    })),
                )
                .child(
                    self.configuration_button(
                        "restore-project-resources",
                        self.tr("恢复项目默认", "Restore project defaults"),
                    )
                    .when(blocked.is_some(), |b| b.opacity(0.5).tab_stop(false))
                    .when(blocked.is_none(), |b| {
                        b.on_click(cx.listener(|shell, _, _, cx| {
                            if let Some(Editor::Session(f)) = &mut shell.resource_settings.editor {
                                f.capabilities.confirming = true;
                                cx.notify();
                            }
                        }))
                    }),
                ),
        )
        .when_some(blocked, |body, reason| {
            body.child(self.text(reason, 12., palette.muted))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use work_core::api::NativeTools;

    fn session() -> NativeSessionResources {
        serde_json::from_value(json!({
            "configuration": {
                "revision": 4,
                "desired": {
                    "mainPackage": {"reference":"dev","identity":"dev"},
                    "packageInstructions": [], "skills": [{"reference":"writer","identity":"writer"}],
                    "extensions": [], "tools": {"mode":"default"}, "supplementaryInstructions":""
                },
                "historicalObservation":{"modelEffectiveTools":["outdated"]}
            },
            "operations": [], "readiness":"closed"
        })).unwrap()
    }

    #[test]
    fn choices_require_fresh_verified_state_and_track_pending_removals() {
        let state = &mut session();
        let skill = |s: &NativeSessionResources, selected| {
            choice_state(Some(s), NativeKind::Skill, "writer", selected)
        };
        assert_eq!(
            choice_state(Some(state), NativeKind::Extension, "reader", false),
            ChoiceState::Installed
        );
        assert_eq!(
            choice_state(Some(state), NativeKind::Extension, "reader", true),
            ChoiceState::Pending
        );
        assert_eq!(skill(state, true), ChoiceState::Selected);
        state.readiness = NativeReadiness::Verified;
        assert_eq!(skill(state, true), ChoiceState::Selected);
        state.actual = Some(json!({"loadedSkills":[{"name":"writer"}]}));
        assert_eq!(skill(state, true), ChoiceState::Applied);
        assert_eq!(skill(state, false), ChoiceState::Pending);
        state.readiness = NativeReadiness::Blocked;
        assert_eq!(skill(state, true), ChoiceState::Selected);
    }

    #[test]
    fn tools_exclude_historical_and_registered_only_entries() {
        let mut state = session();
        assert_eq!(effective_tools(Some(&state), None), None);
        let active = [json!("read")];
        assert_eq!(
            effective_tools(Some(&state), Some(&active)),
            Some(active.as_slice())
        );
        state.actual = Some(json!({"registeredTools":["read","write"],"modelEffectiveTools":[]}));
        assert_eq!(
            effective_tools(Some(&state), Some(&active)),
            Some([].as_slice())
        );
        state.actual =
            Some(json!({"registeredTools":["read","write"],"modelEffectiveTools":["read"]}));
        assert_eq!(effective_tools(Some(&state), None), Some(active.as_slice()));
    }

    #[test]
    fn loaded_skills_distinguish_model_visibility_without_showing_paths() {
        let skills = [
            json!({"name":"one","modelVisible":true,"path":"/private/one"}),
            json!({"name":"two","modelVisible":false}),
        ];
        assert_eq!(visible_skills(&skills), Some(1));
        assert_eq!(visible_skills(&[json!({"name":"legacy"})]), None);
        assert_eq!(capability_names(&skills, "name"), "one · two");
    }

    #[test]
    fn restore_requires_unchanged_project_defaults_and_uses_session_revision() {
        let selection = NativeSelection {
            main_package: "dev".into(),
            skills: vec!["reviewer".into()],
            extensions: vec!["helper".into()],
            tools: NativeTools::Only {
                names: vec!["read".into()],
            },
            supplementary_instructions: "Project guide".into(),
            ..empty_selection()
        };
        let defaults = NativeProjectResources {
            revision: 8,
            selection: Some(selection.clone()),
            diagnostic: None,
        };
        assert!(restore_matches(&defaults, Some(&defaults)));
        assert!(!restore_matches(&defaults, None));
        let mut observed = defaults.clone();
        observed.revision += 1;
        assert!(!restore_matches(&defaults, Some(&observed)));
        observed.revision -= 1;
        observed.selection = None;
        assert!(!restore_matches(&defaults, Some(&observed)));
        assert!(!restore_matches(&observed, Some(&observed)));
        let mut invalid = defaults.clone();
        invalid.diagnostic = Some("missing".into());
        assert!(!restore_matches(&invalid, Some(&invalid)));
        let request = session_request(
            &session(),
            default_selection(Some(&defaults)).unwrap().clone(),
        );
        assert_eq!(request.expected_revision, 4);
        assert_eq!(request.target, selection);
        assert_eq!(defaults.revision, 8);
        let body = serde_json::to_value(request).unwrap();
        assert!(body["target"].get("model").is_none());
        assert!(body["target"].get("thinkingLevel").is_none());
    }
}
