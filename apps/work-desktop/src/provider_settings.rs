//! Node-owned provider settings and write-only credentials.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

use gpui::{Context, Div, FocusHandle, FontWeight, Task, Window, div, prelude::*, px};
use work_core::api::{
    CredentialLocation, ProviderAction, ProviderCatalog, ProviderEntry, ProviderMutation,
    StoredCredential,
};

use super::Shell;

#[path = "provider_cards.rs"]
mod cards;
#[path = "provider_definition.rs"]
mod definition;

#[path = "provider_quick_setup.rs"]
mod quick_setup;
#[path = "provider_switch.rs"]
mod switching;

pub(super) use cards::ProviderSearch;
pub(super) use definition::Field as DefinitionField;
pub(super) use switching::configured_model_options;

#[derive(Default)]
pub(super) struct Panel {
    pending: Option<Task<()>>,
    catalog: Option<Result<ProviderCatalog, Option<String>>>,
    editor: Option<(String, CredentialChange)>,
    recover_credentials: Option<(usize, String)>,
    definition: Option<definition::Editor>,
    subscription: Option<quick_setup::Dialog>,
    quick_setup: Option<quick_setup::QuickSetup>,
    add_step: Option<ProviderAddStep>,
    advanced_setup: bool,
    closing_setup: bool,
    setup_drafts: definition::SetupDrafts,
    setup_keys: HashMap<String, zeroize::Zeroizing<String>>,
    models_after_read: Option<String>,
    extension_install: quick_setup::ExtensionInstall,
    definition_inputs: Option<[super::editor::SearchInput; DefinitionField::COUNT]>,
    searches: [Option<super::editor::SearchInput>; 5],
    model_pages: BTreeMap<String, usize>,
    model_filters: BTreeMap<String, cards::ModelFilter>,
    expanded_provider: Option<String>,
    search_collapsed: bool,
    credentials_open: bool,
    return_to_management: Option<String>,
    discard_confirmation: bool,
    focus_regions: RefCell<HashMap<gpui::ElementId, FocusHandle>>,
    pub(super) reveal_focus: Rc<Cell<bool>>,
    modal_scroll: gpui::ScrollHandle,
    pub(super) modal_focus: Option<FocusHandle>,
    default_draft: Option<switching::DefaultDraft>,
    default_page: usize,
    reload_status: Option<switching::ReloadStatus>,
    unconfirmed_definition: Option<Box<definition::Draft>>,
    notice: Option<Notice>,
    needs_refresh: bool,
    refresh_after_read: bool,
    writing: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProviderAddStep {
    Choose,
    Configure,
}

#[derive(Clone, Copy)]
enum CredentialChange {
    SetKey,
    Clear(CredentialLocation),
}

impl CredentialChange {
    fn available(self, entry: &ProviderEntry) -> bool {
        match self {
            Self::SetKey => true,
            Self::Clear(CredentialLocation::Stored) => {
                entry.stored_credential != StoredCredential::None
            }
            Self::Clear(CredentialLocation::Config) => entry.config_key_present,
        }
    }

    fn observed(self, entry: Option<&ProviderEntry>) -> bool {
        match self {
            Self::SetKey => {
                entry.is_some_and(|entry| entry.stored_credential == StoredCredential::ApiKey)
            }
            Self::Clear(location) => {
                entry.is_none_or(|entry| !Self::Clear(location).available(entry))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Notice {
    Saved { requires_restart: bool },
    Unconfirmed,
    SubscriptionUnconfirmed,
    SavedWithoutSwitch,
    InvalidKey,
}

impl Panel {
    pub(super) fn editing(&self) -> bool {
        self.choosing_provider()
            || self.editor.is_some()
            || self.definition.is_some()
            || self.subscription.is_some()
    }

    fn choosing_provider(&self) -> bool {
        self.add_step == Some(ProviderAddStep::Choose)
    }

    fn begin_provider_setup(&mut self) {
        self.add_step = Some(ProviderAddStep::Configure);
        self.modal_scroll = gpui::ScrollHandle::default();
    }

    pub(super) fn entering_subscription_callback(&self) -> bool {
        self.subscription
            .as_ref()
            .is_some_and(quick_setup::Dialog::accepting_callback)
    }

    pub(super) fn masking_credential(&self) -> bool {
        matches!(self.editor, Some((_, CredentialChange::SetKey)))
            || self.entering_subscription_callback()
    }

    pub(super) fn reloading(&self) -> bool {
        matches!(self.reload_status, Some(switching::ReloadStatus::Pending))
    }

    pub(super) fn leave(&mut self) {
        self.setup_drafts.clear();
        self.setup_keys.clear();
        self.reset_editor();
    }

    fn reset_editor(&mut self) {
        self.recover_credentials = None;
        self.editor = None;
        self.definition = None;
        self.credentials_open = false;
        self.subscription = None;
        self.add_step = None;
        self.closing_setup = false;
        self.models_after_read = None;
        self.definition_inputs = None;
        self.modal_focus = None;
        self.modal_scroll = gpui::ScrollHandle::default();
        self.searches[ProviderSearch::Discovery as usize] = None;
        self.searches[ProviderSearch::Configured as usize] = None;
        self.return_to_management = None;
        self.discard_confirmation = false;
        self.default_draft = None;
        if matches!(self.reload_status, Some(switching::ReloadStatus::Confirm)) {
            self.reload_status = None;
        }
        self.default_page = 0;
        self.searches[ProviderSearch::DefaultModel as usize] = None;
        if matches!(self.notice, Some(Notice::InvalidKey)) {
            self.notice = None;
        }
    }

    fn basic_setup(&self) -> bool {
        self.add_step == Some(ProviderAddStep::Configure) && !self.advanced_setup
    }

    fn leave_for_write(&mut self, provider: Option<&str>) {
        let next = provider.filter(|_| self.basic_setup()).map(str::to_owned);
        self.leave();
        self.models_after_read = next;
    }

    fn reveal_provider(&mut self, id: String) {
        if let Some(input) = self.search_input_mut(ProviderSearch::Models) {
            input.clear();
        }
        self.model_pages.remove(&id);
        self.model_filters.remove(&id);
        self.expanded_provider = Some(id);
        self.search_collapsed = false;
    }

    fn provider_entry(&self, id: &str) -> Option<&ProviderEntry> {
        self.catalog
            .as_ref()?
            .as_ref()
            .ok()?
            .providers
            .iter()
            .find(|entry| entry.id == id)
    }

    fn begin_management_action(&mut self, id: &str) -> bool {
        if self.definition.is_none()
            || self.writable_catalog().is_none()
            || self.definition_dirty()
            || self.discard_confirmation
        {
            return false;
        }
        let add_step = self.add_step;
        self.reset_editor();
        self.add_step = add_step;
        self.return_to_management = Some(id.to_owned());
        true
    }

    fn writable_catalog(&self) -> Option<&ProviderCatalog> {
        if self.pending.is_some() || self.needs_refresh {
            return None;
        }
        self.catalog
            .as_ref()?
            .as_ref()
            .ok()
            .filter(|catalog| !catalog.revision.is_empty())
    }
}

impl Shell {
    pub(super) fn refresh_open_provider_catalog(&mut self, cx: &mut Context<Self>) {
        if self.model_settings_open() {
            // A model and a thinking level are verified separately. The second
            // acknowledgement can arrive before the first catalog read finishes.
            if self.provider_settings.pending.is_some() || self.provider_settings.editing() {
                self.provider_settings.refresh_after_read = true;
            } else {
                self.read_provider_catalog(cx);
            }
        }
    }

    pub(super) fn read_provider_catalog(&mut self, cx: &mut Context<Self>) {
        if self.provider_settings.pending.is_some() || self.provider_settings.editing() {
            return;
        }
        let Some(node) = &self.node else {
            return;
        };
        for search in [ProviderSearch::Models, ProviderSearch::Directory] {
            self.provider_settings.init_search(search, cx);
        }
        self.provider_settings.refresh_after_read = false;
        let origin = self.navigation_node_key();
        let read = node.read_provider_catalog();
        self.load_settings_levels(cx);
        self.provider_settings.pending = Some(cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(result) => result.map_err(|error| Some(error.to_string())),
                Err(_) => Err(None),
            };
            let _ = this.update(cx, |shell, cx| {
                let same_node = origin == shell.navigation_node_key();
                let panel = &mut shell.provider_settings;
                panel.pending = None;
                if !same_node {
                    panel.models_after_read = None;
                    panel.catalog = None;
                    shell.refresh_open_provider_catalog(cx);
                    cx.notify();
                    return;
                }
                if result.is_ok() {
                    panel.needs_refresh = false;
                }
                if panel.default_draft.is_some()
                    && panel
                        .catalog
                        .as_ref()
                        .and_then(|c| c.as_ref().ok())
                        .map(|c| &c.revision)
                        != result.as_ref().ok().map(|c| &c.revision)
                {
                    panel.leave();
                }
                panel.catalog = Some(result);
                cx.notify();
            });
        }));
        self.load_quick_providers(cx);
        cx.notify();
    }

    pub(super) fn recover_provider_credentials(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let provider = self
            .composer
            .config
            .observed
            .as_ref()
            .and_then(|observed| observed.runtime.provider.clone());
        self.open_provider_settings(window, cx);
        if self.model_settings_open() {
            self.provider_settings.recover_credentials = self.session.zip(provider);
        }
    }

    // Wait for the refreshed catalog before choosing an editor. Never infer
    // the provider from a server error string or replace an OAuth login.
    pub(super) fn sync_credential_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.provider_settings.pending.is_some() {
            return;
        }
        if self.provider_settings.refresh_after_read
            && self.model_settings_open()
            && !self.provider_settings.editing()
            && self.node.is_some()
            && !self.provider_settings.needs_refresh
        {
            self.read_provider_catalog(cx);
            return;
        }
        if let Some(id) = self.provider_settings.models_after_read.take() {
            if self.model_settings_open()
                && !self.provider_settings.editing()
                && self.provider_settings.writable_catalog().is_some()
                && self.provider_settings.provider_entry(&id).is_some()
            {
                let notice = self.provider_settings.notice.take();
                self.open_provider_management(&id, window, cx);
                self.provider_settings.notice = notice;
            }
            return;
        }
        let Some((session, id)) = self.provider_settings.recover_credentials.take() else {
            return;
        };
        if !self.model_settings_open()
            || self.provider_settings.editing()
            || self.session != Some(session)
            || self
                .composer
                .config
                .observed
                .as_ref()
                .and_then(|o| o.runtime.provider.as_ref())
                != Some(&id)
        {
            return;
        }
        let Some(entry) = self.provider_settings.provider_entry(&id) else {
            return;
        };
        if matches!(
            entry.stored_credential,
            StoredCredential::ApiKey | StoredCredential::None
        ) && self.provider_settings.writable_catalog().is_some()
        {
            self.begin_credential_edit(&id, CredentialChange::SetKey, window, cx);
        } else {
            self.open_provider_management(&id, window, cx);
        }
    }

    fn open_credential_editor(
        &mut self,
        id: &str,
        change: CredentialChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.provider_settings;
        if !panel
            .provider_entry(id)
            .is_some_and(|entry| change.available(entry))
            || !panel.begin_management_action(id)
        {
            return;
        }
        self.begin_credential_edit(id, change, window, cx);
    }

    fn begin_credential_edit(
        &mut self,
        id: &str,
        change: CredentialChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.provider_settings.editor = Some((id.to_owned(), change));
        self.provider_settings.notice = None;
        self.search.clear();
        self.focus_provider_modal(window, cx);
        if self.provider_settings.masking_credential() {
            if let Some(key) = self.provider_settings.setup_keys.remove(id) {
                self.search.set_value(&key);
            }
            self.search.focus.focus(window);
        }
        cx.notify();
    }

    fn back_to_provider_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        if panel.add_step != Some(ProviderAddStep::Configure) {
            return;
        }
        panel.pause_setup_definition();
        if let Some((id, CredentialChange::SetKey)) = panel.editor.take()
            && !self.search.buffer.text.is_empty()
        {
            panel.setup_keys.insert(
                id,
                zeroize::Zeroizing::new(std::mem::take(&mut self.search.buffer.text)),
            );
        }
        panel.subscription = None;
        panel.credentials_open = false;
        panel.searches[ProviderSearch::Configured as usize] = None;
        panel.searches[ProviderSearch::Discovery as usize] = None;
        panel.return_to_management = None;
        panel.notice = None;
        panel.modal_scroll = gpui::ScrollHandle::default();
        self.search.clear();
        self.show_provider_directory(window, cx);
    }

    fn close_provider_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        panel.closing_setup = true;
        if panel.definition_dirty()
            || !panel.setup_drafts.is_empty()
            || !panel.setup_keys.is_empty()
            || (matches!(panel.editor, Some((_, CredentialChange::SetKey)))
                && !self.search.buffer.text.is_empty())
        {
            panel.discard_confirmation = true;
            self.focus_provider_modal(window, cx);
            cx.notify();
        } else {
            self.discard_provider_edit(window, cx);
        }
    }

    pub(super) fn cancel_provider_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.provider_settings.discard_confirmation {
            self.provider_settings.discard_confirmation = false;
            self.provider_settings.closing_setup = false;
            self.focus_provider_modal(window, cx);
            cx.notify();
            return;
        }
        if self.provider_settings.choosing_provider() {
            self.close_provider_setup(window, cx);
            return;
        }
        if self.provider_settings.reviewing_discovery() {
            self.leave_discovery(window, cx);
            return;
        }
        if self.provider_settings.editing_batch() {
            self.leave_model_batch(false, window, cx);
            return;
        }
        if self.provider_settings.definition_dirty() {
            self.provider_settings.discard_confirmation = true;
            self.focus_provider_modal(window, cx);
            cx.notify();
            return;
        }
        self.discard_provider_edit(window, cx);
    }

    fn discard_provider_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        let return_to = panel
            .return_to_management
            .take()
            .filter(|_| !panel.closing_setup);
        let return_to_directory =
            !panel.closing_setup && panel.add_step == Some(ProviderAddStep::Configure);
        if return_to_directory {
            panel.reset_editor();
        } else {
            panel.leave();
        }
        self.search.clear();
        if let Some(id) = return_to {
            if return_to_directory {
                self.provider_settings.begin_provider_setup();
            }
            self.open_provider_management(&id, window, cx);
        } else if return_to_directory && self.provider_settings.writable_catalog().is_some() {
            self.show_provider_directory(window, cx);
        } else {
            self.focus_settings_title(window);
        }
        cx.notify();
    }

    pub(super) fn activate_provider_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.provider_settings.discard_confirmation {
            return;
        }
        if self.provider_settings.subscription.is_some() {
            self.submit_subscription(window, cx);
        } else {
            self.submit_credential_change(window, cx);
        }
    }

    fn submit_credential_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        let Some((id, change)) = panel.editor.clone() else {
            return;
        };
        if panel.writable_catalog().is_none() || !self.search.buffer.is_committed() {
            return;
        }
        let action = match change {
            CredentialChange::SetKey => {
                let key = std::mem::take(&mut self.search.buffer.text);
                self.search.clear();
                if key.trim().is_empty() || key.len() > 8192 || key.chars().any(char::is_control) {
                    panel.notice = Some(Notice::InvalidKey);
                    cx.notify();
                    return;
                }
                ProviderAction::SetKey {
                    id: id.clone(),
                    key,
                }
            }
            CredentialChange::Clear(location) => ProviderAction::ClearCredential {
                id: id.clone(),
                location,
            },
        };
        self.write_provider(action, id, move |entry| change.observed(entry), window, cx);
    }

    fn write_provider(
        &mut self,
        action: ProviderAction,
        id: String,
        matches: impl FnOnce(Option<&ProviderEntry>) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.write_provider_settings(
            action,
            move |catalog| matches(catalog.providers.iter().find(|entry| entry.id == id)),
            window,
            cx,
        );
    }

    fn write_provider_settings(
        &mut self,
        action: ProviderAction,
        matches: impl FnOnce(&ProviderCatalog) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = self.navigation_node_key();
        let panel = &mut self.provider_settings;
        let Some(catalog) = panel.writable_catalog() else {
            return;
        };
        let Some(node) = &self.node else { return };
        let write = node.mutate_provider(ProviderMutation {
            expected_revision: catalog.revision.clone(),
            action,
        });
        let mut requested_switch = None;
        let mut reveal = match &panel.editor {
            Some((id, CredentialChange::SetKey)) => Some(id.clone()),
            _ => None,
        };
        let submitted_definition = match panel.definition.take() {
            Some(definition::Editor::Definition(mut draft)) => {
                reveal = Some(draft.provider_id().to_owned());
                if let Some((provider, id, level)) = draft.switch_on_save.take() {
                    requested_switch = self.session.map(|index| {
                        (
                            self.snapshot.sessions[index].id.clone(),
                            crate::shell::composer_config::Choice::Model { provider, id },
                            level,
                        )
                    });
                }
                draft.clear_submission();
                Some(draft)
            }
            _ => None,
        };
        panel.leave_for_write(reveal.as_deref().filter(|_| submitted_definition.is_none()));
        panel.notice = None;
        panel.reload_status = None;
        panel.writing = true;
        panel.pending = Some(cx.spawn(async move |this, cx| {
            let result = write.await.ok();
            let _ = this.update(cx, |shell, cx| {
                let same_node = origin == shell.navigation_node_key();
                let panel = &mut shell.provider_settings;
                panel.pending = None;
                panel.writing = false;
                if !same_node {
                    panel.models_after_read = None;
                    panel.catalog = None;
                    shell.refresh_open_provider_catalog(cx);
                    cx.notify();
                    return;
                }
                let (receipt, observed) =
                    result.map_or((None, None), |result| (result.receipt, result.observed));
                let confirmed = receipt.and_then(|receipt| {
                    let catalog = observed.as_ref()?;
                    (!catalog.revision.is_empty()
                        && catalog.revision == receipt.catalog.revision
                        && matches(catalog))
                    .then_some(receipt)
                });
                panel.needs_refresh = confirmed.is_none();
                if submitted_definition.is_some() {
                    panel.unconfirmed_definition =
                        submitted_definition.filter(|_| panel.needs_refresh);
                }
                panel.notice = Some(match confirmed {
                    Some(receipt) => Notice::Saved {
                        requires_restart: receipt.requires_restart,
                    },
                    None => Notice::Unconfirmed,
                });
                panel.catalog = Some(observed.ok_or(None));
                if !panel.needs_refresh {
                    if let Some(provider) = reveal {
                        panel.reveal_provider(provider);
                    }
                    if let Some((session, choice, level)) = requested_switch {
                        use work_viewmodel::config_requests::ConfigField;
                        if shell
                            .session
                            .is_some_and(|index| shell.snapshot.sessions[index].id == session)
                            && shell.can_choose_config(ConfigField::Model)
                            && (level.is_none() || shell.can_choose_config(ConfigField::Thinking))
                        {
                            if let Some(level) = level {
                                let thinking =
                                    crate::shell::composer_config::Choice::Thinking(level);
                                shell.queue_config([choice, thinking], cx);
                            } else {
                                shell.change_config(choice, cx);
                            }
                        } else {
                            shell.provider_settings.notice = Some(Notice::SavedWithoutSwitch);
                        }
                    }
                }
                cx.notify();
            });
        }));
        self.search.clear();
        self.focus_settings_title(window);
        cx.notify();
    }

    fn focus_provider_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.provider_settings
            .modal_focus
            .get_or_insert_with(|| cx.focus_handle())
            .focus(window);
    }

    pub(super) fn desktop_providers(
        &mut self,
        operation: &str,
        args: &serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        self.desktop_settings_section("settings-configuration", window, cx)?;
        let Some(result) = &self.provider_settings.catalog else {
            self.read_provider_catalog(cx);
            return Ok(serde_json::json!({"status":"loading","retry":true}));
        };
        let catalog = result
            .as_ref()
            .map_err(|_| "Provider catalog unavailable")?;
        match operation {
            "providers.list" => Ok(
                serde_json::json!({"providers":catalog.providers.iter().map(|p|serde_json::json!({"id":p.id,"models":p.definition.as_ref().map(|d|d.models.iter().map(|m|&m.id).collect::<Vec<_>>())})).collect::<Vec<_>>()}),
            ),
            "providers.add" => {
                if let Some(definition) = args.get("definition") {
                    let definition = serde_json::from_value(definition.clone())
                        .map_err(|_| "Invalid provider definition")?;
                    return self.desktop_provider_definition(definition, window, cx);
                }
                self.open_provider_directory(window, cx);
                if !self.provider_settings.choosing_provider() {
                    return Err("Provider setup is unavailable".into());
                }
                Ok(serde_json::json!({"status":"choose_provider"}))
            }
            _ => {
                let id = args["id"].as_str().ok_or("Missing provider id")?;
                if !catalog.providers.iter().any(|p| p.id == id) {
                    return Err("Unknown provider".into());
                }
                self.open_provider_management(id, window, cx);
                Ok(serde_json::json!({"status":"editor_open"}))
            }
        }
    }

    fn open_provider_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        if panel.editing() || panel.writable_catalog().is_none() {
            return;
        }
        panel.searches[ProviderSearch::Directory as usize] = None;
        panel.advanced_setup = false;
        self.show_provider_directory(window, cx);
    }

    fn show_provider_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.provider_settings.add_step = Some(ProviderAddStep::Choose);
        self.provider_settings
            .init_search(ProviderSearch::Directory, cx);
        self.focus_provider_modal(window, cx);
        if let Some(input) = self
            .provider_settings
            .search_input(ProviderSearch::Directory)
        {
            input.focus.focus(window);
        }
        cx.notify();
    }

    pub(super) fn provider_modal(
        &self,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let panel = &self.provider_settings;
        let focus = panel.modal_focus.as_ref()?;
        let choosing = panel.choosing_provider();
        let top_inset = if cfg!(target_os = "macos") { 40. } else { 16. };
        let max_width: f32 = if choosing {
            880.0
        } else if panel.definition.is_some() {
            820.0
        } else {
            600.0
        };
        let form = if panel.discard_confirmation {
            self.provider_discard_form(cx)
        } else if let Some((id, change)) = &panel.editor {
            self.provider_credential_form(id, *change, cx)
        } else if let Some(dialog) = &panel.subscription {
            self.subscription_form(dialog, cx)
        } else if choosing {
            self.provider_directory(
                panel.catalog.as_ref()?.as_ref().ok()?,
                width.min(max_width + 32.0) - 72.0,
                cx,
            )
        } else {
            self.provider_definition_form(panel.definition.as_ref()?, cx)
        };
        let palette = self.palette;
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .pt(px(top_inset))
                .bg(gpui::rgba(if self.dark { 0x00000088 } else { 0x00000040 }))
                .child(
                    div()
                        .id("provider-modal")
                        .track_focus(focus)
                        .tab_group()
                        .tab_index(0)
                        .tab_stop(false)
                        .w_full()
                        .max_w(px(max_width))
                        .max_h(px((height - top_inset - 16.0).max(0.0)))
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .rounded(px(16.0))
                        .border_1()
                        .border_color(palette.line)
                        .bg(palette.bg)
                        .shadow_lg()
                        .when_some(
                            panel.add_step.filter(|_| !panel.discard_confirmation),
                            |dialog, step| {
                                dialog.child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .px_5()
                                        .py_2()
                                        .border_b_1()
                                        .border_color(palette.line)
                                        .when(step == ProviderAddStep::Configure, |header| {
                                            header.child(
                                                self.button("back-provider-directory", "")
                                                    .px_1()
                                                    .gap_1()
                                                    .tab_index(0)
                                                    .focus(|b| b.bg(palette.hover))
                                                    .child(crate::icons::icon(
                                                        "chevron-left",
                                                        15.,
                                                        palette.muted,
                                                    ))
                                                    .child(self.text(
                                                        self.tr("返回选择", "Back to providers"),
                                                        13.,
                                                        palette.muted,
                                                    ))
                                                    .on_click(cx.listener(
                                                        |shell, _, window, cx| {
                                                            shell.back_to_provider_directory(
                                                                window, cx,
                                                            )
                                                        },
                                                    )),
                                            )
                                        })
                                        .child(
                                            self.text(
                                                if panel.basic_setup() {
                                                    if panel.definition.is_some() {
                                                        self.tr(
                                                            "添加供应商 · 选择模型",
                                                            "Add Provider · Choose Model",
                                                        )
                                                    } else {
                                                        self.tr(
                                                            "添加供应商 · 连接与授权",
                                                            "Add Provider · Connect",
                                                        )
                                                    }
                                                } else {
                                                    self.tr("添加供应商", "Add Provider")
                                                },
                                                16.0,
                                                palette.text,
                                            )
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .min_w_0()
                                            .truncate()
                                            .flex_1(),
                                        )
                                        .when(choosing, |header| {
                                            header.child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .max_w(px(235.0))
                                                    .ml_auto()
                                                    .child(self.provider_search(
                                                        ProviderSearch::Directory,
                                                        cx,
                                                    )),
                                            )
                                        })
                                        .child(
                                            self.navigation_tooltip(
                                                self.icon_button(
                                                    "close-provider-directory",
                                                    "x",
                                                    28.0,
                                                )
                                                .tab_index(0)
                                                .on_click(cx.listener(|shell, _, window, cx| {
                                                    shell.close_provider_setup(window, cx);
                                                })),
                                                self.tr("关闭", "Close"),
                                            ),
                                        ),
                                )
                            },
                        )
                        .child(
                            div()
                                .id("provider-modal-form")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&panel.modal_scroll)
                                .p_5()
                                .child(form),
                        )
                        .when_some(
                            (!panel.discard_confirmation)
                                .then_some(panel)
                                .and_then(|panel| {
                                    panel.definition.as_ref().and_then(|editor| {
                                        self.provider_definition_submit_label(editor)
                                    })
                                }),
                            |dialog, label| {
                                dialog.child(
                                    div()
                                        .flex_none()
                                        .border_t_1()
                                        .border_color(palette.line)
                                        .px_5()
                                        .py_3()
                                        .child(self.provider_definition_footer(label, cx)),
                                )
                            },
                        )
                        .when_some(
                            panel
                                .editor
                                .as_ref()
                                .filter(|_| !panel.discard_confirmation),
                            |dialog, (_, change)| {
                                dialog.child(
                                    div()
                                        .flex_none()
                                        .border_t_1()
                                        .border_color(palette.line)
                                        .px_5()
                                        .py_3()
                                        .child(self.provider_credential_footer(*change, cx)),
                                )
                            },
                        ),
                ),
        )
    }

    pub(super) fn provider_settings(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.provider_settings;
        let palette = self.palette;
        let pending = panel.pending.is_some();
        if let Some(prompt) = self.settings_connection_prompt(
            self.tr(
                "连接节点后可查看供应商。",
                "Connect to a node to view its providers.",
            ),
            cx,
        ) {
            return prompt;
        }
        if panel.default_draft.is_some() {
            return self.global_default_model_settings(cx);
        }
        let body = div()
            .w_full()
            .max_w(px(820.0))
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.global_default_model_settings(cx))
            .when_some(self.config_notice(), |body, notice| {
                body.child(self.text(notice.to_owned(), 12.0, palette.muted))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .mt_2()
                    .child(
                        self.text(self.tr("模型服务商", "Model Providers"), 15.0, palette.text)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .when(self.node.is_some(), |heading| {
                        let refresh = self
                            .setting_choice("refresh-providers", self.tr("刷新", "Refresh"), false)
                            .when(pending, |button| button.opacity(0.55).tab_stop(false))
                            .when(!pending, |button| {
                                button.on_click(
                                    cx.listener(|shell, _, _, cx| shell.read_provider_catalog(cx)),
                                )
                            });
                        heading.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(self.provider_reload_button(cx))
                                .child(refresh)
                                .when(panel.writable_catalog().is_some(), |bar| {
                                    bar.child(
                                        self.dialog_button(
                                            "add-model-provider",
                                            self.tr("添加供应商", "Add provider"),
                                            true,
                                            true,
                                        )
                                        .tab_index(0)
                                        .h(self.settings_choice_height())
                                        .px_3()
                                        .on_click(
                                            cx.listener(|shell, _, window, cx| {
                                                shell.open_provider_directory(window, cx)
                                            }),
                                        ),
                                    )
                                }),
                        )
                    }),
            )
            .children(self.provider_reload_notice(cx));
        let body = body.when_some(panel.notice, |body, notice| {
            let message = match notice {
                Notice::Saved {
                    requires_restart: true,
                } => self.tr("更改已保存并回读确认。点击「重载空闲宿主」，让空闲会话在下次使用时读取配置。", "Changes saved and confirmed. Use Reload Idle Hosts to read the saved provider settings the next time an idle session is used."),
                Notice::Saved {
                    requires_restart: false,
                } => self.tr("已回读确认保存状态。", "Save confirmed."),
                Notice::Unconfirmed if panel.needs_refresh => {
                    self.tr("上次操作结果待核对。请刷新目录，检查节点保存的配置。", "The previous operation is unconfirmed. Refresh to check the node’s saved configuration.")
                }
                Notice::Unconfirmed => self.tr("目录已刷新。上次操作仍缺少可核对的回执。", "Catalog refreshed. The previous operation is still unconfirmed."),
                Notice::SubscriptionUnconfirmed => self.tr("订阅登录未能确认。请刷新节点配置，再重新授权。", "Subscription sign-in could not be confirmed. Refresh the node configuration before trying again."),
                Notice::SavedWithoutSwitch=>self.tr("配置已保存。原会话已切换或暂不可用，请在目标会话中选择模型。","Saved. The original session changed or is unavailable. Select the model in the intended session."),
                Notice::InvalidKey => return body,
            };
            body.child(self.text(message, 13.0, palette.muted))
        });
        let body = body.when(panel.can_resume_definition(), |body| {
            body.child(
                div().child(
                    self.provider_button(
                        "restore-provider-definition",
                        self.tr("恢复上次编辑", "Resume Editing"),
                    )
                    .on_click(cx.listener(Shell::resume_provider_definition)),
                ),
            )
        });
        let body = body.when(panel.writing, |body| {
            body.child(self.text(
                self.tr(
                    "正在保存并核对节点配置…",
                    "Saving and verifying node configuration…",
                ),
                13.0,
                palette.muted,
            ))
        });
        match &panel.catalog {
            None if pending => body.child(self.text(
                self.tr("正在读取节点配置…", "Loading node configuration…"),
                13.0,
                palette.muted,
            )),
            None => body,
            Some(Err(detail)) => body
                .child(self.text(
                    self.tr(
                        "无法读取节点的供应商配置。可刷新重试。",
                        "Could not load the node’s providers. Refresh to retry.",
                    ),
                    13.0,
                    palette.danger,
                ))
                .when_some(detail.as_ref(), |body, detail| {
                    body.child(self.text(detail.clone(), 13.0, palette.danger))
                }),
            Some(Ok(catalog)) => {
                if catalog.providers.is_empty() {
                    body.child(self.text(
                        self.tr(
                            "节点尚未报告已保存的服务商。",
                            "The node reported no saved providers yet.",
                        ),
                        13.0,
                        palette.muted,
                    ))
                } else {
                    body.child(self.provider_search(ProviderSearch::Models, cx))
                        .child(self.provider_cards(&catalog.providers, cx))
                }
            }
        }
    }

    fn provider_icon_action(
        &self,
        id: impl Into<gpui::ElementId>,
        icon: &'static str,
        label: impl Into<gpui::SharedString>,
    ) -> gpui::Stateful<Div> {
        self.navigation_tooltip(
            self.button(id, "")
                .size(px(32.0))
                .px_0()
                .tab_index(0)
                .border_1()
                .border_color(gpui::transparent_black())
                .focus(|button| button.border_color(self.palette.text))
                .child(crate::icons::icon(icon, 15.0, self.palette.muted)),
            label,
        )
    }

    fn provider_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &'static str,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.button(id, label)
            .h(Self::FORM_ACTION_HEIGHT)
            .border_1()
            .border_color(palette.line)
            .tab_index(0)
            .focus(|button| button.border_color(palette.strong_line))
    }

    fn provider_credential_form(
        &self,
        id: &str,
        change: CredentialChange,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let entry = self.provider_settings.provider_entry(id);
        let replacing =
            entry.is_some_and(|entry| entry.stored_credential != StoredCredential::None);
        let heading = match change {
            CredentialChange::SetKey if !replacing => {
                self.tr("添加授权 API Key", "Add Authorization API Key")
            }
            CredentialChange::SetKey => {
                self.tr("更换授权 API Key", "Replace Authorization API Key")
            }
            CredentialChange::Clear(CredentialLocation::Stored) => {
                self.tr("删除授权文件中的凭据", "Delete Authorization Credentials")
            }
            CredentialChange::Clear(CredentialLocation::Config) => {
                self.tr("删除服务商配置中的凭据", "Delete Configuration Credentials")
            }
        };
        let name = quick_setup::entry_name(id, entry);
        let current = self.session.is_some()
            && self
                .composer
                .config
                .observed
                .as_ref()
                .is_some_and(|observed| observed.runtime.provider.as_deref() == Some(id));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                self.text(heading, 15.0, palette.text)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(self.text(format!("{name} · {id}"), 13.0, palette.text))
            .child(self.text(match change {
                CredentialChange::SetKey if !replacing => self.tr("输入该供应商的 API Key，保存到当前节点。", "Enter the provider’s API key to save it on this node."),
                CredentialChange::SetKey => self.tr("仅更新此节点授权文件中该服务商的 API Key。输入新 Key 后保存。取消会保留原凭据。", "Update this provider’s API key in the node’s authorization file. Enter a new key and save. Cancel to keep the existing credentials."),
                CredentialChange::Clear(CredentialLocation::Stored) => self.tr("仅删除此服务商在节点授权文件中保存的凭据。服务商配置内的 Key、环境变量和远端订阅授权会保留；此操作无法撤销。", "Delete only this provider’s saved authorization credentials on the node. Configuration keys, environment variables and remote subscription grants remain. This cannot be undone."),
                CredentialChange::Clear(CredentialLocation::Config) => self.tr("仅删除此服务商配置中保存的凭据，模型和连接设置会保留。单独的授权凭据及环境变量不受影响；此操作无法撤销。", "Delete only the credentials saved in this provider’s configuration. Models, connection settings, separate authorization credentials and environment variables remain. This cannot be undone."),
            }, 13.0, palette.muted))
            .when(current, |form| form.child(self.text(
                self.tr("本会话正在使用此服务商。更改在会话宿主重载后生效；若无其他有效凭据，后续模型调用可能失败。可取消并先切换本会话模型。", "This session uses this provider. Changes take effect after session hosts reload. Without another valid credential, later model calls may fail. Cancel to switch this session’s model first."),
                13.0, palette.danger,
            )))
            .when(matches!(change, CredentialChange::SetKey) && entry.is_some_and(|entry| matches!(entry.stored_credential, StoredCredential::OAuth | StoredCredential::Other)), |form| form.child(self.text(
                self.tr("保存新 API Key 会替换此服务商已保存的订阅登录或其他授权凭据。", "Saving a new API key replaces this provider’s saved subscription sign-in or other authorization credentials."), 13.0, palette.danger,
            )))
            .when(matches!(change, CredentialChange::SetKey), |form| {
                form.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(44.0))
                        .px_2()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(palette.strong_line)
                        .child(self.search_input_element(cx)),
                )
            })
            .when(
                matches!(self.provider_settings.notice, Some(Notice::InvalidKey)),
                |form| {
                    form.child(self.text(
                        self.tr("请输入非空 API 密钥，最多 8192 字节且不得含控制字符。", "Enter a nonempty API key of up to 8192 bytes with no control characters."),
                        13.0,
                        palette.danger,
                    ))
                },
            )
    }

    fn provider_credential_footer(&self, change: CredentialChange, cx: &mut Context<Self>) -> Div {
        let deleting = matches!(change, CredentialChange::Clear(_));
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .child(
                self.provider_button("cancel-provider-edit", self.tr("取消", "Cancel"))
                    .on_click(
                        cx.listener(|shell, _, window, cx| shell.cancel_provider_edit(window, cx)),
                    ),
            )
            .child(
                self.provider_button(
                    "submit-provider-credential",
                    if deleting {
                        self.tr("确认删除凭据", "Delete Credentials")
                    } else if self.provider_settings.basic_setup() {
                        self.tr("保存并选择模型", "Save and Choose Model")
                    } else {
                        self.tr("保存 API Key", "Save API Key")
                    },
                )
                .when(deleting, |button| button.border_color(self.palette.danger))
                .on_click(
                    cx.listener(|shell, _, window, cx| shell.submit_credential_change(window, cx)),
                ),
            )
    }

    fn provider_discard_form(&self, cx: &mut Context<Self>) -> Div {
        div().flex().flex_col().gap_3()
            .child(self.text(self.tr("放弃未应用的更改？", "Discard Unapplied Changes?"), 16.0, self.palette.text).font_weight(FontWeight::SEMIBOLD))
            .child(self.text(self.tr("服务商及模型的编辑尚未保存。继续编辑以保留草稿，或放弃本次更改。节点上已保存的配置不会被修改。", "Provider and model edits have not been saved. Continue editing to keep the draft, or discard these changes. Saved node settings remain unchanged."), 13.0, self.palette.muted))
            .child(div().flex().flex_wrap().justify_end().gap_2()
                .child(self.provider_button("continue-provider-edit", self.tr("继续编辑", "Continue Editing"))
                    .on_click(cx.listener(|shell, _, window, cx| shell.cancel_provider_edit(window, cx))))
                .child(self.provider_button("discard-provider-edit", self.tr("放弃更改", "Discard Changes"))
                    .border_color(self.palette.danger)
                    .on_click(cx.listener(|shell, _, window, cx| shell.discard_provider_edit(window, cx)))))
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn unsaved_keys_are_confined_to_one_provider_and_setup_session() {
        let mut panel = Panel::default();
        panel
            .setup_keys
            .insert("first".into(), zeroize::Zeroizing::new("fixture".into()));
        panel.reset_editor();
        assert!(!panel.setup_keys.contains_key("second"));
        assert!(panel.setup_keys.contains_key("first"));
        panel.leave();
        assert!(panel.setup_keys.is_empty());
    }

    #[test]
    fn only_basic_setup_advances_after_confirming_credentials() {
        let mut panel = Panel::default();
        panel.begin_provider_setup();
        panel.leave_for_write(Some("example"));
        assert_eq!(panel.models_after_read.as_deref(), Some("example"));
        panel.leave();
        assert!(panel.models_after_read.is_none());
        panel.advanced_setup = true;
        panel.begin_provider_setup();
        panel.leave_for_write(Some("example"));
        assert!(panel.models_after_read.is_none());
    }
}
