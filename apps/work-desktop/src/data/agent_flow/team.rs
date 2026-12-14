use super::*;
use crate::data::project_session::catalog;
pub(super) use crate::data::project_session::{configure, label};
impl Batch {
    pub(super) fn validate_plan(&self, extra: Option<&Task>) -> Result<(), String> {
        let mut tasks: Vec<_> = self
            .workers
            .iter()
            .map(|w| Task {
                role: w.role.clone(),
                task: w.task.clone(),
                deps: w.deps.clone(),
                model: w.model.clone(),
                tools: w.tools,
            })
            .collect();
        if let Some(t) = extra {
            tasks.push(t.clone());
        }
        let p = Plan {
            goal: self.goal.clone(),
            parallel: self.parallel,
            coordinator_model: self.coordinator_model.clone(),
            tasks,
        };
        Plan::parse(json!(p)).map(|_| ())
    }
}
impl Plan {
    pub(super) fn validate_models(&self) -> Result<(), String> {
        if self
            .coordinator_model
            .iter()
            .chain(self.tasks.iter().filter_map(|t| t.model.as_ref()))
            .all(Model::valid)
        {
            Ok(())
        } else {
            Err("模型必须包含有效的提供方和模型 ID。".into())
        }
    }
}
impl Node {
    pub(crate) fn flow_models(
        &self,
        owner: Owner,
    ) -> tokio::task::JoinHandle<Result<Value, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            if !client.is_local() {
                return Err("仅支持本机模型目录。".into());
            }
            let session = client
                .get_session(&owner.session)
                .await
                .map_err(|e| e.to_string())?;
            if session.project_id.as_ref() != Some(&owner.project) || session.archived {
                return Err("来源项目或会话已改变。".into());
            }
            catalog(&client, &owner.session).await
        })
    }
}
