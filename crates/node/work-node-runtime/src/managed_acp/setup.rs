//! Local-only setup. The Agent receives the selected key in its child
//! environment. `WorkrPi` never writes it into Pi settings or returns it to UI.
use super::{launch, root};
use crate::{
    runtime::RuntimeError,
    workspace::{WorkspaceError, agents, providers},
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Check {
    Ready,
    SignIn,
    Failed,
    Timeout,
}

pub async fn check_connection(settings: &Path, id: &str) -> Check {
    let check = async {
        let temp = tempfile::tempdir()
            .map_err(|_| RuntimeError::Process("temporary directory unavailable".into()))?;
        let path = temp
            .path()
            .canonicalize()
            .map_err(|_| RuntimeError::Process("test path unavailable".into()))?;
        let client = agents::check_agent(settings, id, &path).await?;
        let result = client
            .new_session(path.to_string_lossy().into_owned())
            .await;
        if let Ok(session) = &result
            && id == "pi"
            && !session.is_empty()
        {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                client.request("session/delete", json!({"sessionId":session})),
            )
            .await;
        }
        let _ = client.stop().await;
        Ok::<_, WorkspaceError>(result?)
    };
    match tokio::time::timeout(Duration::from_secs(40), check).await {
        Ok(Ok(session)) if !session.trim().is_empty() => Check::Ready,
        Ok(Err(WorkspaceError::Runtime(ref err))) if err.acp_auth_required() => Check::SignIn,
        Err(_) | Ok(Err(WorkspaceError::Runtime(RuntimeError::RequestTimeout(_)))) => {
            Check::Timeout
        }
        _ => Check::Failed,
    }
}

/// Absolute managed Pi CLI when available, otherwise use the Agent's own
/// terminal command. Never run an ACP adapter or a remote-provided command.
pub fn terminal_command(settings: &Path, id: &str, models: bool) -> Option<Vec<String>> {
    if id == "pi" && agents::managed_pi(settings) {
        let profile = launch(settings, "pi")?;
        let entry = Path::new(profile.args.first()?)
            .parent()?
            .parent()?
            .parent()?
            .join("@earendil-works/pi-coding-agent/dist/bundle/cli.js");
        if !entry.is_file() {
            return None;
        }
        return Some(vec![
            profile.executable.to_str()?.to_owned(),
            entry.to_str()?.to_owned(),
        ]);
    }
    if id == "opencode"
        && let Some(launch) = launch(settings, id)
    {
        let mut args = vec![launch.executable.to_str()?.to_owned()];
        if !models {
            args.extend(["auth".into(), "login".into()]);
        }
        return Some(args);
    }
    let words = match (id, models) {
        ("pi", _) => vec!["pi"],
        ("claude", true) => vec!["claude"],
        ("claude", false) => vec!["claude", "auth", "login"],
        ("codex", true) => vec!["codex"],
        ("codex", false) => vec!["codex", "login"],
        ("opencode", true) => vec!["opencode"],
        ("opencode", false) => vec!["opencode", "auth", "login"],
        _ => return None,
    };
    Some(words.into_iter().map(String::from).collect())
}

fn unavailable() -> WorkspaceError {
    RuntimeError::Acp("Pi provider configuration unavailable".into()).into()
}

fn selected(path: &Path) -> Result<Option<String>, WorkspaceError> {
    match fs::read(path.join("provider.json")) {
        Ok(bytes) => serde_json::from_slice::<Option<String>>(&bytes).map_err(|_| unavailable()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(unavailable()),
    }
}

pub type PiSources = (Option<String>, Vec<String>);

/// None means that this node uses an unmanaged/custom Pi command.
pub fn pi_providers(settings: &Path) -> Result<Option<PiSources>, WorkspaceError> {
    if !agents::managed_pi(settings) {
        return Ok(None);
    }
    let dir = root(settings, "pi").ok_or_else(unavailable)?;
    let active = selected(&dir)?;
    // Keep the independent-profile action available even when RPI settings
    // are broken or the linked provider has been removed.
    let choices = match providers::pi_sources() {
        Ok(list) => list,
        Err(_) if active.is_some() => Vec::new(),
        Err(err) => return Err(err),
    };
    Ok(Some((active, choices)))
}

fn write_json(dir: &Path, name: &str, doc: &Value) -> Result<(), WorkspaceError> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| unavailable())?;
    serde_json::to_writer(&mut tmp, doc).map_err(|_| unavailable())?;
    tmp.persist(dir.join(name)).map_err(|_| unavailable())?;
    Ok(())
}

pub fn select_pi_provider(settings: &Path, id: Option<&str>) -> Result<(), WorkspaceError> {
    if !agents::managed_pi(settings) {
        return Err(unavailable());
    }
    let dir = root(settings, "pi").ok_or_else(unavailable)?;
    if let Some(id) = id {
        providers::pi_source_by_id(id)?;
    }
    write_json(&dir, "provider.json", &json!(id))
}

pub(crate) struct PiProfile {
    dir: PathBuf,
    key: String,
}
impl PiProfile {
    pub(crate) fn env(&self) -> [(&'static str, &OsStr); 2] {
        [
            ("PI_CODING_AGENT_DIR", self.dir.as_os_str()),
            ("WORKRPI_PI_KEY", OsStr::new(&self.key)),
        ]
    }
}

pub(crate) fn pi_profile(settings: &Path) -> Result<Option<PiProfile>, WorkspaceError> {
    let root = root(settings, "pi").ok_or_else(unavailable)?;
    let Some(id) = selected(&root)? else {
        return Ok(None);
    };
    let (definition, key, bearer) = providers::pi_source_by_id(&id)?;
    // id is validated by pi_source_by_id. Never touch the user's regular Pi profile.
    let dir = root.join("profiles").join(&id);
    fs::create_dir_all(&dir).map_err(|_| unavailable())?;
    let models: Vec<_> = definition
        .models
        .iter()
        .map(|model| {
            let mut value = json!({"id":model.id});
            if !model.name.is_empty() {
                value["name"] = json!(model.name);
            }
            if let Some(reasoning) = model.reasoning {
                value["reasoning"] = json!(reasoning);
            }
            if let Some(context) = model.context_window {
                value["contextWindow"] = json!(context);
            }
            if let Some(limit) = model.max_tokens {
                value["maxTokens"] = json!(limit);
            }
            if let Some(input) = &model.input {
                value["input"] = json!(input);
            }
            value
        })
        .collect();
    write_json(
        &dir,
        "models.json",
        &json!({"providers":{"workrpi":{
            "baseUrl":definition.base_url,"api":definition.api,"apiKey":"$WORKRPI_PI_KEY",
            "authHeader":bearer,"models":models
        }}}),
    )?;
    if !dir.join("settings.json").exists() {
        write_json(
            &dir,
            "settings.json",
            &json!({"defaultProvider":"workrpi","defaultModel":definition.models[0].id}),
        )?;
    }
    Ok(Some(PiProfile { dir, key }))
}
