//! The panel publishes candidates. Queries, keystrokes and edits stay in GPUI.
use super::{Document, Shell, UiSlot};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use work_plugin_api::Contribution;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registration {
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    token: String,
    description: Option<String>,
}

impl Registration {
    pub(super) fn parse(arguments: Value) -> Result<Self, String> {
        let registration: Self = serde_json::from_value(arguments)
            .map_err(|_| "Expected an items array of composer completions")?;
        let mut seen = HashSet::new();
        if registration.items.len() > 100
            || !registration.items.iter().all(|item| {
                UiSlot::valid_completion(&item.token, item.description.as_deref())
                    && seen.insert(item.token.to_lowercase())
            })
        {
            return Err("Expected up to 100 unique @, # or / completions".into());
        }
        Ok(registration)
    }

    pub(super) fn len(&self) -> usize {
        self.items.len()
    }
}

impl Shell {
    fn mounted_completions(&self) -> Option<(&str, &Registration)> {
        let doc = self.plugin_ui.inspector_document.as_ref()?;
        let Ok(Some(Document::Interactive(panel))) = doc.result.as_ref()? else {
            return None;
        };
        let mount = panel.mount.as_ref()?;
        if mount.completions.items.is_empty()
            || panel.error.is_some()
            || doc.revision != self.desktop_plugins.archives.revision
            || self.plugin_ui.inspector.as_ref() != Some(&doc.surface)
            || self
                .plugin_surface(&doc.surface, UiSlot::InspectorTabs)
                .is_none()
        {
            return None;
        }
        Some((&doc.surface.key.plugin, &mount.completions))
    }

    pub(in crate::shell) fn plugin_completions(&self, prefix: &str) -> Vec<(String, String)> {
        let dynamic = self
            .mounted_completions()
            .into_iter()
            .flat_map(|(plugin, list)| {
                list.items
                    .iter()
                    .map(move |item| (plugin, item.token.as_str(), item.description.as_deref()))
            });
        let declared = self
            .desktop_plugins
            .entries(UiSlot::ComposerCompletions)
            .filter_map(|entry| {
                let Contribution::Ui {
                    title, text, scope, ..
                } = entry.view
                else {
                    return None;
                };
                self.plugin_binding(*scope)?;
                Some((entry.plugin, title.as_str(), text.as_deref()))
            });
        let prefix = prefix.to_lowercase();
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for (plugin, token, description) in dynamic.chain(declared) {
            let folded = token.to_lowercase();
            if folded.starts_with(&prefix)
                && token.contains(' ') == prefix.contains(' ')
                && seen.insert(folded)
            {
                let label =
                    description.map_or_else(|| plugin.to_owned(), |s| format!("{plugin} · {s}"));
                items.push((token.to_owned(), label));
            }
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_completions_validate_the_entire_replacement() {
        assert_eq!(Registration::parse(json!({"items":[]})).unwrap().len(), 0);
        assert_eq!(Registration::parse(json!({"items":[{"token":"@开发"},{"token":"#review"},{"token":"/team add","description":"Add member"}]})).unwrap().len(), 3);
        for invalid in [
            json!({"items":[{"token":"@dev"},{"token":"@DEV"}]}),
            json!({"items":[{"token":"@dev", "send":true}]}),
            json!({"items":[{"token":"@dev"},{"token":"#bad\nname"}]}),
            json!({"items": (0..101).map(|i|json!({"token":format!("@dev{i}")})).collect::<Vec<_>>() }),
        ] {
            assert!(Registration::parse(invalid).is_err());
        }
    }
}
