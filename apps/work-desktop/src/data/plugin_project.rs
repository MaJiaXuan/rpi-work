//! The host supplies project identity. Panels and desktop tools share node checks
//! and output limits, but desktop tools can only submit a typed read query.
use super::{Node, project_task::Suite};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use work_client::WorkspaceClient;
use work_core::api::ProjectFileSave;
use work_plugin_api::ProjectCapability;
mod agent;
mod jobs;
mod network;
mod query;
pub(crate) use query::Query;

pub(crate) enum Operation {
    Query(Query),
    Save(ProjectFileSave),
    Task { suite: Suite },
    TaskStatus,
    Get { url: String },
    Agent(agent::Request),
}

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    if !args.is_object() {
        return Err("Expected an argument object".into());
    }
    serde_json::from_value(args).map_err(|_| "Invalid project arguments".into())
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
impl Operation {
    pub(crate) fn parse(capability: &str, args: Value) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Task {
            suite: Suite,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Get {
            url: String,
        }
        // Resolve the tag only from the admitted manifest action, never the input.
        let kind = ProjectCapability::parse(capability).ok_or("Unknown project capability")?;
        match kind {
            ProjectCapability::Query(kind) => Query::parse(kind, args).map(Self::Query),
            ProjectCapability::Save => {
                let req: ProjectFileSave = decode(args)?;
                if !visible(&req.path)
                    || req.expected_sha256.len() != 64
                    || !req.expected_sha256.bytes().all(|c| c.is_ascii_hexdigit())
                    || req.content.len() > 8192
                    || req.content.contains('\0')
                {
                    return Err("Invalid or restricted file save".into());
                }
                Ok(Self::Save(req))
            }
            ProjectCapability::Task => Ok(Self::Task {
                suite: decode::<Task>(args)?.suite,
            }),
            ProjectCapability::TaskStatus => {
                if args != json!({}) {
                    return Err("Task status requires an empty object".into());
                }
                Ok(Self::TaskStatus)
            }
            ProjectCapability::Get => {
                let Get { url } = decode(args)?;
                network::parse(&url)?;
                Ok(Self::Get { url })
            }
            ProjectCapability::Agent => {
                let request: agent::Request = decode(args)?;
                if !request.valid() {
                    return Err("Invalid agent request".into());
                }
                Ok(Self::Agent(request))
            }
        }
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
            Self::Agent(agent::Request { prompt, model }) => format!(
                "在新建的无工具会话中请求 {} / {}，会产生模型费用。回复会返回插件。\n\n{}",
                model.provider, model.id, prompt
            ),
            Self::Get { url } => format!(
                "向外部网站发送下列 GET 请求，响应正文会返回插件。请核对完整网址及参数。\n\n{url}"
            ),
            Self::Query(_) | Self::TaskStatus => return None,
        })
    }

    async fn execute(
        self,
        client: WorkspaceClient,
        project: String,
        root: String,
        digest: String,
    ) -> Result<Value, String> {
        verify_project(&client, &project, &root).await?;
        let id = &project;
        match self {
            Self::Query(query) => query.execute(&client, id).await,
            Self::Save(req) => {
                let digest = sha(&req.content);
                client.save_project_file(id, req).await.map_err(
                    |_| "Save failed. Check permissions and reload the file before retrying.",
                )?;
                Ok(json!({"saved":true,"sha256":digest}))
            }
            Self::Task { suite } => jobs::start((digest, project, root), suite),
            Self::TaskStatus => jobs::status(&(digest, project, root)),
            Self::Get { url } => network::get(&url).await,
            Self::Agent(request) => request.run(&client, id).await,
        }
    }
}

async fn verify_project(client: &WorkspaceClient, project: &str, root: &str) -> Result<(), String> {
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
    Ok(())
}

// Desktop-only location checks do not extend plugin permissions.
pub(crate) enum DesktopRead {
    Project(Query),
    Resolve(work_viewmodel::conversation::markdown::FileReference),
}

impl DesktopRead {
    async fn execute(self, client: &WorkspaceClient, project: &str) -> Result<Value, String> {
        match self {
            Self::Project(query) => query.execute(client, project).await,
            Self::Resolve(mut file) => {
                let location = client
                    .file_location(project, &file.path)
                    .await
                    .map_err(|e| e.to_string())?;
                let absolute = location.absolute_path();
                file.path = if location.worktree {
                    absolute.clone()
                } else {
                    location.path.clone()
                };
                Ok(json!({
                    "root": location.root, "path": location.path, "worktree": location.worktree,
                    "absolutePath": absolute, "line": file.line, "linkPath": file.target()
                }))
            }
        }
    }
}

type Job = tokio::task::JoinHandle<Result<Value, String>>;
impl Node {
    pub(crate) fn desktop_project_read(
        &self,
        query: DesktopRead,
        project: String,
        root: String,
    ) -> Job {
        let client = self.client.clone();
        self.project_job(20, async move {
            verify_project(&client, &project, &root).await?;
            query.execute(&client, &project).await
        })
    }

    pub(crate) fn plugin_project(
        &self,
        op: Operation,
        project: String,
        root: String,
        digest: String,
    ) -> Job {
        let seconds = if matches!(op, Operation::Agent(_)) {
            180
        } else {
            20
        };
        self.project_job(
            seconds,
            op.execute(self.client.clone(), project, root, digest),
        )
    }

    fn project_job(
        &self,
        seconds: u64,
        work: impl Future<Output = Result<Value, String>> + Send + 'static,
    ) -> Job {
        self.runtime.spawn(async move {
            let value = tokio::time::timeout(Duration::from_secs(seconds), work)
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
