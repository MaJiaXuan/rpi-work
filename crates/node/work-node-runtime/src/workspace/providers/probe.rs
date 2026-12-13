//! Probe the saved node configuration without returning its credentials.

use super::{
    LocalWorkspace, Snapshot, WorkspaceError, conflict, id_ok, invalid, project_definition,
    snapshot,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use std::time::Duration;
use work_node_api::api::{ProviderDefinition, ProviderProbeOutput, ProviderProbeRequest};

struct Target {
    definition: ProviderDefinition,
    key: String,
    bearer: bool,
    headers: HeaderMap,
    stored_secrets: Vec<String>,
}

const UNRESOLVED_KEY: &str = "节点无法读取已配置的 API Key，请检查服务商的授权设置。";
const INVALID_HEADERS: &str = "节点无法使用已保存的请求头，请检查服务商配置。";

impl LocalWorkspace {
    pub async fn provider_probe(
        &self,
        request: ProviderProbeRequest,
    ) -> Result<ProviderProbeOutput, WorkspaceError> {
        if !id_ok(&request.id) {
            return Err(invalid("invalid provider identity"));
        }
        let Ok(_permit) = self.inner.resource_workers.try_acquire() else {
            return Ok(ProviderProbeOutput::Failed(
                "节点正在处理其他资源请求，请稍后重试。".into(),
            ));
        };
        let ProviderProbeRequest {
            id,
            expected_revision,
            action,
        } = request;
        let target = self
            .provider_io(move |store| {
                let current = snapshot(store)?;
                if current.revision != expected_revision {
                    return Err(conflict(
                        "provider configuration changed; refresh before retrying",
                    ));
                }
                let raw = &current.models["providers"][&id];
                let definition = project_definition(&id, raw, &current.auth[&id])
                    .ok_or_else(|| invalid("provider has no saved, supported definition"))?;
                Ok(target(&current, raw, definition))
            })
            .await?;
        let Target {
            definition,
            key,
            bearer,
            headers,
            stored_secrets,
        } = match target {
            Ok(target) => target,
            Err(message) => return Ok(ProviderProbeOutput::Failed(message.into())),
        };
        let result = tokio::time::timeout(
            Duration::from_secs(13),
            crate::provider_probe::run_with_headers(
                definition.api,
                &definition.base_url,
                &key,
                bearer,
                &headers,
                &stored_secrets,
                action,
            ),
        )
        .await;
        Ok(match result {
            Ok(Ok(output)) => output,
            Ok(Err(message)) => ProviderProbeOutput::Failed(message),
            Err(_) => ProviderProbeOutput::Failed("供应商请求超时。".into()),
        })
    }
}

fn target(
    current: &Snapshot,
    raw: &Value,
    definition: ProviderDefinition,
) -> Result<Target, &'static str> {
    let auth = &current.auth[&definition.id];
    let stored_key = (auth["type"] == "api_key")
        .then(|| auth["key"].as_str())
        .flatten();
    let configured_key = raw["apiKey"].as_str();
    let key = stored_key
        .and_then(|value| resolve_value(value, &auth["env"]))
        .or_else(|| configured_key.and_then(|value| resolve_value(value, &Value::Null)));
    let headers = saved_headers(raw)?;
    let has_header_auth = ["authorization", "x-api-key", "cf-aig-authorization"]
        .iter()
        .any(|header| headers.get(*header).is_some_and(|value| !value.is_empty()));
    if key.is_none() && !has_header_auth {
        if auth["type"] == "oauth" {
            return Err("此服务商使用订阅授权。请在会话模型选择器中查看可用模型。");
        }
        if !auth.is_null() || !raw["apiKey"].is_null() {
            return Err(UNRESOLVED_KEY);
        }
    }
    Ok(Target {
        definition,
        key: key.unwrap_or_default(),
        bearer: raw["authHeader"].as_bool().unwrap_or(false),
        headers,
        stored_secrets: super::saved_secrets(raw, auth),
    })
}

fn saved_headers(raw: &Value) -> Result<HeaderMap, &'static str> {
    let mut headers = HeaderMap::new();
    if raw["headers"].is_null() {
        return Ok(headers);
    }
    let entries = raw["headers"].as_object().ok_or(INVALID_HEADERS)?;
    if entries.len() > 128 {
        return Err(INVALID_HEADERS);
    }
    for (name, raw) in entries {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| INVALID_HEADERS)?;
        if matches!(
            name.as_str(),
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "proxy-connection"
                | "proxy-authorization"
                | "upgrade"
                | "te"
                | "trailer"
                | "expect"
        ) {
            continue;
        }
        let raw = raw.as_str().ok_or(INVALID_HEADERS)?;
        let value = resolve_value(raw, &Value::Null).ok_or(INVALID_HEADERS)?;
        let mut value = HeaderValue::from_str(&value).map_err(|_| INVALID_HEADERS)?;
        value.set_sensitive(true);
        headers.insert(name, value);
    }
    Ok(headers)
}

// Use the native literal escapes and explicit environment references. Control
// requests never run a shell command from models.json or auth.json.
pub(super) fn resolve_value(raw: &str, overlay: &Value) -> Option<String> {
    if raw.starts_with('!') {
        return None;
    }
    let mut value = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((prefix, after)) = rest.split_once('$') {
        value.push_str(prefix);
        if let Some(escaped) = after.strip_prefix('$') {
            value.push('$');
            rest = escaped;
        } else if let Some(escaped) = after.strip_prefix('!') {
            value.push('!');
            rest = escaped;
        } else if let Some((name, tail)) = after.strip_prefix('{').and_then(|v| v.split_once('}')) {
            if env_name(name) == name && !name.is_empty() {
                value.push_str(&environment(name, overlay)?);
            } else {
                value.push('$');
                value.push_str(&after[..name.len() + 2]);
            }
            rest = tail;
        } else {
            let name = env_name(after);
            if name.is_empty() {
                value.push('$');
            } else {
                value.push_str(&environment(name, overlay)?);
            }
            rest = &after[name.len()..];
        }
    }
    value.push_str(rest);
    (value.len() <= 8192 && !value.trim().is_empty()).then_some(value)
}

fn env_name(value: &str) -> &str {
    if !value
        .as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
    {
        return "";
    }
    let end = value
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
        .count();
    &value[..end]
}

fn environment(name: &str, overlay: &Value) -> Option<String> {
    overlay[name]
        .as_str()
        .map(str::to_owned)
        .or_else(|| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_saved_literal_escapes_and_env_references_without_commands() {
        let env = json!({"TOKEN_PART":"two"});
        assert_eq!(
            resolve_value("$!one-$$-$(literal)-${TOKEN_PART}", &env),
            Some("!one-$-$(literal)-two".into())
        );
        assert_eq!(resolve_value("!echo disabled", &env), None);
    }
}
