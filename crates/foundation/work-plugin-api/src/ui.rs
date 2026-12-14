use super::{Contribution, identifier, text};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum UiSlot {
    #[serde(rename = "home.cards")]
    HomeCards,
    #[serde(rename = "project.create.actions")]
    ProjectCreateActions,
    #[serde(rename = "project.tree.actions")]
    ProjectTreeActions,
    #[serde(rename = "project.row.menu")]
    ProjectRowMenu,
    #[serde(rename = "sidebar.entries")]
    SidebarEntries,
    #[serde(rename = "sidebar.rail.actions")]
    SidebarRailActions,
    #[serde(rename = "sidebar.footer.actions")]
    SidebarFooterActions,
    #[serde(rename = "conversation.message.actions")]
    ConversationMessageActions,
    #[serde(rename = "conversation.turn.after")]
    ConversationTurnAfter,
    #[serde(rename = "conversation.tool.result")]
    ConversationToolResult,
    #[serde(rename = "inspector.tabs")]
    InspectorTabs,
    #[serde(rename = "browser.menu")]
    BrowserMenu,
    #[serde(rename = "browser.toolbar", alias = "browser.toolbar.actions")]
    BrowserToolbar,
    #[serde(rename = "composer.actions")]
    ComposerActions,
    #[serde(rename = "composer.completions")]
    ComposerCompletions,
    #[serde(rename = "composer.footer.items")]
    ComposerFooterItems,
    #[serde(rename = "settings.menu.items")]
    SettingsMenuItems,
    #[serde(rename = "settings.sections")]
    SettingsSections,
    #[serde(rename = "nested.components")]
    NestedComponents,
    #[serde(rename = "session.row.menu")]
    SessionRowMenu,
    #[serde(rename = "session.title.view")]
    SessionTitleView,
    #[serde(rename = "inspector.menu")]
    InspectorMenu,
    #[serde(rename = "composer.controls")]
    ComposerControls,
    #[serde(rename = "markdown.code.block")]
    MarkdownCodeBlock,
    #[serde(rename = "markdown.code.after")]
    MarkdownCodeAfter,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiScope {
    #[default]
    Device,
    Project,
    SessionMaybe,
    Session,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiIcon {
    Clock,
    ChartColumn,
    Workflow,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolProgressStyle {
    #[default]
    Ring,
    Bar,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiMetric {
    InputTokens,
    OutputTokens,
    ContextPercent,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum UiAction {
    OpenPanel { target: String },
    OpenSettings { target: String },
    InsertDraft { text: String },
    CopyText { text: String },
    CopyMessage {},
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum UiField {
    Toggle {
        id: String,
        label: String,
        default: bool,
    },
    Choice {
        id: String,
        label: String,
        options: Vec<String>,
        default: String,
    },
}

/// Visibility condition referencing a toggle on this plugin's settings page.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiCondition {
    pub section: String,
    pub field: String,
    pub equals: bool,
}

impl UiSlot {
    pub fn is_project_action(self) -> bool {
        matches!(
            self,
            Self::ProjectCreateActions | Self::ProjectTreeActions | Self::ProjectRowMenu
        )
    }

    /// Static contributions and live panel registrations use the same syntax.
    pub fn valid_completion(token: &str, description: Option<&str>) -> bool {
        if !text(token, 120, false) || description.is_some_and(|s| !text(s, 240, false)) {
            return false;
        }
        let word = |s: &str| {
            s.chars().any(char::is_alphanumeric)
                && s.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        };
        if let Some(name) = token.strip_prefix(['@', '#']) {
            return word(name);
        }
        token.strip_prefix('/').is_some_and(|body| {
            let mut parts = body.split(' ');
            parts.next().is_some_and(work_node_api::api::is_slash_name) && parts.all(word)
        })
    }

    fn requires_session(self) -> bool {
        matches!(
            self,
            Self::ConversationMessageActions
                | Self::ConversationTurnAfter
                | Self::ConversationToolResult
        )
    }

    fn requires_action(self) -> bool {
        matches!(
            self,
            Self::SidebarEntries
                | Self::SidebarRailActions
                | Self::SidebarFooterActions
                | Self::ConversationMessageActions
                | Self::ComposerActions
                | Self::SettingsMenuItems
        )
    }
}

impl UiScope {
    fn permits_target(self, target: Self) -> bool {
        match target {
            Self::Device => true,
            Self::Project | Self::SessionMaybe => self != Self::Device,
            Self::Session => self == Self::Session,
        }
    }
}

impl UiAction {
    fn valid_in(&self, slot: UiSlot) -> bool {
        if matches!(slot, UiSlot::InspectorTabs | UiSlot::SettingsSections) {
            return false;
        }
        if matches!(slot, UiSlot::SidebarRailActions | UiSlot::SettingsMenuItems) {
            return self.target().is_some();
        }
        match self {
            Self::OpenPanel { .. } | Self::OpenSettings { .. } => true,
            Self::InsertDraft { text: body } | Self::CopyText { text: body } => {
                text(body, 4096, true)
            }
            Self::CopyMessage {} => slot == UiSlot::ConversationMessageActions,
        }
    }

    fn target(&self) -> Option<(&str, UiSlot)> {
        match self {
            Self::OpenPanel { target } => Some((target, UiSlot::InspectorTabs)),
            Self::OpenSettings { target } => Some((target, UiSlot::SettingsSections)),
            _ => None,
        }
    }
}

pub(super) fn valid_contribution(contribution: &Contribution) -> bool {
    let Contribution::Ui {
        slot,
        title,
        scope,
        text: body,
        metric,
        tool,
        icon,
        action,
        fields,
        tool_progress_style,
        ..
    } = contribution
    else {
        return false;
    };

    if *slot == UiSlot::ComposerCompletions {
        return UiSlot::valid_completion(title, body.as_deref())
            && action.is_none()
            && metric.is_none()
            && icon.is_none()
            && tool.is_none()
            && fields.is_empty()
            && tool_progress_style.is_none();
    }
    if *slot == UiSlot::BrowserMenu && !matches!(action, Some(UiAction::OpenPanel { .. })) {
        return false;
    }
    if *slot == UiSlot::BrowserToolbar
        && (icon.is_none() || !matches!(action, Some(UiAction::OpenPanel { .. })))
    {
        return false;
    }
    if slot.is_project_action()
        && (*scope != UiScope::Project
            || !matches!(action, Some(UiAction::OpenPanel { .. }))
            || body.is_some())
    {
        return false;
    }
    if !text(title, 120, false)
        || body.as_deref().is_some_and(|body| !text(body, 2048, true))
        || ((slot.requires_session() || metric.is_some()) && *scope != UiScope::Session)
        || (*slot == UiSlot::SidebarRailActions && icon.is_none())
        || (icon.is_some()
            && (!matches!(
                slot,
                UiSlot::SidebarRailActions | UiSlot::ComposerActions | UiSlot::BrowserToolbar
            ) || body.is_some()
                || metric.is_some()))
        || (tool_progress_style.is_some()
            && (*slot != UiSlot::NestedComponents
                || *scope != UiScope::Session
                || body.is_some()
                || metric.is_some()
                || action.is_some()))
        || match tool {
            Some(tool) => {
                !matches!(
                    slot,
                    UiSlot::ConversationToolResult
                        | UiSlot::MarkdownCodeBlock
                        | UiSlot::MarkdownCodeAfter
                ) || !valid_tool_name(tool)
            }
            None => *slot == UiSlot::ConversationToolResult,
        }
        || match action {
            Some(action) => !action.valid_in(*slot),
            None => slot.requires_action(),
        }
    {
        return false;
    }

    fields.is_empty() || (*slot == UiSlot::SettingsSections && valid_fields(fields))
}

pub(super) fn valid_tool_name(tool: &str) -> bool {
    (1..=64).contains(&tool.len())
        && tool
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        && tool.bytes().any(|byte| byte.is_ascii_alphanumeric())
}

fn valid_fields(fields: &[UiField]) -> bool {
    let mut ids = BTreeSet::new();
    fields.len() <= 8
        && fields.iter().all(|field| {
            let (id, label) = match field {
                UiField::Toggle { id, label, .. } => (id, label),
                UiField::Choice {
                    id,
                    label,
                    options,
                    default,
                } => {
                    let mut choices = BTreeSet::new();
                    if options.len() > 8
                        || !options
                            .iter()
                            .all(|option| text(option, 120, false) && choices.insert(option))
                        || !choices.contains(default)
                    {
                        return false;
                    }
                    (id, label)
                }
            };
            identifier(id, 64, false) && ids.insert(id) && text(label, 120, false)
        })
}

pub(super) fn validate_targets(contributions: &[Contribution]) -> Result<(), String> {
    let targets: BTreeMap<_, _> = contributions
        .iter()
        .filter_map(|contribution| match contribution {
            Contribution::Ui {
                id, slot, scope, ..
            } => Some((id.as_str(), (*slot, *scope))),
            _ => None,
        })
        .collect();

    for contribution in contributions {
        if let Contribution::Ui {
            id,
            slot,
            when: Some(condition),
            ..
        } = contribution
        {
            let valid = *slot != UiSlot::SettingsSections && contributions.iter().any(|item| {
                matches!(item, Contribution::Ui { id, slot: UiSlot::SettingsSections, fields, .. }
                    if *id == condition.section && fields.iter().any(|field| matches!(field,
                        UiField::Toggle { id, .. } if *id == condition.field)))
            });
            if !valid {
                return Err(format!("Invalid toggle condition for contribution {id}"));
            }
        }
        let Contribution::Ui {
            id,
            scope,
            slot: source,
            action: Some(action),
            ..
        } = contribution
        else {
            continue;
        };
        let Some((target, expected_slot)) = action.target() else {
            continue;
        };
        if !targets.get(target).is_some_and(|(slot, target_scope)| {
            *slot == expected_slot
                && scope.permits_target(*target_scope)
                && (!source.is_project_action() || *target_scope == UiScope::Project)
        }) {
            return Err(format!(
                "Invalid action target {target:?} for contribution {id}"
            ));
        }
    }
    Ok(())
}
