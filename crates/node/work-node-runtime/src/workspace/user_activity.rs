//! Supplemental navigation timestamps. Model events must never move a session.
use super::{SessionSummary, Snapshot};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct Submission {
    command: &'static str,
    sent_at: u64,
}

impl Submission {
    pub(super) fn begin(command: &str) -> Option<Self> {
        let command = match command {
            "prompt" => "prompt",
            "queue_message" => "queue_message",
            _ => return None,
        };
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            command,
            sent_at: elapsed.as_millis().try_into().ok()?,
        })
    }
}

pub(super) struct UserActivity {
    path: PathBuf,
    times: Mutex<HashMap<String, u64>>,
}

impl UserActivity {
    pub(super) fn load(data: &Path) -> Self {
        let path = data.join("rpc/last-user-message.json");
        let times = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            times: Mutex::new(times),
        }
    }

    pub(super) fn enrich(&self, sessions: &mut [SessionSummary]) {
        let times = self
            .times
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for session in sessions {
            session.last_user_message_at = times
                .get(&session.session_id)
                .copied()
                .max(session.last_user_message_at);
        }
    }

    pub(super) fn confirm(&self, id: &str, send: Option<Submission>, reply: &Value) {
        let Some(send) = send else { return };
        if reply["type"] == "response"
            && reply["command"] == send.command
            && reply["success"] == true
            && reply["data"]["accepted"] == true
        {
            self.update(|times| {
                let previous = times.entry(id.to_owned()).or_default();
                if *previous >= send.sent_at {
                    return false;
                }
                *previous = send.sent_at;
                true
            });
        }
    }

    // Reuse an existing snapshot for older sessions. Do not wake every host or
    // replace an explicitly queued send time with its later delivery time.
    pub(super) fn observe_history(&self, snapshot: &Snapshot) {
        let Some(timestamp) = snapshot.messages.iter().rev().find_map(|msg| {
            if msg["role"] != "user" && msg["kind"] != "user" {
                return None;
            }
            msg["timestamp"].as_u64().filter(|time| *time > 0)
        }) else {
            return;
        };
        self.update(|times| {
            if times.contains_key(&snapshot.session_id) {
                return false;
            }
            times.insert(snapshot.session_id.clone(), timestamp);
            true
        });
    }

    pub(super) fn remove(&self, id: &str) {
        self.update(|times| times.remove(id).is_some());
    }

    fn update(&self, change: impl FnOnce(&mut HashMap<String, u64>) -> bool) {
        let mut times = self
            .times
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !change(&mut times) {
            return;
        }
        // A cache error cannot turn an accepted prompt into a failed send.
        if let Some(dir) = self.path.parent()
            && let Ok(mut staged) = tempfile::NamedTempFile::new_in(dir)
            && serde_json::to_writer(&mut staged, &*times).is_ok()
        {
            let _ = staged.persist(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_confirmed_sends_advance_the_persisted_clock() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("rpc")).unwrap();
        let activity = UserActivity::load(dir.path());
        let mut summary: SessionSummary = serde_json::from_value(json!({
            "sessionId":"a", "status":"ready", "createdAt":1, "updatedAt":100, "lastSeq":2
        }))
        .unwrap();
        let history: Snapshot = serde_json::from_value(json!({
            "sessionId":"a", "lastSeq":2, "messages":[
                {"role":"user", "timestamp":10}, {"role":"assistant", "timestamp":90}
            ]
        }))
        .unwrap();
        activity.observe_history(&history);
        activity.enrich(std::slice::from_mut(&mut summary));
        assert_eq!(summary.last_user_message_at, Some(10));
        assert!(Submission::begin("get_state").is_none());
        for (command, sent_at, accepted) in [
            ("queue_message", 30, true),
            ("prompt", 20, true),
            ("prompt", 50, false),
        ] {
            activity.confirm("a", Some(Submission {command, sent_at}), &json!({
                "type":"response", "command":command, "success":true, "data":{"accepted":accepted}
            }));
        }
        let reopened = UserActivity::load(dir.path());
        summary.last_user_message_at = None;
        reopened.enrich(std::slice::from_mut(&mut summary));
        assert_eq!(summary.last_user_message_at, Some(30));
        assert_eq!(summary.updated_at, 100);
        reopened.remove("a");
        summary.last_user_message_at = None;
        UserActivity::load(dir.path()).enrich(std::slice::from_mut(&mut summary));
        assert_eq!(summary.last_user_message_at, None);
    }
}
