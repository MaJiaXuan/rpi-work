//! Optional local Git panel in the project inspector.

use gpui::{Context, Window};
use work_client::{ClientError, WorkspaceClient};
use work_core::api::{GitCommitDraft, ProjectGit, ProjectGitAction};

use super::{Shell, editor::SearchInput, feature_entries::Entry, project_files::Tab};
#[path = "git_plugin/panel.rs"]
mod panel;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Branch,
    Commit,
}

pub(crate) enum Request {
    Refresh,
    Mutate(ProjectGitAction),
    Draft {
        model: Option<(String, String)>,
        instructions: Option<String>,
    },
}

pub(crate) enum Response {
    State(ProjectGit),
    Draft {
        draft: GitCommitDraft,
        state: ProjectGit,
    },
}

impl Request {
    pub(crate) async fn run(
        self,
        client: &WorkspaceClient,
        project: &str,
    ) -> Result<Response, ClientError> {
        match self {
            Self::Refresh => client.project_git(project).await.map(Response::State),
            Self::Mutate(action) => client
                .project_git_action(project, action)
                .await
                .map(Response::State),
            Self::Draft {
                model,
                instructions,
            } => {
                let draft = client
                    .project_git_draft_with_instructions(project, model, instructions)
                    .await?;
                let state = client.project_git(project).await?;
                Ok(Response::Draft { draft, state })
            }
        }
    }
}

pub(super) struct Plugin {
    project: Option<String>,
    state: Option<ProjectGit>,
    form: Option<Form>,
    pub(super) input: SearchInput,
    busy: bool,
    error: Option<String>,
    notice: Option<&'static str>,
    draft_tree: Option<String>,
}

impl Plugin {
    pub fn new(cx: &Context<Shell>) -> Self {
        Self {
            project: None,
            state: None,
            form: None,
            input: SearchInput::new(cx),
            busy: false,
            error: None,
            notice: None,
            draft_tree: None,
        }
    }

    fn close_form(&mut self) {
        self.form = None;
        self.input.clear();
        self.draft_tree = None;
    }

    fn set_project(&mut self, project: Option<String>) {
        if self.project != project {
            self.project = project;
            self.state = None;
            self.error = None;
            self.notice = None;
            self.close_form();
        }
    }

    fn stale_draft(&self) -> bool {
        self.draft_tree.as_ref().is_some_and(|tree| {
            self.state
                .as_ref()
                .and_then(|state| state.index_tree.as_ref())
                != Some(tree)
        })
    }

    fn can_commit(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|state| state.staged > 0 && state.index_tree.is_some())
    }

    fn push_target(&self) -> Option<(&str, &str)> {
        let state = self.state.as_ref()?;
        state.commits.first()?;
        state.branch.as_deref().zip(state.upstream.as_deref())
    }
}

impl Shell {
    pub(super) fn git_plugin_available(&self) -> bool {
        self.preferences.entries.shows(Entry::Git)
            && self.node.as_ref().is_some_and(crate::data::Node::is_local)
            && self.project.is_some()
    }

    pub(super) fn update_git_plugin(&mut self, cx: &mut Context<Self>) {
        let project = if self.git_plugin_available() {
            self.project
                .and_then(|index| self.snapshot.projects.get(index))
                .map(|project| project.id.clone())
        } else {
            None
        };
        self.git_plugin.set_project(project);
        if !self.git_plugin_available() {
            if self.files.tab == Tab::Git {
                self.files.tab = Tab::Changes;
            }
            return;
        }
        if self.files.tab == Tab::Changes && self.git_plugin.form == Some(Form::Branch) {
            self.git_plugin.close_form();
        }
        if matches!(self.files.tab, Tab::Changes | Tab::Git) {
            self.request_git(Request::Refresh, cx);
        }
    }

    pub(super) fn active_git_form(&self) -> Option<Form> {
        match self.files.tab {
            Tab::Changes if self.git_plugin_available() => Some(Form::Commit),
            Tab::Git if self.git_plugin_available() => self.git_plugin.form,
            _ => None,
        }
    }

    pub(super) fn git_busy(&self) -> bool {
        self.git_plugin.busy || self.files.staging_files()
    }

    // Background observations must not clear the commit message or operation feedback.
    pub(super) fn observe_git_state(&mut self, state: ProjectGit, cx: &mut Context<Self>) {
        if self.git_plugin.state.as_ref() != Some(&state) {
            self.git_plugin.state = Some(state);
            cx.notify();
        }
    }

    pub(super) fn accept_staging_state(&mut self, state: ProjectGit) {
        self.git_plugin.state = Some(state);
        self.git_plugin.notice = None;
        self.git_plugin.error = None;
    }

    fn request_git(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some((node, project)) = self.node.as_ref().zip(self.git_plugin.project.clone()) else {
            return;
        };
        if self.git_busy() || !self.git_plugin_available() {
            return;
        }
        let mutation = matches!(request, Request::Mutate(_));
        let submitted_form = matches!(
            request,
            Request::Mutate(
                ProjectGitAction::Branch { .. }
                    | ProjectGitAction::Commit { .. }
                    | ProjectGitAction::CommitAndPush { .. }
            )
        );
        let refresh = matches!(request, Request::Refresh);
        let result_notice = match &request {
            Request::Mutate(ProjectGitAction::Pull) => Some(self.tr("拉取完成", "Pull completed")),
            Request::Mutate(ProjectGitAction::Branch { .. }) => {
                Some(self.tr("已创建并切换分支", "Branch created and checked out"))
            }
            Request::Mutate(
                ProjectGitAction::SetFileStaged { staged, .. }
                | ProjectGitAction::SetFilesStaged { staged, .. },
            ) => Some(if *staged {
                self.tr("文件已暂存", "File staged")
            } else {
                self.tr("已取消暂存", "File unstaged")
            }),
            Request::Mutate(ProjectGitAction::Commit { .. }) => {
                Some(self.tr("已提交暂存改动", "Staged changes committed"))
            }
            Request::Mutate(ProjectGitAction::Push { .. }) => {
                Some(self.tr("已推送到上游", "Pushed to upstream"))
            }
            Request::Mutate(ProjectGitAction::CommitAndPush { .. }) => {
                Some(self.tr("已提交并推送到上游", "Committed and pushed to upstream"))
            }
            Request::Refresh | Request::Draft { .. } => None,
        };
        let editor_revision = self.git_plugin.input.buffer.revision;
        let read = node.project_git(project.clone(), request);
        self.git_plugin.busy = true;
        self.git_plugin.error = None;
        self.git_plugin.notice = None;
        cx.spawn(async move |this, cx| {
            let result = read
                .await
                .map_err(|_| "Git operation interrupted".to_owned())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                shell.git_plugin.busy = false;
                if shell.git_plugin.project.as_ref() != Some(&project)
                    || !shell.git_plugin_available()
                {
                    if matches!(shell.files.tab, Tab::Changes | Tab::Git) {
                        shell.update_git_plugin(cx);
                    }
                    cx.notify();
                    return;
                }
                let push_failed = shell.tr(
                    "本地提交已创建，推送未确认。检查远端、凭据或分支状态后，可单独重试推送。",
                    "The local commit was created, but the push could not be confirmed. Check the remote, credentials, or branch, then retry Push.",
                );
                let inline = shell.files.tab == Tab::Changes;
                let plugin = &mut shell.git_plugin;
                match result {
                    Ok(Response::State(state)) => {
                        if submitted_form && plugin.input.buffer.revision == editor_revision {
                            plugin.close_form();
                        }
                        if state.push_failed {
                            plugin.error = Some(push_failed.into());
                        } else {
                            plugin.notice = result_notice;
                        }
                        plugin.state = Some(state);
                    }
                    Ok(Response::Draft { draft, state }) => {
                        plugin.state = Some(state);
                        if (inline || plugin.form == Some(Form::Commit))
                            && plugin.input.buffer.revision == editor_revision
                        {
                            plugin.input.buffer.select_all();
                            plugin.input.buffer.replace(None, &draft.message);
                            plugin.draft_tree = Some(draft.index_tree);
                        }
                    }
                    Err(error) => {
                        if refresh {
                            plugin.state = None;
                        }
                        plugin.error = Some(error);
                    }
                }
                if mutation && inline {
                    shell.refresh_git_changes(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn edit_git_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_plugin.form != Some(form) {
            if form != Form::Commit || self.git_plugin.form.is_some() {
                self.git_plugin.close_form();
            }
            self.git_plugin.form = Some(form);
        }
        self.git_plugin.input.focus.focus(window);
        cx.notify();
    }

    pub(super) fn cancel_git_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.files.tab != Tab::Git
            || !self.git_plugin_available()
            || self.git_plugin.form.is_none()
            || self.git_plugin.busy
        {
            return false;
        }
        self.git_plugin.close_form();
        self.layout.inspector_focus.focus(window);
        cx.notify();
        true
    }

    pub(super) fn submit_git_form(&mut self, cx: &mut Context<Self>) {
        self.submit_git_form_with_push(false, cx);
    }

    fn submit_git_form_with_push(&mut self, push: bool, cx: &mut Context<Self>) {
        let plugin = &self.git_plugin;
        if self.git_busy() || !plugin.input.buffer.can_send() {
            return;
        }
        let text = plugin.input.buffer.text.trim().to_owned();
        let action = match self.active_git_form() {
            Some(Form::Branch) if !push => ProjectGitAction::Branch { name: text },
            Some(Form::Commit) if plugin.can_commit() => {
                let Some(tree) = plugin
                    .state
                    .as_ref()
                    .and_then(|state| state.index_tree.clone())
                else {
                    return;
                };
                if plugin.stale_draft() {
                    self.git_plugin.error = Some(self.tr("暂存改动已变化，请重新生成提交说明或关闭后手动输入。", "Staged changes changed. Regenerate the message or reopen the editor to enter it manually.").into());
                    cx.notify();
                    return;
                }
                if push {
                    let Some((branch, upstream)) = plugin.push_target() else {
                        return;
                    };
                    let Some(parent) = plugin
                        .state
                        .as_ref()
                        .and_then(|state| state.commits.first())
                    else {
                        return;
                    };
                    ProjectGitAction::CommitAndPush {
                        message: text,
                        index_tree: tree,
                        branch: branch.into(),
                        upstream: upstream.into(),
                        parent: parent.id.clone(),
                    }
                } else {
                    ProjectGitAction::Commit {
                        message: text,
                        index_tree: tree,
                    }
                }
            }
            _ => return,
        };
        self.request_git(Request::Mutate(action), cx);
    }

    fn push_git_branch(&mut self, cx: &mut Context<Self>) {
        let plugin = &self.git_plugin;
        let Some((branch, upstream)) = plugin.push_target() else {
            return;
        };
        let Some(commit) = plugin
            .state
            .as_ref()
            .and_then(|state| state.commits.first())
        else {
            return;
        };
        self.request_git(
            Request::Mutate(ProjectGitAction::Push {
                branch: branch.into(),
                upstream: upstream.into(),
                commit: commit.id.clone(),
            }),
            cx,
        );
    }

    fn draft_git_commit(&mut self, cx: &mut Context<Self>) {
        if !self.git_plugin.can_commit()
            || self.active_git_form() != Some(Form::Commit)
            || !self.git_plugin.input.buffer.is_committed()
        {
            return;
        }
        let instructions = self.preferences.git_panel.commit_instructions.trim();
        self.request_git(
            Request::Draft {
                model: self.git_draft_model(),
                instructions: (!instructions.is_empty()).then(|| instructions.to_owned()),
            },
            cx,
        );
    }

    fn git_draft_model(&self) -> Option<(String, String)> {
        self.preferences.git_panel.commit_model.clone().or_else(|| {
            let runtime = &self.composer.config.observed.as_ref()?.runtime;
            runtime.provider.clone().zip(runtime.model_id.clone())
        })
    }
}
