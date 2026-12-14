//! Goal mode belongs to the current branch. Only read its most recent checkpoint.
use super::{Node, WorkspaceClient};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use work_viewmodel::config_requests::bounded;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Active,
    Paused,
    Blocked,
    Waiting,
    UsageLimited,
    BudgetLimited,
    Complete,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Goal {
    pub id: String,
    pub title: String,
    pub status: Status,
    #[serde(default)]
    pub notes: String,
    pub active_ms: Option<u64>,
    pub active_since: Option<u64>,
    pub token_budget: Option<u64>,
    pub max_turns: Option<u64>,
    pub deadline_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Pause,
    Resume,
    Clear,
}

impl Goal {
    pub fn toggle(&self) -> Action {
        if self.status == Status::Active {
            Action::Pause
        } else {
            Action::Resume
        }
    }

    pub fn elapsed(&self, now: u64) -> Option<u64> {
        let running = self.active_since.filter(|_| self.status == Status::Active);
        if self.active_ms.is_none() && running.is_none() {
            return None;
        }
        Some(
            self.active_ms
                .unwrap_or(0)
                .saturating_add(running.map_or(0, |since| now.saturating_sub(since)))
                / 1000,
        )
    }

    // Counters can change between a click and its preflight without the user
    // having selected a different goal.
    pub fn matches(&self, other: &Self) -> bool {
        self.id == other.id && self.status == other.status && self.title == other.title
    }
}

fn checkpoint(session: &str, data: &Value) -> Result<Option<Goal>, ()> {
    if data["filtered"] != true || data["sessionId"] != session {
        return Err(());
    }
    let entry = match data["entries"].as_array().ok_or(())?.as_slice() {
        [] => return Ok(None),
        [entry] if entry["customType"] == "goal-state" => entry,
        _ => return Err(()),
    };
    let active = entry["data"].get("active").ok_or(())?;
    if active.is_null() {
        return Ok(None);
    }
    let goal: Goal = serde_json::from_value(active.clone()).map_err(|_| ())?;
    if goal.id.is_empty() || goal.title.trim().is_empty() {
        return Err(());
    }
    Ok((goal.status != Status::Complete).then_some(goal))
}

async fn latest(client: &WorkspaceClient, session: &str) -> Result<Option<Goal>, ()> {
    let data = bounded(
        "读取目标",
        client.command_data(
            session,
            "get_session_branch",
            json!({"customTypes":["goal-state"],"order":"newestFirst","limit":1}),
        ),
    )
    .await
    .map_err(|_| ())?;
    checkpoint(session, &data)
}

impl Node {
    pub(crate) fn read_goal(&self, session: String) -> JoinHandle<Result<Option<Goal>, ()>> {
        let client = self.client.clone();
        self.runtime
            .spawn(async move { latest(&client, &session).await })
    }

    pub(crate) fn change_goal(
        &self,
        session: String,
        expected: Goal,
        action: Action,
    ) -> JoinHandle<Result<(), ()>> {
        let client = self.client.clone();
        self.runtime.spawn(async move {
            // An extension command acts on the current goal. Recheck after a
            // confirmation dialog or changes from another connected client.
            let current = latest(&client, &session).await?.ok_or(())?;
            if !current.matches(&expected)
                || (action != Action::Clear && action != current.toggle())
            {
                return Err(());
            }
            let args = match action {
                Action::Pause => "pause",
                Action::Resume => "resume",
                Action::Clear => "clear",
            };
            let result: Value = bounded(
                "更新目标",
                client.command_data(
                    &session,
                    "execute_command",
                    json!({"command":"goal", "args":args}),
                ),
            )
            .await
            .map_err(|_| ())?;
            // The extension can report an error inside a successful RPC.
            let text = result["text"].as_str().ok_or(())?;
            if text.is_empty() || text.starts_with('⚠') {
                return Err(());
            }
            let after = latest(&client, &session).await?;
            match (action, after) {
                (Action::Clear, None) => Ok(()),
                (Action::Pause, Some(g)) if g.status == Status::Paused && g.id == current.id => {
                    Ok(())
                }
                (Action::Resume, Some(g))
                    if g.status == Status::Active && g.title == current.title =>
                {
                    Ok(())
                }
                _ => Err(()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_bound_branch_and_latest_live_goal_drive_the_strip() {
        let mut state = json!({"sessionId":"s","filtered":true,"entries":[{
            "customType":"goal-state","data":{"active":{
                "id":"g","status":"active","title":"Check layout","activeMs":840000,
                "activeSince":1000000
            },"archived":[{"title":"Previous goal"}]}
        }]});
        let goal = checkpoint("s", &state).unwrap().unwrap();
        assert_eq!(goal.elapsed(1034000), Some(874));
        assert_eq!(goal.elapsed(900000), Some(840));
        assert_eq!(goal.toggle(), Action::Pause);
        assert!(checkpoint("other", &state).is_err());
        state["entries"][0]["data"]["active"]["status"] = json!("paused");
        let paused = checkpoint("s", &state).unwrap().unwrap();
        assert_eq!(paused.elapsed(1034000), Some(840));
        assert_eq!(paused.toggle(), Action::Resume);
        assert!(!goal.matches(&paused));
        state["entries"][0]["data"]["active"]["status"] = json!("complete");
        assert!(checkpoint("s", &state).unwrap().is_none());
        state["entries"][0]["data"]["active"] = Value::Null;
        assert!(checkpoint("s", &state).unwrap().is_none());
        state["entries"] = json!([]);
        assert!(checkpoint("s", &state).unwrap().is_none());
        state["filtered"] = json!(false);
        assert!(checkpoint("s", &state).is_err());
    }
}
