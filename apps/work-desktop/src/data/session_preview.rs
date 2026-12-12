//! A best-effort read of the native saved transcript. Never starts an agent.
use super::{Node, Snapshot};
use serde::Deserialize;
use serde_json::Value;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, task::JoinHandle};

const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct Preview {
    #[serde(rename = "sessionId")]
    session_id: String,
    messages: Vec<Value>,
}

fn decode(id: &str, bytes: &[u8]) -> Option<Vec<Value>> {
    let preview: Preview = serde_json::from_slice(bytes).ok()?;
    (preview.session_id == id
        && !preview.messages.is_empty()
        && preview.messages.len() <= work_client::MESSAGE_PAGE_SIZE as usize
        && preview.messages.iter().all(Value::is_object))
    .then_some(preview.messages)
}

async fn read(id: &str, project: &Path) -> Option<Vec<Value>> {
    let dir = crate::host_mode::preview_directory(project).ok()?;
    let mut child = Command::new(work_host::setup::runtime_executable().ok()?)
        .current_dir(project)
        .args(["--session-preview", id, "--session-dir"])
        .arg(dir)
        .env("RPI_OFFLINE", "1")
        .env("RPI_DISABLE_UPDATE_CHECK", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES || !child.wait().await.ok()?.success() {
        return None;
    }
    decode(id, &bytes)
}

impl Node {
    pub(crate) fn preview_session(
        &self,
        snapshot: &Snapshot,
        index: usize,
    ) -> Option<JoinHandle<Option<Vec<Value>>>> {
        let item = snapshot.sessions.get(index)?;
        if !self.is_local()
            || item.deleted
            || item.project_removed
            || uuid::Uuid::parse_str(&item.id).is_err()
        {
            return None;
        }
        let (_, project) = snapshot
            .registered_projects()
            .find(|(_, p)| p.id == item.project_id)?;
        let root = std::path::PathBuf::from(&project.path);
        if !root.is_absolute() {
            return None;
        }
        let id = item.id.clone();
        Some(self.runtime.spawn(async move {
            tokio::time::timeout(Duration::from_secs(2), read(&id, &root))
                .await
                .ok()
                .flatten()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_requested_nonempty_message_window_is_accepted() {
        let bytes = br#"{"sessionId":"a","messages":[{"role":"user","content":"hello"}]}"#;
        assert_eq!(decode("a", bytes).unwrap()[0]["content"], "hello");
        assert!(decode("b", bytes).is_none());
        assert!(decode("a", b"unsupported option").is_none());
        assert!(decode("a", br#"{"sessionId":"a","messages":[]}"#).is_none());
        assert!(decode("a", br#"{"sessionId":"a","messages":[null]}"#).is_none());
    }
}
