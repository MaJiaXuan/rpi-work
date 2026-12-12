//! Resource selection for projects and existing conversations.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    Context, Div, FocusHandle, FontWeight, PathPromptOptions, Stateful, Task, Window, div, point,
    prelude::*, px,
};
use rpi_extcore::reply::ReplyKind;
use work_client::{ClientError, LocalError};
use work_core::api::{
    NativeApply, NativeCatalog, NativeKind, NativeOperationStatus, NativeProjectResources,
    NativeReadiness, NativeReference, NativeResource, NativeScope, NativeSelection,
    NativeSessionResources, SessionActivity,
};
use work_viewmodel::resources::catalog::display_name;

use super::{ProjectTarget, Shell};
use crate::data::{AbortRead, ProjectResourceWrite, ResourceManagement, SessionResourceWrite};
use crate::icons::icon;

#[path = "session_capabilities.rs"]
mod capabilities;

#[derive(Default)]
pub(super) struct Activity {
    drafts: HashMap<EditTarget, (u64, NativeSelection)>,
    pending: HashMap<(String, String), Task<()>>,
    importing: Option<Task<()>>,
    uncertain: HashMap<(String, String), NativeApply>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct EditTarget {
    pub(super) project: ProjectTarget,
    pub(super) session: Option<String>,
}

impl EditTarget {
    pub(super) fn accepts_install(&self, node: &str, project: Option<&str>) -> bool {
        self.project.node == node && project.is_none_or(|id| id == self.project.project)
    }

    pub(super) fn label(&self, shell: &Shell) -> Option<String> {
        if self.project.node != shell.navigation_node_key() {
            return None;
        }
        let project = shell
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == self.project.project && !p.removed)?;
        match &self.session {
            None => Some(format!(
                "{} · {}",
                project.name,
                shell.tr("项目默认", "Project defaults")
            )),
            Some(id) => {
                let session = shell
                    .snapshot
                    .sessions
                    .iter()
                    .find(|s| &s.id == id && s.project_id == project.id && s.visible())?;
                Some(format!(
                    "{} / {}",
                    project.name,
                    shell.session_title(session)
                ))
            }
        }
    }
}

impl Activity {
    fn take_draft(
        &mut self,
        target: &EditTarget,
        revision: u64,
    ) -> Result<Option<NativeSelection>, ()> {
        match self.drafts.remove(target) {
            Some((expected, draft)) if expected == revision => Ok(Some(draft)),
            Some(_) => Err(()),
            None => Ok(None),
        }
    }
}

pub(super) enum Editor {
    Project(Box<ProjectDefaults>),
    Session(Box<Form>),
}

impl Editor {
    fn key(&self) -> EditTarget {
        EditTarget {
            project: self.target().clone(),
            session: self.session().map(|f| f.session.clone()),
        }
    }

    fn baseline(&self) -> Option<(u64, NativeSelection)> {
        match self {
            Self::Project(f) => {
                let saved = f.saved.as_ref()?;
                Some((
                    saved.revision,
                    saved.selection.clone().unwrap_or_else(empty_selection),
                ))
            }
            Self::Session(f) => {
                let state = f.baseline.as_ref()?;
                Some((revision(state), saved_selection(state)?))
            }
        }
    }

    fn draft_mut(&mut self) -> &mut NativeSelection {
        match self {
            Self::Project(f) => &mut f.draft,
            Self::Session(f) => &mut f.draft,
        }
    }
    fn set_notice(&mut self, message: String) {
        match self {
            Self::Project(f) => f.notice = Some((false, message)),
            Self::Session(f) => f.notice = Some((false, message)),
        }
    }

    pub(super) fn target(&self) -> &ProjectTarget {
        match self {
            Self::Project(form) => &form.target,
            Self::Session(form) => &form.target,
        }
    }

    pub(super) fn session(&self) -> Option<&Form> {
        match self {
            Self::Session(form) => Some(form),
            Self::Project(_) => None,
        }
    }

    fn session_mut(&mut self) -> Option<&mut Form> {
        match self {
            Self::Session(form) => Some(form),
            Self::Project(_) => None,
        }
    }
}

pub(super) struct ProjectDefaults {
    pub(super) target: ProjectTarget,
    pending: Option<Task<()>>,
    saved: Option<NativeProjectResources>,
    draft_revision: Option<u64>,
    kind: NativeKind,
    draft: NativeSelection,
    notice: Option<(bool, String)>,
}

impl ProjectDefaults {
    fn new(target: ProjectTarget) -> Self {
        Self {
            target,
            pending: None,
            saved: None,
            draft_revision: None,
            kind: NativeKind::Package,
            draft: empty_selection(),
            notice: None,
        }
    }

    fn accept(&mut self, saved: Option<NativeProjectResources>, reset_draft: bool) {
        if let Some(state) = &saved {
            if reset_draft || self.draft_revision != Some(state.revision) {
                self.draft = state.selection.clone().unwrap_or_else(empty_selection);
            }
            self.draft_revision = Some(state.revision);
        }
        // A failed read blocks saving but keeps the draft's revision for retry.
        self.saved = saved;
    }
}

pub(super) struct Form {
    capabilities: capabilities::Overview,
    target: ProjectTarget,
    session: String,
    name: String,
    back: FocusHandle,
    kind: NativeKind,
    pending: Option<Task<()>>,
    baseline: Option<NativeSessionResources>,
    readback_failed: bool,
    draft: NativeSelection,
    notice: Option<(bool, String)>,
    import_status: Option<(bool, String)>,
}

impl Form {
    fn key(&self) -> (String, String) {
        (self.target.node.clone(), self.session.clone())
    }

    pub(super) fn focus_back(&self, window: &mut Window) {
        self.back.focus(window);
    }

    fn accept(&mut self, state: NativeSessionResources, reset_draft: bool) {
        if reset_draft
            || self.baseline.as_ref().is_none_or(|previous| {
                revision(previous) != revision(&state) || !self.changed(previous)
            })
        {
            self.draft = saved_selection(&state).unwrap_or_else(empty_selection);
        }
        self.baseline = Some(state);
        self.readback_failed = false;
    }

    fn changed(&self, baseline: &NativeSessionResources) -> bool {
        saved_selection(baseline).is_some_and(|saved| saved != self.draft)
    }
}

fn revision(state: &NativeSessionResources) -> u64 {
    state
        .configuration
        .as_ref()
        .map_or(0, |saved| saved.revision)
}

fn saved_selection(state: &NativeSessionResources) -> Option<NativeSelection> {
    let Some(saved) = &state.configuration else {
        return Some(empty_selection());
    };
    let desired = &saved.desired;
    // Unresolved identities stay visible and prevent saving until explicitly replaced or removed.
    let reference = |entry: &NativeReference| {
        entry
            .reference
            .clone()
            .unwrap_or_else(|| format!("unresolved:{}", entry.identity))
    };
    Some(NativeSelection {
        main_package: desired
            .main_package
            .as_ref()
            .map_or_else(String::new, reference),
        package_instructions: desired.package_instructions.clone(),
        skills: desired.skills.iter().map(reference).collect(),
        extensions: desired.extensions.iter().map(reference).collect(),
        tools: desired.tools.clone(),
        supplementary_instructions: desired.supplementary_instructions.clone()?,
    })
}

fn settled_request(state: &NativeSessionResources, request: &NativeApply) -> bool {
    revision(state) > request.expected_revision
        || state.operations.iter().any(|op| {
            op.operation_id == request.operation_id && op.status != NativeOperationStatus::Pending
        })
}

fn applied_request(state: &NativeSessionResources, request: &NativeApply) -> bool {
    request.expected_revision.checked_add(1) == Some(revision(state))
        && saved_selection(state).as_ref() == Some(&request.target)
        && state.operations.iter().any(|op| {
            op.operation_id == request.operation_id
                && op.status == NativeOperationStatus::Applied
                && op.expected_revision == request.expected_revision
                && op.result_revision == Some(revision(state))
        })
}

fn session_request(base: &NativeSessionResources, target: NativeSelection) -> NativeApply {
    NativeApply {
        expected_revision: revision(base),
        operation_id: resource_operation_id(),
        target,
        supersedes_operation_id: base
            .operations
            .last()
            .filter(|operation| operation.status == NativeOperationStatus::Blocked)
            .map(|operation| operation.operation_id.clone()),
    }
}

fn empty_selection() -> NativeSelection {
    NativeSelection::empty()
}

const RESOURCE_KINDS: [NativeKind; 3] = [
    NativeKind::Package,
    NativeKind::Skill,
    NativeKind::Extension,
];

fn selected_references(selection: &NativeSelection, kind: NativeKind) -> &[String] {
    match kind {
        NativeKind::Package => std::slice::from_ref(&selection.main_package),
        NativeKind::Skill => &selection.skills,
        NativeKind::Extension => &selection.extensions,
    }
}

fn choose_resource(
    draft: &mut NativeSelection,
    saved: Option<&NativeSelection>,
    kind: NativeKind,
    reference: &str,
) {
    let references = match kind {
        NativeKind::Package => {
            draft.main_package = reference.to_owned();
            draft.package_instructions = saved
                .filter(|base| base.main_package == reference)
                .map_or_else(Vec::new, |base| base.package_instructions.clone());
            return;
        }
        NativeKind::Skill => &mut draft.skills,
        NativeKind::Extension => &mut draft.extensions,
    };
    if let Some(index) = references.iter().position(|value| value == reference) {
        references.remove(index);
    } else {
        references.push(reference.to_owned());
    }
}

fn selection_available(catalog: &NativeCatalog, selection: &NativeSelection) -> bool {
    RESOURCE_KINDS.into_iter().all(|kind| {
        selected_references(selection, kind)
            .iter()
            .all(|reference| available(catalog, kind, reference))
    })
}

fn resource_operation_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "gpui-{}-{now}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn confirmed_project_selection(state: &NativeProjectResources, request: &NativeApply) -> bool {
    request.expected_revision.checked_add(1) == Some(state.revision)
        && state.selection.as_ref()
            == Some(&request.target).filter(|target| **target != NativeSelection::empty())
}

fn project_defaults_unsupported(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Unsupported { .. }
            | ClientError::Local(
                LocalError::Unsupported(_)
                    | LocalError::Service {
                        kind: ReplyKind::Unsupported,
                        ..
                    }
            )
    ) || matches!(error, ClientError::Api { status, .. } if matches!(status.as_u16(), 404 | 405 | 501))
}

fn project_defaults_conflict(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Local(LocalError::Service {
            kind: ReplyKind::Conflict,
            ..
        })
    ) || matches!(error, ClientError::Api { status, .. } if status.as_u16() == 409)
}

fn selectable(resource: &NativeResource) -> bool {
    let facts = &resource.facts;
    facts["installed"] == true
        && facts["ownership"] == "resource"
        && facts["recordedDigest"]
            .as_str()
            .is_some_and(|digest| facts["observed"]["sha256"] == digest)
        && match resource.kind {
            NativeKind::Package => facts["selectable"]["main_package"].is_object(),
            NativeKind::Skill => facts["selectable"]["skills"][0].is_string(),
            NativeKind::Extension => facts["selectable"]["extensions"][0].is_string(),
        }
}

fn available(catalog: &NativeCatalog, kind: NativeKind, reference: &str) -> bool {
    catalog
        .resources
        .iter()
        .any(|entry| entry.kind == kind && entry.reference == reference && selectable(entry))
}

fn rejected(error: &ClientError) -> bool {
    match error {
        ClientError::Unsupported { .. }
        | ClientError::Local(
            LocalError::InvalidInput(_) | LocalError::NotFound(_) | LocalError::Unsupported(_),
        ) => true,
        ClientError::Api { status, .. } => {
            matches!(status.as_u16(), 400 | 401 | 403 | 404 | 409 | 413 | 422)
        }
        ClientError::Local(LocalError::Service { kind, .. }) => matches!(
            kind,
            ReplyKind::InvalidInput
                | ReplyKind::AccessDenied
                | ReplyKind::Conflict
                | ReplyKind::NotFound
                | ReplyKind::Unsupported
                | ReplyKind::LimitExceeded
        ),
        _ => false,
    }
}

impl Shell {
    pub(in crate::shell) fn enable_quick_resources(&mut self) {
        self.resource_settings.quick = self.resource_settings.editor.is_some();
    }

    pub(in crate::shell) fn quick_resources_open(&self) -> bool {
        self.resource_settings.quick && self.resource_settings.editor.is_some()
    }

    pub(super) fn resume_resource_editor(
        &mut self,
        key: EditTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key.label(self).is_none() {
            return;
        }
        self.open_project_resource_settings(window, cx);
        if let Some(id) = key.session {
            self.open_session_resource_configuration(&id, window, cx);
        } else {
            self.open_project_resource_form(&key.project.project, window, cx);
        }
        self.enable_quick_resources();
    }

    pub(super) fn remember_resource_choices(&mut self) {
        let panel = &mut self.resource_settings;
        let Some(editor) = panel.editor.as_mut() else {
            return;
        };
        let Some((rev, saved)) = editor.baseline() else {
            return;
        };
        let key = editor.key();
        if *editor.draft_mut() != saved {
            panel
                .configuration
                .drafts
                .insert(key, (rev, editor.draft_mut().clone()));
        } else {
            panel.configuration.drafts.remove(&key);
        }
    }

    pub(super) fn restore_resource_choices(&mut self) {
        let stale = self.tr(
            "配置已变化，已读取最新选择。请重新核对。",
            "Configuration changed. Review the latest selection.",
        );
        let missing = self.tr(
            "此资源暂不可选。请检查安装范围和资源类型。",
            "Resource unavailable. Check its scope and type.",
        );
        let panel = &mut self.resource_settings;
        let Some(editor) = panel.editor.as_mut() else {
            return;
        };
        let Some((rev, saved)) = editor.baseline() else {
            return;
        };
        match panel.configuration.take_draft(&editor.key(), rev) {
            Ok(Some(draft)) => *editor.draft_mut() = draft,
            Err(()) => editor.set_notice(stale.to_owned()),
            Ok(None) => {}
        }
        let Some(Ok(catalog)) = &panel.catalog else {
            return;
        };
        if let Some(choice) = panel.suggested.take() {
            if let Some(resource) = choice.resolve(catalog).filter(|entry| selectable(entry)) {
                let draft = editor.draft_mut();
                if !selected_references(draft, resource.kind).contains(&resource.reference) {
                    choose_resource(draft, Some(&saved), resource.kind, &resource.reference);
                }
            } else {
                editor.set_notice(missing.to_owned());
            }
        }
    }

    fn discover_resources(
        &mut self,
        kind: NativeKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = &self.resource_settings.editor else {
            return;
        };
        let key = editor.key();
        self.close_resource_catalog();
        self.resource_settings.browsing_for = Some(key);
        self.resource_tab = Some(match kind {
            NativeKind::Package => super::ResourceTab::Packages,
            NativeKind::Skill => super::ResourceTab::Skills,
            NativeKind::Extension => super::ResourceTab::Extensions,
        });
        self.open_discovery_settings(window, cx);
        self.set_portal_mode(true, cx);
    }

    fn configuration_catalog(&self) -> Option<&NativeCatalog> {
        self.resource_settings.catalog.as_ref()?.as_ref().ok()
    }

    pub(super) fn resource_configuration_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        self.resource_project_target()?;
        Some(
            self.catalog_action_button(
                "project-resource-configuration",
                self.tr("资源配置", "Resource Configuration"),
                "settings",
                true,
            )
            .on_click(cx.listener(|shell, _, window, cx| {
                if shell.resource_search.buffer.is_committed() {
                    shell.open_project_resource_settings(window, cx);
                }
            })),
        )
    }

    pub(in crate::shell) fn open_project_resource_configuration(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.node.is_none()
            || !self.navigation_keyboard_enabled()
            || self.composer_is_marked()
            || self.snapshot.projects.get(index).is_none()
        {
            return;
        }
        let project = self.snapshot.projects[index].id.clone();
        self.open_project_resource_settings(window, cx);
        self.open_project_resource_form(&project, window, cx);
        self.enable_quick_resources();
    }

    pub(super) fn open_project_resource_form(
        &mut self,
        project: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.node.is_none()
            || !self
                .snapshot
                .projects
                .iter()
                .any(|entry| entry.id == project)
        {
            return;
        }
        let target = ProjectTarget {
            node: self.navigation_node_key(),
            project: project.to_owned(),
        };
        self.resource_settings.editor =
            Some(Editor::Project(Box::new(ProjectDefaults::new(target))));
        self.begin_resource_edit(window, cx);
        self.read_project_resource_defaults(cx);
    }

    fn begin_resource_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resource_settings.pending = None;
        self.resource_settings
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        self.focus_settings_title(window);
        self.read_resource_catalog(cx);
    }

    fn read_project_resource_defaults(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.resource_settings;
        let (Some(node), Some(Editor::Project(form))) = (&self.node, &mut panel.editor) else {
            return;
        };
        if form.pending.is_some() || panel.project_default_writes.contains_key(&form.target) {
            return;
        }
        let target = form.target.clone();
        let read = node.read_project_resources(target.project.clone());
        let cancel = AbortRead(read.abort_handle());
        form.notice = None;
        form.pending = Some(cx.spawn(async move |this, cx| {
            let _cancel = cancel;
            let result = read.await;
            let _ =
                this.update(cx, |shell, cx| {
                    if shell.resource_project_target().as_ref() != Some(&target) {
                        return;
                    }
                    let (saved, notice) = match result {
                    Ok(Ok(saved)) => (Some(saved), None),
                    Ok(Err(error)) if project_defaults_unsupported(&error) => (
                        None,
                        Some(shell.tr(
                            "当前节点不支持项目资源配置。",
                            "This node does not support project resource configuration.",
                        ).to_owned()),
                    ),
                    Ok(Err(error)) => (None, Some(error.to_string())),
                    Err(error) => (None, Some(error.to_string())),
                };
                    if let Some(Editor::Project(form)) = shell.resource_settings.editor.as_mut() {
                        form.pending = None;
                        form.accept(saved, false);
                        form.notice = notice.map(|notice| (false, notice));
                        shell.restore_resource_choices();
                        cx.notify();
                    }
                });
        }));
        cx.notify();
    }

    fn project_resource_save_block(&self, form: &ProjectDefaults) -> Option<&'static str> {
        if form.pending.is_some()
            || self.resource_project_target().as_ref() != Some(&form.target)
            || self
                .resource_settings
                .project_default_writes
                .contains_key(&form.target)
            || self.resource_install_in_progress()
        {
            return Some(self.tr(
                "请等待资源操作完成。",
                "Wait for the resource operation to finish.",
            ));
        }
        let Some(saved) = &form.saved else {
            return Some(self.tr(
                "刷新并读取项目默认配置后即可保存。",
                "Reload the project defaults before saving.",
            ));
        };
        if saved.selection.as_ref() == Some(&form.draft)
            || (saved.selection.is_none() && form.draft == NativeSelection::empty())
        {
            return Some(self.unchanged_resource_selection());
        }
        if form.draft == NativeSelection::empty() {
            return None;
        }
        self.selection_save_block(self.configuration_catalog(), &form.draft)
    }

    fn save_project_resources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(Editor::Project(form)), Some(node)) =
            (&self.resource_settings.editor, &self.node)
        else {
            return;
        };
        if self.project_resource_save_block(form).is_some() {
            return;
        }
        let Some(saved) = &form.saved else {
            return;
        };
        let request = NativeApply {
            expected_revision: saved.revision,
            operation_id: resource_operation_id(),
            target: form.draft.clone(),
            supersedes_operation_id: None,
        };
        let target = form.target.clone();
        let write = node.write_project_resources(target.project.clone(), request.clone());
        self.focus_settings_title(window);
        self.resource_settings.project_default_writes.insert(
            target.clone(),
            cx.spawn_in(window, async move |this, cx| {
                let result = write.await.ok();
                let _ = cx.update(|window, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        shell.finish_project_resource_save(&target, &request, result, window, cx);
                    });
                });
            }),
        );
        cx.notify();
    }

    fn finish_project_resource_save(
        &mut self,
        target: &ProjectTarget,
        request: &NativeApply,
        result: Option<ProjectResourceWrite>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resource_settings.project_default_writes.remove(target);
        if self.navigation_node_key() != target.node {
            return;
        }
        let observed = result.as_ref().and_then(|write| write.observed.as_ref());
        let error = result
            .as_ref()
            .and_then(|write| write.receipt.as_ref().err());
        let confirmed = observed.is_some_and(|state| confirmed_project_selection(state, request));
        if confirmed
            && let Some(receipt) = result
                .as_ref()
                .and_then(|write| write.receipt.as_ref().ok())
            && let Some(project) = self
                .snapshot
                .projects
                .iter_mut()
                .find(|project| project.id == target.project && !project.removed)
        {
            project
                .package_appearance
                .clone_from(&receipt.package_appearance);
        }
        let conflict = error.is_some_and(project_defaults_conflict)
            || observed.is_some_and(|state| state.revision != request.expected_revision);
        let message = if confirmed && request.target == NativeSelection::empty() {
            self.tr("已清除项目默认配置。", "Project defaults cleared.")
                .to_owned()
        } else if confirmed {
            self.tr(
                "项目资源配置已保存。",
                "Project resource configuration saved.",
            )
            .to_owned()
        } else if conflict && observed.is_some() {
            self.tr(
                "保存发生冲突。已读取节点上的最新配置，请重新选择。",
                "The save conflicted with another change. The latest node settings are shown. Choose again.",
            ).to_owned()
        } else if let Some(error) = error.filter(|error| observed.is_some() && rejected(error)) {
            error.to_string()
        } else {
            self.tr(
                "无法确认保存结果。请刷新后查看节点上的配置。",
                "The save could not be confirmed. Reload to check the node's settings.",
            )
            .to_owned()
        };
        if let Some(Editor::Project(form)) = &mut self.resource_settings.editor
            && &form.target == target
        {
            form.accept(
                result.and_then(|write| write.observed),
                confirmed || conflict,
            );
            if confirmed && self.resource_settings.quick {
                self.close_settings(window, cx);
                self.show_workbench_notice(message, std::time::Duration::from_secs(3), cx);
            } else {
                form.notice = Some((confirmed, message));
            }
        }
        cx.notify();
    }

    pub(super) fn project_resource_form(
        &self,
        form: &ProjectDefaults,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let name = self.resource_editor_project_name(&form.target);
        let saving = self
            .resource_settings
            .project_default_writes
            .contains_key(&form.target);
        let busy = saving || form.pending.is_some() || self.resource_settings.pending.is_some();
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(self.resource_editor_toolbar(
                !busy,
                |shell, _, window, cx| {
                    shell.focus_settings_title(window);
                    shell.read_project_resource_defaults(cx);
                    shell.read_resource_catalog(cx);
                },
                cx,
            ))
            .child(self.resource_editor_heading(
                self.tr("项目默认资源", "Project Default Resources"),
                name,
                self.tr(
                    "用于该项目中新建的会话。",
                    "Used by new conversations in this project.",
                ),
            ));
        if busy {
            return body.child(self.text(
                if saving {
                    self.tr(
                        "正在保存并核对项目资源…",
                        "Saving and checking project resources…",
                    )
                } else {
                    self.tr("正在读取项目资源…", "Loading project resources…")
                },
                13.0,
                palette.muted,
            ));
        }
        let body = body.when_some(form.notice.as_ref(), |body, (success, message)| {
            body.child(self.text(
                message.clone(),
                13.0,
                if *success {
                    palette.success
                } else {
                    palette.danger
                },
            ))
        });
        let Some(saved) = &form.saved else {
            return body.child(self.text(
                self.tr(
                    "无法读取项目配置或节点目录。",
                    "Could not load project resources or the node catalog.",
                ),
                13.0,
                palette.danger,
            ));
        };
        let save_block = self.project_resource_save_block(form);
        let can_save = save_block.is_none();
        let clearing = form.draft == NativeSelection::empty() && saved.selection.is_some();
        let catalog = self.configuration_catalog();
        body.when_some(saved.diagnostic.as_ref(), |body, error| {
            body.child(self.text(error.clone(), 13.0, palette.danger))
        })
        .when_some(catalog, |body, catalog| {
            if self.quick_resources_open() {
                body.child(self.quick_resource_choices(catalog, &form.draft, cx))
            } else {
                body.child(self.configuration_kind_tabs(form.kind, &form.draft, cx))
                    .child(self.configuration_choices(catalog, form.kind, &form.draft, cx))
            }
        })
        .when(catalog.is_none(), |body| {
            body.child(self.text(
                self.tr(
                    "无法读取节点资源目录。",
                    "Could not load the node resource catalog.",
                ),
                13.0,
                palette.danger,
            ))
        })
        .when(clearing, |body| {
            body.child(self.text(
                self.tr(
                    "保存后，新建会话将使用节点默认资源。",
                    "After saving, new conversations will use the node defaults.",
                ),
                13.0,
                palette.muted,
            ))
        })
        .when_some(save_block, |body, reason| {
            body.child(self.text(reason, 13.0, palette.muted))
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap_2()
                .when(
                    !self.quick_resources_open()
                        && saved.selection.is_some()
                        && !clearing
                        && !self.resource_install_in_progress(),
                    |actions| {
                        actions.child(
                            self.configuration_button(
                                "clear-project-resources",
                                self.tr("清除项目默认配置", "Clear Project Defaults"),
                            )
                            .on_click(cx.listener(
                                |shell, _, _, cx| {
                                    if let Some(Editor::Project(form)) =
                                        &mut shell.resource_settings.editor
                                    {
                                        form.draft = NativeSelection::empty();
                                        form.notice = None;
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                    },
                )
                .child(
                    self.resource_confirm_button(
                        "save-project-resources",
                        self.tr("保存项目配置", "Save Project Resources"),
                        can_save,
                    )
                    .when(can_save, |button| {
                        button.on_click(cx.listener(|shell, _, window, cx| {
                            shell.save_project_resources(window, cx);
                        }))
                    }),
                ),
        )
    }

    pub(super) fn resource_session_list(&self, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        if self.node.is_none() || self.snapshot.registered_projects().next().is_none() {
            let label = if self.node.is_none() {
                self.tr(
                    "连接节点后可查看项目和会话。",
                    "Connect to a node to see its projects and conversations.",
                )
            } else {
                self.tr("当前节点暂无项目。", "This node has no projects yet.")
            };
            return div().child(self.text(label, 13.0, palette.muted));
        }
        let mut sessions: HashMap<&str, Vec<_>> = HashMap::new();
        for session in self
            .snapshot
            .sessions
            .iter()
            .filter(|session| session.visible())
        {
            sessions
                .entry(&session.project_id)
                .or_default()
                .push(session);
        }
        let node = self.navigation_node_key();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(self.snapshot.registered_projects().map(|(_, project)| {
                let id = project.id.clone();
                let mut conversations = sessions.remove(id.as_str()).unwrap_or_default();
                let target = ProjectTarget {
                    node: node.clone(),
                    project: id.clone(),
                };
                let expanded = self
                    .resource_settings
                    .expanded_configuration_projects
                    .contains(&target);
                let heading = self.resource_project_heading(
                    &project.name,
                    conversations.len(),
                    expanded,
                    target,
                    cx,
                );
                if expanded {
                    conversations.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
                } else {
                    conversations.clear();
                }
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(palette.line)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .child(heading)
                            .child(
                                self.resource_target_button(
                                    gpui::SharedString::from(format!("project-config-{id}")),
                                    self.tr("项目默认配置", "Project Defaults"),
                                )
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        shell.open_project_resource_form(&id, window, cx)
                                    },
                                )),
                            ),
                    )
                    .children(conversations.into_iter().map(|session| {
                        let id = session.id.clone();
                        let title = if session.title.is_empty() {
                            self.tr("未命名会话", "Untitled conversation").to_owned()
                        } else {
                            session.title.clone()
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .pl_8()
                            .pr_3()
                            .py_1()
                            .border_t_1()
                            .border_color(palette.line)
                            .child(
                                self.text(title, 13.0, palette.text)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(
                                self.resource_target_button(
                                    gpui::SharedString::from(format!("session-config-{id}")),
                                    self.tr("会话配置", "Conversation Settings"),
                                )
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        shell.open_session_resource_configuration(&id, window, cx)
                                    },
                                )),
                            )
                    }))
            }))
    }

    fn resource_project_heading(
        &self,
        name: &str,
        count: usize,
        expanded: bool,
        target: ProjectTarget,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let palette = self.palette;
        let caption = match count {
            0 => self.tr("暂无会话", "No conversations yet").to_owned(),
            1 => self.tr("1 条会话", "1 conversation").to_owned(),
            count => format!("{count}{}", self.tr(" 条会话", " conversations")),
        };
        let heading = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .when(count > 0, |heading| {
                heading.child(
                    icon(
                        if expanded {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.0,
                        palette.muted,
                    )
                    .flex_none(),
                )
            })
            .child(icon("folder", 16.0, palette.muted).flex_none())
            .child(
                self.text(name.to_owned(), 15.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(self.text(caption, 12.0, palette.muted).flex_none());
        if count == 0 {
            return heading.pl(px(28.0)).pr_2().into_any_element();
        }
        self.button(
            gpui::SharedString::from(format!("resource-project-{}", target.project)),
            "",
        )
        .flex_1()
        .min_w_0()
        .h(px(36.0))
        .tab_index(0)
        .focus(|button| button.bg(palette.hover))
        .child(heading)
        .on_click(cx.listener(move |shell, _, _, cx| {
            let projects = &mut shell.resource_settings.expanded_configuration_projects;
            if !projects.remove(&target) {
                projects.insert(target.clone());
            }
            cx.notify();
        }))
        .into_any_element()
    }

    fn resource_target_button(&self, id: impl Into<gpui::ElementId>, label: &str) -> Stateful<Div> {
        self.configuration_button(id, "")
            .flex_none()
            .gap_1()
            .child(icon("settings", 14.0, self.palette.muted))
            .child(self.text(label.to_owned(), 13.0, self.palette.text))
    }

    pub(in crate::shell) fn open_quick_session_resources(
        &mut self,
        session: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_project_resource_settings(window, cx);
        if self.settings.open {
            self.open_session_resource_configuration(session, window, cx);
            self.enable_quick_resources();
        }
    }

    pub(in crate::shell) fn open_session_resource_configuration(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .snapshot
            .sessions
            .iter()
            .find(|session| session.id == id && session.visible())
        else {
            return;
        };
        if self.node.is_none() {
            return;
        }
        let target = ProjectTarget {
            node: self.navigation_node_key(),
            project: session.project_id.clone(),
        };
        self.resource_settings
            .expanded_configuration_projects
            .insert(target.clone());
        self.resource_settings.editor = Some(Editor::Session(Box::new(Form {
            capabilities: Default::default(),
            target,
            session: session.id.clone(),
            name: if session.title.is_empty() {
                self.tr("未命名会话", "Untitled conversation").to_owned()
            } else {
                session.title.clone()
            },
            back: cx.focus_handle().tab_stop(false),
            kind: NativeKind::Package,
            pending: None,
            baseline: None,
            readback_failed: false,
            draft: empty_selection(),
            notice: None,
            import_status: None,
        })));
        self.begin_resource_edit(window, cx);
        self.read_resource_configuration(cx);
    }

    pub(in crate::shell) fn return_to_resource_sessions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.remember_resource_choices();
        self.resource_settings.suggested = None;
        self.resource_settings.quick = false;
        if self.resource_settings.editor.take().is_none() {
            return false;
        }
        self.resource_settings.pending = None;
        self.resource_settings.catalog = None;
        self.resource_settings
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        self.focus_settings_title(window);
        self.resume_resource_uninstall(cx);
        cx.notify();
        true
    }

    fn read_resource_configuration(&mut self, cx: &mut Context<Self>) {
        let node_key = self.navigation_node_key();
        let panel = &mut self.resource_settings;
        let (Some(Editor::Session(form)), Some(node)) = (&mut panel.editor, &self.node) else {
            return;
        };
        let key = form.key();
        if node_key != key.0
            || form.pending.is_some()
            || panel.configuration.pending.contains_key(&key)
            || panel.configuration.importing.is_some()
        {
            cx.notify();
            return;
        }
        let focus = form.back.clone();
        form.capabilities.clear_observation();
        let read = node.read_session_resources(key.1.clone());
        let cancel = AbortRead(read.abort_handle());
        form.pending = Some(cx.spawn(async move |this, cx| {
            let _cancel = cancel;
            let result = read
                .await
                .map_err(|error| error.to_string())
                .and_then(|state| state.map_err(|error| error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                if shell.navigation_node_key() != key.0 {
                    return;
                }
                let saved_notice =
                    shell.tr("会话资源配置已保存。", "Conversation resources saved.");
                let panel = &mut shell.resource_settings;
                let Some(form) = panel
                    .editor
                    .as_mut()
                    .and_then(Editor::session_mut)
                    .filter(|form| form.back == focus)
                else {
                    return;
                };
                form.pending = None;
                let mut rebind = false;
                match result {
                    Ok(state) => {
                        rebind = form.baseline.as_ref().is_some_and(|previous| {
                            previous.generation != state.generation && state.generation.is_some()
                        });
                        let mut confirmed = false;
                        if let Some(request) = panel.configuration.uncertain.get(&key)
                            && settled_request(&state, request)
                        {
                            confirmed = applied_request(&state, request);
                            panel.configuration.uncertain.remove(&key);
                        }
                        rebind |= confirmed;
                        form.accept(state, confirmed);
                        form.notice = confirmed.then(|| (true, saved_notice.to_owned()));
                    }
                    Err(error) => {
                        form.readback_failed = true;
                        form.notice = Some((false, error));
                    }
                }
                shell.restore_resource_choices();
                shell.read_capability_details(cx);
                if rebind {
                    shell.rebind_resource_session(&key.1, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_legacy_resource_session(&mut self, cx: &mut Context<Self>) {
        let (Some(Editor::Session(form)), Some(node)) =
            (&mut self.resource_settings.editor, &self.node)
        else {
            return;
        };
        if form.pending.is_some() {
            return;
        }
        let focus = form.back.clone();
        let open = node.open_resource_session(form.session.clone());
        form.pending = Some(cx.spawn(async move |this, cx| {
            let result = open
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                let Some(form) = shell
                    .resource_settings
                    .editor
                    .as_mut()
                    .and_then(Editor::session_mut)
                    .filter(|form| form.back == focus)
                else {
                    return;
                };
                form.pending = None;
                match result {
                    Ok(_) => shell.read_resource_configuration(cx),
                    Err(error) => form.notice = Some((false, error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn rebind_resource_session(&mut self, id: &str, cx: &mut Context<Self>) {
        self.request_session_catalog_refresh();
        if self
            .session
            .and_then(|index| self.snapshot.sessions.get(index))
            .is_some_and(|session| session.id == id)
        {
            self.rebind_session(cx);
        }
    }

    fn session_resource_write_block(&self, form: &Form) -> Option<&'static str> {
        let activity = &self.resource_settings.configuration;
        if form.pending.is_some()
            || activity.pending.contains_key(&form.key())
            || activity.importing.is_some()
            || self.resource_install_in_progress()
        {
            return Some(self.tr(
                "请等待资源操作完成。",
                "Wait for the resource operation to finish.",
            ));
        }
        let activity = self
            .snapshot
            .sessions
            .iter()
            .enumerate()
            .find(|(_, session)| session.id == form.session)
            .and_then(|(index, session)| self.live_session_activity(index).or(session.activity));
        if matches!(
            activity,
            Some(SessionActivity::Running | SessionActivity::AwaitingApproval)
        ) {
            return Some(self.tr(
                "请等会话空闲后再保存。",
                "Wait until the conversation is idle to save.",
            ));
        }
        if !form.readback_failed
            && form
                .baseline
                .as_ref()
                .is_some_and(|base| base.readiness == NativeReadiness::Applying)
        {
            return Some(self.tr(
                "节点正在应用会话资源。请刷新查看结果。",
                "The node is applying conversation resources. Reload to check the result.",
            ));
        }
        None
    }

    fn session_resource_save_block(
        &self,
        form: &Form,
        catalog: Option<&NativeCatalog>,
    ) -> Option<&'static str> {
        if let Some(reason) = self.session_resource_write_block(form) {
            return Some(reason);
        }
        if self
            .resource_settings
            .configuration
            .uncertain
            .contains_key(&form.key())
        {
            return Some(self.tr(
                "上次保存结果待确认。请刷新或重试上次保存。",
                "The previous save is unconfirmed. Reload or retry it.",
            ));
        }
        let Some(base) = form.baseline.as_ref().filter(|_| !form.readback_failed) else {
            return Some(self.tr(
                "刷新并读取会话配置后即可保存。",
                "Reload the conversation configuration before saving.",
            ));
        };
        if saved_selection(base).is_none() {
            return Some(self.tr(
                "节点未能回读会话附加指引，请刷新后再编辑。",
                "The node could not read the supplementary instructions. Reload before editing.",
            ));
        }
        if catalog.is_none() {
            return Some(self.tr(
                "刷新并读取节点资源目录后即可保存。",
                "Reload the node resource catalog before saving.",
            ));
        }
        if !form.changed(base) {
            return Some(self.unchanged_resource_selection());
        }
        self.selection_save_block(catalog, &form.draft)
    }

    fn selection_save_block(
        &self,
        catalog: Option<&NativeCatalog>,
        draft: &NativeSelection,
    ) -> Option<&'static str> {
        if draft.main_package.is_empty() {
            return Some(self.tr("请选择一个主 Package。", "Select a main package."));
        }
        let Some(catalog) = catalog else {
            return Some(self.tr(
                "刷新并读取节点资源目录后即可保存。",
                "Reload the node resource catalog before saving.",
            ));
        };
        if !available(catalog, NativeKind::Package, &draft.main_package) {
            return Some(self.tr(
                "请选择可用的主 Package。",
                "Select an available main package.",
            ));
        }
        if !selection_available(catalog, draft) {
            return Some(self.tr(
                "请在技能或扩展标签中移除不可用的资源。",
                "Remove unavailable resources from the Skills or Extensions tab.",
            ));
        }
        None
    }

    fn save_resource_configuration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Editor::Session(form)) = &self.resource_settings.editor else {
            return;
        };
        if self
            .session_resource_save_block(form, self.configuration_catalog())
            .is_some()
        {
            return;
        }
        let Some(base) = &form.baseline else {
            return;
        };
        self.apply_resource_configuration(session_request(base, form.draft.clone()), window, cx);
    }

    fn apply_resource_configuration(
        &mut self,
        request: NativeApply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &self.resource_settings;
        let (Some(Editor::Session(form)), Some(node)) = (&panel.editor, &self.node) else {
            return;
        };
        let key = form.key();
        if self.navigation_node_key() != key.0 || self.session_resource_write_block(form).is_some()
        {
            return;
        }
        let focus = form.back.clone();
        form.focus_back(window);
        self.resource_settings
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        let write = node.write_session_resources(key.1.clone(), request.clone());
        self.resource_settings.configuration.pending.insert(
            key.clone(),
            cx.spawn_in(window, async move |this, cx| {
                let result = write.await.ok();
                let _ = cx.update(|window, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        shell
                            .finish_session_resource_apply(key, focus, request, result, window, cx);
                    });
                });
            }),
        );
        cx.notify();
    }

    fn finish_session_resource_apply(
        &mut self,
        key: (String, String),
        focus: FocusHandle,
        request: NativeApply,
        result: Option<SessionResourceWrite>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same_node = self.navigation_node_key() == key.0;
        let applied = result
            .as_ref()
            .and_then(|result| result.receipt.as_ref().ok())
            .is_some_and(|receipt| {
                receipt.operation_id == request.operation_id
                    && receipt.status == NativeOperationStatus::Applied
            });
        let confirmed = result
            .as_ref()
            .and_then(|result| result.observed.as_ref())
            .is_some_and(|state| applied_request(state, &request));
        let settled = result
            .as_ref()
            .and_then(|result| result.observed.as_ref())
            .is_some_and(|state| settled_request(state, &request));
        let error = result
            .as_ref()
            .and_then(|result| result.receipt.as_ref().err());
        let uncertain = !settled && !error.is_some_and(rejected);
        let message = if confirmed {
            self.tr("会话资源配置已保存。", "Conversation resources saved.")
                .to_owned()
        } else if let Some(error) = error {
            error.to_string()
        } else if let Some(error) = result
            .as_ref()
            .and_then(|result| result.receipt.as_ref().ok())
            .and_then(|receipt| receipt.error.as_ref())
        {
            error.clone()
        } else {
            self.tr(
                "节点尚未确认本次保存。",
                "The node has not confirmed this save.",
            )
            .to_owned()
        };
        let panel = &mut self.resource_settings;
        panel.configuration.pending.remove(&key);
        panel.configuration.uncertain.remove(&key);
        if uncertain {
            panel.configuration.uncertain.insert(key.clone(), request);
        }
        if same_node
            && let Some(form) = panel
                .editor
                .as_mut()
                .and_then(Editor::session_mut)
                .filter(|form| form.back == focus)
        {
            if let Some(observed) = result.and_then(|result| result.observed) {
                form.accept(observed, confirmed);
            } else {
                form.readback_failed = true;
            }
            if confirmed && panel.quick {
                self.close_settings(window, cx);
                self.show_workbench_notice(message, std::time::Duration::from_secs(3), cx);
            } else {
                form.notice = Some((confirmed, message));
                form.capabilities.clear_observation();
                self.read_capability_details(cx);
            }
        }
        if same_node && (applied || confirmed) {
            self.rebind_resource_session(&key.1, cx);
        }
        if self
            .resource_settings
            .editor
            .as_ref()
            .and_then(Editor::session)
            .is_some_and(|form| {
                form.key() == key
                    && form.back != focus
                    && form.baseline.is_none()
                    && form.pending.is_none()
            })
        {
            self.read_resource_configuration(cx);
        }
        cx.notify();
    }

    fn pick_project_skill(&mut self, directory: bool, cx: &mut Context<Self>) {
        let panel = &self.resource_settings;
        let (Some(Editor::Session(form)), Some(_)) = (&panel.editor, &self.node) else {
            return;
        };
        if panel.configuration.importing.is_some()
            || panel.configuration.pending.contains_key(&form.key())
            || form.pending.is_some()
            || self.resource_install_in_progress()
        {
            return;
        }
        let project = form.target.project.clone();
        let form_focus = form.back.clone();
        let node_key = self.navigation_node_key();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(self.tr("导入到当前项目", "Import into Project").into()),
        });
        self.resource_settings.configuration.importing = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let selection = picker
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| error.to_string())?;
                let Some(path) = selection.and_then(|paths| paths.into_iter().next()) else {
                    return Ok(None);
                };
                let work = this
                    .update(cx, |shell, _| {
                        let same_form = shell
                            .resource_settings
                            .editor
                            .as_ref()
                            .and_then(Editor::session)
                            .is_some_and(|form| form.back == form_focus);
                        if same_form && shell.navigation_node_key() == node_key {
                            shell
                                .node
                                .as_ref()
                                .map(|node| node.import_native_skill(project.clone(), path))
                        } else {
                            None
                        }
                    })
                    .ok()
                    .flatten();
                match work {
                    Some(work) => Ok(Some(work.await.map_err(|error| error.to_string())??)),
                    None => Ok(None),
                }
            }
            .await;
            let _ = this.update(cx, |shell, cx| {
                shell.resource_settings.configuration.importing = None;
                if shell.navigation_node_key() == node_key {
                    shell.finish_project_skill_import(&project, &form_focus, result, cx);
                }
                if shell
                    .resource_settings
                    .editor
                    .as_ref()
                    .and_then(Editor::session)
                    .is_some_and(|form| form.baseline.is_none() && form.pending.is_none())
                {
                    shell.read_resource_configuration(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn finish_project_skill_import(
        &mut self,
        project: &str,
        form_focus: &FocusHandle,
        result: Result<Option<ResourceManagement>, String>,
        cx: &mut Context<Self>,
    ) {
        let mut imported = None;
        let error = match result {
            Ok(Some(result)) => {
                let same_project = self
                    .resource_project_target()
                    .is_some_and(|target| target.project == project);
                let (reference, error) = match result.receipt {
                    Ok(receipt) => {
                        if self.resource_receipt_released_session(&receipt) {
                            self.rebind_session(cx);
                        }
                        let resource = &receipt.observation["data"]["resource"];
                        let entry = result.observed.as_ref().and_then(|catalog| {
                            catalog.resources.iter().find(|entry| {
                                receipt.success
                                    && entry.scope == NativeScope::Project
                                    && entry.kind == NativeKind::Skill
                                    && selectable(entry)
                                    && resource["name"] == entry.name
                                    && resource["recordedDigest"] == entry.facts["recordedDigest"]
                            })
                        });
                        let message = if entry.is_some() {
                            None
                        } else if receipt.success {
                            Some(self.tr("节点已接收技能，但目录回读未确认。请重新读取节点配置。", "The node accepted the skill, but catalog readback failed. Reload the node configuration.").into())
                        } else {
                            Some(
                                receipt.observation["error"]
                                    .as_str()
                                    .filter(|error| !error.is_empty())
                                    .or_else(|| {
                                        (!receipt.diagnostics.trim().is_empty())
                                            .then(|| receipt.diagnostics.trim())
                                    })
                                    .unwrap_or(self.tr(
                                        "节点拒绝导入技能。",
                                        "The node rejected the skill import.",
                                    ))
                                    .to_owned(),
                            )
                        };
                        (entry.map(|entry| entry.reference.clone()), message)
                    }
                    Err(error) => (None, Some(error.to_string())),
                };
                if same_project
                    && self.resource_tab.is_some()
                    && let Some(catalog) = result.observed
                {
                    self.resource_settings.pending = None;
                    self.resource_settings.detail = None;
                    self.accept_resource_catalog(Ok(catalog));
                }
                imported = reference;
                error
            }
            Ok(None) => return,
            Err(error) => Some(error),
        };
        let success = self.tr("技能已导入并选中。", "Skill imported and selected.");
        if let Some(Editor::Session(form)) = &mut self.resource_settings.editor
            && &form.back == form_focus
        {
            if let Some(reference) = imported {
                form.kind = NativeKind::Skill;
                if !form.draft.skills.contains(&reference) {
                    form.draft.skills.push(reference);
                }
                form.import_status = Some((true, success.into()));
            } else if let Some(error) = error {
                form.import_status = Some((false, error));
            }
        }
    }

    pub(super) fn resource_configuration_form(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let activity = &self.resource_settings.configuration;
        let key = form.key();
        let saving = activity.pending.contains_key(&key);
        let busy = form.pending.is_some() || saving || activity.importing.is_some();
        let project = self.resource_editor_project_name(&form.target);
        let subtitle = format!(
            "{project} · {}",
            self.tr("仅用于此会话", "Applies to this conversation")
        );
        let setup = div()
            .track_focus(&form.back)
            .tab_index(0)
            .tab_stop(false)
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.resource_editor_toolbar(
                !busy,
                |shell, _, window, cx| {
                    shell.focus_settings_title(window);
                    shell.read_resource_configuration(cx);
                    shell.read_resource_catalog(cx);
                },
                cx,
            ))
            .child(self.resource_editor_heading(
                if form.capabilities.visible {
                    self.tr("当前会话能力", "Conversation capabilities")
                } else {
                    self.tr("会话资源配置", "Conversation Resource Configuration")
                },
                &form.name,
                &subtitle,
            ))
            .when_some(
                form.baseline
                    .as_ref()
                    .filter(|_| !form.readback_failed && !form.capabilities.visible),
                |body, base| {
                    let package = base
                        .configuration
                        .as_ref()
                        .and_then(|configuration| configuration.desired.main_package.as_ref());
                    let name = package.map_or_else(
                        || {
                            self.tr("暂无已保存的 Package", "No saved package")
                                .to_owned()
                        },
                        |package| display_name(&package.identity),
                    );
                    let status = match base.readiness {
                        NativeReadiness::Verified => {
                            self.tr("实际加载已核对", "Loaded resources verified")
                        }
                        NativeReadiness::Closed => {
                            self.tr("会话宿主已关闭", "Conversation host closed")
                        }
                        NativeReadiness::Blocked => self.tr("上次应用受阻", "Last apply blocked"),
                        NativeReadiness::Unknown => {
                            self.tr("实际加载状态待核对", "Loaded resources unverified")
                        }
                        NativeReadiness::Legacy => {
                            self.tr("沿用原会话资源", "Using original conversation resources")
                        }
                        NativeReadiness::Applying => {
                            self.tr("正在应用资源配置", "Applying resource configuration")
                        }
                    };
                    let caption = if package.is_some() {
                        format!(
                            "{} {name} · {status}",
                            self.tr("已保存的主 Package", "Saved main package")
                        )
                    } else {
                        status.to_owned()
                    };
                    body.child(self.text(caption, 13.0, palette.muted))
                },
            );
        if busy {
            let message = if activity.importing.is_some() {
                self.tr(
                    "正在导入并核对项目技能…",
                    "Importing and checking the project skill…",
                )
            } else if saving {
                self.tr(
                    "正在保存并回读会话资源配置…",
                    "Saving and checking conversation resources…",
                )
            } else {
                self.tr("正在读取会话资源配置…", "Loading conversation resources…")
            };
            return setup.child(self.text(message, 13.0, palette.muted));
        }
        let setup = setup.when_some(form.notice.as_ref(), |body, (success, message)| {
            body.child(self.text(
                message.clone(),
                13.0,
                if *success {
                    palette.success
                } else {
                    palette.danger
                },
            ))
        });
        if self.resource_settings.pending.is_some() {
            return setup.child(self.text(
                self.tr(
                    "正在读取节点资源目录…",
                    "Loading the node resource catalog…",
                ),
                13.0,
                palette.muted,
            ));
        }
        let base = form.baseline.as_ref();
        let catalog = self.configuration_catalog();
        let save_block = self.session_resource_save_block(form, catalog);
        let can_save = save_block.is_none();
        let save_button = self
            .resource_confirm_button(
                "save-session-resources",
                if self.quick_resources_open() {
                    self.tr("应用到此会话", "Apply to conversation")
                } else {
                    self.tr("保存会话配置", "Save Conversation Resources")
                },
                can_save,
            )
            .when(can_save, |button| {
                button.on_click(cx.listener(|shell, _, window, cx| {
                    shell.save_resource_configuration(window, cx);
                }))
            });
        let blocked = base
            .filter(|_| !form.readback_failed)
            .and_then(|base| base.operations.last())
            .filter(|op| op.status == NativeOperationStatus::Blocked);
        let retry = activity
            .uncertain
            .get(&key)
            .or_else(|| blocked.and_then(|op| op.retry.as_ref()));
        let setup = setup
            .when_some(blocked.and_then(|op| op.error.as_ref()), |body, error| {
                body.child(self.text(error.clone(), 13.0, palette.danger))
            })
            .when_some(retry, |body, request| {
                let request = request.clone();
                let enabled = self.session_resource_write_block(form).is_none();
                body.child(
                    div().flex().child(
                        self.resource_confirm_button(
                            "retry-session-resources",
                            self.tr("重试上次保存", "Retry Previous Save"),
                            enabled,
                        )
                        .when(enabled, |button| {
                            button.on_click(cx.listener(move |shell, _, window, cx| {
                                shell.apply_resource_configuration(request.clone(), window, cx)
                            }))
                        }),
                    ),
                )
            });
        if form.capabilities.visible {
            return setup.child(self.capability_overview(form, catalog, cx));
        }
        let setup = setup.when_some(save_block, |body, reason| {
            body.child(self.text(reason, 13.0, palette.muted))
        });
        let (Some(base), Some(catalog), Some(saved)) =
            (base, catalog, base.and_then(saved_selection))
        else {
            return setup.child(div().flex().justify_end().child(save_button));
        };
        let setup = setup.when(!form.readback_failed && base.readiness == NativeReadiness::Legacy && base.actual.is_none(), |body| {
            body.child(div().flex().flex_wrap().items_center().gap_2()
                .child(self.configuration_button("open-legacy-resource-session", self.tr("打开原会话", "Open Original Conversation"))
                    .on_click(cx.listener(|shell, _, _, cx| shell.open_legacy_resource_session(cx))))
                .child(self.text(self.tr("旧会话可能需要先打开一次才能保存资源。", "Older conversations may need to be opened before saving resources."), 13.0, palette.muted)))
        });
        let setup = setup.when(
            saved.main_package != form.draft.main_package && !saved.package_instructions.is_empty(),
            |body| {
                body.child(self.text(
                    self.tr(
                        "保存后将清除原 Package 的专属指引。",
                        "Saving clears the previous package’s instructions.",
                    ),
                    13.0,
                    palette.muted,
                ))
            },
        );
        if self.quick_resources_open() {
            return setup
                .child(self.quick_resource_choices(catalog, &form.draft, cx))
                .child(div().flex().justify_end().child(save_button));
        }
        let setup = setup.child(self.configuration_kind_tabs(form.kind, &form.draft, cx));
        let setup = setup
            .when(form.kind == NativeKind::Package, |body| {
                body.children(self.resource_install_notice(Some(NativeKind::Package)))
            })
            .when(form.kind == NativeKind::Skill, |body| {
                body.child(
                    div().flex().flex_wrap().gap_2().children(
                        [
                            (false, self.tr("导入 SKILL.md", "Import SKILL.md")),
                            (true, self.tr("导入技能目录", "Import Skill Folder")),
                        ]
                        .map(|(directory, label)| {
                            self.configuration_button(label, label)
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    shell.pick_project_skill(directory, cx)
                                }))
                        }),
                    ),
                )
                .when_some(
                    form.import_status.as_ref(),
                    |body, (success, message)| {
                        body.child(self.text(
                            message.clone(),
                            13.0,
                            if *success {
                                palette.muted
                            } else {
                                palette.danger
                            },
                        ))
                    },
                )
            });
        let group = self.configuration_choices(catalog, form.kind, &form.draft, cx);
        let actions = div().flex().flex_wrap().justify_end().gap_2().children(
            (form.kind == NativeKind::Package)
                .then(|| self.resource_install_button(NativeKind::Package, cx))
                .flatten(),
        );
        setup.child(group).child(actions.child(save_button))
    }

    fn unchanged_resource_selection(&self) -> &'static str {
        self.tr("尚未修改资源选择。", "The resource selection is unchanged.")
    }

    fn resource_editor_project_name<'a>(&'a self, target: &'a ProjectTarget) -> &'a str {
        self.snapshot
            .projects
            .iter()
            .find(|project| project.id == target.project)
            .map_or(target.project.as_str(), |project| project.name.as_str())
    }

    fn resource_editor_heading(&self, scope: &str, name: &str, caption: &str) -> Div {
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.text(scope.to_owned(), 13.0, palette.muted))
            .child(
                self.text(name.to_owned(), 18.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate(),
            )
            .child(self.text(caption.to_owned(), 13.0, palette.muted))
    }

    fn resource_editor_toolbar(
        &self,
        can_reload: bool,
        reload: impl Fn(&mut Shell, &gpui::ClickEvent, &mut Window, &mut Context<Shell>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let quick = self.quick_resources_open();
        let session = self
            .resource_settings
            .editor
            .as_ref()
            .and_then(Editor::session);
        let overview = session.is_some_and(|form| form.capabilities.visible);
        div()
            .flex()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .when(
                session.is_some()
                    && !overview
                    && can_reload
                    && self.resource_settings.uninstall_return.is_none(),
                |bar| {
                    bar.child(
                        self.configuration_button(
                            "view-session-capabilities",
                            self.tr("当前会话能力", "Capabilities"),
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.show_capability_overview(true, window, cx)
                        })),
                    )
                },
            )
            .when(
                !overview && self.resource_settings.uninstall_return.is_none(),
                |bar| {
                    bar.child(
                        self.configuration_button(
                            "toggle-resource-editor",
                            if quick {
                                self.tr("完整资源配置", "Full configuration")
                            } else {
                                self.tr("快捷设置", "Quick settings")
                            },
                        )
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                shell.resource_settings.quick = !quick;
                                shell.focus_settings_title(window);
                                cx.notify();
                            },
                        )),
                    )
                },
            )
            .when(!quick, |bar| {
                bar.child(
                    self.configuration_button(
                        "return-to-resource-sessions",
                        if self.resource_settings.uninstall_return.is_some() {
                            self.tr("返回卸载确认", "Back to Uninstall")
                        } else {
                            self.tr("返回项目列表", "Back to Projects")
                        },
                    )
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.return_to_resource_sessions(window, cx);
                    })),
                )
            })
            .when(quick && can_reload, |bar| {
                bar.child(
                    self.configuration_button("discard-resource-edit", self.tr("取消", "Cancel"))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.resource_settings.editor = None;
                            shell.close_settings(window, cx);
                        })),
                )
            })
            .when(can_reload, |bar| {
                bar.child(
                    self.configuration_button("reload-resource-editor", self.tr("刷新", "Reload"))
                        .on_click(cx.listener(reload)),
                )
            })
    }

    fn resource_selection_preview(
        &self,
        catalog: &NativeCatalog,
        draft: &NativeSelection,
    ) -> Option<Div> {
        use super::super::navigation::IconTarget;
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
                    && selectable(entry)
            })
            .map(|entry| work_core::api::PackageAppearance {
                package: entry.name.clone(),
                icons: serde_json::from_value(entry.facts["navigationIcons"].clone())
                    .unwrap_or_default(),
            });
        let (shape, manual) = self.resource_icon_preview(target, id, package.as_ref());
        let caption = if manual {
            self.tr("保留自定义图标", "Custom icon kept")
        } else {
            self.tr("跟随主包图标", "Follow package icon")
        };
        let name = package.as_ref().map_or_else(
            || {
                self.tr("未选择可用主包", "No available package selected")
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

    fn quick_resource_choices(
        &self,
        catalog: &NativeCatalog,
        draft: &NativeSelection,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(self.resource_selection_preview(catalog, draft))
            .children(RESOURCE_KINDS.into_iter().enumerate().map(|(index, kind)| {
                let title = match kind {
                    NativeKind::Package => self.tr("主包 · 单选", "Main package · choose one"),
                    NativeKind::Skill => self.tr("技能 · 多选", "Skills · choose multiple"),
                    NativeKind::Extension => self.tr("扩展 · 多选", "Extensions · choose multiple"),
                };
                let selected = selected_references(draft, kind)
                    .iter()
                    .filter(|r| !r.is_empty())
                    .count();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                self.text(format!("{title} ({selected})"), 13., self.palette.text)
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(
                                self.button(
                                    ("discover-resources", index),
                                    self.tr("发现更多", "Discover more"),
                                )
                                .tab_index(0)
                                .child(icon("arrow-up-right", 13., self.palette.muted))
                                .on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        shell.discover_resources(kind, window, cx)
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .id(("quick-choices", index))
                            .max_h(px(132.))
                            .overflow_y_scroll()
                            .child(self.configuration_choices(catalog, kind, draft, cx)),
                    )
            }))
    }

    fn configuration_kind_tabs(
        &self,
        active: NativeKind,
        draft: &NativeSelection,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let labels = [
            "Package",
            self.tr("技能", "Skills"),
            self.tr("扩展", "Extensions"),
        ];
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(RESOURCE_KINDS.into_iter().zip(labels).map(|(kind, label)| {
                let count = selected_references(draft, kind)
                    .iter()
                    .filter(|reference| !reference.is_empty())
                    .count();
                let title = if count == 0 {
                    label.to_owned()
                } else {
                    format!("{label} ({count})")
                };
                self.configuration_button(label, &title)
                    .when(active == kind, |button| {
                        button.bg(palette.subtle).border_color(palette.strong_line)
                    })
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        match &mut shell.resource_settings.editor {
                            Some(Editor::Project(form)) => form.kind = kind,
                            Some(Editor::Session(form)) => form.kind = kind,
                            None => return,
                        }
                        cx.notify();
                    }))
            }))
    }

    fn configuration_choices(
        &self,
        catalog: &NativeCatalog,
        kind: NativeKind,
        draft: &NativeSelection,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let selected = selected_references(draft, kind);
        let mut entries: Vec<_> = catalog
            .resources
            .iter()
            .filter(|entry| entry.kind == kind && selectable(entry))
            .collect();
        if self.quick_resources_open() {
            entries.sort_by_key(|entry| !selected.contains(&entry.reference));
        }
        let missing = selected
            .iter()
            .filter(|reference| !reference.is_empty() && !available(catalog, kind, reference));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(entries.is_empty(), |list| {
                list.child(self.text(
                    self.tr(
                        "此类别没有可选的已安装资源。",
                        "No selectable installed resources in this category.",
                    ),
                    13.0,
                    palette.muted,
                ))
            })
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
                            "原 Package 不可用。请选择一个已安装的 Package。",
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
        let status = if self.quick_resources_open() {
            match (selected, kind) {
                (true, NativeKind::Package) => "●",
                (false, NativeKind::Package) => "○",
                (true, _) => "☑",
                (false, _) => "☐",
            }
        } else {
            match (selected, kind) {
                (true, NativeKind::Package) => self.tr("已选", "Selected"),
                (true, _) => self.tr("移出配置", "Remove"),
                (false, _) => self.tr("选择", "Select"),
            }
        };
        self.configuration_choice_row(reference.clone(), name, caption, status, selected)
            .on_click(cx.listener(move |shell, _, _, cx| {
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

    fn configuration_choice_row(
        &self,
        reference: String,
        name: String,
        caption: String,
        status: &str,
        selected: bool,
    ) -> Stateful<Div> {
        let palette = self.palette;
        self.configuration_button(gpui::SharedString::from(reference), "")
            .min_w_0()
            .w_full()
            .justify_between()
            .gap_2()
            .h_auto()
            .min_h(px(44.0))
            .py_2()
            .when(self.quick_resources_open(), |row| row.min_h(px(34.)).py_1())
            .when(selected, |row| row.bg(palette.subtle))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(self.quick_resources_open(), |label| {
                        label.flex().items_center().gap_2()
                    })
                    .child(self.text(name, 13.0, palette.text).min_w_0().truncate())
                    .child(self.text(caption, 12.0, palette.muted).truncate()),
            )
            .child(
                self.text(status.to_owned(), 13.0, palette.muted)
                    .flex_none(),
            )
    }

    fn configuration_button(&self, id: impl Into<gpui::ElementId>, label: &str) -> Stateful<Div> {
        let palette = self.palette;
        self.button(id, label)
            .h(px(36.0))
            .tab_index(0)
            .border_1()
            .border_color(palette.line)
            .focus(|button| button.border_color(palette.strong_line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use work_core::api::NativeTools;

    #[test]
    fn project_refresh_keeps_edits_until_the_node_revision_changes() {
        let mut form = ProjectDefaults::new(ProjectTarget {
            node: "fixture-node".into(),
            project: "fixture-project".into(),
        });
        let snapshot = |revision, package: &str| NativeProjectResources {
            revision,
            selection: Some(NativeSelection {
                main_package: package.into(),
                ..empty_selection()
            }),
            diagnostic: None,
        };
        form.accept(Some(snapshot(7, "original")), false);
        choose_resource(&mut form.draft, None, NativeKind::Package, "edited");
        form.accept(Some(snapshot(7, "original")), false);
        assert_eq!(form.draft.main_package, "edited");
        form.accept(None, false);
        assert!(form.saved.is_none());
        form.accept(Some(snapshot(7, "original")), false);
        assert_eq!(form.draft.main_package, "edited");
        form.accept(Some(snapshot(8, "newer")), false);
        assert_eq!(form.draft.main_package, "newer");
    }

    #[test]
    fn project_package_change_preserves_shared_defaults_and_requires_exact_readback() {
        let saved = NativeSelection {
            main_package: "old".into(),
            package_instructions: vec!["old guide".into()],
            skills: vec!["skill".into()],
            extensions: vec!["extension".into()],
            tools: NativeTools::Only {
                names: vec!["read".into()],
            },
            supplementary_instructions: "keep".into(),
        };
        let mut draft = saved.clone();
        choose_resource(&mut draft, Some(&saved), NativeKind::Package, "old");
        assert_eq!(draft, saved);
        choose_resource(&mut draft, Some(&saved), NativeKind::Package, "new");
        let request = NativeApply {
            expected_revision: 2,
            operation_id: "change".into(),
            target: draft,
            supersedes_operation_id: None,
        };
        assert_eq!(
            request.target,
            NativeSelection {
                main_package: "new".into(),
                package_instructions: Vec::new(),
                ..saved.clone()
            }
        );
        let mut readback = NativeProjectResources {
            revision: 3,
            selection: Some(saved),
            diagnostic: None,
        };
        assert!(!confirmed_project_selection(&readback, &request));
        readback.selection = Some(request.target.clone());
        assert!(confirmed_project_selection(&readback, &request));
        readback.revision += 1;
        assert!(!confirmed_project_selection(&readback, &request));
    }

    #[test]
    fn session_readback_confirms_only_the_retried_operation() {
        let mut state: NativeSessionResources = serde_json::from_value(json!({
            "configuration": {"revision": 4, "desired": {
                "mainPackage": {"reference": "pkg", "identity": "main"},
                "packageInstructions": [], "skills": [], "extensions": [],
                "tools": {"mode": "default"}, "supplementaryInstructions": ""
            }},
            "operations": [], "readiness": "verified"
        }))
        .unwrap();
        let target = saved_selection(&state).unwrap();
        let request = NativeApply {
            expected_revision: 3,
            operation_id: "original-save".into(),
            target,
            supersedes_operation_id: None,
        };
        let mut operation: work_core::api::NativeOperation = serde_json::from_value(json!({
            "operationId": "another-save", "expectedRevision": 3, "resultRevision": 4,
            "target": state.configuration.as_ref().unwrap().desired, "status": "applied"
        }))
        .unwrap();
        state.operations.push(operation.clone());
        assert!(settled_request(&state, &request));
        assert!(!applied_request(&state, &request));
        operation.operation_id.clone_from(&request.operation_id);
        state.operations[0] = operation;
        assert!(applied_request(&state, &request));
        state.configuration.as_mut().unwrap().revision = 5;
        assert!(!applied_request(&state, &request));
    }

    #[test]
    fn drafts_are_scoped_to_the_original_target_and_revision() {
        let mut activity = Activity::default();
        let target = EditTarget {
            project: ProjectTarget {
                node: "local".into(),
                project: "p".into(),
            },
            session: Some("s".into()),
        };
        let mut draft = empty_selection();
        draft.main_package = "review".into();
        activity.drafts.insert(target.clone(), (4, draft.clone()));
        let mut other = target.clone();
        other.session = None;
        assert_eq!(activity.take_draft(&other, 4), Ok(None));
        other.session = Some("s".into());
        other.project.node = "remote".into();
        assert_eq!(activity.take_draft(&other, 4), Ok(None));
        assert_eq!(activity.take_draft(&target, 4), Ok(Some(draft.clone())));
        activity.drafts.insert(target.clone(), (4, draft));
        assert_eq!(activity.take_draft(&target, 5), Err(()));
        assert!(activity.drafts.is_empty());
        assert!(target.accepts_install("local", None));
        assert!(target.accepts_install("local", Some("p")));
        assert!(!target.accepts_install("remote", None));
        assert!(!target.accepts_install("local", Some("other")));
    }

    #[test]
    fn saved_session_selection_preserves_resources_and_unrelated_settings() {
        let state: NativeSessionResources = serde_json::from_value(json!({
            "configuration": {"revision": 3, "desired": {
                "mainPackage": {"reference": "pkg", "identity": "main"},
                "packageInstructions": ["guide"],
                "skills": [{"reference": "skill", "identity": "known"}],
                "extensions": [{"identity": "missing-extension"}],
                "tools": {"mode": "only", "names": ["read"]},
                "supplementaryInstructions": "preserve this"
            }},
            "operations": [], "readiness": "closed"
        }))
        .unwrap();
        let saved = saved_selection(&state).unwrap();
        assert_eq!(revision(&state), 3);
        assert_eq!(saved.main_package, "pkg");
        assert_eq!(saved.package_instructions, ["guide"]);
        assert_eq!(saved.skills, ["skill"]);
        assert_eq!(saved.extensions, ["unresolved:missing-extension"]);
        assert_eq!(
            saved.tools,
            NativeTools::Only {
                names: vec!["read".into()]
            }
        );
        assert_eq!(saved.supplementary_instructions, "preserve this");
    }
}
