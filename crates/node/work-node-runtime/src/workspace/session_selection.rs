//! Work-owned session selections for native RPC hosts that start from global defaults.

use super::{LocalError, LocalWorkspace, WorkspaceError, decode, local, service};
use rpi_extcore::{
    host::HostSession,
    protocol::ApiCommand,
    reply::{ReplyKind, ServiceReply},
    service::Service,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::OwnedMutexGuard;
use work_node_api::api::SessionSummary;
use work_node_api::api::realtime::SessionConflict;

const RESTORE_TIMEOUT: Duration = Duration::from_secs(5);
const CONFIGURE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_SELECTION_BYTES: u64 = 64 * 1024;

#[derive(Default)]
pub(super) struct Selections(Mutex<HashMap<String, Arc<tokio::sync::Mutex<LiveSelection>>>>);

#[derive(Default)]
pub(super) struct LiveSelection {
    host: Weak<HostSession>,
    released: bool,
    restore_error: Option<&'static str>,
}

type SelectionGuard = OwnedMutexGuard<LiveSelection>;

#[derive(Default, Serialize, Deserialize)]
struct SavedSelection {
    model: Option<Model>,
    thinking: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Model {
    provider: String,
    id: String,
}

impl Selections {
    async fn lock(&self, id: &str) -> Result<SelectionGuard, LocalError> {
        let state = {
            let mut states = self.0.lock().map_err(|_| LocalError::Poisoned)?;
            if let Some(state) = states.get(id) {
                state.clone()
            } else {
                // Keep live hosts and any operation holding or waiting for its lock.
                states.retain(|_, state| {
                    Arc::strong_count(state) > 1
                        || state
                            .try_lock()
                            .map_or(true, |s| s.released || s.host.strong_count() > 0)
                });
                states.entry(id.to_owned()).or_default().clone()
            }
        };
        Ok(state.lock_owned().await)
    }
}

pub(super) fn changes_selection(command: &str) -> bool {
    matches!(command, "set_model" | "set_thinking_level")
}

fn native_writer_locked(reply: &ServiceReply) -> bool {
    reply.kind == ReplyKind::Conflict && reply.value["code"] == "session_in_use"
}

impl LocalWorkspace {
    pub(super) async fn open_native_session(
        &self,
        service: &Service,
        id: &str,
    ) -> Result<(SessionSummary, Arc<HostSession>, SelectionGuard), WorkspaceError> {
        let (summary, host, mut selection) = self.open_native_host(service, id).await?;
        selection.restore(&host, &selection_path(service, id)).await;
        Ok((summary, host, selection))
    }

    pub(super) async fn open_native_host(
        &self,
        service: &Service,
        id: &str,
    ) -> Result<(SessionSummary, Arc<HostSession>, SelectionGuard), WorkspaceError> {
        self.admit_native_host(service, id, false, None).await
    }

    pub(super) async fn release_native_session(
        &self,
        service: &Service,
        id: &str,
    ) -> Result<(), WorkspaceError> {
        let mut selection = self.inner.session_selections.lock(id).await?;
        let _: Value = decode(service::close_idle_session(service, id.into()).await)?;
        // A read, subscription retry or stale command must not reacquire the writer.
        selection.released = true;
        Ok(())
    }

    pub(super) async fn explicit_native_open(
        &self,
        service: &Service,
        id: &str,
        project: Option<String>,
    ) -> Result<SessionSummary, WorkspaceError> {
        let (summary, host, mut selection) =
            self.admit_native_host(service, id, true, project).await?;
        selection.restore(&host, &selection_path(service, id)).await;
        Ok(summary)
    }

    async fn admit_native_host(
        &self,
        service: &Service,
        id: &str,
        explicit: bool,
        project: Option<String>,
    ) -> Result<(SessionSummary, Arc<HostSession>, SelectionGuard), WorkspaceError> {
        let mut selection = self.inner.session_selections.lock(id).await?;
        if selection.released && !explicit {
            return Err(LocalError::Service {
                kind: ReplyKind::Conflict,
                message: "Agent closed. Open the conversation to continue.".into(),
            }
            .into());
        }
        if project.is_some() {
            match self.session_service(id) {
                Ok(existing) if !std::ptr::eq(existing.as_ref(), service) => {
                    return Err(LocalError::InvalidInput(
                        "Session belongs to another project".into(),
                    )
                    .into());
                }
                Err(WorkspaceError::Local(LocalError::NotFound(_))) | Ok(_) => (),
                Err(error) => return Err(error),
            }
        }
        let service = service.clone();
        let id = id.to_owned();
        // A cancelled caller must not drop the session lock while core's retained
        // open task is still able to publish a replacement host.
        tokio::spawn(async move {
            let summary = decode(match project {
                Some(project) => {
                    service::open_saved_session(&service, id.clone(), Some(&project)).await
                }
                None => service::open_session(&service, id.clone()).await,
            })?;
            selection.released = false;
            let host = service
                .live_session(&id)
                .await
                .ok_or_else(|| LocalError::NotFound(format!("live session {id}")))?;
            Ok((summary, host, selection))
        })
        .await
        .map_err(|_| LocalError::Initialization("native session open worker failed".into()))?
    }

    pub(super) async fn prepare_live_prompt(
        &self,
        service: &Service,
        host: &Arc<HostSession>,
        id: &str,
    ) -> Result<(), WorkspaceError> {
        let mut selection = local(self.inner.session_selections.lock(id).await)?;
        selection.restore(host, &selection_path(service, id)).await;
        selection.check_run("prompt")
    }

    pub(super) async fn delete_native_session(
        &self,
        service: &Service,
        id: &str,
    ) -> Result<(), WorkspaceError> {
        let _selection = local(self.inner.session_selections.lock(id).await)?;
        let owner = match service.live_session(id).await {
            Some(host) if host.snapshot().await.status != "closed" => Some(host),
            _ => None,
        };
        let mut reply = service::delete_session(service, id.into()).await;
        // A local Host daemon can hold the native writer briefly after its RPC
        // client has exited. Keep the session gates and repeat lock acquisition
        // only for the host this request just retired, before any durable intent.
        if let Some(host) = owner
            && native_writer_locked(&reply)
            && host.snapshot().await.status == "closed"
        {
            let closed_at = tokio::time::Instant::now();
            for elapsed_ms in [40, 160, 480, 1280] {
                let retry_at = closed_at + Duration::from_millis(elapsed_ms);
                if retry_at < tokio::time::Instant::now() {
                    continue;
                }
                tokio::time::sleep_until(retry_at).await;
                let (kind, detail) = service::get_session(service, id.into()).await;
                if kind != ReplyKind::Success
                    || detail["status"] != "offline"
                    || detail["deleting"] != false
                    || service.live_session(id).await.is_some()
                {
                    break;
                }
                reply = service::delete_session(service, id.into()).await;
                if !native_writer_locked(&reply) {
                    break;
                }
            }
        }
        let _: Value = decode(reply)?;
        self.inner.user_activity.remove(id);
        match fs::remove_file(selection_path(service, id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(LocalError::from(error).into()),
        }
    }

    pub(super) async fn save_native_selection(
        &self,
        service: &Service,
        id: &str,
        host: &HostSession,
        command: ApiCommand,
        remember_default: bool,
        mut selection: SelectionGuard,
    ) -> Result<(ReplyKind, Value), WorkspaceError> {
        let set_model = command.kind == "set_model";
        let requested = if set_model {
            command
                .payload
                .get("modelId")
                .or_else(|| command.payload.get("model"))
        } else {
            command
                .payload
                .get("level")
                .or_else(|| command.payload.get("thinkingLevel"))
        }
        .and_then(Value::as_str)
        .map(str::to_owned);
        let provider = command
            .payload
            .get("provider")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let (kind, mut response) = tokio::time::timeout(
            CONFIGURE_TIMEOUT,
            service::command(service, id.into(), command),
        )
        .await
        .map_err(|_| LocalError::Service {
            kind: ReplyKind::HostUnavailable,
            message: "Native session selection was not confirmed".into(),
        })?;
        if kind != ReplyKind::Success || response["success"] != true {
            return Ok((kind, response));
        }

        let result = if set_model {
            if let Some(model) = confirmed_model(
                host,
                &response["data"],
                requested.as_deref(),
                provider.as_deref(),
            )
            .await
            {
                match save(
                    &selection_path(service, id),
                    Selection::Model(model.clone()),
                ) {
                    Ok(()) => {
                        selection.restore_error = None;
                        if remember_default {
                            self.remember_default_model(model.provider, model.id).await
                        } else {
                            Ok(())
                        }
                    }
                    Err(error) => Err(error.into()),
                }
            } else {
                let message = "The host did not confirm the requested provider and model";
                selection.restore_error = Some(message);
                Err(LocalError::InvalidInput(message.into()).into())
            }
        } else {
            let mut level = response["data"]["thinkingLevel"]
                .as_str()
                .map(str::to_owned);
            if level.is_none() {
                level = host
                    .command("get_state", json!({}), RESTORE_TIMEOUT)
                    .await
                    .ok()
                    .and_then(|state| state["thinkingLevel"].as_str().map(str::to_owned));
            }
            match level.filter(|level| Some(level.as_str()) == requested.as_deref()) {
                Some(level) => {
                    match save(&selection_path(service, id), Selection::Thinking(&level)) {
                        Ok(()) if remember_default => {
                            let _preference = self.inner.thinking_preference.lock().await;
                            self.inner.providers.save_default_thinking(&level)
                        }
                        result => result.map_err(WorkspaceError::from),
                    }
                }
                None => Err(LocalError::InvalidInput(
                    "The host did not confirm the requested thinking level".into(),
                )
                .into()),
            }
        };
        if let Err(error) = result {
            response["success"] = json!(false);
            response["error"] = json!(format!("Could not save the session selection: {error}"));
        }
        Ok((kind, response))
    }
}

impl LiveSelection {
    async fn restore(&mut self, host: &Arc<HostSession>, path: &Path) {
        if self.host.ptr_eq(&Arc::downgrade(host)) {
            return;
        }
        self.restore_error = match read(path) {
            Ok(saved) => saved.restore(host).await,
            Err(_) => Some(SessionConflict::SavedSelection.message()),
        };
        self.host = Arc::downgrade(host);
    }

    pub(super) fn check_run(&self, command: &str) -> Result<(), WorkspaceError> {
        if matches!(command, "prompt" | "queue_message" | "resume_pending")
            && let Some(message) = self.restore_error
        {
            return Err(LocalError::Service {
                kind: ReplyKind::Conflict,
                message: message.into(),
            }
            .into());
        }
        Ok(())
    }
}

impl SavedSelection {
    async fn restore(self, host: &HostSession) -> Option<&'static str> {
        let model_unavailable = if let Some(model) = self.model {
            if host.supports_command("set_model") {
                match host
                    .command(
                        "set_model",
                        json!({"modelId": model.id, "provider": model.provider}),
                        RESTORE_TIMEOUT,
                    )
                    .await
                {
                    Ok(reply) => {
                        confirmed_model(host, &reply, Some(&model.id), Some(&model.provider))
                            .await
                            .is_none()
                    }
                    Err(_) => true,
                }
            } else {
                true
            }
        } else {
            false
        };
        if let Some(level) = self.thinking
            && host.supports_command("set_thinking_level")
        {
            // Some runtimes reject a level the restored model no longer supports.
            // Runtime state continues to report the actual level and it can be changed in the UI.
            let _ = host
                .command(
                    "set_thinking_level",
                    json!({"level": level}),
                    RESTORE_TIMEOUT,
                )
                .await;
        }
        model_unavailable.then_some(SessionConflict::SavedModel.message())
    }
}

fn model_from(value: &Value) -> Option<Model> {
    Some(Model {
        provider: value["provider"]
            .as_str()
            .filter(|provider| !provider.is_empty())?
            .to_owned(),
        id: value["modelId"]
            .as_str()
            .filter(|id| !id.is_empty())?
            .to_owned(),
    })
}

async fn confirmed_model(
    host: &HostSession,
    reply: &Value,
    id: Option<&str>,
    provider: Option<&str>,
) -> Option<Model> {
    let id = id?;
    // Older hosts acknowledge a change without naming the resolved provider.
    let model = if let Some(model) = model_from(reply) {
        model
    } else {
        let state = host
            .command("get_state", json!({}), RESTORE_TIMEOUT)
            .await
            .ok()?;
        model_from(&state)?
    };
    (model.id.eq_ignore_ascii_case(id)
        && provider.is_none_or(|p| model.provider.eq_ignore_ascii_case(p)))
    .then_some(model)
}

fn selection_path(service: &Service, id: &str) -> PathBuf {
    let name = format!("{:x}.json", Sha256::digest(id.as_bytes()));
    service
        .config
        .registry
        .with_file_name("session-selections")
        .join(name)
}

fn read(path: &Path) -> Result<SavedSelection, LocalError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(SavedSelection::default()),
        Err(error) => return Err(error.into()),
    };
    let mut data = Vec::new();
    file.take(MAX_SELECTION_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_SELECTION_BYTES {
        return Err(LocalError::InvalidInput(
            "session selection is too large".into(),
        ));
    }
    Ok(serde_json::from_slice(&data)?)
}

enum Selection<'a> {
    Model(Model),
    Thinking(&'a str),
}

fn save(path: &Path, selection: Selection<'_>) -> Result<(), LocalError> {
    let mut saved = match read(path) {
        Ok(saved) => saved,
        // An explicit, confirmed model selection also repairs an unreadable record.
        Err(LocalError::Json(_) | LocalError::InvalidInput(_))
            if matches!(selection, Selection::Model(_)) =>
        {
            SavedSelection::default()
        }
        Err(error) => return Err(error),
    };
    match selection {
        Selection::Model(model) => saved.model = Some(model),
        Selection::Thinking(level) => saved.thinking = Some(level.to_owned()),
    }
    let data = serde_json::to_vec(&saved)?;
    if data.len() as u64 > MAX_SELECTION_BYTES {
        return Err(LocalError::InvalidInput(
            "session selection is too large".into(),
        ));
    }
    let parent = path.parent().expect("session selection parent");
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(&data)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_a_model_repairs_corrupt_selection_without_masking_io_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("selection.json");
        let model = || {
            Selection::Model(Model {
                id: "test".into(),
                provider: "local".into(),
            })
        };
        std::fs::write(&path, b"{").unwrap();
        assert!(save(&path, Selection::Thinking("high")).is_err());
        save(&path, model()).unwrap();
        save(&path, Selection::Thinking("high")).unwrap();
        let saved = read(&path).unwrap();
        assert_eq!(saved.model.unwrap().provider, "local");
        assert_eq!(saved.thinking.as_deref(), Some("high"));
        assert!(save(tmp.path(), model()).is_err());
    }

    #[tokio::test]
    async fn retires_unused_session_locks_but_keeps_existing_callers_serialized() {
        let states = Selections::default();
        let held = states.lock("busy").await.unwrap();
        for n in 0..20 {
            drop(states.lock(&n.to_string()).await.unwrap());
        }
        {
            let map = states.0.lock().unwrap();
            assert_eq!(map.len(), 2);
            assert!(map["busy"].try_lock().is_err());
        }
        drop(held);
        drop(states.lock("new").await.unwrap());
        assert_eq!(states.0.lock().unwrap().len(), 1);
    }
}
