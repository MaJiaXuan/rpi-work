//! Project panels may choose a stable key within their own project namespace.
//! Only the local node supplies authoritative session IDs, resources and history.
use super::{Node, SessionItem};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write};
use work_client::WorkspaceClient;
use work_core::{
    RunPhase,
    api::{NativeReadiness, NativeTools},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProjectSession {
    key: String,
    title: String,
    #[serde(default)]
    draft: String,
    #[serde(default)]
    only_if_empty: bool,
    model: Option<Model>,
    tools: Tools,
}
impl ProjectSession {
    pub(crate) fn parse(args: Value) -> Result<Self, String> {
        let req: Self = serde_json::from_value(args).map_err(|_| "项目会话参数无效。")?;
        if req.key.is_empty()
            || req.key.len() > 96
            || !req
                .key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            || req.title.trim().is_empty()
            || req.title.len() > 120
            || req.title.contains(char::is_control)
            || req.draft.len() > 8192
            || req
                .draft
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            || req.model.as_ref().is_some_and(|m| !m.valid())
            || !matches!(req.tools, Tools::None | Tools::Read | Tools::Edit)
        {
            return Err("请核对项目会话标识、标题、草稿、模型和工具范围。".into());
        }
        Ok(req)
    }
    #[cfg(feature = "agent-flow-preview")]
    pub(crate) fn link(&self) -> String {
        format!(
            "{}:{}",
            self.key,
            match self.tools {
                Tools::Read => "read",
                Tools::Edit => "edit",
                Tools::None => "none",
                _ => unreachable!("validated project tool policy"),
            }
        )
    }
    pub(crate) fn review(&self, plugin: &str, root: &str) -> String {
        let policy = if self.draft.is_empty() {
            "不写入草稿。"
        } else if self.only_if_empty {
            "仅在会话没有消息时写入草稿。"
        } else {
            "写入草稿，不会自动发送。"
        };
        format!(
            "插件 {plugin}\n项目 {root}\n会话 {}\n{}\n\n在项目原目录创建或复用本机 RPI 会话，应用上述标题及模型设置。{policy}\n\n{}",
            self.title,
            self.tools.summary(self.model.as_ref()),
            self.draft
        )
    }
}
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Model {
    pub provider: String,
    pub id: String,
}
impl Model {
    pub(in crate::data) fn valid(&self) -> bool {
        [&self.provider, &self.id].iter().all(|s| {
            !s.is_empty()
                && s.len() <= 192
                && s.trim() == s.as_str()
                && !s.contains(char::is_control)
        })
    }
}
pub(in crate::data) fn label(model: Option<&Model>) -> String {
    model
        .map(|m| format!("{} / {}", m.provider, m.id))
        .unwrap_or_else(|| "会话默认模型".into())
}
#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(in crate::data) enum Tools {
    #[default]
    Default,
    None,
    Read,
    Edit,
    Develop,
}
impl Tools {
    #[cfg(feature = "agent-flow-preview")]
    pub(in crate::data) fn is_default(&self) -> bool {
        *self == Self::Default
    }
    pub(in crate::data) fn names(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Default => None,
            Self::None => Some(&[]),
            Self::Read => Some(&["read"]),
            Self::Edit => Some(&["read", "edit", "write"]),
            Self::Develop => Some(&["read", "edit", "write", "bash"]),
        }
    }
    pub(in crate::data) fn summary(self, model: Option<&Model>) -> String {
        let tools = match self.names() {
            None => "会话默认工具".into(),
            Some([]) => "无工具".into(),
            Some(names) => names.join(", "),
        };
        format!("{} · {tools}", label(model))
    }
}
impl Node {
    pub(crate) fn open_project_session(
        &self,
        plugin: String,
        project: String,
        root: String,
        request: ProjectSession,
    ) -> tokio::task::JoinHandle<Result<(SessionItem, String), String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            if !client.is_local() {
                return Err("仅支持本机项目会话。".into());
            }
            let err = |e: work_client::ClientError| e.to_string();
            if !client
                .projects()
                .await
                .map_err(err)?
                .iter()
                .any(|p| p.id == project && p.path == root)
            {
                return Err("来源项目已改变。".into());
            }
            let base = work_client::native_config_directory().ok_or("无法访问桌面配置。")?;
            let digest = Sha256::digest(
                json!([plugin, project, root, request.key, request.tools]).to_string(),
            );
            // Existing preview associations used the same namespaced key.
            let old = base
                .join("agent-flow-bots-v1")
                .join(format!("{digest:x}.json"));
            let base = base.join("plugin-project-sessions-v1");
            fs::create_dir_all(&base).map_err(|e| e.to_string())?;
            let path = if old.try_exists().map_err(|e| e.to_string())? {
                old
            } else {
                base.join(format!("{digest:x}.json"))
            };
            let lock = fs::File::options()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(path.with_extension("lock"))
                .map_err(|e| e.to_string())?;
            lock.try_lock().map_err(|_| "其他窗口正在打开此会话。")?;
            let (id, fresh) = match fs::read(&path) {
                Ok(data) => (
                    serde_json::from_slice::<String>(&data).map_err(|_| "项目会话记录损坏。")?,
                    false,
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let mut file =
                        tempfile::NamedTempFile::new_in(&base).map_err(|e| e.to_string())?;
                    let id = client
                        .create_restricted_session(
                            &project,
                            request.tools.names().ok_or("缺少工具范围。")?,
                        )
                        .await
                        .map_err(err)?;
                    serde_json::to_writer(&mut file, &id).map_err(|e| e.to_string())?;
                    file.flush()
                        .and_then(|_| file.as_file().sync_all())
                        .map_err(|e| e.to_string())?;
                    file.persist_noclobber(&path)
                        .map_err(|e| format!("会话已创建，无法保存关联，请先检查项目会话。{e}"))?;
                    (id, true)
                }
                Err(e) => return Err(e.to_string()),
            };
            let read = || async {
                let s = client.get_session(&id).await.map_err(err)?;
                if s.session_id != id
                    || s.archived
                    || s.pending_resume
                    || s.project_id.as_ref() != Some(&project)
                {
                    return Err("项目会话已归档、待恢复或不属于本项目。".to_string());
                }
                Ok(s)
            };
            let s = read().await?;
            let conn = client.connect_session(id.clone()).await.map_err(err)?;
            if !matches!(
                conn.projection().phase,
                RunPhase::Ready | RunPhase::Settled(_)
            ) || !conn.pending_dialogs().is_empty()
                || (fresh && !conn.messages().is_empty())
            {
                return Err("项目会话正在运行或等待处理。".into());
            }
            configure(&client, &id, request.model.as_ref(), request.tools).await?;
            let title = request.title;
            if s.title.as_ref() != Some(&title) {
                client.rename_session(&id, &title).await.map_err(err)?;
            }
            let summary = read().await?;
            let draft = if request.only_if_empty && !conn.messages().is_empty() {
                String::new()
            } else {
                request.draft
            };
            Ok((summary.into(), draft))
        })
    }

    pub(crate) fn project_models(&self) -> tokio::task::JoinHandle<Result<Value, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            if !client.is_local() {
                return Err("仅支持本机模型目录。".into());
            }
            let id = client.control_session().await.map_err(|e| e.to_string())?;
            catalog(&client, &id).await
        })
    }
}
pub(in crate::data) async fn catalog(client: &WorkspaceClient, id: &str) -> Result<Value, String> {
    let mut items = vec![];
    let mut size = 0;
    for model in client.models(id).await.map_err(|e| e.to_string())? {
        let item = Model {
            provider: model.provider,
            id: model.id,
        };
        if !item.valid() || items.contains(&item) {
            continue;
        }
        size += json!(item).to_string().len() + 1;
        if size > 56000 {
            return Ok(json!({"models":items,"truncated":true}));
        }
        items.push(item);
    }
    Ok(json!({"models":items,"truncated":false}))
}

pub(in crate::data) async fn configure(
    client: &WorkspaceClient,
    id: &str,
    model: Option<&Model>,
    tools: Tools,
) -> Result<(), String> {
    let err = |e: work_client::ClientError| e.to_string();
    if let Some(m) = model {
        if !client
            .models(id)
            .await
            .map_err(err)?
            .iter()
            .any(|item| item.id == m.id && item.provider == m.provider)
        {
            return Err(format!(
                "指定模型 {} 在此会话不可用，未发送。",
                label(model)
            ));
        }
        client
            .command_data::<Value>(
                id,
                "set_model",
                json!({"modelId":m.id,"provider":m.provider,"rememberDefault":false}),
            )
            .await
            .map_err(err)?;
        let state = client.runtime_state(id).await.map_err(err)?;
        if state.model_id.as_ref() != Some(&m.id) || state.provider.as_ref() != Some(&m.provider) {
            return Err("模型回读不匹配，未发送。".into());
        }
    }
    let Some(names) = tools.names() else {
        return Ok(());
    };
    let resources = client.native_session_resources(id).await.map_err(err)?;
    let expected = if names.is_empty() {
        NativeTools::None {}
    } else {
        NativeTools::Only {
            names: names.iter().map(|n| (*n).into()).collect(),
        }
    };
    if resources.readiness != NativeReadiness::Verified
        || resources.executable != Some(true)
        || !resources.configuration.is_some_and(|c| {
            c.desired.tools == expected
                && c.desired.main_package.is_none()
                && c.desired.skills.is_empty()
                && c.desired.extensions.is_empty()
                && c.desired.package_instructions.is_empty()
                // None means the node could not read the instruction source.
                && c.desired.supplementary_instructions.as_deref() == Some("")
        })
        || !resources.actual.is_some_and(|v| {
            v["modelEffectiveTools"].as_array().is_some_and(|list| {
                list.len() == names.len()
                    && names.iter().all(|name| list.iter().any(|v| v == *name))
            })
        })
    {
        return Err("会话实际工具与请求范围不符，未发送。".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn project_panel_cannot_choose_session_or_expand_access() {
        let spec = json!({"key":"review-1","title":"Weekly review","tools":"read"});
        assert!(ProjectSession::parse(spec.clone()).is_ok());
        for (field, value) in [
            ("key", json!("../foreign")),
            ("draft", json!("x".repeat(8193))),
            ("title", json!("a\nb")),
            ("project", json!("other")),
            ("sessionId", json!("other")),
            ("root", json!("/")),
            ("send", json!(true)),
            ("tools", json!("default")),
            ("tools", json!("develop")),
            ("model", json!({"id":"x"})),
        ] {
            let mut request = spec.clone();
            request[field] = value;
            assert!(ProjectSession::parse(request).is_err(), "{field}");
        }
    }

    #[test]
    #[ignore = "run via tests/e2e/project-sessions.py with an isolated local provider"]
    fn project_session_reuse() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("demo");
        std::fs::create_dir(&root).unwrap();
        let root = root.to_str().unwrap();
        let runtime = Arc::new(Node::runtime().unwrap());
        let test = async {
            let local = work_client::LocalWorkspace::with_session_dir(
                std::env::var_os("PROJECT_FIXTURE_RPI").unwrap().into(),
                base.join("data"),
                Some(base.join("sessions")),
            )
            .unwrap();
            let client = WorkspaceClient::Local(Arc::new(local));
            let project = client
                .create_project("demo", Some(root), false)
                .await
                .unwrap();
            let node = Node {
                runtime: runtime.clone(),
                client: client.clone(),
                #[cfg(feature = "agent-flow-preview")]
                flows: Default::default(),
                certificate_pin: None,
                _connection: None,
            };
            let model = json!({"provider":"fixture","id":"analyst"});
            assert!(
                node.project_models().await.unwrap().unwrap()["models"]
                    .as_array()
                    .unwrap()
                    .contains(&model)
            );
            let open = |plugin: &str, key: &str, tools: &str, dir: &str| {
                let request = ProjectSession::parse(json!({
                    "key":key,"title":"Review","draft":"Check the changelog",
                    "tools":tools,"model":model
                }))
                .unwrap();
                node.open_project_session(plugin.into(), project.id.clone(), dir.into(), request)
            };
            let first = || open("review-kit", "weekly", "read", root);
            let (home, draft) = first().await.unwrap().unwrap();
            assert_eq!(home.project_id, project.id);
            assert_eq!(home.title, "Review");
            assert_eq!(draft, "Check the changelog");
            assert_eq!(home.id, first().await.unwrap().unwrap().0.id);
            for (plugin, key, tools) in [
                ("review-kit", "weekly", "none"),
                ("review-kit", "daily", "read"),
                ("release-notes", "weekly", "read"),
            ] {
                assert_ne!(
                    home.id,
                    open(plugin, key, tools, root).await.unwrap().unwrap().0.id
                );
            }
            assert!(
                open("review-kit", "weekly", "read", "wrong-path")
                    .await
                    .unwrap()
                    .is_err()
            );
            client
                .session_preferences(&home.id, Some(true), None)
                .await
                .unwrap();
            assert!(first().await.unwrap().is_err());
        };
        runtime.block_on(test);
    }
}
