//! Project-scoped local history. Only explicit continuation admits a writer.
use super::{LocalError, LocalWorkspace, ReplyKind, SessionSummary, WorkspaceError, service};
use rpi_extcore::service::LocalSessionSummary;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use work_node_api::api::SavedConversation;

fn catalog_error((kind, body): (ReplyKind, Value)) -> LocalError {
    LocalError::Service {
        kind,
        message: body["error"]
            .as_str()
            .unwrap_or("Native session catalog unavailable")
            .into(),
    }
}

impl LocalWorkspace {
    pub async fn saved_conversations(
        &self,
        project: &str,
    ) -> Result<Vec<SavedConversation>, WorkspaceError> {
        let _lease = self.inner.lifecycle.read().await;
        let service = self.project_service(project)?;
        let mut index = service::local_session_index(&service, project, false)
            .await
            .map_err(catalog_error)?;
        let mut rows = Vec::new();
        while index.has_more() {
            for item in index.next_page().await.map_err(catalog_error)? {
                let session = item.session;
                rows.push(SavedConversation {
                    title: session
                        .title
                        .or(item.first_prompt)
                        .unwrap_or_default()
                        .chars()
                        .take(100)
                        .collect(),
                    modified: session.modified_at_ms.unwrap_or(session.created_at_ms),
                    id: session.id,
                });
            }
        }
        Ok(rows)
    }

    pub async fn continue_saved_conversation(
        &self,
        project: &str,
        id: &str,
    ) -> Result<SessionSummary, WorkspaceError> {
        let lease = self.inner.lifecycle.clone().read_owned().await;
        let service = self.project_service(project)?;
        if self.contains_agent_session(id)? {
            return Err(LocalError::InvalidInput("Not a native session".into()).into());
        }
        let owner = self.clone();
        let project = project.to_owned();
        let id = id.to_owned();
        tokio::spawn(async move {
            let _lease = lease;
            let summary = owner
                .explicit_native_open(&service, &id, Some(project))
                .await?;
            owner.enrich_summary(&service, summary)
        })
        .await
        .map_err(|_| LocalError::Initialization("Saved session worker failed".into()))?
    }

    pub async fn preview_saved_conversation(
        &self,
        project: &str,
        id: &str,
    ) -> Result<Vec<Value>, WorkspaceError> {
        let _lease = self.inner.lifecycle.read().await;
        let service = self.project_service(project)?;
        let mut index = service::local_session_index(&service, project, false)
            .await
            .map_err(catalog_error)?;
        while index.has_more() {
            if let Some(row) = index
                .next_page()
                .await
                .map_err(catalog_error)?
                .into_iter()
                .find(|row| row.session.id == id)
            {
                return tokio::task::spawn_blocking(move || recent_text(row))
                    .await
                    .map_err(|_| LocalError::Initialization("Saved preview worker failed".into()))?
                    .map_err(Into::into);
            }
        }
        Err(LocalError::NotFound("saved session".into()).into())
    }
}

// The native --session-preview command is Unix-only. Sample a fixed window of
// committed v4 text entries, never acquiring a lease, repairing a torn tail,
// loading tools, or treating the preview as live state or a resumable cursor.
fn recent_text(row: LocalSessionSummary) -> Result<Vec<Value>, LocalError> {
    const WINDOW: u64 = 4 * 1024 * 1024;
    let invalid = || LocalError::InvalidInput("Saved conversation changed or unavailable".into());
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(row.path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(invalid());
    }
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    (&mut reader).take(65537).read_line(&mut line)?;
    if line.len() > 65536 || !line.ends_with('\n') {
        return Err(invalid());
    }
    let header: Value = serde_json::from_str(&line)?;
    if header["kind"] != "header"
        || header["version"] != 4
        || header["id"] != row.session.id
        || header["cwd"].as_str() != row.session.cwd.to_str()
    {
        return Err(invalid());
    }
    let start = metadata.len().saturating_sub(WINDOW).max(line.len() as u64);
    if start > line.len() as u64 {
        reader.seek(SeekFrom::Start(start - 1))?;
    }
    let mut bytes = Vec::new();
    reader
        .take(metadata.len().saturating_sub(start) + 1)
        .read_to_end(&mut bytes)?;
    let mut lines = bytes.split_inclusive(|b| *b == b'\n');
    if start > line.len() as u64 {
        lines.next();
    }
    let mut entries = std::collections::HashMap::new();
    let mut leaf = None;
    for line in lines.filter(|line| line.ends_with(b"\n")) {
        let entry: Value = serde_json::from_slice(line)?;
        if entry["kind"] == "lane" && entry["lane"] == "main" {
            leaf = entry["leafId"].as_str().map(str::to_owned);
        } else if entry["kind"] == "entry" {
            let id = entry["id"].as_str().ok_or_else(invalid)?.to_owned();
            if entry["lane"] == "main" {
                leaf = Some(id.clone());
            }
            // Older parents outside this window are intentionally not fetched.
            let parent = entry["parentId"]
                .as_str()
                .filter(|p| entries.contains_key(*p));
            let msg = &entry["message"];
            let mut item = json!({"parentId":parent});
            if entry["type"] == "message"
                && matches!(msg["role"].as_str(), Some("user" | "assistant"))
            {
                let content = &msg["content"];
                let text = content.as_str().map_or_else(
                    || {
                        content
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|b| b["type"] == "text")
                            .filter_map(|b| b["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    },
                    str::to_owned,
                );
                if !text.trim().is_empty() {
                    item["type"] = json!("message");
                    item["message"] = json!({"role":msg["role"],"content":text.chars().take(8192).collect::<String>()});
                }
            }
            if entries.insert(id, item).is_some() {
                return Err(invalid());
            }
        }
    }
    let mut messages =
        rpi_extcore::history::branch_messages_from_entries(&entries, leaf.as_deref())
            .map_err(|_| invalid())?;
    messages.drain(..messages.len().saturating_sub(40));
    Ok(messages)
}
