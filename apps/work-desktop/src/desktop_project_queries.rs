//! Local desktop-tools reads share project routing and pagination with the inspector.
use super::{Action, Reply, Request, Shell, Workbench};
use crate::data::plugin_project::Query;
use gpui::{Context, Window, prelude::*};
use serde_json::{Value, json};
use std::time::Duration;
use work_plugin_api::ProjectQuery;

impl Action {
    fn read_capability(self) -> Option<ProjectQuery> {
        Some(match self {
            Self::FileList => ProjectQuery::List,
            Self::FileRead => ProjectQuery::Read,
            Self::FileSearch => ProjectQuery::Search,
            Self::GitStatus => ProjectQuery::Status,
            Self::GitDiff => ProjectQuery::Diff,
            Self::GitHistory => ProjectQuery::History,
            _ => return None,
        })
    }

    pub(super) fn project_query(self, args: &Value) -> Option<Result<Query, String>> {
        let capability = self.read_capability()?;
        let mut args = args.clone();
        if let Some(fields) = args.as_object_mut() {
            if self == Self::FileList {
                fields.entry("path").or_insert(json!(""));
            }
            if self == Self::FileSearch {
                fields.entry("directory").or_insert(json!(""));
                fields.entry("mode").or_insert(json!("text"));
            }
        }
        Some(Query::parse(capability, args))
    }
}

impl Shell {
    fn query_project(&self, session: usize) -> Option<&crate::data::ProjectItem> {
        let caller = self.snapshot.sessions.get(session)?;
        self.snapshot
            .projects
            .get(self.project?)
            .filter(|p| !p.removed && p.id == caller.project_id && caller.visible())
    }

    pub(super) fn dispatch_project_query(
        &self,
        session: usize,
        request: Request,
        query: Result<Query, String>,
        respond: impl FnOnce(Reply) + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((node, project)) = self.node.as_ref().zip(self.query_project(session)) else {
            respond(Err("Select the calling session's local project".into()));
            return;
        };
        let op = match query {
            Ok(op) => op,
            Err(error) => {
                respond(Err(error));
                return;
            }
        };
        let owner = cx.entity_id();
        let revision = self.navigation_revision;
        let id = project.id.clone();
        let root = project.path.clone();
        let job = node.desktop_project_read(op, id.clone(), root.clone());
        let timeout = cx.background_executor().timer(Duration::from_secs(16));
        cx.spawn_in(window, async move |this, cx| {
            let _abort = crate::data::AbortRead(job.abort_handle());
            let result = match futures_util::future::select(timeout, job).await {
                futures_util::future::Either::Right((reply, _)) => {
                    reply.unwrap_or_else(|_| Err("Project query interrupted".into()))
                }
                futures_util::future::Either::Left(_) => Err("Project query timed out".into()),
            };
            let result = this
                .update_in(cx, |shell, window, cx| {
                    let (current, _) = shell.validated_request(&request)?;
                    if request.expired()
                        || !Workbench::shows(owner, window, cx)
                        || shell.navigation_revision != revision
                        || !shell
                            .query_project(current)
                            .is_some_and(|p| p.id == id && p.path == root)
                    {
                        return Err("The calling session or project changed".into());
                    }
                    result
                })
                .unwrap_or_else(|_| Err("Workbench closed".into()));
            cx.background_spawn(async move { respond(result) }).await;
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn desktop_query_contracts_are_read_only_and_independently_switchable() {
        let cases = [
            (Action::FileList, json!({})),
            (Action::FileRead, json!({"path":"src/main.rs","offset":0})),
            (Action::FileSearch, json!({"query":"main"})),
            (Action::GitStatus, json!({"offset":0})),
            (Action::GitDiff, json!({"path":"a","staged":false})),
            (Action::GitHistory, json!({"path":"a"})),
        ];
        assert_eq!(
            Action::ALL
                .iter()
                .filter(|a| a.read_capability().is_some())
                .count(),
            cases.len()
        );
        for (action, mut args) in cases {
            action.validate(&args).unwrap();
            action.project_query(&args).unwrap().unwrap();
            let name = format!("desktop.{}", action.id());
            assert_eq!(
                work_plugin_api::ProjectCapability::parse(&name),
                action
                    .read_capability()
                    .map(work_plugin_api::ProjectCapability::Query),
                "{name}"
            );
            assert!(Action::resolve(action.id(), &BTreeSet::from([action.id().into()])).is_err());
            args["projectId"] = json!("foreign");
            assert!(action.validate(&args).is_err());
        }
        assert!(Action::FileSave.project_query(&json!({})).is_none());
        for (action, args) in [
            (Action::FileRead, json!({"path":"src/main.rs","offset":-1})),
            (Action::FileSearch, json!({"query":"test","mode":"regex"})),
            (Action::GitDiff, json!({"path":"a","staged":"true"})),
            (Action::GitDiff, json!({"path":"a"})),
            (Action::FileHistory, json!({"path":"a","compare":1})),
            (Action::PluginOpen, json!({"plugin":"test"})),
        ] {
            assert!(action.validate(&args).is_err());
        }
        for path in [".env", "../outside", ".git/config", "/tmp/x"] {
            assert!(
                Action::FileRead
                    .project_query(&json!({"path":path}))
                    .unwrap()
                    .is_err()
            );
        }
    }
}
