//! Git responses must not reveal hidden paths, including rename sources.
use super::{Diff, page, visible};
use serde_json::{Value, json};
use work_client::WorkspaceClient;

async fn visible_changes(
    client: &WorkspaceClient,
    id: &str,
) -> Result<work_client::GitStatus, String> {
    let mut status = client
        .git_status(id)
        .await
        .map_err(|_| "Git status unavailable")?;
    status
        .files
        .retain(|f| visible(&f.path) && f.original_path.as_deref().is_none_or(visible));
    Ok(status)
}

pub(super) async fn status(
    client: &WorkspaceClient,
    id: &str,
    offset: usize,
) -> Result<Value, String> {
    let status = visible_changes(client, id).await?;
    let files = status.files.get(offset..).ok_or("Refresh Git status")?;
    let count = files.len().min(50);
    Ok(
        json!({"isRepository":status.is_repository,"branch":status.branch,"files":&files[..count],"nextOffset":(count<files.len()).then_some(offset+count)}),
    )
}

pub(super) async fn diff(client: &WorkspaceClient, id: &str, query: Diff) -> Result<Value, String> {
    let Diff {
        path,
        staged,
        offset,
    } = query;
    let status = visible_changes(client, id).await?;
    if !status
        .files
        .iter()
        .any(|f| f.path == path && (if staged { f.staged } else { f.unstaged }))
    {
        return Err("No visible change in this scope".into());
    }
    let diff = client
        .diff(id, &path, staged)
        .await
        .map_err(|_| "Diff unavailable")?;
    page(&diff.patch, offset)
}

pub(super) async fn history(
    client: &WorkspaceClient,
    id: &str,
    path: &str,
) -> Result<Value, String> {
    let mut history = client
        .git_file_history(id, path)
        .await
        .map_err(|_| "File history unavailable")?;
    history
        .entries
        .retain(|e| visible(&e.path) && e.previous_path.as_deref().is_none_or(visible));
    Ok(json!(history))
}
