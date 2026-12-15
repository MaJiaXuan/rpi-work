//! Only a new, verified, tool-free session may be used for one-shot requests.
use crate::data::project_session::{Model, Tools, configure};
use serde::Deserialize;
use serde_json::{Value, json};
use work_client::WorkspaceClient;
use work_core::{MessageBlock, RunPhase, SettlementOutcome};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub(super) prompt: String,
    pub(super) model: Model,
}

impl Request {
    pub(super) fn valid(&self) -> bool {
        self.model.valid()
            && !self.prompt.trim().is_empty()
            && self.prompt.len() <= 4096
            && !self.prompt.trim_start().starts_with('/')
            && !self
                .prompt
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    }
    pub(super) async fn run(self, client: &WorkspaceClient, id: &str) -> Result<Value, String> {
        let Self { prompt, model } = self;
        let session = client
            .create_restricted_session(id, &[])
            .await
            .map_err(|_| "Cannot create restricted session")?;
        let mut conn = client
            .connect_session(session.clone())
            .await
            .map_err(|_| "Cannot connect to agent")?;
        if conn.latest_settlement().is_some()
            || !conn.messages().is_empty()
            || !conn.pending_dialogs().is_empty()
        {
            return Err("Expected a fresh agent session".into());
        }
        configure(client, &session, Some(&model), Tools::None).await?;
        let ack = client
            .prompt(&session, &prompt)
            .await
            .map_err(|_| "Submission uncertain. Check project sessions before retrying.")?;
        if !ack.success {
            return Err("Agent request refused".into());
        }
        loop {
            conn.next()
                .await
                .map_err(|_| "Agent connection failed")?
                .ok_or("Agent disconnected")?;
            let view = conn.projection();
            if !conn.pending_dialogs().is_empty() {
                return Err("Open the new project session to continue".into());
            }
            if let RunPhase::Settled(outcome) = &view.phase {
                if *outcome != SettlementOutcome::Completed {
                    return Err("Agent did not complete. Check project sessions.".into());
                }
                let text = view
                    .blocks
                    .iter()
                    .rev()
                    .find_map(|b| match b {
                        MessageBlock::Text { text, .. } if !text.trim().is_empty() => Some(text),
                        _ => None,
                    })
                    .ok_or("No agent text returned")?;
                let end = text.floor_char_boundary(8192.min(text.len()));
                return Ok(json!({"text":&text[..end],"truncated":end<text.len()}));
            }
        }
    }
}
