//! Project-scoped selections for the empty composer. Browsing the provider
//! catalog must not create a session, touch defaults or submit a draft.
use std::collections::HashMap;
use work_core::api::ProviderCatalog;

use super::{Choice, Choices, ConfigField, Menu, Panel, Shell, field_index};
use crate::shell::provider_settings::configured_model_options;
use gpui::Context;

#[derive(Default)]
pub(super) struct Welcome {
    projects: HashMap<usize, [Option<Choice>; 2]>,
}

impl Welcome {
    pub(super) fn has_choice(&self, project: usize) -> bool {
        self.projects.contains_key(&project)
    }

    pub(super) fn choice(&self, project: Option<usize>, field: ConfigField) -> Option<&Choice> {
        self.projects.get(&project?)?[field_index(field)].as_ref()
    }

    pub(super) fn select(&mut self, project: usize, choice: Choice) {
        let choices = self.projects.entry(project).or_default();
        let slot = field_index(choice.field());
        if choice.field() == ConfigField::Model && choices[slot].as_ref() != Some(&choice) {
            choices[field_index(ConfigField::Thinking)] = None;
        }
        choices[slot] = Some(choice);
    }

    pub(super) fn discard(&mut self, project: usize) {
        self.projects.remove(&project);
    }

    fn options(&self, project: usize, catalog: &ProviderCatalog, field: ConfigField) -> Choices {
        if field == ConfigField::Model {
            return configured_model_options(catalog)
                .into_iter()
                .map(|((provider, id), label)| {
                    (
                        Choice::Model {
                            provider: provider.into(),
                            id: id.into(),
                        },
                        label.into(),
                    )
                })
                .collect();
        }
        let target = match self.choice(Some(project), ConfigField::Model) {
            Some(Choice::Model { provider, id }) => Some((provider.as_str(), id.as_str())),
            _ => catalog
                .defaults
                .as_ref()
                .and_then(|d| d.provider.as_deref().zip(d.model.as_deref())),
        };
        let Some((provider, id)) = target else {
            return vec![];
        };
        catalog
            .providers
            .iter()
            .find(|p| p.id == provider)
            .and_then(|p| p.definition.as_ref())
            .and_then(|d| d.models.iter().find(|m| m.id == id))
            .filter(|m| catalog.model_capabilities && m.reasoning != Some(false))
            .and_then(|m| m.supported_thinking_levels.as_deref())
            .unwrap_or_default()
            .iter()
            .filter(|level| !level.trim().is_empty())
            .map(|level| (Choice::Thinking(level.clone()), level.clone()))
            .collect()
    }
}

impl Panel {
    pub(in crate::shell) fn bind_welcome_choices(&mut self, project: usize, index: usize) {
        if let Some(choices) = self.welcome.projects.remove(&project) {
            self.updates.entry(index).or_default().pending_choices = choices;
        }
    }

    pub(in crate::shell) fn preparing_first_prompt(&self, index: usize) -> bool {
        self.has_pending_choices(Some(index))
            || self
                .updates
                .get(&index)
                .is_some_and(|update| update.task.is_some())
    }
}

impl Shell {
    pub(super) fn welcome_menu(&mut self, field: ConfigField, cx: &mut Context<Self>) {
        let Some((project, node)) = self.project.zip(self.node.as_ref()) else {
            return;
        };
        let work = node.read_provider_catalog();
        let revision = self.navigation_revision;
        self.composer.config.menu = Some(Menu {
            field,
            choices: None,
            dragging_level: None,
        });
        self.composer.config.catalog = Some(cx.spawn(async move |this, cx| {
            let result = work
                .await
                .map_err(|error| error.to_string())
                .and_then(|value| value.map_err(|error| error.to_string()));
            let _ = this.update(cx, |shell, cx| {
                if shell.session.is_some()
                    || shell.project != Some(project)
                    || shell.navigation_revision != revision
                {
                    return;
                }
                let panel = &mut shell.composer.config;
                if let Some(menu) = panel.menu.as_mut().filter(|menu| menu.field == field) {
                    menu.choices =
                        Some(result.map(|catalog| panel.welcome.options(project, &catalog, field)));
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn composer_choice(&self, field: ConfigField) -> Option<&Choice> {
        if self.session.is_none() {
            self.composer.config.welcome.choice(self.project, field)
        } else {
            self.composer.config.pending_choice(self.session, field)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(provider: &str) -> Choice {
        Choice::Model {
            provider: provider.into(),
            id: "same".into(),
        }
    }

    #[test]
    fn preview_is_scoped_and_only_transfers_once_to_a_fresh_session() {
        let mut panel = Panel::default();
        panel.welcome.select(1, model("first"));
        panel.welcome.select(1, Choice::Thinking("high".into()));
        panel.welcome.select(2, model("other"));
        assert!(panel.updates.is_empty());
        panel.welcome.select(1, model("second"));
        assert!(
            panel
                .welcome
                .choice(Some(1), ConfigField::Thinking)
                .is_none()
        );
        panel.bind_welcome_choices(1, 5);
        panel.bind_welcome_choices(1, 6);
        assert!(panel.pending_choice(Some(5), ConfigField::Model) == Some(&model("second")));
        assert!(panel.preparing_first_prompt(5));
        assert!(!panel.preparing_first_prompt(6));
        assert!(panel.welcome.choice(Some(2), ConfigField::Model) == Some(&model("other")));
    }

    #[test]
    fn provider_identity_and_reported_levels_are_required_for_preview() {
        let providers = ["first", "second"].map(|provider| serde_json::json!({
            "id":provider, "configured":true, "configKeyPresent":true, "storedCredential":"apiKey",
            "definition":{"id":provider,"api":"openai-responses","baseUrl":"https://example.invalid",
                "models":[{"id":"same","supportedThinkingLevels":[provider]}]}
        }));
        let mut catalog: ProviderCatalog = serde_json::from_value(serde_json::json!({
            "revision":"1", "providers":providers, "modelCapabilities":true,
            "defaults":{"provider":"first","model":"same"}
        }))
        .unwrap();
        let mut preview = Welcome::default();
        assert_eq!(preview.options(1, &catalog, ConfigField::Model).len(), 2);
        assert_eq!(
            preview.options(1, &catalog, ConfigField::Thinking)[0].1,
            "first"
        );
        preview.select(1, model("second"));
        assert_eq!(
            preview.options(1, &catalog, ConfigField::Thinking)[0].1,
            "second"
        );
        catalog.model_capabilities = false;
        assert!(
            preview
                .options(1, &catalog, ConfigField::Thinking)
                .is_empty()
        );
    }
}
