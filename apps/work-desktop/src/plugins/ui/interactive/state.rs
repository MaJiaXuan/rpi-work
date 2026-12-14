//! Bounded current-window projections, delivered only while the grant and mount are live.
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use gpui::{Context, Task, Window};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{InspectorDocument, PanelTheme, Shell};
use crate::shell::Row;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum StateField {
    Session,
    Workspace,
    Chat,
    Tools,
    Input,
    Theme,
    #[cfg(feature = "agent-flow-preview")]
    AgentFlow,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Observe {
    pub(super) subscribe: bool,
}

pub(super) struct Subscription {
    pub(super) last: Value,
    pub(super) local_only: bool,
}

impl StateField {
    pub(super) fn from_capability(name: &str) -> Option<Self> {
        [
            Self::Session,
            Self::Workspace,
            Self::Chat,
            Self::Tools,
            Self::Input,
            Self::Theme,
            #[cfg(feature = "agent-flow-preview")]
            Self::AgentFlow,
        ]
        .into_iter()
        .find(|field| field.capability() == name)
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Session => "desktop.observeSession",
            Self::Workspace => "desktop.observeWorkspace",
            Self::Chat => "desktop.observeChat",
            Self::Tools => "desktop.observeTools",
            Self::Input => "desktop.observeInput",
            Self::Theme => "desktop.observeTheme",
            #[cfg(feature = "agent-flow-preview")]
            Self::AgentFlow => "desktop.observeAgentFlow",
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Workspace => "workspace",
            Self::Chat => "chat",
            Self::Tools => "tools",
            Self::Input => "input",
            Self::Theme => "theme",
            #[cfg(feature = "agent-flow-preview")]
            Self::AgentFlow => "agentFlow",
        }
    }

    pub(super) fn value(self, shell: &Shell) -> Value {
        match self {
            Self::Session => shell
                .session
                .and_then(|index| shell.snapshot.sessions.get(index))
                .filter(|session| !session.deleted && !session.project_removed)
                .map_or(Value::Null, |session| {
                    json!({
                        "id": session.id, "projectId": session.project_id,
                        "title": bounded_text(&session.title, 512),
                        "activity": session.activity, "archived": session.archived,
                    })
                }),
            Self::Workspace => {
                let project = shell.project.and_then(|index| shell.snapshot.projects.get(index))
                    .filter(|project| !project.removed)
                    .map(|project| json!({"id": project.id, "name": bounded_text(&project.name, 512)}));
                json!({"connected": shell.node.is_some(), "local": shell.node.as_ref().is_some_and(crate::data::Node::is_local), "nodeId": shell.snapshot.node_id, "project": project, "projectAction": shell.plugin_ui.project_action, "projectEntry":shell.plugin_ui.project_entries.selection()})
            }
            Self::Chat if shell.session.is_some() && shell.transcript.session == shell.session => {
                let rows = shell.transcript.rows.iter().rev().filter_map(|row| match row {
                    Row::User { key, text, .. } => Some((key, text, "user")),
                    Row::Assistant { key, source, .. } => Some((key, source, "assistant")),
                    _ => None,
                }).take(12).map(|(key, text, role)| json!({
                    "id": bounded_text(key, 512), "role": role, "text": bounded_text(text, 768)
                })).collect::<Vec<_>>();
                let mut rows = rows;
                rows.reverse();
                json!({"messages": rows})
            }
            Self::Chat => Value::Null,
            Self::Tools if shell.session.is_some() && shell.transcript.session == shell.session => {
                use work_viewmodel::conversation::transcript_view::ActivityItem;
                let mut tools = shell.transcript.rows.iter().rev().filter_map(|row| match row {
                    Row::Activity {items, ..} => Some(items.iter().rev()),
                    _ => None,
                }).flatten().filter_map(|item| match item {
                    ActivityItem::Tool {block,..} => Some(json!({
                        "id":bounded_text(&block.id, 128), "name":bounded_text(&block.name,128), "status":block.status
                    })),
                    _ => None,
                }).take(12).collect::<Vec<_>>();
                tools.reverse();
                json!({"tools":tools})
            }
            Self::Tools => Value::Null,
            Self::Input => shell.drafts.get(&shell.draft_key()).map_or_else(
                || json!({"text": "", "truncated": false}),
                |draft| {
                    json!({"text": bounded_text(&draft.input.text, 4096),
                    "truncated": draft.input.text.len() > 4096})
                },
            ),
            Self::Theme => PanelTheme::current(shell).message(),
            #[cfg(feature = "agent-flow-preview")]
            Self::AgentFlow => super::agent_flow::snapshot(shell),
        }
    }
}

fn bounded_text(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(super) fn watch(
    cx: &mut Context<Shell>,
    window: &mut Window,
    token: Arc<()>,
    revision: u64,
    owner: String,
    digest: String,
) -> Task<()> {
    let background = cx.background_executor().clone();
    cx.spawn_in(window, async move |shell, cx| {
        loop {
            background.timer(Duration::from_millis(250)).await;
            let observed = cx.update(|window, cx| shell.update(cx, |shell, cx| {
                if !shell.live_inspector(&token, window) {
                    if !shell.plugin_panel_window_active(window) { cx.notify(); }
                    return None;
                }
                let fields = subscriptions(shell)?.iter().map(|(field, sub)| (*field, sub.last.clone()))
                    .collect::<Vec<_>>();
                Some(fields.into_iter().filter_map(|(field, last)| {
                    let value = field.value(shell);
                    (last != value).then_some((field, value))
                }).collect::<Vec<_>>())
            })).ok().and_then(Result::ok).flatten();
            let Some(observed) = observed else { break };
            for (field, value) in observed {
                let owner = owner.clone();
                let digest = digest.clone();
                let admission = background.spawn(async move {
                    work_host::plugins::Store::admit_inspector_call(revision, &owner, &digest, field.capability())
                }).await;
                let _ = cx.update(|window, cx| shell.update(cx, |shell, _cx| {
                    if !shell.live_inspector(&token, window) { return; }
                    let local = shell.node.as_ref().is_some_and(crate::data::Node::is_local);
                    let current = field.value(shell);
                    let Some(mount) = shell.plugin_ui.inspector_document.as_mut()
                        .and_then(InspectorDocument::interactive).and_then(|panel| panel.mount.as_mut()) else { return };
                    let Some(subscription) = mount.subscriptions.get_mut(&field) else { return };
                    if current != value || current == subscription.last || (subscription.local_only && !local) { return; }
                    if let Ok(_guard) = admission {
                        #[cfg(feature="agent-flow-preview")]
                        let refresh = field == StateField::AgentFlow && super::agent_flow::sessions_changed(&subscription.last, &current);
                        subscription.last = current;
                        mount.view.event(&json!({"type": "hostState", "field": field.name(), "value": subscription.last}));
                        #[cfg(feature="agent-flow-preview")]
                        if refresh { shell.refresh_node_catalog(_cx); }
                    }
                }));
            }
        }
    })
}

fn subscriptions(shell: &mut Shell) -> Option<&BTreeMap<StateField, Subscription>> {
    Some(
        &shell
            .plugin_ui
            .inspector_document
            .as_mut()?
            .interactive()?
            .mount
            .as_ref()?
            .subscriptions,
    )
}
