//! Bounded HTTP checks for provider model discovery and generation.

use std::{collections::HashSet, time::Duration};

use reqwest::{
    Client, Response, StatusCode, Url,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
    redirect, retry,
};
use serde_json::{Value, json};
use work_node_api::api::{DiscoveredProviderModel, ProviderApi};
pub use work_node_api::api::{ProviderProbeAction as Request, ProviderProbeOutput as Output};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const INVALID_ENDPOINT: &str = "请输入不含凭据、查询或片段的 HTTP(S) 服务地址。";
const INVALID_KEY: &str = "请输入有效的 API 密钥。";
const INVALID_MODEL: &str = "请输入有效的模型 ID。";
const INVALID_RESPONSE: &str = "供应商返回了无效的协议响应。";
const LARGE_RESPONSE: &str = "供应商响应超出大小限制。";
const API_ROOT_HINT: &str = "请填写供应商的 API 根地址（例如以 /v1 结尾），并核对所选 API 协议。";

pub async fn run(
    api: ProviderApi,
    base_url: String,
    key: String,
    request: Request,
) -> Result<Output, String> {
    run_with_headers(api, &base_url, &key, false, &HeaderMap::new(), &[], request).await
}

pub(crate) async fn run_with_headers(
    api: ProviderApi,
    base_url: &str,
    key: &str,
    bearer: bool,
    configured_headers: &HeaderMap,
    stored_secrets: &[String],
    request: Request,
) -> Result<Output, String> {
    let mut secrets: Vec<_> = stored_secrets.iter().map(String::as_str).collect();
    for value in configured_headers.values() {
        if let Ok(value) = std::str::from_utf8(value.as_bytes()) {
            collect_header_secrets(value, &mut secrets);
        }
    }
    let mut headers = configured_headers.clone();
    if !key.is_empty() {
        secrets.push(key);
    }
    if api == ProviderApi::AnthropicMessages {
        headers
            .entry(HeaderName::from_static("anthropic-version"))
            .or_insert(HeaderValue::from_static("2023-06-01"));
    }
    if !key.is_empty() {
        let (header, credential) = credential_header(api, key, bearer)?;
        headers.insert(header, credential);
    }
    headers
        .entry(ACCEPT)
        .or_insert(HeaderValue::from_static("application/json"));
    let sent_key = !key.is_empty()
        || configured_headers
            .iter()
            .any(|(name, value)| credential_header_name(name.as_str()) && !value.is_empty());
    let (suffix, body) = match &request {
        Request::Models | Request::ModelsWithCapabilities => ("models", None),
        Request::Test(model) => {
            if !valid_model_id(model, &secrets) {
                return Err(INVALID_MODEL.into());
            }
            let (suffix, body) = generation_request(api, model);
            (suffix, Some(body))
        }
    };
    let url = endpoint(api, base_url, suffix)?;
    let client = Client::builder()
        .redirect(redirect::Policy::none())
        .referer(false)
        .no_proxy()
        .retry(retry::never())
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|error| transport_error(&error))?;
    let build = |body: Option<&Value>| {
        let builder = match body {
            Some(body) => client.post(url.clone()).json(body),
            None => client.get(url.clone()),
        };
        builder.headers(headers.clone())
    };
    let mut response = build(body.as_ref())
        .send()
        .await
        .map_err(|error| transport_error(&error))?;
    if api == ProviderApi::OpenaiCompletions
        && matches!(
            response.status(),
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
        )
        && let Some(mut body) = body
        && let Some(object) = body.as_object_mut()
        && let Some(limit) = object.remove("max_completion_tokens")
    {
        object.insert("max_tokens".into(), limit);
        response = build(Some(&body))
            .send()
            .await
            .map_err(|error| transport_error(&error))?;
    }
    check_response(&response, &request, sent_key)?;
    let value = read_response(response).await?;
    if !value["error"].is_null() {
        return Err(INVALID_RESPONSE.into());
    }
    match request {
        Request::Models | Request::ModelsWithCapabilities => {
            Ok(model_list(&value, &secrets, &request)?)
        }
        Request::Test(_) if valid_generation(api, &value) => Ok(Output::Tested),
        Request::Test(_) => Err(INVALID_RESPONSE.into()),
    }
}

fn check_response(response: &Response, request: &Request, sent_key: bool) -> Result<(), String> {
    let status = response.status();
    if !status.is_success() {
        return Err(status_error(status, request, sent_key));
    }
    if response
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|content_type| {
            content_type
                .to_str()
                .ok()
                .and_then(|value| value.split(';').next())
                .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/html"))
        })
    {
        return Err(format!(
            "供应商返回了网页（HTTP {}）。{API_ROOT_HINT}",
            status.as_u16()
        ));
    }
    Ok(())
}

fn endpoint(api: ProviderApi, base_url: &str, suffix: &str) -> Result<Url, &'static str> {
    let (scheme, rest) = base_url.split_once("://").ok_or(INVALID_ENDPOINT)?;
    let authority = rest.split('/').next().unwrap_or_default();
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || base_url.len() > 2048
        || authority.is_empty()
        || authority.contains('@')
        || base_url.contains(['\\', '?', '#'])
        || base_url
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(INVALID_ENDPOINT);
    }
    let mut url = Url::parse(base_url).map_err(|_| INVALID_ENDPOINT)?;
    let path = url.path().trim_end_matches('/');
    let path = if path.is_empty() && api == ProviderApi::AnthropicMessages {
        "/v1"
    } else {
        path
    };
    url.set_path(&format!("{path}/{suffix}"));
    Ok(url)
}

fn credential_header(
    api: ProviderApi,
    key: &str,
    bearer: bool,
) -> Result<(HeaderName, HeaderValue), &'static str> {
    if key.is_empty() || key.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return Err(INVALID_KEY);
    }
    let (name, value) = match api {
        ProviderApi::AnthropicMessages if !bearer => (
            HeaderName::from_static("x-api-key"),
            HeaderValue::from_str(key),
        ),
        _ => (
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {key}")),
        ),
    };
    let mut value = value.map_err(|_| INVALID_KEY)?;
    value.set_sensitive(true);
    Ok((name, value))
}

fn status_error(status: StatusCode, request: &Request, sent_key: bool) -> String {
    let hint = match status {
        status if status.is_redirection() => {
            return format!(
                "供应商返回了重定向（HTTP {}）。{API_ROOT_HINT}",
                status.as_u16()
            );
        }
        StatusCode::UNAUTHORIZED if !sent_key => "请检查服务商的授权配置。",
        StatusCode::UNAUTHORIZED => "请核对 API 密钥和所选 API 协议。",
        StatusCode::FORBIDDEN => "请核对密钥的接口和模型访问权限。",
        StatusCode::NOT_FOUND if matches!(request, Request::Test(_)) => {
            "请核对 API 根地址、所选协议和模型 ID。"
        }
        StatusCode::NOT_FOUND => API_ROOT_HINT,
        StatusCode::TOO_MANY_REQUESTS => "请核对供应商的限流和额度。",
        _ => "",
    };
    format!("供应商返回 HTTP {}。{hint}", status.as_u16())
}

fn transport_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "供应商请求超时。".into()
    } else {
        "供应商请求失败。".into()
    }
}

async fn read_response(mut response: Response) -> Result<Value, String> {
    if response
        .content_length()
        .is_some_and(|size| size > MAX_RESPONSE_BYTES as u64)
    {
        return Err(LARGE_RESPONSE.into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| transport_error(&error))?
    {
        if chunk.len() > MAX_RESPONSE_BYTES - bytes.len() {
            return Err(LARGE_RESPONSE.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| INVALID_RESPONSE.into())
}

fn credential_header_name(name: &str) -> bool {
    ["auth", "key", "token", "secret", "cookie"]
        .iter()
        .any(|part| name.contains(part))
}

pub(super) fn collect_header_secrets<'a>(value: &'a str, secrets: &mut Vec<&'a str>) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    secrets.push(value);
    if let Some((scheme, token)) = value.split_once(char::is_whitespace)
        && (scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic"))
        && !token.trim().is_empty()
    {
        secrets.push(token.trim());
    }
}

fn valid_model_id(id: &str, secrets: &[&str]) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id.trim() == id
        && !id.chars().any(|ch| {
            ch.is_control()
                || matches!(ch, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !secrets.iter().any(|secret| id.contains(secret))
}

fn model_list(value: &Value, secrets: &[&str], request: &Request) -> Result<Output, &'static str> {
    let data = value["data"].as_array().ok_or(INVALID_RESPONSE)?;
    let mut seen = HashSet::new();
    let entries = data.iter().filter_map(|entry| {
        let id = entry["id"].as_str()?;
        (valid_model_id(id, secrets) && seen.insert(id)).then_some((id, entry))
    });
    if *request == Request::Models {
        Ok(Output::Models(
            entries.map(|(id, _)| id.to_owned()).collect(),
        ))
    } else {
        Ok(Output::ModelsWithCapabilities(
            entries
                .map(|(id, entry)| discovered_model(id, entry, secrets))
                .collect(),
        ))
    }
}

pub(crate) const MAX_TOKEN_LIMIT: u64 = 100_000_000;

#[derive(Clone, Copy)]
pub(super) enum CapabilityList {
    Thinking,
    Input,
}

impl CapabilityList {
    pub(super) fn limit(self) -> usize {
        match self {
            Self::Thinking => 32,
            Self::Input => 2,
        }
    }

    pub(super) fn accepts(self, token: &str, secrets: &[&str]) -> bool {
        valid_model_id(token, secrets)
            && match self {
                Self::Thinking => token.len() <= 64 && !token.chars().any(char::is_whitespace),
                Self::Input => matches!(token, "text" | "image"),
            }
    }
}

fn declared_list(
    value: &Value,
    field: Option<&str>,
    kind: CapabilityList,
    secrets: &[&str],
) -> Option<Vec<String>> {
    let entries = value.as_array()?;
    let mut values = Vec::new();
    for entry in entries {
        let Some(token) = field.map_or(entry, |key| &entry[key]).as_str() else {
            continue;
        };
        if kind.accepts(token, secrets) && !values.iter().any(|v| v == token) {
            values.push(token.to_owned());
            if values.len() == kind.limit() {
                break;
            }
        }
    }
    (entries.is_empty() || !values.is_empty()).then_some(values)
}

fn discovered_model(id: &str, entry: &Value, secrets: &[&str]) -> DiscoveredProviderModel {
    let token_limit = |value: &Value| value.as_u64().filter(|n| (1..=MAX_TOKEN_LIMIT).contains(n));
    let context_window =
        token_limit(&entry["context_window"]).or_else(|| token_limit(&entry["context_length"]));
    let max_tokens = [
        &entry["max_output_tokens"],
        &entry["max_completion_tokens"],
        &entry["max_tokens"],
        &entry["top_provider"]["max_completion_tokens"],
    ]
    .into_iter()
    .filter_map(token_limit)
    .find(|limit| context_window.is_none_or(|window| *limit <= window));
    DiscoveredProviderModel {
        id: id.into(),
        reasoning: entry["reasoning"]
            .as_bool()
            .or_else(|| entry["supports_reasoning"].as_bool()),
        supported_thinking_levels: declared_list(
            &entry["supported_reasoning_levels"],
            Some("effort"),
            CapabilityList::Thinking,
            secrets,
        )
        .or_else(|| {
            declared_list(
                &entry["reasoning_levels"],
                None,
                CapabilityList::Thinking,
                secrets,
            )
        }),
        input: declared_list(
            &entry["modalities"]["input"],
            None,
            CapabilityList::Input,
            secrets,
        )
        .or_else(|| {
            declared_list(
                &entry["input_modalities"],
                None,
                CapabilityList::Input,
                secrets,
            )
        })
        .or_else(|| {
            declared_list(
                &entry["architecture"]["input_modalities"],
                None,
                CapabilityList::Input,
                secrets,
            )
        }),
        context_window,
        max_tokens,
    }
}

fn generation_request(api: ProviderApi, model: &str) -> (&'static str, Value) {
    let prompt = "Reply with OK.";
    let messages = json!([{ "role": "user", "content": prompt }]);
    match api {
        ProviderApi::OpenaiCompletions => (
            "chat/completions",
            json!({ "model": model, "messages": messages, "max_completion_tokens": 32, "stream": false }),
        ),
        ProviderApi::OpenaiResponses => (
            "responses",
            json!({ "model": model, "input": prompt, "max_output_tokens": 32, "stream": false, "store": false }),
        ),
        ProviderApi::AnthropicMessages => (
            "messages",
            json!({ "model": model, "messages": messages, "max_tokens": 16, "stream": false }),
        ),
    }
}

fn valid_generation(api: ProviderApi, value: &Value) -> bool {
    match api {
        ProviderApi::OpenaiCompletions => value["choices"].as_array().is_some_and(|choices| {
            choices.iter().any(|choice| {
                let message = &choice["message"];
                message["role"] == "assistant"
                    && (message["content"].is_string()
                        || message["refusal"].is_string()
                        || (choice["finish_reason"] == "length" && message["content"].is_null()))
            })
        }),
        ProviderApi::OpenaiResponses => {
            if value["object"] != "response" {
                return false;
            }
            let Some(output) = value["output"].as_array() else {
                return false;
            };
            match value["status"].as_str() {
                Some("completed") => output.iter().any(|item| {
                    item["type"] == "message"
                        && item["role"] == "assistant"
                        && item["content"].as_array().is_some_and(|content| {
                            content.iter().any(|block| match block["type"].as_str() {
                                Some("output_text") => block["text"].is_string(),
                                Some("refusal") => block["refusal"].is_string(),
                                _ => false,
                            })
                        })
                }),
                // Reasoning can consume the entire output budget before any text is emitted.
                Some("incomplete") => value["incomplete_details"]["reason"] == "max_output_tokens",
                _ => false,
            }
        }
        ProviderApi::AnthropicMessages => {
            value["type"] == "message"
                && value["role"] == "assistant"
                && value["content"].as_array().is_some_and(|content| {
                    content
                        .iter()
                        .any(|block| block["type"] == "text" && block["text"].is_string())
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        runtime::Builder,
        time::timeout,
    };

    const KEY: &str = "loopback";

    fn with_runtime(test: impl Future<Output = ()>) {
        Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async { timeout(Duration::from_secs(5), test).await.unwrap() });
    }

    async fn read_request(stream: &mut TcpStream) -> (String, Option<Value>) {
        let mut bytes = Vec::new();
        let mut buffer = [0; 2048];
        loop {
            let read = stream.read(&mut buffer).await.unwrap();
            assert!(read > 0 && bytes.len() + read <= 4096);
            bytes.extend_from_slice(&buffer[..read]);
            let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
                continue;
            };
            let headers = std::str::from_utf8(&bytes[..end]).unwrap();
            let length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .map_or(0, |length| length.parse::<usize>().unwrap());
            if bytes.len() >= end + 4 + length {
                let body = (length > 0).then(|| serde_json::from_slice(&bytes[end + 4..]).unwrap());
                return (headers.into(), body);
            }
        }
    }

    async fn exchange(
        api: ProviderApi,
        base_path: &str,
        request: Request,
        response: String,
    ) -> (Result<Output, String>, String, Option<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}{base_path}", listener.local_addr().unwrap());
        let server = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let wire = read_request(&mut stream).await;
            // The client can close early when a response exceeds its byte limit.
            let _ = stream.write_all(response.as_bytes()).await;
            wire
        };
        let (result, (headers, body)) =
            tokio::join!(run(api, base_url, KEY.into(), request), server);
        (result, headers, body)
    }

    fn http_response(status: &str, extra_headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{extra_headers}\r\n{body}",
            body.len()
        )
    }

    fn assert_auth(api: ProviderApi, headers: &str) {
        let carrying_key: Vec<_> = headers.lines().filter(|line| line.contains(KEY)).collect();
        let expected = if api == ProviderApi::AnthropicMessages {
            assert!(
                headers
                    .lines()
                    .any(|line| line == "anthropic-version: 2023-06-01")
            );
            format!("x-api-key: {KEY}")
        } else {
            assert!(!headers.contains("anthropic-version:"));
            format!("authorization: Bearer {KEY}")
        };
        assert_eq!(carrying_key, [expected.as_str()]);
    }

    #[test]
    fn endpoints_preserve_prefixes_and_require_explicit_http_authority() {
        let anthropic = ProviderApi::AnthropicMessages;
        let openai = ProviderApi::OpenaiCompletions;
        assert_eq!(
            endpoint(anthropic, "https://fixture.invalid", "models")
                .unwrap()
                .path(),
            "/v1/models"
        );
        assert_eq!(
            endpoint(openai, "https://fixture.invalid", "models")
                .unwrap()
                .path(),
            "/models"
        );
        assert_eq!(
            endpoint(
                anthropic,
                "https://fixture.invalid/reverse%2Fproxy/v1/",
                "messages"
            )
            .unwrap()
            .path(),
            "/reverse%2Fproxy/v1/messages"
        );
        for invalid in [
            "",
            "fixture.invalid/v1",
            "file://fixture.invalid/v1",
            "http:fixture.invalid://v1",
            "http:///fixture.invalid",
            "https://@fixture.invalid",
            "https://user@fixture.invalid",
            "https://fixture.invalid?",
            "https://fixture.invalid#",
            "https://fixture.invalid\\other",
            "https://fixture.invalid/\n/v1",
        ] {
            assert_eq!(
                endpoint(anthropic, invalid, "models"),
                Err(INVALID_ENDPOINT)
            );
        }
    }

    #[test]
    fn lists_models_and_filters_unusable_or_credential_bearing_ids() {
        with_runtime(async {
            let reply = json!({ "data": [
                { "id": "vendor/first", "display_name": KEY },
                { "id": format!("echo-{KEY}") },
                { "id": "bad\ncontrol" },
                { "id": "bad\u{202e}direction" },
                { "id": " padded " },
                { "id": "x".repeat(201) },
                { "id": "vendor/first" },
                { "id": "vendor/second" }
            ] });
            for (api, base_path, path) in [
                (
                    ProviderApi::OpenaiResponses,
                    "/gateway/v1/",
                    "/gateway/v1/models",
                ),
                (ProviderApi::AnthropicMessages, "", "/v1/models"),
            ] {
                let response = http_response("200 OK", "", &reply.to_string());
                let (result, headers, body) =
                    exchange(api, base_path, Request::Models, response).await;
                let Ok(Output::Models(ids)) = result else {
                    panic!("model list check failed")
                };
                assert_eq!(ids, ["vendor/first", "vendor/second"]);
                assert_eq!(
                    headers.lines().next().unwrap(),
                    format!("GET {path} HTTP/1.1")
                );
                assert_auth(api, &headers);
                assert!(body.is_none());
            }
        });
    }

    #[test]
    fn discovers_only_declared_capabilities_and_filters_credentials() {
        with_runtime(async {
            let reply = json!({"data":[
                {"id":"magpie", "reasoning":true, "context_window":200_000,
                 "supported_reasoning_levels":[{"effort":"high","description":KEY},{"effort":KEY},{"effort":"low"},{"effort":"high"}],
                 "modalities":{"input":["text",KEY,"image","text"],"output":["audio"]}},
                {"id":"magpie", "max_output_tokens":8192}, {"id":KEY},
                {"id":"small", "reasoning":false, "reasoning_levels":["medium","low"], "max_output_tokens":4096},
                {"id":"bare", "name":KEY, "reasoning":"true", "supported_reasoning_levels":[{"effort":KEY}],
                 "modalities":{"input":[KEY]}, "context_window":-2, "max_output_tokens":"8192"}
            ]});
            let (result, _, _) = exchange(
                ProviderApi::OpenaiCompletions,
                "/v1",
                Request::ModelsWithCapabilities,
                http_response("200 OK", "", &reply.to_string()),
            )
            .await;
            let output = serde_json::to_value(result.unwrap()).unwrap();
            assert_eq!(
                output,
                json!({"type":"modelsWithCapabilities","value":[
                    {"id":"magpie","reasoning":true,"supportedThinkingLevels":["high","low"],"input":["text","image"],"contextWindow":200_000},
                    {"id":"small","reasoning":false,"supportedThinkingLevels":["medium","low"],"maxTokens":4096},
                    {"id":"bare"}
                ]})
            );
        });
    }

    #[test]
    fn discovery_filters_configured_header_values_but_keeps_protocol_defaults() {
        with_runtime(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let mut headers = HeaderMap::new();
            headers.insert("x-tenant", HeaderValue::from_static("Basic private-tenant"));
            headers.insert("x-feature", HeaderValue::from_static("image"));
            headers.insert("x-region", HeaderValue::from_str("région").unwrap());
            headers.insert("x-empty", HeaderValue::from_static(""));
            let service = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (headers, _) = read_request(&mut stream).await;
                assert!(headers.contains("x-tenant: Basic private-tenant"));
                let body = json!({"data":[{"id":"model", "reasoning_levels":["echo-private-tenant", "région", "model-header", "2023-06-01", "application/json", "high"], "input_modalities":["text", "image"]}]});
                stream
                    .write_all(http_response("200 OK", "", &body.to_string()).as_bytes())
                    .await
                    .unwrap();
            };
            let stored = ["model-header".into()];
            let (result, ()) = tokio::join!(
                run_with_headers(
                    ProviderApi::AnthropicMessages,
                    &url,
                    "",
                    false,
                    &headers,
                    &stored,
                    Request::ModelsWithCapabilities
                ),
                service
            );
            assert_eq!(
                serde_json::to_value(result.unwrap()).unwrap(),
                json!({"type":"modelsWithCapabilities", "value":[{"id":"model", "supportedThinkingLevels":["2023-06-01", "application/json", "high"], "input":["text"]}]})
            );
        });
    }

    #[test]
    fn discovers_bounded_architecture_and_top_provider_fallbacks() {
        let mut entry = json!({"architecture":{"input_modalities":["text","audio","image","text"]}, "context_length":8192, "top_provider":{"max_completion_tokens":2048}});
        let fallback = discovered_model("m", &entry, &[]);
        assert_eq!(fallback.input.unwrap(), ["text", "image"]);
        assert_eq!(
            (fallback.context_window, fallback.max_tokens),
            (Some(8192), Some(2048))
        );

        entry["input_modalities"] = json!([]);
        entry["context_window"] = json!(4096);
        entry["max_tokens"] = json!(1024);
        let primary = discovered_model("m", &entry, &[]);
        assert_eq!(primary.input, Some(vec![]));
        assert_eq!(
            (primary.context_window, primary.max_tokens),
            (Some(4096), Some(1024))
        );

        let invalid = discovered_model(
            "m",
            &json!({"architecture":{"input_modalities":["audio"]}, "context_length":8192,"top_provider":{"max_completion_tokens":8193}}),
            &[],
        );
        assert_eq!(invalid.input, None);
        assert_eq!(invalid.max_tokens, None);
    }

    #[test]
    fn discovers_provider_defined_efforts_with_exact_spelling_and_order() {
        let levels = [
            "minimal",
            "low",
            "medium",
            "high",
            "xhigh",
            "ultra",
            "persistent",
        ];
        let advertised: Vec<_> = levels
            .iter()
            .map(|level| json!({"effort": level, "description": KEY}))
            .collect();
        let entry = json!({"id":"vendor/reasoner", "supports_reasoning":true,
            "context_window":272_000, "max_output_tokens":128_000,
            "input_modalities":["text","image"], "supported_reasoning_levels":advertised});
        let model = discovered_model("vendor/reasoner", &entry, &[KEY]);
        assert_eq!(model.supported_thinking_levels.unwrap(), levels);
        assert_eq!(model.input.unwrap(), ["text", "image"]);
        assert_eq!(model.reasoning, Some(true));
        assert_eq!(model.context_window, Some(272_000));
        assert_eq!(model.max_tokens, Some(128_000));
    }

    #[test]
    fn filters_invalid_efforts_before_applying_the_list_limit() {
        let max = "é".repeat(32);
        let mut levels = vec![
            String::new(),
            "bad token".into(),
            "bad\u{2003}token".into(),
            "ctl\u{001b}".into(),
            "bidi\u{202e}".into(),
            format!("{max}x"),
            format!("prefix{KEY}"),
            "Ultra".into(),
            "ultra".into(),
            "Ultra".into(),
            max.clone(),
        ];
        levels.extend((0..40).map(|n| format!("effort-{n}")));
        let model = discovered_model("m", &json!({"reasoning_levels":levels}), &[KEY]);
        let efforts = model.supported_thinking_levels.unwrap();
        assert_eq!(&efforts[..3], &["Ultra", "ultra", &max]);
        assert_eq!(efforts.len(), 32);
        assert_eq!(efforts.last().unwrap(), "effort-28");
    }

    #[test]
    fn handles_empty_declarations_and_bounds_without_fabricating_defaults() {
        let model = discovered_model(
            "m",
            &json!({"context_window":1024,"max_output_tokens":2048,
            "modalities":{"input":[]}, "supported_reasoning_levels":[], "reasoning_levels":["low"]}),
            &[],
        );
        assert_eq!(model.context_window, Some(1024));
        assert_eq!(model.max_tokens, None);
        assert_eq!(model.input, Some(vec![]));
        assert_eq!(model.supported_thinking_levels, Some(vec![]));
        let model = discovered_model(
            "m",
            &json!({"reasoning_levels":["low","high"],
            "modalities":{"input":["image"]}, "context_window":100_000_001,"max_tokens":0}),
            &["low", "image"],
        );
        assert_eq!(model.supported_thinking_levels, Some(vec!["high".into()]));
        assert_eq!(model.input, None);
        assert_eq!(model.context_window, None);
        assert_eq!(model.max_tokens, None);
    }

    #[test]
    fn sends_generation_for_each_protocol_and_returns_only_success() {
        with_runtime(async {
            for (api, path, limit, reply) in [
                (
                    ProviderApi::OpenaiCompletions,
                    "/gateway/v1/chat/completions",
                    "max_completion_tokens",
                    json!({
                        "choices": [{ "message": { "role": "assistant", "content": KEY } }]
                    }),
                ),
                (
                    ProviderApi::OpenaiResponses,
                    "/gateway/v1/responses",
                    "max_output_tokens",
                    json!({
                        "object": "response", "status": "completed", "error": null,
                        "output": [{ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": KEY }] }]
                    }),
                ),
                (
                    ProviderApi::AnthropicMessages,
                    "/gateway/v1/messages",
                    "max_tokens",
                    json!({
                        "type": "message", "role": "assistant", "content": [{ "type": "text", "text": KEY }]
                    }),
                ),
            ] {
                let response = http_response("200 OK", "", &reply.to_string());
                let (result, headers, body) = exchange(
                    api,
                    "/gateway/v1/",
                    Request::Test("fixture-model".into()),
                    response,
                )
                .await;
                assert!(matches!(result, Ok(Output::Tested)));
                assert_eq!(
                    headers.lines().next().unwrap(),
                    format!("POST {path} HTTP/1.1")
                );
                assert_auth(api, &headers);
                let body = body.unwrap();
                assert_eq!(body["model"], "fixture-model");
                assert_eq!(body["stream"], false);
                let prompt = if api == ProviderApi::OpenaiResponses {
                    assert_eq!(body["store"], false);
                    &body["input"]
                } else {
                    assert_eq!(body["messages"][0]["role"], "user");
                    &body["messages"][0]["content"]
                };
                assert_eq!(prompt, "Reply with OK.");
                assert!(matches!(body[limit].as_u64(), Some(1..=32)));
                assert!(!body.to_string().contains(KEY));
            }
        });
    }

    #[test]
    fn reports_safe_http_and_protocol_errors() {
        with_runtime(async {
            let api = ProviderApi::OpenaiCompletions;
            for (status, body, expected) in [
                (
                    "401 Unauthorized",
                    KEY.to_owned(),
                    "供应商返回 HTTP 401。请核对 API 密钥和所选 API 协议。",
                ),
                (
                    "404 Not Found",
                    KEY.to_owned(),
                    "供应商返回 HTTP 404。请核对 API 根地址、所选协议和模型 ID。",
                ),
                (
                    "200 OK",
                    json!({ "error": { "message": KEY } }).to_string(),
                    INVALID_RESPONSE,
                ),
                (
                    "200 OK",
                    json!({ "data": [{ "id": KEY }] }).to_string(),
                    INVALID_RESPONSE,
                ),
                ("200 OK", KEY.to_owned(), INVALID_RESPONSE),
            ] {
                let response = http_response(status, "", &body);
                let (result, _, _) =
                    exchange(api, "/v1", Request::Test("fixture-model".into()), response).await;
                assert_eq!(result.err().as_deref(), Some(expected));
            }
            let result = run(
                api,
                "http://127.0.0.1:1".into(),
                KEY.into(),
                Request::Test(KEY.into()),
            )
            .await;
            assert_eq!(result.err().as_deref(), Some(INVALID_MODEL));
        });
    }

    #[test]
    fn tests_an_openai_compatible_endpoint_without_a_key_and_retries_legacy_token_limit() {
        with_runtime(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/v1", listener.local_addr().unwrap());
            let service = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (headers, body) = read_request(&mut stream).await;
                assert!(!headers.contains("authorization:"));
                assert_eq!(body.unwrap()["max_completion_tokens"], 32);
                stream
                    .write_all(
                        http_response("400 Bad Request", "connection: close\r\n", "{}").as_bytes(),
                    )
                    .await
                    .unwrap();
                drop(stream);
                let (mut stream, _) = listener.accept().await.unwrap();
                let (headers, body) = read_request(&mut stream).await;
                let body = body.unwrap();
                assert!(!headers.contains("authorization:"));
                assert_eq!(body["max_tokens"], 32);
                assert!(body.get("max_completion_tokens").is_none());
                let success = json!({"choices":[{"message":{"role":"assistant","content":"OK"}}]});
                stream
                    .write_all(http_response("200 OK", "", &success.to_string()).as_bytes())
                    .await
                    .unwrap();
            };
            let (result, ()) = tokio::join!(
                run(
                    ProviderApi::OpenaiCompletions,
                    url,
                    String::new(),
                    Request::Test("local-model".into()),
                ),
                service
            );
            assert!(matches!(result, Ok(Output::Tested)));
        });
    }

    #[test]
    fn declines_redirects_and_cross_origin_credential_forwarding() {
        with_runtime(async {
            let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let location = format!(
                "location: http://{}/models\r\n",
                target.local_addr().unwrap()
            );
            let response = http_response("307 Temporary Redirect", &location, KEY);
            let exchange = exchange(
                ProviderApi::AnthropicMessages,
                "",
                Request::Models,
                response,
            );
            let (observation, (result, _, _)) = tokio::join!(
                timeout(Duration::from_millis(200), target.accept()),
                exchange
            );
            assert!(observation.is_err());
            assert_eq!(
                result.err().unwrap(),
                format!("供应商返回了重定向（HTTP 307）。{API_ROOT_HINT}")
            );
        });
    }

    #[test]
    fn identifies_an_html_page_instead_of_a_model_catalog() {
        with_runtime(async {
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\n\r\n{KEY}",
                KEY.len()
            );
            let (result, _, _) = exchange(
                ProviderApi::OpenaiResponses,
                "/gateway",
                Request::Models,
                response,
            )
            .await;
            assert_eq!(
                result.err().unwrap(),
                format!("供应商返回了网页（HTTP 200）。{API_ROOT_HINT}")
            );
        });
    }

    #[test]
    fn limits_declared_and_chunked_response_bodies() {
        with_runtime(async {
            let body = "x".repeat(MAX_RESPONSE_BYTES + 1);
            for response in [
                http_response("200 OK", "", &body),
                format!(
                    "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                    body.len()
                ),
            ] {
                let (result, _, _) = exchange(
                    ProviderApi::OpenaiCompletions,
                    "/v1",
                    Request::Models,
                    response,
                )
                .await;
                assert_eq!(result.err().as_deref(), Some(LARGE_RESPONSE));
            }
        });
    }
}
