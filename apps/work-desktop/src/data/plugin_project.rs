//! Project identity comes from the mounted inspector, never from panel JSON.
use super::{
    Node,
    project_session::{Model, Tools, configure},
    project_task::Suite,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use work_client::WorkspaceClient;
use work_core::{
    MessageBlock, RunPhase, SettlementOutcome,
    api::{ProjectFileSave, ProjectSearchQuery},
};
mod jobs;
mod network;

#[derive(Deserialize)]
#[serde(
    tag = "capability",
    content = "args",
    deny_unknown_fields,
    rename_all_fields = "camelCase"
)]
pub(crate) enum Operation {
    #[serde(rename = "desktop.files.list")]
    List {
        path: String,
        cursor: Option<String>,
    },
    #[serde(rename = "desktop.files.read")]
    Read {
        path: String,
        #[serde(default)]
        offset: usize,
    },
    #[serde(rename = "desktop.files.search")]
    Search(ProjectSearchQuery),
    #[serde(rename = "desktop.files.save")]
    Save(ProjectFileSave),
    #[serde(rename = "desktop.git.status")]
    Status {
        #[serde(default)]
        offset: usize,
    },
    #[serde(rename = "desktop.git.diff")]
    Diff {
        path: String,
        staged: bool,
        #[serde(default)]
        offset: usize,
    },
    #[serde(rename = "desktop.git.history")]
    History { path: String },
    #[serde(rename = "desktop.tasks.run")]
    Task { suite: Suite },
    #[serde(rename = "desktop.tasks.status")]
    TaskStatus {},
    #[serde(rename = "desktop.network.get")]
    Get { url: String },
    #[serde(rename = "desktop.agent.run")]
    Agent { prompt: String, model: Model },
}

fn visible(path: &str) -> bool {
    path.len() <= 4096
        && !path.contains(['\\', ':'])
        && !path.contains(char::is_control)
        && path.split('/').all(|part| {
            let name = part.to_ascii_lowercase();
            !matches!(
                name.as_str(),
                "" | "." | ".." | ".git" | ".rpi" | ".deploy" | "node_modules" | "target"
            ) && !name.starts_with(".env")
                && !part.ends_with(['.', ' '])
        })
}
fn sha(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
fn page(text: &str, offset: usize) -> Result<Value, String> {
    let tail = text.get(offset..).ok_or("Invalid UTF-8 byte offset")?;
    let end = offset + tail.floor_char_boundary(8192.min(tail.len()));
    Ok(
        json!({"content":&text[offset..end], "sha256":sha(text), "nextOffset":(end<text.len()).then_some(end)}),
    )
}
impl Operation {
    pub(crate) fn parse(capability: &str, args: Value) -> Result<Self, String> {
        if !args.is_object() {
            return Err("Expected an argument object".into());
        }
        // The tag is supplied by the admitted manifest action, never merged with input.
        let op: Self = serde_json::from_value(json!({"capability":capability,"args":args}))
            .map_err(|_| format!("Invalid arguments for {capability}"))?;
        let valid = match &op {
            Self::List { path, .. } => path.is_empty() || visible(path),
            Self::Read { path, .. } | Self::Diff { path, .. } | Self::History { path } => {
                visible(path)
            }
            Self::Search(q) => {
                (q.directory.is_empty() || visible(&q.directory))
                    && !q.query.trim().is_empty()
                    && q.query.len() <= 256
            }
            Self::Save(req) => {
                visible(&req.path)
                    && req.expected_sha256.len() == 64
                    && req.expected_sha256.bytes().all(|c| c.is_ascii_hexdigit())
                    && req.content.len() <= 8192
                    && !req.content.contains('\0')
            }
            Self::Agent { prompt, model } => {
                model.valid()
                    && !prompt.trim().is_empty()
                    && prompt.len() <= 4096
                    && !prompt.trim_start().starts_with('/')
                    && !prompt
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            }
            Self::Get { url } => network::parse(url).is_ok(),
            _ => true,
        };
        if !valid {
            return Err(format!("Invalid or restricted argument for {capability}"));
        }
        Ok(op)
    }

    pub(crate) fn review(&self) -> Option<String> {
        Some(match self {
            Self::Save(r) => format!(
                "替换文件 {:?} 的全部内容（{} 字节）。原版本 {}\n\n{}",
                r.path,
                r.content.len(),
                r.expected_sha256,
                r.content
            ),
            Self::Task { suite } => format!(
                "在项目根目录执行 {}。项目代码使用本机用户权限，可以读写文件或联网，面板关闭后任务仍会继续，日志可由插件读取。",
                suite.label()
            ),
            Self::Agent { prompt, model } => format!(
                "在新建的无工具会话中请求 {} / {}，会产生模型费用。回复会返回插件。\n\n{}",
                model.provider, model.id, prompt
            ),
            Self::Get { url } => format!(
                "向外部网站发送下列 GET 请求，响应正文会返回插件。请核对完整网址及参数。\n\n{url}"
            ),
            _ => return None,
        })
    }

    async fn execute(
        self,
        client: WorkspaceClient,
        project: String,
        root: String,
        digest: String,
    ) -> Result<Value, String> {
        // Supervised IPC uses the transport client with a local-control credential.
        if !client.is_local() {
            return Err("Local project required".into());
        }
        if !client
            .projects()
            .await
            .map_err(|_| "Cannot verify project")?
            .iter()
            .any(|p| p.id == project && p.path == root)
        {
            return Err("Project changed".into());
        }
        let id = &project;
        match self {
            Self::List { path, cursor } => {
                let listing = client
                    .files_page(id, &path, cursor.as_deref())
                    .await
                    .map_err(|_| "Cannot read directory. Refresh the first page.")?;
                Ok(json!(listing))
            }
            Self::Read { path, offset } => {
                let file = client
                    .file(id, &path)
                    .await
                    .map_err(|_| "Project text file unavailable")?;
                if file.path != path {
                    return Err("File path changed".into());
                }
                page(&file.content, offset)
            }
            Self::Search(q) => {
                let mut result = client
                    .project_search(id, q)
                    .await
                    .map_err(|_| "Project search failed")?;
                let mut budget = 60000usize;
                let count = result
                    .hits
                    .iter()
                    .take_while(|h| {
                        let size = json!(h).to_string().len() + 1;
                        if size > budget {
                            return false;
                        }
                        budget -= size;
                        true
                    })
                    .count();
                result.truncated |= count < result.hits.len();
                result.hits.truncate(count);
                Ok(json!(result))
            }
            Self::Save(req) => {
                let digest = sha(&req.content);
                client.save_project_file(id, req).await.map_err(
                    |_| "Save failed. Check permissions and reload the file before retrying.",
                )?;
                Ok(json!({"saved":true,"sha256":digest}))
            }
            Self::Status { offset } => {
                let mut status = client
                    .git_status(id)
                    .await
                    .map_err(|_| "Git status unavailable")?;
                status
                    .files
                    .retain(|f| visible(&f.path) && f.original_path.as_deref().is_none_or(visible));
                let files = status.files.get(offset..).ok_or("Refresh Git status")?;
                let count = files.len().min(50);
                Ok(
                    json!({"isRepository":status.is_repository,"branch":status.branch,"files":&files[..count],"nextOffset":(count<files.len()).then_some(offset+count)}),
                )
            }
            Self::Diff {
                path,
                staged,
                offset,
            } => {
                let status = client
                    .git_status(id)
                    .await
                    .map_err(|_| "Git status unavailable")?;
                if !status.files.iter().any(|f| {
                    f.path == path
                        && f.original_path.as_deref().is_none_or(visible)
                        && (if staged { f.staged } else { f.unstaged })
                }) {
                    return Err("No visible change in this scope".into());
                }
                let diff = client
                    .diff(id, &path, staged)
                    .await
                    .map_err(|_| "Diff unavailable")?;
                page(&diff.patch, offset)
            }
            Self::History { path } => {
                let mut history = client
                    .git_file_history(id, &path)
                    .await
                    .map_err(|_| "File history unavailable")?;
                history
                    .entries
                    .retain(|e| visible(&e.path) && e.previous_path.as_deref().is_none_or(visible));
                Ok(json!(history))
            }
            Self::Task { suite } => jobs::start((digest, project, root), suite),
            Self::TaskStatus {} => jobs::status(&(digest, project, root)),
            Self::Get { url } => network::get(&url).await,
            Self::Agent { prompt, model } => {
                let session = client
                    .create_restricted_session(id, &[])
                    .await
                    .map_err(|_| "Cannot create restricted session")?;
                let mut conn = client
                    .connect_session(session.clone())
                    .await
                    .map_err(|_| "Cannot connect to agent")?;
                if conn.latest_settlement().is_some()
                    || !conn.messages().is_empty()
                    || !conn.pending_dialogs().is_empty()
                {
                    return Err("Expected a fresh agent session".into());
                }
                configure(&client, &session, Some(&model), Tools::None).await?;
                let ack = client
                    .prompt(&session, &prompt)
                    .await
                    .map_err(|_| "Submission uncertain. Check project sessions before retrying.")?;
                if !ack.success {
                    return Err("Agent request refused".into());
                }
                loop {
                    conn.next()
                        .await
                        .map_err(|_| "Agent connection failed")?
                        .ok_or("Agent disconnected")?;
                    let view = conn.projection();
                    if !conn.pending_dialogs().is_empty() {
                        return Err("Open the new project session to continue".into());
                    }
                    if let RunPhase::Settled(outcome) = &view.phase {
                        if *outcome != SettlementOutcome::Completed {
                            return Err("Agent did not complete. Check project sessions.".into());
                        }
                        let text = view
                            .blocks
                            .iter()
                            .rev()
                            .find_map(|b| match b {
                                MessageBlock::Text { text, .. } if !text.trim().is_empty() => {
                                    Some(text)
                                }
                                _ => None,
                            })
                            .ok_or("No agent text returned")?;
                        let end = text.floor_char_boundary(8192.min(text.len()));
                        return Ok(json!({"text":&text[..end],"truncated":end<text.len()}));
                    }
                }
            }
        }
    }
}
impl Node {
    /// A desktop tool never receives a plugin identity or a grant for side effects.
    pub(crate) fn desktop_project_read(
        &self,
        op: Operation,
        project: String,
        root: String,
    ) -> tokio::task::JoinHandle<Result<Value, String>> {
        match op {
            Operation::List { .. }
            | Operation::Read { .. }
            | Operation::Search(_)
            | Operation::Status { .. }
            | Operation::Diff { .. }
            | Operation::History { .. } => self.plugin_project(op, project, root, String::new()),
            _ => self
                .runtime
                .spawn(async { Err("Expected a read-only project query".into()) }),
        }
    }

    pub(crate) fn plugin_project(
        &self,
        op: Operation,
        project: String,
        root: String,
        digest: String,
    ) -> tokio::task::JoinHandle<Result<Value, String>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            let seconds = match op {
                Operation::Agent { .. } => 180,
                _ => 20,
            };
            let value = tokio::time::timeout(
                Duration::from_secs(seconds),
                op.execute(client, project, root, digest),
            )
            .await
            .map_err(|_| "Timed out. Check the project before retrying.")??;
            if value.to_string().len() > 64 * 1024 {
                return Err("Project response exceeds 64 KiB".into());
            }
            Ok(value)
        })
    }
}

#[cfg(test)]
mod tests;
