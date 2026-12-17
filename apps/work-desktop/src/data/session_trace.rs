//! Read-only trace data for a session-scoped desktop inspector.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use work_client::{ClientError, MessageWindowQuery, canonical_entry_id};
use work_core::api::LangfuseQuery;
use work_viewmodel::config_requests::bounded;

use super::Node;

const PAGE_SIZE: u64 = 32;
const PAGE_BYTES: usize = 56 * 1024;
const PREVIEW_BYTES: usize = 4096;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    before_id: String,
    leaf_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    cursor: Option<Cursor>,
}

impl Node {
    pub(crate) fn read_langfuse_trace(
        &self,
        session: String,
        arguments: Value,
    ) -> Result<JoinHandle<Result<Value, String>>, String> {
        let query: LangfuseQuery =
            serde_json::from_value(arguments).map_err(|_| "Invalid Langfuse trace query")?;
        let client = self.client.clone();
        Ok(self.runtime.spawn(async move {
            let page = bounded(
                "读取 Langfuse 调用链",
                client.langfuse_trace(&session, query),
            )
            .await
            .map_err(langfuse_error)?;
            serde_json::to_value(page).map_err(|error| error.to_string())
        }))
    }

    pub(crate) fn read_session_trace(
        &self,
        session: String,
        arguments: Value,
    ) -> Result<JoinHandle<Result<Value, String>>, String> {
        let request: Request = serde_json::from_value(arguments)
            .map_err(|_| "Expected an optional session trace cursor")?;
        let client = self.client.clone();
        Ok(self.runtime.spawn(async move {
            let operation = "读取会话调用链";
            match request.cursor {
                Some(cursor) => {
                    let query = MessageWindowQuery {
                        limit: PAGE_SIZE,
                        before_id: Some(cursor.before_id),
                        leaf_id: Some(cursor.leaf_id),
                        ..Default::default()
                    };
                    let page = bounded(operation, client.message_window(&session, &query))
                        .await
                        .map_err(|error| error.to_string())?;
                    project_page(
                        &page.messages,
                        page.leaf_id,
                        page.has_more_before,
                        PAGE_BYTES,
                    )
                }
                None => {
                    let snapshot =
                        bounded(operation, client.snapshot_with_limit(&session, PAGE_SIZE))
                            .await
                            .map_err(|error| error.to_string())?;
                    if snapshot.session_id != session {
                        return Err("The node returned a different session".into());
                    }
                    project_page(
                        &snapshot.messages,
                        snapshot.leaf_id,
                        snapshot.has_more || snapshot.truncated,
                        PAGE_BYTES,
                    )
                }
            }
        }))
    }
}

fn langfuse_error(error: ClientError) -> String {
    match error {
        ClientError::Api { message, .. }
            if message == "Langfuse is not configured on this node" =>
        {
            "此节点尚未配置 Langfuse。请在节点的数据目录添加 langfuse-read.json 后刷新。".into()
        }
        error => error.to_string(),
    }
}

#[derive(Default)]
struct TraceSize(usize);

impl std::io::Write for TraceSize {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn project_page(
    messages: &[Value],
    leaf_id: Option<String>,
    mut has_more: bool,
    budget: usize,
) -> Result<Value, String> {
    let mut bytes = 0;
    let mut projected = Vec::new();
    let mut first_id = None;
    for (index, message) in messages.iter().enumerate().rev() {
        let id = canonical_entry_id(message);
        if let Some(entry) = project_message(message, id, index) {
            let mut entry_size = TraceSize::default();
            serde_json::to_writer(&mut entry_size, &entry).map_err(|error| error.to_string())?;
            bytes += entry_size.0 + 1;
            if bytes > budget {
                if first_id.is_none() {
                    return Err("A session trace entry exceeds the inspector size limit".into());
                }
                has_more = true;
                break;
            }
            projected.push(entry);
        }
        first_id = id;
    }
    projected.reverse();
    let next_cursor = match (has_more, first_id, leaf_id) {
        (true, Some(id), Some(leaf_id)) => Some(Cursor {
            before_id: id.into(),
            leaf_id,
        }),
        _ => None,
    };
    let mut page = json!({
        "olderUnavailable": has_more && next_cursor.is_none(),
        "nextCursor": next_cursor,
    });
    page["messages"] = Value::Array(projected);
    Ok(page)
}

fn project_message(message: &Value, id: Option<&str>, index: usize) -> Option<Value> {
    let role = message["role"].as_str()?;
    let content = &message["content"];
    let mut entry = match role {
        "user" => json!({ "text": text_preview(content) }),
        "assistant" => {
            let tool_calls = content
                .as_array()
                .into_iter()
                .flatten()
                .filter(|block| block["type"] == "toolCall");
            let preview_budget = (8192 / tool_calls.clone().count().max(1)).min(1024);
            let calls = tool_calls
                .filter_map(|block| {
                    Some(json!({
                        "id": block["id"].as_str()?,
                        "name": block["name"].as_str()?,
                        "input": json_preview(&block["arguments"], preview_budget),
                    }))
                })
                .collect::<Vec<_>>();
            json!({
                "text": text_preview(content),
                "model": message["model"].as_str().map(|value| preview(value, 256)),
                "provider": message["provider"].as_str().map(|value| preview(value, 256)),
                "stopReason": message["stopReason"].as_str().map(|value| preview(value, 128)),
                "error": message["errorMessage"].as_str().map(|value| preview(value, 1024)),
                "usage": usage(&message["usage"]),
                "calls": calls,
            })
        }
        "toolResult" => json!({
            "callId": message["toolCallId"].as_str(),
            "name": message["toolName"].as_str(),
            "isError": message["isError"].as_bool(),
            "text": text_preview(content),
            "usage": usage(&message["usage"]),
        }),
        "compaction" | "compactionSummary" | "branchSummary" => json!({
            "text": message["summary"].as_str().map_or_else(
                || text_preview(content),
                |summary| preview(summary, PREVIEW_BYTES),
            ),
        }),
        _ => return None,
    };
    entry["id"] = id.map_or_else(|| json!(index), |id| json!(id));
    entry["role"] = json!(role);
    entry["timestamp"] = json!(message["timestamp"].as_i64());
    Some(entry)
}

fn usage(value: &Value) -> Value {
    if !value.is_object() {
        return Value::Null;
    }
    json!({
        "input": value["input"].as_i64(),
        "output": value["output"].as_i64(),
        "cacheRead": value["cacheRead"].as_i64(),
        "cacheWrite": value["cacheWrite"].as_i64(),
        "totalTokens": value["totalTokens"].as_i64(),
        "cost": value["cost"]["total"].as_f64(),
    })
}

fn text_preview(content: &Value) -> Preview {
    if let Some(text) = content.as_str() {
        return preview(text, PREVIEW_BYTES);
    }
    let mut text = String::new();
    for block in content.as_array().into_iter().flatten() {
        let part = match block["type"].as_str() {
            Some("text") => block["text"].as_str().unwrap_or_default(),
            Some("image") => "[图片]",
            _ => continue,
        };
        if part.is_empty() {
            continue;
        }
        if !text.is_empty() {
            if text.len() == PREVIEW_BYTES {
                return Preview {
                    text,
                    truncated: true,
                };
            }
            text.push('\n');
        }
        let max = PREVIEW_BYTES - text.len();
        text.push_str(&part[..part.floor_char_boundary(max)]);
        if part.len() > max {
            return Preview {
                text,
                truncated: true,
            };
        }
    }
    Preview {
        text,
        truncated: false,
    }
}

#[derive(Serialize)]
struct Preview {
    text: String,
    truncated: bool,
}

fn preview(text: &str, max: usize) -> Preview {
    Preview {
        text: text[..text.floor_char_boundary(max)].into(),
        truncated: text.len() > max,
    }
}

fn json_preview(value: &Value, max: usize) -> Option<Preview> {
    if value.is_null() {
        return None;
    }
    let mut bytes = Vec::new();
    let result = serde_json::to_writer_pretty(
        PreviewWriter {
            bytes: &mut bytes,
            max,
        },
        value,
    );
    let valid = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?,
    };
    Some(Preview {
        text: valid.into(),
        truncated: result.is_err(),
    })
}

struct PreviewWriter<'a> {
    bytes: &'a mut Vec<u8>,
    max: usize,
}

impl std::io::Write for PreviewWriter<'_> {
    fn write(&mut self, chunk: &[u8]) -> std::io::Result<usize> {
        let count = chunk.len().min(self.max - self.bytes.len());
        self.bytes.extend_from_slice(&chunk[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_trace_projects_call_ids_usage_and_bounded_payloads() {
        let messages = [
            json!({"entryId":"generation", "role":"assistant", "model":"demo",
            "usage":{"totalTokens":42, "cost":{"total":0.002}}, "content":[
                {"type":"thinking", "thinking":"private reasoning"},
                {"type":"toolCall", "id":"call", "name":"read", "arguments":{"path":"示".repeat(4096)}},
            ]}),
            json!({"entryId":"result", "role":"toolResult", "toolCallId":"call", "isError":true,
                "content":[{"type":"image", "data":"image data"},{"type":"text", "text":"missing file"}]}),
        ];
        let page = project_page(&messages, Some("result".into()), false, PAGE_BYTES).unwrap();
        let entries = page["messages"].as_array().unwrap();
        assert_eq!(entries[0]["usage"]["totalTokens"], 42);
        assert_eq!(entries[0]["calls"][0]["id"], entries[1]["callId"]);
        assert_eq!(entries[0]["calls"][0]["input"]["truncated"], true);
        assert_eq!(entries[1]["text"]["text"], "[图片]\nmissing file");
        assert_eq!(entries[1]["isError"], true);
        assert!(!page.to_string().contains("private reasoning"));
        assert!(!page.to_string().contains("image data"));
    }

    #[test]
    fn session_trace_keeps_the_cursor_at_the_first_consumed_entry() {
        let messages = [
            json!({"entryId":"old", "role":"user", "content":"长".repeat(300)}),
            json!({"entryId":"middle", "role":"system"}),
            json!({"entryId":"current", "role":"user", "content":"Latest"}),
        ];
        let page = project_page(&messages, Some("leaf".into()), false, 400).unwrap();
        assert_eq!(page["messages"].as_array().unwrap().len(), 1);
        assert_eq!(page["messages"][0]["id"], "current");
        assert_eq!(
            page["nextCursor"],
            json!({"beforeId":"middle", "leafId":"leaf"})
        );
        let legacy = project_page(&messages[2..], None, true, PAGE_BYTES).unwrap();
        assert_eq!(legacy["olderUnavailable"], true);
        assert!(legacy["nextCursor"].is_null());
    }
}
