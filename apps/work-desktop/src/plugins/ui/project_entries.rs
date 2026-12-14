//! Window-local children of a project sidebar entry. A child can only bring
//! its own panel forward and publish a selection. It cannot run an action.
use super::*;
use serde::Deserialize;

#[derive(Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Item {
    id: String,
    title: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    items: Vec<Item>,
}
impl List {
    fn parse(value: Value) -> Result<Vec<Item>, String> {
        let list: List = serde_json::from_value(value).map_err(|_| "Expected sidebar items")?;
        let mut ids = HashSet::new();
        if list.items.len() > 16
            || list.items.iter().any(|i| {
                i.id.is_empty()
                    || i.id.len() > 96
                    || !i
                        .id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                    || !ids.insert(&i.id)
                    || i.title.trim().is_empty()
                    || i.title.len() > 96
                    || i.title.contains(char::is_control)
            })
        {
            return Err("Invalid or duplicate project sidebar items".into());
        }
        Ok(list.items)
    }
}
#[derive(Default)]
pub(super) struct Entries {
    lists: HashMap<Key, (Binding, u64, Vec<Item>)>,
    selected: Option<String>,
    sequence: u64,
}
impl Entries {
    pub(super) fn reset_selection(&mut self) {
        self.selected = None;
    }
    pub(super) fn selection(&self) -> Value {
        serde_json::json!({"id":self.selected,"sequence":self.sequence})
    }
}
impl Shell {
    pub(super) fn update_project_entries(
        &mut self,
        args: Value,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let surface = self
            .plugin_ui
            .inspector
            .as_ref()
            .ok_or("No active project panel")?;
        if surface.binding.scope != UiScope::Project
            || self.plugin_binding(UiScope::Project).as_ref() != Some(&surface.binding)
        {
            return Err("Expected a project panel".into());
        }
        let items = List::parse(args)?;
        let count = items.len();
        let entries = &mut self.plugin_ui.project_entries;
        if entries
            .selected
            .as_ref()
            .is_some_and(|id| !items.iter().any(|item| item.id == *id))
        {
            entries.reset_selection();
            entries.sequence = entries.sequence.wrapping_add(1);
        }
        let lists = &mut entries.lists;
        if count == 0 {
            lists.remove(&surface.key);
        } else {
            lists.insert(
                surface.key.clone(),
                (
                    surface.binding.clone(),
                    self.desktop_plugins.archives.revision,
                    items,
                ),
            );
        }
        cx.notify();
        Ok(serde_json::json!({"count":count}))
    }
    fn project_children(&self, target: &Key, binding: &Binding) -> Option<&[Item]> {
        let (registered, revision, items) = self.plugin_ui.project_entries.lists.get(target)?;
        (registered == binding
            && *revision == self.desktop_plugins.archives.revision
            && self
                .desktop_plugins
                .entry(target, UiSlot::InspectorTabs)
                .is_some())
        .then_some(items.as_slice())
    }
    pub(super) fn sidebar_children(
        &self,
        source: &Key,
        binding: &Binding,
        action: Option<&UiAction>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(UiAction::OpenPanel { target }) = action else {
            return vec![];
        };
        let key = Key {
            plugin: source.plugin.clone(),
            contribution: target.clone(),
        };
        let Some(items) = self.project_children(&key, binding) else {
            return vec![];
        };
        items
            .iter()
            .map(|item| {
                let key = key.clone();
                let binding = binding.clone();
                let id = item.id.clone();
                let selected = self
                    .plugin_ui
                    .inspector
                    .as_ref()
                    .is_some_and(|s| s.key == key)
                    && self.plugin_ui.project_entries.selected.as_ref() == Some(&id);
                let element = SharedString::from(format!(
                    "project-child/{}/{}/{}",
                    source.plugin, source.contribution, id
                ));
                let palette = self.palette;
                self.navigation_control(
                    self.button_frame(element.clone()),
                    self.plugin_keyboard_enabled(UiSlot::SidebarEntries),
                )
                .debug_selector(|| element.to_string())
                .w_full()
                .justify_start()
                .pl(px(22.))
                .gap_2()
                .hover(move |s| s.bg(palette.hover))
                .when(selected, |s| s.bg(palette.hover))
                .child(crate::icons::icon("message-circle", 13., palette.muted))
                .child(self.text(item.title.clone(), 12., palette.text).truncate())
                .on_click(cx.listener(move |shell, _, window, cx| {
                    if shell.plugin_binding(UiScope::Project).as_ref() != Some(&binding)
                        || !shell
                            .project_children(&key, &binding)
                            .is_some_and(|items| items.iter().any(|i| i.id == id))
                    {
                        return;
                    }
                    let surface = Surface {
                        key: key.clone(),
                        binding: binding.clone(),
                    };
                    if shell.plugin_ui.inspector.as_ref() != Some(&surface) {
                        shell.set_plugin_panel(surface, window)
                    } else {
                        shell.reveal_inspector(window)
                    }
                    shell.plugin_ui.project_action = None;
                    let entries = &mut shell.plugin_ui.project_entries;
                    entries.selected = Some(id.clone());
                    entries.sequence = entries.sequence.wrapping_add(1);
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn validate_sidebar_items() {
        let valid = json!({"id":"review","title":"Review"});
        assert!(List::parse(json!({"items":[valid]})).is_ok());
        for value in [
            json!([valid, valid]),
            json!([{"id":"x","title":"bad\nname"}]),
            json!([{"id":"x","title":"X","action":"other"}]),
            json!([{"id":"../x","title":"X"}]),
        ] {
            assert!(List::parse(json!({"items":value})).is_err());
        }
    }
}
