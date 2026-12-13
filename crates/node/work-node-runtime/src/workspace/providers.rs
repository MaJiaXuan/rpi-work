//! Native provider configuration and discovery through the node’s rpi executable.
use super::resources::{conflict, invalid, plain_directory};
use super::{LocalError, LocalWorkspace, Path, PathBuf, WorkspaceError, WorkspaceFileLock};
use crate::provider_probe::{CapabilityList, MAX_TOKEN_LIMIT};
use fs2::FileExt;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::{Read, Write},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use work_node_api::api::{
    CredentialLocation, NativeReleaseBlock, NativeReleaseReport, ProviderAction, ProviderCatalog,
    ProviderDefaults, ProviderDefinition, ProviderEntry, ProviderModelRef, ProviderMutation,
    ProviderReceipt, StoredCredential,
};

mod probe;
mod subscriptions;

const LIMIT: u64 = 2 * 1024 * 1024;
const MAX_PROVIDERS: usize = 1024;
pub(super) struct Store {
    root: Option<PathBuf>,
    salt: [u8; 32],
    pub gate: Arc<tokio::sync::Mutex<()>>,
    login: tokio::sync::Mutex<Option<subscriptions::Login>>,
}
impl Store {
    pub fn new() -> Result<Self, LocalError> {
        let root = match std::env::var_os("RPI_CODING_AGENT_DIR") {
            Some(path) => Some(PathBuf::from(path)).filter(|p| p.is_absolute()),
            None => std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".rpi/agent")),
        };
        let mut salt = [0; 32];
        getrandom::fill(&mut salt).map_err(|_| {
            LocalError::Initialization("provider revision entropy unavailable".into())
        })?;
        Ok(Self {
            root,
            salt,
            gate: Arc::new(tokio::sync::Mutex::new(())),
            login: tokio::sync::Mutex::new(None),
        })
    }
    pub(super) fn save_default_thinking(&self, level: &str) -> Result<(), WorkspaceError> {
        let _lock = lock_provider_files(self)?;
        let root = self.root()?;
        let name = "settings.json";
        let before = read(root, name)?;
        let mut settings = document(before.as_deref())?;
        if settings["defaultThinkingLevel"] == level {
            return Ok(());
        }
        settings["defaultThinkingLevel"] = json!(level);
        write_document(root, name, &settings, || {
            if read(root, name)? == before {
                Ok(())
            } else {
                Err(conflict("native settings changed while saving"))
            }
        })
    }

    pub(super) fn root(&self) -> Result<&Path, WorkspaceError> {
        self.root.as_deref().ok_or_else(|| {
            LocalError::Unsupported(
                "set an absolute RPI_CODING_AGENT_DIR before starting the node".into(),
            )
            .into()
        })
    }
}
fn storage() -> WorkspaceError {
    LocalError::Service { kind: rpi_extcore::reply::ReplyKind::Unavailable,
        message: "provider storage unavailable; refresh before retrying; no credentials are included in diagnostics".into() }.into()
}
fn ordinary(meta: &std::fs::Metadata) -> bool {
    let ordinary = meta.is_file() && !meta.file_type().is_symlink();
    #[cfg(windows)]
    let ordinary = {
        use std::os::windows::fs::MetadataExt;
        ordinary && meta.file_attributes() & 0x400 == 0
    };
    ordinary
}
fn read(root: &Path, name: &str) -> Result<Option<Vec<u8>>, WorkspaceError> {
    // Validate every existing ancestor even if the final directory is absent.
    for ancestor in root.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => {
                plain_directory(ancestor, false).map_err(|_| storage())?;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(storage()),
        }
    }
    let path = root.join(name);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(storage()),
    };
    if !ordinary(&meta) || meta.len() > LIMIT {
        return Err(storage());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| storage())?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| storage())?;
    if bytes.len() as u64 > LIMIT {
        return Err(storage());
    }
    Ok(Some(bytes))
}
fn uncomment(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let (mut string, mut escape) = (false, false);
    while let Some(ch) = chars.next() {
        if !string && ch == '/' && chars.peek() == Some(&'/') {
            for c in chars.by_ref() {
                if c == '\n' {
                    out.push(c);
                    break;
                }
            }
            continue;
        }
        out.push(ch);
        if escape {
            escape = false;
        } else if string && ch == '\\' {
            escape = true;
        } else if ch == '"' {
            string = !string;
        }
    }
    out
}
// Reject duplicate keys rather than silently discarding unrelated definitions
// during an edit. serde_json::Value alone accepts last-key-wins input.
struct Unique(Value);
impl<'de> serde::Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Unique;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON without duplicate fields")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(json!(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(json!(v)))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(json!(v)))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Unique, E> {
                Ok(Unique(json!(v)))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(json!(v)))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Unique, A::Error> {
                let mut out = Vec::new();
                while let Some(Unique(v)) = seq.next_element()? {
                    out.push(v);
                }
                Ok(Unique(Value::Array(out)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Unique, A::Error> {
                let mut out = Map::new();
                while let Some((k, Unique(v))) = map.next_entry::<String, Unique>()? {
                    if out.contains_key(&k) {
                        return Err(serde::de::Error::custom("duplicate configuration field"));
                    }
                    out.insert(k, v);
                }
                Ok(Unique(Value::Object(out)))
            }
        }
        d.deserialize_any(Visitor)
    }
}
fn document(bytes: Option<&[u8]>) -> Result<Value, WorkspaceError> {
    let Some(bytes) = bytes else {
        return Ok(json!({}));
    };
    let text = std::str::from_utf8(bytes).map_err(|_| storage())?;
    let Unique(value) = serde_json::from_str(&uncomment(text)).map_err(|_| storage())?;
    if !value.is_object() {
        return Err(storage());
    }
    Ok(value)
}
struct Snapshot {
    models: Value,
    auth: Value,
    defaults: Option<ProviderDefaults>,
    revision: String,
}
fn snapshot(store: &Store) -> Result<Snapshot, WorkspaceError> {
    let root = store.root()?;
    let model_bytes = read(root, "models.json")?;
    let auth_bytes = read(root, "auth.json")?;
    let models = document(model_bytes.as_deref())?;
    let auth = document(auth_bytes.as_deref())?;
    if models
        .get("providers")
        .is_some_and(|p| p.as_object().is_none_or(|p| p.len() > MAX_PROVIDERS))
        || auth.as_object().is_some_and(|p| p.len() > MAX_PROVIDERS)
    {
        return Err(storage());
    }
    let mut h = Sha256::new();
    h.update(store.salt);
    let defaults = read(root, "settings.json")
        .and_then(|bytes| document(bytes.as_deref()))
        .ok()
        .map(|settings| {
            let field = |key: &str| {
                settings[key]
                    .as_str()
                    .filter(|value| text_ok(value, 200))
                    .map(str::to_owned)
            };
            ProviderDefaults {
                can_set_thinking: true,
                thinking_level: field("defaultThinkingLevel"),
                provider: field("defaultProvider"),
                model: field("defaultModel"),
            }
        });
    h.update(serde_json::to_vec(&defaults).map_err(|_| storage())?);
    for bytes in [&model_bytes, &auth_bytes] {
        h.update([u8::from(bytes.is_some())]);
        h.update(
            bytes
                .as_ref()
                .map_or(0u64, |b| b.len() as u64)
                .to_le_bytes(),
        );
        if let Some(b) = bytes {
            h.update(b);
        }
    }
    Ok(Snapshot {
        models,
        auth,
        defaults,
        revision: format!("{:x}", h.finalize()),
    })
}
fn id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && s != "."
        && s != ".."
}
fn text_ok(s: &str, max: usize) -> bool {
    s.len() <= max && !s.chars().any(char::is_control)
}
fn valid_list(values: &[String], kind: CapabilityList, secrets: &[&str]) -> bool {
    values.len() <= kind.limit()
        && values
            .iter()
            .enumerate()
            .all(|(i, value)| kind.accepts(value, secrets) && !values[..i].contains(value))
}

fn validate(d: &ProviderDefinition) -> Result<(), WorkspaceError> {
    if !id_ok(&d.id) || !text_ok(&d.name, 160) || d.models.len() > 128 || d.base_url.len() > 2048 {
        return Err(invalid(
            "invalid provider identity/name/model count/endpoint length",
        ));
    }
    let url = url::Url::parse(&d.base_url)
        .map_err(|_| invalid("provider endpoint must be an absolute HTTP(S) URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || d.base_url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid(
            "provider endpoint rejects credentials, query, fragment and whitespace",
        ));
    }
    let mut ids = BTreeSet::new();
    for m in &d.models {
        if m.id.is_empty()
            || !text_ok(&m.id, 200)
            || m.id.trim() != m.id
            || !text_ok(&m.name, 200)
            || !ids.insert(&m.id)
            || m.input
                .as_ref()
                .is_some_and(|v| !valid_list(v, CapabilityList::Input, &[]))
            || m.supported_thinking_levels
                .as_ref()
                .is_some_and(|v| !valid_list(v, CapabilityList::Thinking, &[]))
            || m.context_window == Some(0)
            || m.max_tokens == Some(0)
            || m.context_window.is_some_and(|v| v > MAX_TOKEN_LIMIT)
            || m.max_tokens.is_some_and(|v| v > MAX_TOKEN_LIMIT)
            || m.context_window
                .zip(m.max_tokens)
                .is_some_and(|(c, t)| t > c)
        {
            return Err(invalid(
                "invalid or duplicate provider model; token bounds are 1..100000000 and maxTokens <= contextWindow",
            ));
        }
    }
    Ok(())
}
fn optional_type(raw: &Value, key: &str, check: fn(&Value) -> bool) -> bool {
    raw.get(key).is_none_or(|v| v.is_null() || check(v))
}
// Compare against stored credentials without evaluating native config expressions.
fn saved_secrets(raw: &Value, auth: &Value) -> Vec<String> {
    let mut secrets = Vec::new();
    for value in [
        &raw["apiKey"],
        &auth["key"],
        &auth["access"],
        &auth["refresh"],
    ] {
        if let Some(secret) = value.as_str().filter(|s| !s.is_empty()) {
            secrets.push(secret);
        }
    }
    let model_headers = raw["models"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| &m["headers"]);
    for headers in std::iter::once(&raw["headers"])
        .chain(model_headers)
        .filter_map(Value::as_object)
    {
        for value in headers.values().filter_map(Value::as_str) {
            crate::provider_probe::collect_header_secrets(value, &mut secrets);
        }
    }
    // A write-only key containing a dollar sign or leading exclamation mark
    // is escaped in native storage. Match the literal spelling in model data.
    let mut spellings = BTreeSet::new();
    for value in secrets {
        spellings.insert(value.to_owned());
        if value.contains('$') {
            spellings.insert(value.replace("$!", "!").replace("$$", "$"));
        }
    }
    spellings.into_iter().collect()
}

// A native list outside the supported vocabulary stays in the raw model. An
// unrelated edit must neither expose its contents nor rewrite it.
fn projected_list(value: &Value, kind: CapabilityList, secrets: &[&str]) -> Option<Vec<String>> {
    let items = value.as_array()?;
    if items.len() > kind.limit() {
        return None;
    }
    let values = items
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    valid_list(&values, kind, secrets).then_some(values)
}

fn project_definition(id: &str, raw: &Value, auth: &Value) -> Option<ProviderDefinition> {
    if !optional_type(raw, "name", Value::is_string) {
        return None;
    }
    let stored = saved_secrets(raw, auth);
    let secrets: Vec<_> = stored.iter().map(String::as_str).collect();
    let mut models = Vec::new();
    for m in raw
        .get("models")
        .map_or(Some(&[][..]), |v| v.as_array().map(Vec::as_slice))?
    {
        if !optional_type(m, "name", Value::is_string)
            || !optional_type(m, "reasoning", Value::is_boolean)
            || !optional_type(m, "contextWindow", Value::is_u64)
            || !optional_type(m, "maxTokens", Value::is_u64)
        {
            return None;
        }
        models.push(work_node_api::api::ProviderModel {
            id: m.get("id")?.as_str()?.into(),
            name: m
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into(),
            reasoning: m.get("reasoning").and_then(Value::as_bool),
            input: projected_list(&m["input"], CapabilityList::Input, &secrets),
            supported_thinking_levels: projected_list(
                &m["supportedThinkingLevels"],
                CapabilityList::Thinking,
                &secrets,
            ),
            context_window: m.get("contextWindow").and_then(Value::as_u64),
            max_tokens: m.get("maxTokens").and_then(Value::as_u64),
        });
    }
    let d = ProviderDefinition {
        id: id.into(),
        name: raw
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        api: serde_json::from_value(raw.get("api")?.clone()).ok()?,
        base_url: raw.get("baseUrl")?.as_str()?.into(),
        models,
    };
    validate(&d).ok()?;
    Some(d)
}
fn catalog(s: &Snapshot) -> ProviderCatalog {
    let defs = s.models.get("providers").and_then(Value::as_object);
    let ids: BTreeSet<_> = defs
        .into_iter()
        .flat_map(Map::keys)
        .chain(s.auth.as_object().into_iter().flat_map(Map::keys))
        .collect();
    let providers = ids
        .into_iter()
        .filter(|id| id_ok(id))
        .map(|id| {
            let raw = defs.and_then(|m| m.get(id));
            let definition = raw.and_then(|r| project_definition(id, r, &s.auth[id]));
            ProviderEntry {
                id: id.clone(),
                configured: raw.is_some(),
                config_key_present: raw
                    .and_then(|v| v.get("apiKey"))
                    .is_some_and(|v| !v.is_null()),
                stored_credential: match s.auth.get(id) {
                    None => StoredCredential::None,
                    Some(v) => match v.get("type").and_then(Value::as_str) {
                        Some("api_key") => StoredCredential::ApiKey,
                        Some("oauth") => StoredCredential::OAuth,
                        _ => StoredCredential::Other,
                    },
                },
                diagnostic: (raw.is_some() && definition.is_none())
                    .then(|| "高级或旧版定义未映射到表单；原文保留且不允许表单覆盖。可在节点端编辑，或显式删除后重新创建。".into()),
                definition,
            }
        })
        .collect();
    ProviderCatalog {
        model_capabilities: true,
        revision: s.revision.clone(),
        defaults: s.defaults.clone(),
        providers,
        available_models: Vec::new(),
    }
}
fn merge_definition(
    old: Option<&Value>,
    d: &ProviderDefinition,
    auth: &Value,
    extended: bool,
) -> Value {
    let mut raw = old
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let old_projection = old.and_then(|v| project_definition(&d.id, v, auth));
    if old_projection.as_ref().is_none_or(|p| p.name != d.name) {
        if d.name.is_empty() {
            raw.as_object_mut().expect("provider object").remove("name");
        } else {
            raw["name"] = json!(d.name);
        }
    }
    raw["api"] = json!(d.api);
    raw["baseUrl"] = json!(d.base_url);
    let models: Vec<_> = d
        .models
        .iter()
        .map(|model| {
            let old_model = old
                .and_then(|v| v.get("models"))
                .and_then(Value::as_array)
                .and_then(|ms| ms.iter().find(|m| m["id"] == model.id));
            let mut raw_model = old_model
                .cloned()
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
            let projected_model = old_projection
                .as_ref()
                .and_then(|p| p.models.iter().find(|m| m.id == model.id));
            let projected_json =
                projected_model.map(|m| serde_json::to_value(m).expect("model serialization"));
            for (k, v) in serde_json::to_value(model)
                .expect("provider model serialization")
                .as_object()
                .expect("model object")
            {
                // Keep absent/null/default spellings unchanged for unrelated edits.
                if projected_json.as_ref().and_then(|p| p.get(k)) == Some(v)
                    || (!extended
                        && k == "reasoning"
                        && v == false
                        && projected_model.is_some_and(|m| m.reasoning.is_none()))
                {
                    continue;
                }
                if v.is_null() || (k == "name" && v == "") {
                    raw_model.as_object_mut().expect("model object").remove(k);
                } else {
                    raw_model[k] = v.clone();
                }
            }
            raw_model
        })
        .collect();
    raw["models"] = json!(models);
    raw
}
// Native expands config strings; escape user input as LITERAL, never !command or
// $ENV interpolation. No resolver is called by this application.
fn literal(key: &str) -> String {
    let escaped = key.replace('$', "$$");
    escaped
        .strip_prefix('!')
        .map_or_else(|| escaped.clone(), |s| format!("$!{s}"))
}
fn validate_key(id: &str, key: &str) -> Result<(), WorkspaceError> {
    if id_ok(id) && !key.is_empty() && text_ok(key, 8192) {
        Ok(())
    } else {
        Err(invalid(
            "invalid provider identity or empty/oversized/control-character API key",
        ))
    }
}
fn check_action(action: &ProviderAction) -> Result<(), WorkspaceError> {
    match action {
        ProviderAction::SetDefaultModel {
            id,
            model,
            thinking_level,
        } => {
            if id_ok(id)
                && !model.is_empty()
                && text_ok(model, 200)
                && thinking_level
                    .as_ref()
                    .is_none_or(|level| CapabilityList::Thinking.accepts(level, &[]))
            {
                Ok(())
            } else {
                Err(invalid("invalid provider or model"))
            }
        }
        ProviderAction::Upsert { definition } => validate(definition),
        ProviderAction::UpsertWithKey { definition, key } => {
            validate(definition)?;
            validate_key(&definition.id, key)
        }
        ProviderAction::RemoveConfig { id } | ProviderAction::ClearCredential { id, .. } => {
            if id_ok(id) {
                Ok(())
            } else {
                Err(invalid("invalid provider identity"))
            }
        }
        ProviderAction::SetKey { id, key } => validate_key(id, key),
    }
}
fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}
fn write_one(
    store: &Store,
    before: &Snapshot,
    name: &str,
    value: &Value,
) -> Result<(), WorkspaceError> {
    write_document(store.root()?, name, value, || {
        // Recheck BOTH files immediately before publication, including external edits.
        if snapshot(store)?.revision != before.revision {
            return Err(conflict(
                "provider files changed externally; refresh before retry",
            ));
        }
        Ok(())
    })
}

fn write_document(
    root: &Path,
    name: &str,
    value: &Value,
    verify: impl FnOnce() -> Result<(), WorkspaceError>,
) -> Result<(), WorkspaceError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| storage())?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid("configuration document exceeds 2 MiB"));
    }
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| storage())?;
    let stage = root.join(format!(
        ".rpi-work-provider-{:x}.tmp",
        u128::from_le_bytes(nonce)
    ));
    let result = (|| {
        let mut file = private_options().open(&stage).map_err(|_| storage())?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| storage())?;
        verify()?;
        std::fs::rename(&stage, root.join(name)).map_err(|_| storage())?;
        #[cfg(unix)]
        File::open(root)
            .and_then(|f| f.sync_all())
            .map_err(|_| storage())?;
        Ok(())
    })();
    let _ = std::fs::remove_file(stage);
    result
}

fn lock_provider_files(store: &Store) -> Result<WorkspaceFileLock, WorkspaceError> {
    let root = store.root()?;
    plain_directory(root, true).map_err(|_| storage())?;
    let lock_path = root.join(".rpi-work-provider.lock");
    if let Ok(m) = std::fs::symlink_metadata(&lock_path) {
        if !ordinary(&m) {
            return Err(storage());
        }
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options.open(&lock_path).map_err(|_| storage())?;
    lock.try_lock_exclusive()
        .map_err(|_| conflict("provider configuration is busy"))?;
    Ok(WorkspaceFileLock(lock))
}

fn snapshot_at_revision(store: &Store, revision: &str) -> Result<Snapshot, WorkspaceError> {
    let current = snapshot(store)?;
    if current.revision != revision {
        return Err(conflict("provider catalog changed; refresh before editing"));
    }
    Ok(current)
}

fn save_default_model(
    store: &Store,
    provider: &str,
    model: &str,
    thinking: Option<&str>,
    revision: Option<&str>,
) -> Result<(), WorkspaceError> {
    if !id_ok(provider) || model.is_empty() || !text_ok(model, 200) {
        return Err(invalid("invalid provider or model"));
    }
    let root = store.root()?;
    let name = "settings.json";
    let before = read(root, name)?;
    let mut settings = document(before.as_deref())?;
    if settings["defaultProvider"] == provider
        && settings["defaultModel"] == model
        && thinking.is_none_or(|level| settings["defaultThinkingLevel"] == level)
    {
        return Ok(());
    }
    settings["defaultProvider"] = json!(provider);
    settings["defaultModel"] = json!(model);
    if let Some(level) = thinking {
        settings["defaultThinkingLevel"] = json!(level);
    }
    write_document(root, name, &settings, || {
        if read(root, name)? != before {
            return Err(conflict("native settings changed while saving"));
        }
        if let Some(revision) = revision {
            snapshot_at_revision(store, revision)?;
        }
        Ok(())
    })
}

fn set_default(
    store: &Store,
    before: &Snapshot,
    available: &[ProviderModelRef],
    id: &str,
    model: &str,
    thinking_level: Option<&String>,
) -> Result<ProviderReceipt, WorkspaceError> {
    let saved = project_definition(id, &before.models["providers"][id], &before.auth[id]);
    let configured = saved
        .as_ref()
        .and_then(|def| def.models.iter().find(|m| m.id == model));
    if configured.is_none()
        && !available
            .iter()
            .any(|entry| entry.provider == id && entry.id == model)
    {
        return Err(invalid("select a model from the node's available models"));
    }
    if let (Some(level), Some(entry)) = (thinking_level, configured)
        && (entry.reasoning == Some(false) && level != "off"
            || entry
                .supported_thinking_levels
                .as_ref()
                .is_some_and(|levels| !levels.contains(level)))
    {
        return Err(invalid("unsupported thinking level for the selected model"));
    }
    save_default_model(
        store,
        id,
        model,
        thinking_level.map(String::as_str),
        Some(&before.revision),
    )?;
    Ok(ProviderReceipt {
        catalog: catalog(&snapshot(store)?),
        requires_restart: false,
    })
}

fn mutate(
    store: &Store,
    request: &ProviderMutation,
    available: &[ProviderModelRef],
    extended: bool,
) -> Result<ProviderReceipt, WorkspaceError> {
    check_action(&request.action)?;
    if request.expected_revision.len() != 64 {
        return Err(invalid(
            "provider revision required; refresh before editing",
        ));
    }
    snapshot_at_revision(store, &request.expected_revision)?;
    let _lock = lock_provider_files(store)?;
    let before = snapshot_at_revision(store, &request.expected_revision)?;
    let mut models = before.models.clone();
    let mut auth = before.auth.clone();
    let (name, value) = match &request.action {
        ProviderAction::SetDefaultModel {
            id,
            model,
            thinking_level,
        } => {
            let level = thinking_level.as_ref();
            return set_default(store, &before, available, id, model, level);
        }
        ProviderAction::Upsert { definition }
        | ProviderAction::UpsertWithKey { definition, .. } => {
            if models.get("providers").is_none() {
                models["providers"] = json!({});
            }
            let providers = models["providers"]
                .as_object_mut()
                .expect("providers object");
            let old = providers.get(&definition.id);
            if old.is_some_and(|v| {
                project_definition(&definition.id, v, &auth[&definition.id]).is_none()
            }) {
                return Err(conflict(
                    "existing provider definition cannot be safely projected; keep original bytes and edit on the node or explicitly delete before recreating",
                ));
            }
            let mut secrets = saved_secrets(old.unwrap_or(&Value::Null), &auth[&definition.id]);
            if let ProviderAction::UpsertWithKey { key, .. } = &request.action {
                secrets.push(key.clone());
            }
            if definition.models.iter().any(|m| {
                m.supported_thinking_levels
                    .iter()
                    .flatten()
                    .chain(m.input.iter().flatten())
                    .any(|token| secrets.iter().any(|secret| token.contains(secret)))
            }) {
                return Err(invalid("invalid provider model capability"));
            }
            let mut merged = merge_definition(old, definition, &auth[&definition.id], extended);
            if let ProviderAction::UpsertWithKey { key, .. } = &request.action {
                if old.is_none() && providers.len() >= MAX_PROVIDERS {
                    return Err(invalid("provider document exceeds 1024 providers"));
                }
                merged["apiKey"] = json!(literal(key));
            }
            providers.insert(definition.id.clone(), merged);
            ("models.json", &models)
        }
        ProviderAction::RemoveConfig { id } => {
            if let Some(p) = models.get_mut("providers").and_then(Value::as_object_mut) {
                p.remove(id);
            }
            ("models.json", &models)
        }
        ProviderAction::SetKey { id, key } => {
            auth[id] = json!({"type":"api_key","key":literal(key)});
            ("auth.json", &auth)
        }
        ProviderAction::ClearCredential {
            id,
            location: CredentialLocation::Stored,
        } => {
            auth.as_object_mut().expect("auth object").remove(id);
            ("auth.json", &auth)
        }
        ProviderAction::ClearCredential {
            id,
            location: CredentialLocation::Config,
        } => {
            if let Some(p) = models
                .get_mut("providers")
                .and_then(|v| v.get_mut(id))
                .and_then(Value::as_object_mut)
            {
                p.remove("apiKey");
            }
            ("models.json", &models)
        }
    };
    write_one(store, &before, name, value)?;
    let after = snapshot(store)?;
    Ok(ProviderReceipt {
        catalog: catalog(&after),
        requires_restart: true,
    })
}
fn discovery_unavailable() -> WorkspaceError {
    LocalError::ProviderUnavailable("could not list supported providers with rpi").into()
}

fn model_provider_ids(output: &str) -> Option<Vec<String>> {
    let ids: BTreeSet<_> = model_table(output)?
        .into_iter()
        .map(|model| model.provider)
        .collect();
    (ids.len() <= MAX_PROVIDERS).then(|| ids.into_iter().collect())
}

fn model_table(output: &str) -> Option<Vec<ProviderModelRef>> {
    let output = output.trim();
    if output.starts_with("No models available.") {
        return Some(Vec::new());
    }
    let mut lines = output.lines();
    if !lines.next()?.split_ascii_whitespace().eq([
        "provider", "model", "context", "max-out", "thinking", "images",
    ]) {
        return None;
    }
    let mut models = BTreeSet::new();
    for line in lines {
        let (provider, rest) = line.split_once("  ")?;
        let mut id = rest.trim();
        // The last four columns contain single words. A model ID can contain spaces.
        for _ in 0..4 {
            id = id.rsplit_once(char::is_whitespace)?.0.trim_end();
        }
        if !id_ok(provider) || id.is_empty() || !text_ok(id, 200) {
            return None;
        }
        models.insert(ProviderModelRef {
            provider: provider.to_owned(),
            id: id.to_owned(),
        });
        if models.len() > 8192 {
            return None;
        }
    }
    Some(models.into_iter().collect())
}

fn extension_provider_ids(output: &str) -> Option<Vec<String>> {
    let response = output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|frame| frame["id"] == "work-providers" && frame["type"] == "response")?;
    let data = &response["data"];
    if response["success"] != true || data["kind"] != "message" || data["markdown"] != true {
        return None;
    }
    let mut ids = BTreeSet::new();
    for line in data["text"].as_str()?.lines().map(str::trim) {
        let Some(row) = line.strip_prefix("| `") else {
            continue;
        };
        let (id, details) = row.split_once("` |")?;
        if !id_ok(id) || !details.ends_with("` |") || details.matches('|').count() != 2 {
            return None;
        }
        ids.insert(id.to_owned());
        if ids.len() > MAX_PROVIDERS {
            return None;
        }
    }
    (!ids.is_empty()).then(|| ids.into_iter().collect())
}

impl LocalWorkspace {
    async fn provider_discovery_output(
        &self,
        agent_dir: &Path,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Option<String> {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut child = rpi_extcore::process::background_command(&self.inner.executable)
                .current_dir(&self.inner.data)
                .env("RPI_CODING_AGENT_DIR", agent_dir)
                .env_remove("RPI_SESSION_ID")
                .args(["--offline", "--no-approve"])
                .args(args)
                .stdin(if input.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stderr(Stdio::null())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .ok()?;
            if let Some(input) = input {
                child.stdin.take()?.write_all(input).await.ok()?;
            }
            let mut output = Vec::new();
            child
                .stdout
                .take()?
                .take(LIMIT + 1)
                .read_to_end(&mut output)
                .await
                .ok()?;
            if output.len() as u64 > LIMIT || !child.wait().await.ok()?.success() {
                return None;
            }
            String::from_utf8(output).ok()
        })
        .await
        .ok()?
    }

    pub async fn provider_available(&self) -> Result<Vec<String>, WorkspaceError> {
        let _lease = self.inner.lifecycle.read().await;
        drop(self.lock()?);
        let _permit = self
            .inner
            .resource_workers
            .try_acquire()
            .map_err(|_| conflict("provider discovery is busy"))?;
        let agent_dir = self.inner.providers.root()?;
        // RPC bootstrap requires credentials even for a command that makes no model request.
        let (extension, models) = tokio::join!(
            self.provider_discovery_output(
                agent_dir,
                &[
                    "--no-session", "--no-skills", "--no-prompt-templates", "--no-context-files",
                    "--mode", "rpc", "--provider", "openai", "--api-key", "local-provider-discovery",
                ],
                Some(b"{\"id\":\"work-providers\",\"type\":\"execute_command\",\"command\":\"/providers\"}\n"),
            ),
            self.provider_discovery_output(agent_dir, &["--list-models"], None),
        );
        let extension = extension.as_deref().and_then(extension_provider_ids);
        let models = models.as_deref().and_then(model_provider_ids);
        if extension.is_none() && models.is_none() {
            return Err(discovery_unavailable());
        }
        let ids: BTreeSet<_> = extension.into_iter().chain(models).flatten().collect();
        if ids.len() > MAX_PROVIDERS {
            return Err(discovery_unavailable());
        }
        Ok(ids.into_iter().collect())
    }

    async fn provider_io<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Store) -> Result<T, WorkspaceError> + Send + 'static,
    ) -> Result<T, WorkspaceError> {
        let lease = self.inner.lifecycle.clone().read_owned().await;
        drop(self.lock()?);
        let gate = self.inner.providers.gate.clone().lock_owned().await;
        let owner = self.clone();
        tokio::task::spawn_blocking(move || {
            let (_lease, _gate) = (lease, gate);
            work(&owner.inner.providers)
        })
        .await
        .map_err(|_| storage())?
    }
    pub async fn provider_catalog(&self) -> Result<ProviderCatalog, WorkspaceError> {
        let mut catalog = self
            .provider_io(|s| snapshot(s).map(|v| catalog(&v)))
            .await
            .map_err(|error| match error {
                WorkspaceError::Local(LocalError::Service {
                    kind: rpi_extcore::reply::ReplyKind::Unavailable,
                    ..
                }) => LocalError::ProviderUnavailable(
                    "could not read the node’s models.json or auth.json provider configuration",
                )
                .into(),
                error => error,
            })?;
        if catalog.defaults.is_some() {
            catalog.available_models = self.list_default_model_options().await;
        }
        Ok(catalog)
    }

    async fn list_default_model_options(&self) -> Vec<ProviderModelRef> {
        let Ok(_permit) = self.inner.resource_workers.try_acquire() else {
            return Vec::new();
        };
        let Ok(agent_dir) = self.inner.providers.root() else {
            return Vec::new();
        };
        self.provider_discovery_output(agent_dir, &["--list-models"], None)
            .await
            .as_deref()
            .and_then(model_table)
            .unwrap_or_default()
    }

    pub(super) async fn remember_default_model(
        &self,
        provider: String,
        model: String,
    ) -> Result<(), WorkspaceError> {
        self.provider_io(move |store| {
            let _lock = lock_provider_files(store)?;
            save_default_model(store, &provider, &model, None, None)
        })
        .await
    }

    pub async fn provider_mutate(
        &self,
        request: ProviderMutation,
    ) -> Result<ProviderReceipt, WorkspaceError> {
        self.provider_mutate_with_format(request, true).await
    }

    pub async fn provider_mutate_with_format(
        &self,
        request: ProviderMutation,
        extended: bool,
    ) -> Result<ProviderReceipt, WorkspaceError> {
        let available = if matches!(request.action, ProviderAction::SetDefaultModel { .. }) {
            self.list_default_model_options().await
        } else {
            Vec::new()
        };
        self.provider_io(move |s| mutate(s, &request, &available, extended))
            .await
    }
    pub async fn provider_release_hosts(&self) -> Result<NativeReleaseReport, WorkspaceError> {
        let _lease = self.inner.lifecycle.read().await;
        let services: Vec<_> = self.lock()?.services.values().cloned().collect();
        let mut report = NativeReleaseReport {
            released: vec![],
            blocked: vec![],
        };
        for service in services {
            let pid = rpi_extcore::workspace::Project::new(&service.config.project)
                .map_err(|_| storage())?
                .id;
            match service
                .release_idle_resources(pid.clone(), rpi_extcore::resources::ResourceScope::Global)
                .await
            {
                Ok(ids) => report.released.extend(ids),
                Err(_) => report.blocked.push(NativeReleaseBlock {
                    project_id: pid,
                    diagnostic: "宿主仍在使用、运行或待结算；未强制停止，请结算后显式重试。".into(),
                }),
            }
        }
        Ok(report)
    }
}
#[cfg(test)]
mod tests;

/// Extract only supported, explicitly reusable API-key providers. Never project a
/// credential into the desktop catalog or forward OAuth sessions / custom headers.
pub(crate) fn pi_sources() -> Result<Vec<String>, WorkspaceError> {
    let saved = snapshot(&Store::new()?)?;
    Ok(catalog(&saved)
        .providers
        .into_iter()
        .filter_map(|p| pi_source(&saved, &p.id).map(|_| p.id))
        .collect())
}

pub(crate) fn pi_source_by_id(
    id: &str,
) -> Result<(ProviderDefinition, String, bool), WorkspaceError> {
    pi_source(&snapshot(&Store::new()?)?, id)
        .ok_or_else(|| invalid("Pi provider is no longer available"))
}

fn pi_source(s: &Snapshot, id: &str) -> Option<(ProviderDefinition, String, bool)> {
    if !id_ok(id) {
        return None;
    }
    let raw = &s.models["providers"][id];
    let auth = &s.auth[id];
    if !raw["headers"].is_null() && !raw["headers"].as_object().is_some_and(Map::is_empty) {
        return None;
    }
    let definition = project_definition(id, raw, auth)?;
    if definition.models.is_empty() || auth["type"] == "oauth" {
        return None;
    }
    let key = (auth["type"] == "api_key")
        .then(|| auth["key"].as_str())
        .flatten()
        .and_then(|key| probe::resolve_value(key, &auth["env"]))
        .or_else(|| {
            raw["apiKey"]
                .as_str()
                .and_then(|key| probe::resolve_value(key, &Value::Null))
        })?;
    if key.chars().any(char::is_control) {
        return None;
    }
    Some((
        definition,
        key,
        raw["authHeader"].as_bool().unwrap_or(false),
    ))
}

#[cfg(test)]
mod pi_tests {
    use super::*;

    #[test]
    fn only_explicit_supported_key_sources_can_be_shared() {
        let mut saved = Snapshot {
            models: json!({"providers":{"example":{"baseUrl":"https://example.invalid/v1","api":"openai-completions","models":[{"id":"group/a"}]}}}),
            auth: json!({"example":{"type":"api_key","key":"literal$$escaped"}}),
            revision: String::new(),
            defaults: None,
        };
        let (definition, key, _) = pi_source(&saved, "example").unwrap();
        assert_eq!(key, "literal$escaped");
        assert_eq!(definition.models[0].id, "group/a");
        assert!(
            !serde_json::to_string(&definition)
                .unwrap()
                .contains("literal")
        );
        for id in ["", "../example", "..", ".", "elsewhere"] {
            assert!(pi_source(&saved, id).is_none());
        }
        saved.auth["example"] = json!({"type":"oauth","access":"opaque"});
        assert!(pi_source(&saved, "example").is_none());
        saved.auth = json!({});
        let raw = &mut saved.models["providers"]["example"];
        raw["apiKey"] = json!("!never-run-a-command");
        assert!(pi_source(&saved, "example").is_none());
        saved.models["providers"]["example"]["apiKey"] = json!("local-key");
        assert!(pi_source(&saved, "example").is_some());
        saved.models["providers"]["example"]["headers"] = json!({"Authorization":"other"});
        assert!(pi_source(&saved, "example").is_none());
    }
}
