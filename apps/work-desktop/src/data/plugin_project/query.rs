//! Read-only queries shared by panels and the built-in desktop tool.
use super::{decode, sha, visible};
use serde::Deserialize;
use serde_json::{Value, json};
use work_client::WorkspaceClient;
use work_core::api::ProjectSearchQuery;
use work_plugin_api::ProjectQuery;

mod git;

// The private representation prevents callers from constructing an unchecked query.
pub(crate) struct Query(Request);

enum Request {
    List(Directory),
    Read(File),
    Search(ProjectSearchQuery),
    Status(Status),
    Diff(Diff),
    History(History),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Directory {
    path: String,
    cursor: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    path: String,
    #[serde(default)]
    offset: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    #[serde(default)]
    offset: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Diff {
    path: String,
    staged: bool,
    #[serde(default)]
    offset: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    path: String,
}
impl Query {
    pub(crate) fn parse(kind: ProjectQuery, args: Value) -> Result<Self, String> {
        let query = match kind {
            ProjectQuery::List => Request::List(decode(args)?),
            ProjectQuery::Read => Request::Read(decode(args)?),
            ProjectQuery::Search => Request::Search(decode(args)?),
            ProjectQuery::Status => Request::Status(decode(args)?),
            ProjectQuery::Diff => Request::Diff(decode(args)?),
            ProjectQuery::History => Request::History(decode(args)?),
        };
        let valid = match &query {
            Request::List(dir) => dir.path.is_empty() || visible(&dir.path),
            Request::Read(file) => visible(&file.path),
            Request::Diff(diff) => visible(&diff.path),
            Request::History(history) => visible(&history.path),
            Request::Search(q) => {
                (q.directory.is_empty() || visible(&q.directory))
                    && !q.query.trim().is_empty()
                    && q.query.len() <= 256
            }
            Request::Status(_) => true,
        };
        if !valid {
            return Err("Invalid or restricted query argument".into());
        }
        Ok(Self(query))
    }

    pub(super) async fn execute(self, client: &WorkspaceClient, id: &str) -> Result<Value, String> {
        match self.0 {
            Request::List(Directory { path, cursor }) => {
                let listing = client
                    .files_page(id, &path, cursor.as_deref())
                    .await
                    .map_err(|_| "Cannot read directory. Refresh the first page.")?;
                Ok(json!(listing))
            }
            Request::Read(File { path, offset }) => {
                let file = client
                    .file(id, &path)
                    .await
                    .map_err(|_| "Project text file unavailable")?;
                if file.path != path {
                    return Err("File path changed".into());
                }
                page(&file.content, offset)
            }
            Request::Search(q) => search(client, id, q).await,
            Request::Status(Status { offset }) => git::status(client, id, offset).await,
            Request::Diff(diff) => git::diff(client, id, diff).await,
            Request::History(History { path }) => git::history(client, id, &path).await,
        }
    }
}

pub(super) fn page(text: &str, offset: usize) -> Result<Value, String> {
    let tail = text.get(offset..).ok_or("Invalid UTF-8 byte offset")?;
    let end = offset + tail.floor_char_boundary(8192.min(tail.len()));
    Ok(
        json!({"content":&text[offset..end], "sha256":sha(text), "nextOffset":(end<text.len()).then_some(end)}),
    )
}

async fn search(
    client: &WorkspaceClient,
    id: &str,
    q: ProjectSearchQuery,
) -> Result<Value, String> {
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
