//! Edit the node's projected provider definitions using the workbench text input.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{ClipboardItem, Context, Div, FontWeight, Task, Window, div, prelude::*, px};
use work_core::api::{
    DiscoveredProviderModel, ProviderAction, ProviderApi, ProviderDefinition, ProviderEntry,
    ProviderModel, ProviderProbeAction, ProviderProbeOutput, ProviderProbeRequest,
};

use super::{Panel, ProviderSearch, Shell, quick_setup};
use crate::shell::{editor::SearchInput, settings::Locale};
use work_client::provider_probe;

#[path = "provider_model_list.rs"]
mod model_list;
const MAX_MODELS: usize = 128;
const DISCOVERY_PAGE: usize = super::cards::MODEL_PAGE;
const APPLY_CONNECTION_FIRST: &str =
    "请先保存服务地址或 API 协议的更改，再打开「管理」使用节点保存的授权。";

pub(super) enum Editor {
    Definition(Box<Draft>),
    Manage(String),
    Remove(String),
}

#[derive(PartialEq, Eq, Hash)]
pub(super) enum SetupTarget {
    Custom,
    Preset(String),
    Existing(String),
}

pub(super) type SetupDrafts =
    std::collections::HashMap<SetupTarget, (Box<Draft>, [SearchInput; Field::COUNT])>;

pub(super) struct Draft {
    model_capabilities: bool,
    original: Option<ProviderDefinition>,
    preset_id: Option<String>,
    value: ProviderDefinition,
    model: Option<usize>,
    connection_expanded: bool,
    saved_models: usize,
    confirm_model_removal: bool,
    removed_model: Option<(usize, ProviderModel, bool)>,
    batch: Option<model_list::Batch>,
    hide_configured: bool,
    last_edited: Option<String>,
    switch_level: Option<String>,
    pub(super) switch_on_save: Option<(String, String, Option<String>)>,
    discovered_page: usize,
    only_selected: bool,
    error: Option<&'static str>,
    key: String,
    discovered: BTreeMap<String, DiscoveredProviderModel>,
    selected: BTreeSet<String>,
    probe: Option<ProbeJob>,
    probe_status: Option<Result<ProbeStatus, String>>,
}

enum ProbeStatus {
    ModelsFetched,
    NoModels,
    ModelPassed,
}

struct ProbeJob {
    _task: Task<()>,
    abort: tokio::task::AbortHandle,
    loading_models: bool,
}

impl Drop for ProbeJob {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ProbeRoute {
    Node,
    Desktop,
}

enum ModelSelection {
    Existing(usize),
    Manual,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::shell) enum Field {
    Id,
    Name,
    Endpoint,
    Key,
    ModelId,
    ModelName,
    ContextWindow,
    MaxTokens,
}

impl Field {
    const PROVIDER: [Self; 4] = [Self::Id, Self::Name, Self::Endpoint, Self::Key];
    const MODEL: [Self; 4] = [
        Self::ModelId,
        Self::ModelName,
        Self::ContextWindow,
        Self::MaxTokens,
    ];
    pub(in crate::shell) const COUNT: usize = Self::PROVIDER.len() + Self::MODEL.len();

    fn all() -> impl Iterator<Item = Self> {
        Self::PROVIDER.into_iter().chain(Self::MODEL)
    }

    pub(in crate::shell) fn label(self, locale: Locale) -> &'static str {
        let (chinese, english) = match self {
            Self::Id => ("服务商 ID", "Provider ID"),
            Self::Name => ("服务商名称", "Provider Name"),
            Self::Endpoint => ("服务地址 URL", "Base URL"),
            Self::Key => ("新 API Key", "New API Key"),
            Self::ModelId => ("模型 ID", "Model ID"),
            Self::ModelName => ("显示名称", "Display Name"),
            Self::ContextWindow => ("上下文窗口", "Context Window"),
            Self::MaxTokens => ("最大输出 Token", "Max Output Tokens"),
        };
        locale.text(chinese, english)
    }
}

impl Draft {
    fn new(original: Option<ProviderDefinition>) -> Self {
        let value = original.clone().unwrap_or_else(|| ProviderDefinition {
            id: String::new(),
            name: String::new(),
            api: ProviderApi::OpenaiCompletions,
            base_url: String::new(),
            models: Vec::new(),
        });
        Self {
            model_capabilities: true,
            connection_expanded: original.is_none(),
            saved_models: value.models.len(),
            confirm_model_removal: false,
            removed_model: None,
            batch: None,
            hide_configured: false,
            last_edited: None,
            switch_level: None,
            switch_on_save: None,
            discovered_page: 0,
            only_selected: false,
            original,
            preset_id: None,
            value,
            model: None,
            error: None,
            key: String::new(),
            discovered: BTreeMap::new(),
            selected: BTreeSet::new(),
            probe: None,
            probe_status: None,
        }
    }

    fn setup_target(&self) -> SetupTarget {
        if let Some(original) = &self.original {
            SetupTarget::Existing(original.id.clone())
        } else if let Some(id) = &self.preset_id {
            SetupTarget::Preset(id.clone())
        } else {
            SetupTarget::Custom
        }
    }

    fn from_preset(id: &str) -> Self {
        let mut draft = Self::new(None);
        draft.value.id = id.to_owned();
        draft.value.name = quick_setup::provider_name(id).to_owned();
        draft.preset_id = Some(id.to_owned());
        draft
    }

    fn key_to_save(&self) -> Option<&str> {
        (!self.key.is_empty()).then_some(self.key.as_str())
    }

    fn changed(&self) -> bool {
        self.key_to_save().is_some()
            || !self.selected.is_empty()
            || match &self.original {
                Some(original) => original != &self.value,
                None => {
                    let id = self.preset_id.as_deref().unwrap_or_default();
                    self.value.id != id
                        || self.value.name != quick_setup::provider_name(id)
                        || !self.value.base_url.is_empty()
                        || !self.value.models.is_empty()
                        || self.value.api != ProviderApi::OpenaiCompletions
                }
            }
    }

    fn probe_route(&self, local_node: bool) -> Result<ProbeRoute, &'static str> {
        if let Some(original) = &self.original
            && self.key_to_save().is_none()
        {
            return if original.api == self.value.api && original.base_url == self.value.base_url {
                Ok(ProbeRoute::Node)
            } else {
                Err(APPLY_CONNECTION_FIRST)
            };
        }
        if !local_node && quick_setup::is_local_service(&self.value.id) {
            return Err("请先保存本地服务的连接，再从管理中让远程节点访问该地址。");
        }
        Ok(ProbeRoute::Desktop)
    }

    fn probe_action(&self, list: bool) -> Result<ProviderProbeAction, &'static str> {
        if list {
            return Ok(ProviderProbeAction::ModelsWithCapabilities);
        }
        self.model
            .and_then(|index| self.value.models.get(index))
            .filter(|model| !model.id.trim().is_empty())
            .map(|model| ProviderProbeAction::Test(model.id.clone()))
            .ok_or("请先填写模型 ID。")
    }

    fn has_model(&self, id: &str) -> bool {
        self.value.models.iter().any(|model| model.id == id)
    }

    fn model_count(&self) -> usize {
        self.value.models.len()
            + self
                .selected
                .iter()
                .filter(|id| !self.has_model(id))
                .count()
    }

    fn discovery_matches(&self, query: &str) -> Vec<&String> {
        self.discovered
            .keys()
            .filter(|id| {
                if self.only_selected {
                    self.selected.contains(id.as_str())
                } else {
                    !self.hide_configured || !self.has_model(id)
                }
            })
            .filter(|id| id.to_lowercase().contains(query))
            .collect()
    }

    fn replace_discovered(&mut self, models: Vec<DiscoveredProviderModel>) -> bool {
        let mut fetched = BTreeMap::new();
        for mut model in models {
            if !self.model_capabilities {
                model.input = None;
                model.supported_thinking_levels = None;
            }
            let id = &model.id;
            if !id.is_empty() && id.trim() == id && valid_text(id, 200) {
                fetched.entry(id.clone()).or_insert(model);
            }
        }
        let found = !fetched.is_empty();
        // Keep pending selections across pages/refetches, but ask the user to
        // select again if the endpoint changes the details they chose.
        self.selected.retain(|id| {
            let Some(previous) = self.discovered.remove(id) else {
                return false;
            };
            if let Some(latest) = fetched.get(id) {
                return *latest == previous;
            }
            fetched.insert(id.clone(), previous);
            true
        });
        self.finish_discovery_selection();
        self.discovered = fetched;
        self.discovered_page = 0;
        found
    }

    fn discovery_status(&mut self, models: Vec<DiscoveredProviderModel>) -> ProbeStatus {
        if self.replace_discovered(models) {
            self.hide_configured = self.model_count() < MAX_MODELS
                && !self.value.models.is_empty()
                && self.discovered.keys().any(|id| !self.has_model(id));
            ProbeStatus::ModelsFetched
        } else {
            ProbeStatus::NoModels
        }
    }

    fn can_select_discovered(&self, id: &str, can_add: bool) -> bool {
        let Some(discovered) = self.discovered.get(id) else {
            return false;
        };
        match self.value.models.iter().find(|model| model.id == id) {
            Some(model) => merged_model(discovered, Some(model)) != *model,
            None => can_add,
        }
    }

    fn toggle_discovered(&mut self, id: &str) {
        if !self.selected.remove(id)
            && self.can_select_discovered(id, self.model_count() < MAX_MODELS)
        {
            self.selected.insert(id.to_owned());
        }
        self.finish_discovery_selection();
    }

    fn toggle_matching_models(&mut self, query: &str) {
        let mut slots = MAX_MODELS.saturating_sub(self.model_count());
        let matches = self.discovery_matches(query);
        let select = matches.iter().any(|id| {
            !self.selected.contains(id.as_str()) && self.can_select_discovered(id, slots > 0)
        });
        let ids: Vec<_> = matches.into_iter().cloned().collect();
        for id in ids {
            if !select {
                self.selected.remove(&id);
            } else if !self.selected.contains(&id) && self.can_select_discovered(&id, slots > 0) {
                if !self.has_model(&id) {
                    slots -= 1;
                }
                self.selected.insert(id);
            }
        }
        self.finish_discovery_selection();
    }

    pub(super) fn provider_id(&self) -> &str {
        &self.value.id
    }

    fn switch_candidate(&self) -> Option<&str> {
        if self.model.is_some() || self.batch.is_some() {
            return None;
        }
        if self.selected.len() == 1 {
            return self.selected.first().map(String::as_str);
        }
        if !self.selected.is_empty() {
            return None;
        }
        self.last_edited.as_deref().filter(|id| self.has_model(id))
    }

    fn select_switch_level(&mut self, key: String, current: Option<&str>) {
        self.switch_level = (current != Some(key.as_str())
            && self.switch_level.as_ref() != Some(&key))
        .then_some(key);
    }

    // A session-level choice alone must never rewrite the provider definition.
    fn level_only(&self) -> bool {
        self.original.is_some()
            && !self.changed()
            && self.switch_level.is_some()
            && self.switch_candidate().is_some()
    }

    fn finish_discovery_selection(&mut self) {
        if self.selected.is_empty() && self.only_selected {
            self.only_selected = false;
            self.hide_configured = false;
            self.discovered_page = 0;
        }
    }

    fn stage_model_inputs(&mut self, values: [String; 4]) {
        let mut error = None;
        for (field, value) in Field::MODEL.into_iter().zip(values) {
            if let Err(problem) = self.set(field, value) {
                error.get_or_insert(problem);
            }
        }
        self.error = error;
    }

    fn remove_model(&mut self, index: usize) {
        self.switch_level = None;
        self.selected.remove(&self.value.models[index].id);
        self.finish_discovery_selection();
        let saved = index < self.saved_models;
        let model = self.value.models.remove(index);
        if saved {
            self.saved_models -= 1;
        }
        self.removed_model = Some((index, model, saved));
    }

    fn undo_model_removal(&mut self) {
        let adds_model = self
            .removed_model
            .as_ref()
            .is_some_and(|(_, model, _)| !self.selected.contains(&model.id));
        if adds_model && self.model_count() >= MAX_MODELS {
            self.error = Some("每个服务商最多可配置 128 个模型，无法撤销本次移除。");
            return;
        }
        if let Some((index, model, saved)) = self.removed_model.take() {
            if self.has_model(&model.id) {
                self.error = Some("模型 ID 须唯一且无首尾空白，ID 和名称最多 200 字节。");
                self.removed_model = Some((index, model, saved));
                return;
            }
            self.selected.remove(&model.id);
            self.finish_discovery_selection();
            self.value.models.insert(index, model);
            if saved {
                self.saved_models += 1;
            }
            self.error = None;
        }
    }

    fn model(&self) -> &ProviderModel {
        &self.value.models[self.model.expect("model editor is open")]
    }

    fn model_mut(&mut self) -> &mut ProviderModel {
        &mut self.value.models[self.model.expect("model editor is open")]
    }

    fn value(&self, field: Field) -> String {
        match field {
            Field::Id => self.value.id.clone(),
            Field::Name => self.value.name.clone(),
            Field::Endpoint => self.value.base_url.clone(),
            Field::Key => self.key.clone(),
            Field::ModelId => self.model().id.clone(),
            Field::ModelName => self.model().name.clone(),
            Field::ContextWindow => self
                .model()
                .context_window
                .map(|v| v.to_string())
                .unwrap_or_default(),
            Field::MaxTokens => self
                .model()
                .max_tokens
                .map(|v| v.to_string())
                .unwrap_or_default(),
        }
    }

    fn set(&mut self, field: Field, value: String) -> Result<(), &'static str> {
        match field {
            Field::Id => self.value.id = value,
            Field::Name => self.value.name = value,
            Field::Endpoint => {
                if self.value.base_url != value {
                    self.reset_connection_probe();
                }
                self.value.base_url = value;
            }
            Field::Key => {
                if !valid_text(&value, 8192) || value.chars().any(char::is_whitespace) {
                    return Err("API 密钥最多 8192 字节，且不能包含空白或控制字符。");
                }
                if self.key != value {
                    self.reset_probe();
                }
                self.key = value;
            }
            Field::ModelId => {
                if self.model().id != value {
                    self.clear_probe_feedback();
                }
                self.model_mut().id = value;
            }
            Field::ModelName => self.model_mut().name = value,
            Field::ContextWindow => self.model_mut().context_window = token_count(&value)?,
            Field::MaxTokens => self.model_mut().max_tokens = token_count(&value)?,
        }
        Ok(())
    }

    fn clear_probe_feedback(&mut self) {
        self.probe = None;
        self.probe_status = None;
    }

    fn reset_probe(&mut self) {
        self.clear_probe_feedback();
        self.replace_discovered(Vec::new());
    }

    fn reset_connection_probe(&mut self) {
        self.selected.clear();
        self.only_selected = false;
        self.reset_probe();
    }

    pub(super) fn clear_submission(&mut self) {
        self.key.clear();
        self.reset_probe();
    }

    fn stage_selection(&mut self) -> Result<usize, &'static str> {
        let Some(id) = self.selected.first().cloned() else {
            return Err("请先选择模型。");
        };
        let value = self.submission_definition()?;
        let index = value
            .models
            .iter()
            .position(|m| m.id == id)
            .ok_or("没有匹配的模型。")?;
        self.switch_level = None;
        self.last_edited = (self.selected.len() == 1).then_some(id);
        self.value = value;
        self.error = None;
        self.reset_connection_probe();
        Ok(index)
    }

    fn submission_definition(&self) -> Result<ProviderDefinition, &'static str> {
        self.validate_submission(self.value.clone())
    }

    fn validate_submission(
        &self,
        mut definition: ProviderDefinition,
    ) -> Result<ProviderDefinition, &'static str> {
        for id in &self.selected {
            let discovered = &self.discovered[id];
            if let Some(model) = definition.models.iter_mut().find(|model| &model.id == id) {
                *model = merged_model(discovered, Some(model));
            } else {
                definition.models.push(merged_model(discovered, None));
            }
        }
        if definition.id.is_empty()
            || definition.id.len() > 96
            || matches!(definition.id.as_str(), "." | "..")
            || !definition
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        {
            return Err("服务商 ID 须为 1–96 个字母、数字或 -_.，且不能为 . 或 ..。");
        }
        if !valid_text(&definition.name, 160) {
            return Err("服务商名称最多 160 字节，且不能包含控制字符。");
        }
        if definition.models.len() > MAX_MODELS {
            return Err("每个服务商最多可配置 128 个模型。");
        }
        let url = &definition.base_url;
        let authority = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .and_then(|rest| rest.split('/').next())
            .unwrap_or_default();
        if authority.is_empty()
            || authority.contains('@')
            || url.contains(['?', '#', '\\'])
            || url.len() > 2048
            || url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err("请输入 HTTP(S) 服务地址，地址中不能包含凭据、查询、片段或空白。");
        }
        let mut ids = std::collections::BTreeSet::new();
        if definition.models.iter().any(|model| {
            model.id.is_empty()
                || model.id.trim() != model.id
                || !valid_text(&model.id, 200)
                || !valid_text(&model.name, 200)
                || !ids.insert(&model.id)
        }) {
            return Err("模型 ID 须唯一且无首尾空白，ID 和名称最多 200 字节。");
        }
        if definition.models.iter().any(|model| {
            model
                .context_window
                .zip(model.max_tokens)
                .is_some_and(|(window, max)| max > window)
        }) {
            return Err("最大输出 Token 不能超过上下文窗口。");
        }
        if !self.model_capabilities {
            if definition
                .models
                .iter()
                .any(|m| m.input.is_some() || m.supported_thinking_levels.is_some())
            {
                return Err("请更新节点后再保存模型输入类型或思考等级。");
            }
            for model in &mut definition.models {
                model.reasoning.get_or_insert(false);
            }
        }
        Ok(definition)
    }
}

fn new_model(id: String) -> ProviderModel {
    ProviderModel {
        id,
        name: String::new(),
        reasoning: None,
        input: None,
        supported_thinking_levels: None,
        context_window: None,
        max_tokens: None,
    }
}

fn discovered_id(id: String) -> DiscoveredProviderModel {
    DiscoveredProviderModel {
        id,
        ..Default::default()
    }
}

fn merged_model(
    discovered: &DiscoveredProviderModel,
    existing: Option<&ProviderModel>,
) -> ProviderModel {
    let mut model = existing
        .cloned()
        .unwrap_or_else(|| new_model(discovered.id.clone()));
    if let Some(input) = &discovered.input {
        model.input = Some(input.clone());
    }
    if let Some(levels) = &discovered.supported_thinking_levels {
        model.supported_thinking_levels = Some(levels.clone());
    }
    model.reasoning = discovered.reasoning.or(model.reasoning);
    model.context_window = discovered.context_window.or(model.context_window);
    model.max_tokens = discovered.max_tokens.or(model.max_tokens);
    model
}

fn toggle_image_input(model: &mut ProviderModel) {
    let modalities = model.input.get_or_insert_with(|| vec!["text".to_owned()]);
    if modalities.iter().any(|input| input == "image") {
        modalities.retain(|input| input != "image");
    } else {
        modalities.push("image".to_owned());
    }
}

fn valid_text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}

fn token_count(value: &str) -> Result<Option<u64>, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    match value.parse::<u64>() {
        Ok(count @ 1..=100_000_000) => Ok(Some(count)),
        _ => Err("Token 数须为 1–100000000 的整数，可留空。"),
    }
}

fn provider_probe_error(error: work_client::ClientError, locale: Locale) -> String {
    let hint = match &error {
        work_client::ClientError::Unsupported { .. } => locale.text(
            "此节点版本不支持已保存供应商的模型请求，请升级节点。",
            "This node does not support requests for saved providers. Update the node.",
        ),
        work_client::ClientError::Api { status, .. } if matches!(status.as_u16(), 404 | 405 | 501) => locale.text(
            "节点没有提供此供应商请求。请核对供应商配置和节点版本。",
            "The node did not provide this provider request. Check the saved provider and node version.",
        ),
        work_client::ClientError::Api { status, .. } if matches!(status.as_u16(), 409 | 412) => locale.text(
            "节点配置已变化。请关闭管理窗口并刷新供应商目录。",
            "The node configuration changed. Close Manage and refresh the provider catalog.",
        ),
        _ => locale.text("节点无法完成供应商请求。", "The node could not complete the provider request."),
    };
    format!("{hint} {error}")
}

fn provider_form_error(error: &'static str, locale: Locale) -> &'static str {
    let english = match error {
        APPLY_CONNECTION_FIRST => {
            "Save the URL or API protocol changes, then reopen Manage to use the node’s saved authorization."
        }
        "API 密钥最多 8192 字节，且不能包含空白或控制字符。" => {
            "API keys must be at most 8192 bytes and contain no whitespace or control characters."
        }
        "服务商 ID 须为 1–96 个字母、数字或 -_.，且不能为 . 或 ..。" => {
            "Provider IDs must use 1–96 ASCII letters, digits or -_. and cannot equal a single or double dot."
        }
        "服务商名称最多 160 字节，且不能包含控制字符。" => {
            "Provider names must be at most 160 bytes and contain no control characters."
        }
        "每个服务商最多可配置 128 个模型。" => {
            "A provider can have at most 128 models."
        }
        "每个服务商最多可配置 128 个模型，无法撤销本次移除。" => {
            "This provider already has the maximum of 128 models. This removal cannot be undone."
        }
        "请输入 HTTP(S) 服务地址，地址中不能包含凭据、查询、片段或空白。" => {
            "Enter an HTTP(S) base URL without credentials, a query, a fragment or whitespace."
        }
        "模型 ID 须唯一且无首尾空白，ID 和名称最多 200 字节。" => {
            "Model IDs must be unique with no leading or trailing whitespace. IDs and names must be at most 200 bytes."
        }
        "最大输出 Token 不能超过上下文窗口。" => {
            "Maximum output tokens cannot exceed the context window."
        }
        "Token 数须为 1–100000000 的整数，可留空。" => {
            "Enter a token count from 1 to 100000000, or leave it blank."
        }
        "此 ID 已有服务商配置，请从目录打开对应条目。" => {
            "This provider ID is already configured. Open its existing entry in the catalog."
        }
        "请更新节点后再保存模型输入类型或思考等级。" => {
            "Update the node to save input modalities or thinking levels."
        }
        "请先填写模型 ID。" => "Enter a model ID first.",
        _ => error,
    };
    locale.text(error, english)
}

impl Panel {
    pub(in crate::shell) fn definition_input(&self, field: Field) -> &SearchInput {
        &self
            .definition_inputs
            .as_ref()
            .expect("provider definition is open")[field as usize]
    }

    pub(in crate::shell) fn definition_input_mut(&mut self, field: Field) -> &mut SearchInput {
        &mut self
            .definition_inputs
            .as_mut()
            .expect("provider definition is open")[field as usize]
    }

    pub(in crate::shell) fn focused_definition_field(&self, window: &Window) -> Option<Field> {
        let inputs = self.definition_inputs.as_ref()?;
        Field::all().find(|&field| inputs[field as usize].focus.is_focused(window))
    }

    fn load_definition_inputs(&mut self, cx: &Context<Shell>) {
        self.init_search(ProviderSearch::Discovery, cx);
        self.init_search(ProviderSearch::Configured, cx);
        let Some(Editor::Definition(draft)) = &self.definition else {
            return;
        };
        let mut inputs = std::array::from_fn(|_| SearchInput::new(cx));
        for field in Field::PROVIDER {
            inputs[field as usize]
                .buffer
                .replace(None, &draft.value(field));
        }
        self.definition_inputs = Some(inputs);
    }

    fn definition_can_save(&self) -> bool {
        let Some(Editor::Definition(draft)) = &self.definition else {
            return false;
        };
        if draft.model.is_some() || draft.level_only() {
            return true;
        }
        let Some(inputs) = &self.definition_inputs else {
            return false;
        };
        if Field::PROVIDER
            .iter()
            .any(|f| !inputs[*f as usize].buffer.is_committed())
        {
            return false;
        }
        let value = |field: Field| inputs[field as usize].buffer.text.as_str();
        let mut candidate = draft.value.clone();
        candidate.id = value(Field::Id).into();
        candidate.name = value(Field::Name).into();
        candidate.base_url = value(Field::Endpoint).into();
        let key = value(Field::Key);
        valid_text(key, 8192)
            && !key.chars().any(char::is_whitespace)
            && (draft.original.is_some()
                || !self
                    .provider_entry(&candidate.id)
                    .is_some_and(|entry| entry.configured))
            && draft.validate_submission(candidate).is_ok()
    }

    pub(super) fn pause_setup_definition(&mut self) {
        let dirty = self.definition_dirty();
        let editor = self.definition.take();
        let inputs = self.definition_inputs.take();
        if let (Some(Editor::Definition(mut draft)), Some(inputs)) = (editor, inputs)
            && dirty
        {
            draft.probe = None;
            self.setup_drafts
                .insert(draft.setup_target(), (draft, inputs));
        }
    }

    pub(in crate::shell) fn definition_dirty(&self) -> bool {
        let Some(Editor::Definition(draft)) = &self.definition else {
            return false;
        };
        if draft.changed() || draft.switch_level.is_some() {
            return true;
        }
        let Some(inputs) = &self.definition_inputs else {
            return false;
        };
        Field::PROVIDER
            .into_iter()
            .chain(
                draft
                    .model
                    .is_some()
                    .then_some(Field::MODEL)
                    .into_iter()
                    .flatten(),
            )
            .any(|field| {
                let buffer = &inputs[field as usize].buffer;
                !buffer.is_committed() || buffer.text != draft.value(field)
            })
    }

    pub(super) fn can_resume_definition(&self) -> bool {
        let Some(catalog) = self.writable_catalog() else {
            return false;
        };
        let Some(draft) = self.unconfirmed_definition.as_ref() else {
            return false;
        };
        let current = catalog
            .providers
            .iter()
            .find(|entry| entry.id == draft.value.id);
        match draft.original.as_ref() {
            Some(original) => current.and_then(|entry| entry.definition.as_ref()) == Some(original),
            None => current.is_none_or(|entry| !entry.configured),
        }
    }

    pub(in crate::shell) fn invalidate_provider_probe(&mut self, field: Field) {
        let (Some(Editor::Definition(draft)), Some(inputs)) =
            (&mut self.definition, &self.definition_inputs)
        else {
            return;
        };
        let text = &inputs[field as usize].buffer.text;
        match field {
            Field::Endpoint if *text != draft.value.base_url => draft.reset_probe(),
            Field::Key if *text != draft.key => draft.reset_probe(),
            Field::ModelId if draft.model.is_some() && *text != draft.model().id => {
                draft.clear_probe_feedback()
            }
            _ => {}
        }
    }

    pub(super) fn set_discovery_page(&mut self, page: usize) {
        if let Some(draft) = self.definition_draft() {
            draft.discovered_page = page;
        }
    }

    pub(in crate::shell) fn reset_discovery_page(&mut self) {
        self.set_discovery_page(0);
    }

    pub(super) fn reviewing_discovery(&self) -> bool {
        matches!(self.definition.as_ref(),Some(Editor::Definition(d)) if d.model.is_none() && !d.discovered.is_empty() && d.batch.is_none())
    }

    pub(super) fn editing_batch(&self) -> bool {
        matches!(&self.definition,Some(Editor::Definition(draft)) if draft.batch.is_some())
    }

    fn definition_draft(&mut self) -> Option<&mut Draft> {
        match self.definition.as_mut()? {
            Editor::Definition(draft) => Some(draft.as_mut()),
            Editor::Manage(_) | Editor::Remove(_) => None,
        }
    }
}

impl Shell {
    pub(super) fn resume_provider_definition(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.provider_settings;
        if panel.editing() || !panel.can_resume_definition() {
            return;
        }
        panel.definition = panel.unconfirmed_definition.take().map(Editor::Definition);
        panel.load_definition_inputs(cx);
        self.search.clear();
        self.focus_provider_modal(window, cx);
        cx.notify();
    }

    pub(in crate::shell) fn desktop_provider_definition(
        &mut self,
        definition: ProviderDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        let panel = &self.provider_settings;
        if panel.editing() || panel.writable_catalog().is_none() {
            return Err("Provider editor unavailable".into());
        }
        if panel.provider_entry(&definition.id).is_some() {
            return Err("Provider ID already exists".into());
        }
        let mut draft = Draft::new(None);
        draft.value = definition;
        self.open_provider_editor(Editor::Definition(Box::new(draft)), window, cx);
        Ok(serde_json::json!({"status":"awaiting_apply"}))
    }
    pub(super) fn open_new_provider(
        &mut self,
        preset: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.provider_settings;
        if !panel.choosing_provider() || panel.writable_catalog().is_none() {
            return;
        }
        panel.begin_provider_setup();
        let draft = preset.map_or_else(|| Draft::new(None), Draft::from_preset);
        self.open_provider_editor(Editor::Definition(Box::new(draft)), window, cx);
        if self.provider_settings.reviewing_discovery() || self.provider_settings.editing_batch() {
            return;
        }
        let editing_model = matches!(&self.provider_settings.definition, Some(Editor::Definition(d)) if d.model.is_some());
        self.provider_settings
            .definition_input(if editing_model {
                Field::ModelId
            } else if preset.is_some() {
                Field::Endpoint
            } else {
                Field::Id
            })
            .focus
            .focus(window);
    }

    pub(super) fn open_provider_management(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &self.provider_settings;
        if panel.editing() {
            return;
        }
        let Some(entry) = panel.provider_entry(id) else {
            return;
        };
        let editor = match &entry.definition {
            Some(definition) if panel.writable_catalog().is_some() => {
                let mut draft = Draft::new(Some(definition.clone()));
                draft.connection_expanded = panel.add_step.is_some() && panel.advanced_setup;
                Editor::Definition(Box::new(draft))
            }
            _ => Editor::Manage(id.to_owned()),
        };
        self.open_provider_editor(editor, window, cx);
    }

    fn open_provider_editor(
        &mut self,
        mut editor: Editor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.provider_settings;
        if let Editor::Definition(draft) = &mut editor {
            draft.model_capabilities = panel
                .writable_catalog()
                .is_some_and(|catalog| catalog.model_capabilities);
        }
        panel.init_search(ProviderSearch::Configured, cx);
        panel.modal_scroll.set_offset(gpui::point(px(0.), px(0.)));
        panel.notice = None;
        if let Editor::Definition(draft) = &editor
            && panel.add_step.is_some()
            && let Some((draft, inputs)) = panel.setup_drafts.remove(&draft.setup_target())
        {
            panel.init_search(ProviderSearch::Discovery, cx);
            panel.definition = Some(Editor::Definition(draft));
            panel.definition_inputs = Some(inputs);
        } else {
            panel.definition = Some(editor);
            if matches!(panel.definition, Some(Editor::Definition(_))) {
                panel.load_definition_inputs(cx);
            }
        }
        self.search.clear();
        self.focus_provider_modal(window, cx);
        cx.notify();
    }

    fn commit_provider_fields(&mut self) -> bool {
        let panel = &mut self.provider_settings;
        let (Some(Editor::Definition(draft)), Some(inputs)) =
            (&mut panel.definition, &panel.definition_inputs)
        else {
            return false;
        };
        let fields = if draft.model.is_some() {
            Field::MODEL
        } else {
            Field::PROVIDER
        };
        for field in fields {
            let buffer = &inputs[field as usize].buffer;
            if !buffer.is_committed() {
                return false;
            }
            if let Err(error) = draft.set(field, buffer.text.clone()) {
                draft.error = Some(error);
                return false;
            }
        }
        draft.error = None;
        true
    }

    fn show_provider_model(
        &mut self,
        selection: ModelSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.commit_provider_fields() {
            cx.notify();
            return;
        }
        let panel = &mut self.provider_settings;
        let (Some(Editor::Definition(draft)), Some(inputs)) =
            (&mut panel.definition, &mut panel.definition_inputs)
        else {
            return;
        };
        let index = match selection {
            ModelSelection::Existing(index) if index < draft.value.models.len() => {
                let model = &mut draft.value.models[index];
                if draft.selected.remove(&model.id) {
                    *model = merged_model(&draft.discovered[&model.id], Some(model));
                    draft.only_selected &= !draft.selected.is_empty();
                }
                index
            }
            ModelSelection::Manual if draft.model_count() < MAX_MODELS => {
                draft.value.models.push(new_model(String::new()));
                draft.value.models.len() - 1
            }
            _ => return,
        };
        draft.clear_probe_feedback();
        draft.confirm_model_removal = false;
        if draft.last_edited.as_ref() != Some(&draft.value.models[index].id) {
            draft.switch_level = None;
        }
        draft.model = Some(index);
        panel.modal_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        for field in Field::MODEL {
            let input = &mut inputs[field as usize];
            input.set_value(&draft.value(field));
        }
        self.focus_provider_modal(window, cx);
        if matches!(selection, ModelSelection::Manual) {
            self.provider_settings
                .definition_input(Field::ModelId)
                .focus
                .focus(window);
        }
        cx.notify();
    }

    fn close_provider_model(&mut self, remove: bool, window: &mut Window, cx: &mut Context<Self>) {
        if remove
            && let (Some(Editor::Definition(draft)), Some(inputs)) = (
                &mut self.provider_settings.definition,
                &self.provider_settings.definition_inputs,
            )
            && draft.model.is_some()
        {
            if Field::MODEL
                .into_iter()
                .any(|field| !inputs[field as usize].buffer.is_committed())
            {
                return;
            }
            draft.stage_model_inputs(
                Field::MODEL.map(|field| inputs[field as usize].buffer.text.clone()),
            );
        }
        if remove
            && let Some(draft) = self.provider_settings.definition_draft()
            && !draft.confirm_model_removal
        {
            draft.confirm_model_removal = true;
            self.focus_provider_modal(window, cx);
            cx.notify();
            return;
        }
        if (remove || self.commit_provider_fields())
            && let Some(draft) = self.provider_settings.definition_draft()
            && let Some(index) = draft.model.take()
        {
            if remove {
                draft.remove_model(index);
            } else {
                draft.last_edited = Some(draft.value.models[index].id.clone());
                draft.selected.remove(&draft.value.models[index].id);
                draft.only_selected &= !draft.selected.is_empty();
            }
            draft.confirm_model_removal = false;
            draft.error = None;
            draft.clear_probe_feedback();
            self.focus_provider_modal(window, cx);
        }
        cx.notify();
    }

    fn save_provider_definition(
        &mut self,
        switch: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            self.provider_settings.definition.as_ref(),
            Some(Editor::Definition(draft)) if draft.model.is_some()
        ) {
            self.close_provider_model(false, window, cx);
            return;
        }
        if let Some(Editor::Remove(id)) = &self.provider_settings.definition {
            let id = id.clone();
            self.write_provider(
                ProviderAction::RemoveConfig { id: id.clone() },
                id,
                |entry| entry.is_none_or(|entry| !entry.configured),
                window,
                cx,
            );
            return;
        }
        if !self.commit_provider_fields() {
            cx.notify();
            return;
        }
        let panel = &mut self.provider_settings;
        let Some(catalog) = panel.writable_catalog() else {
            return;
        };
        let Some(Editor::Definition(draft)) = &panel.definition else {
            return;
        };
        let id_in_use = draft.original.is_none()
            && catalog
                .providers
                .iter()
                .any(|entry| entry.id == draft.value.id && entry.configured);
        let Some(draft) = panel.definition_draft() else {
            return;
        };
        if id_in_use {
            draft.error = Some("此 ID 已有服务商配置，请从目录打开对应条目。");
            cx.notify();
            return;
        }
        if draft.level_only() {
            use crate::shell::composer_config::Choice;
            use work_viewmodel::config_requests::ConfigField;
            let (Some(id), Some(level)) = (draft.switch_candidate(), draft.switch_level.clone())
            else {
                return;
            };
            let provider = draft.value.id.clone();
            let id = id.to_owned();
            if !self.can_choose_config(ConfigField::Model)
                || !self.can_choose_config(ConfigField::Thinking)
            {
                return;
            }
            let current = self.provider_session_model(&provider) == Some(id.as_str());
            self.provider_settings.leave();
            self.search.clear();
            self.focus_settings_title(window);
            if current {
                self.change_config(Choice::Thinking(level), cx);
            } else {
                self.queue_config(
                    [Choice::Model { provider, id }, Choice::Thinking(level)],
                    cx,
                );
            }
            return;
        }
        if draft.original.is_some() && !draft.changed() {
            return;
        }
        let definition = match draft.submission_definition() {
            Ok(definition) => definition,
            Err(error) => {
                draft.error = Some(error);
                cx.notify();
                return;
            }
        };
        if switch {
            let Some(id) = draft.switch_candidate() else {
                return;
            };
            let level = draft.switch_level.clone().filter(|level| {
                draft.last_edited.as_deref() == Some(id)
                    && definition.models.iter().any(|m| {
                        m.id == id
                            && m.reasoning != Some(false)
                            && m.supported_thinking_levels
                                .as_ref()
                                .is_none_or(|levels| levels.contains(level))
                    })
            });
            draft.switch_on_save = Some((draft.value.id.clone(), id.to_owned(), level));
        }
        let key = draft.key_to_save();
        let with_key = key.is_some();
        let action = if let Some(key) = key {
            ProviderAction::UpsertWithKey {
                definition: definition.clone(),
                key: key.to_owned(),
            }
        } else {
            ProviderAction::Upsert {
                definition: definition.clone(),
            }
        };
        self.write_provider(
            action,
            definition.id.clone(),
            move |entry| {
                entry.is_some_and(|entry| {
                    entry.definition.as_ref() == Some(&definition)
                        && (!with_key || entry.config_key_present)
                })
            },
            window,
            cx,
        );
    }

    fn run_provider_probe(&mut self, list: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_provider_fields() {
            cx.notify();
            return;
        }
        let panel = &mut self.provider_settings;
        let (Some(node), Some(catalog)) = (&self.node, panel.writable_catalog()) else {
            return;
        };
        let revision = catalog.revision.clone();
        if list {
            if let Some(input) = panel.search_input_mut(ProviderSearch::Discovery) {
                input.clear()
            }
            panel.modal_scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
        let locale = self.preferences.locale;
        let interrupted = self.preferences.locale.text(
            "服务商请求未完成。",
            "The provider request did not complete.",
        );
        let Some(draft) = panel.definition_draft() else {
            return;
        };
        if draft.probe.is_some() {
            return;
        }
        let route = match draft.probe_route(node.is_local()) {
            Ok(route) => route,
            Err(error) => {
                draft.error = Some(error);
                cx.notify();
                return;
            }
        };
        let action = match draft.probe_action(list) {
            Ok(action) => action,
            Err(error) => {
                draft.error = Some(error);
                cx.notify();
                return;
            }
        };
        draft.clear_probe_feedback();
        let runtime = node.provider_request_runtime();
        let task = match route {
            ProbeRoute::Node => {
                let request = ProviderProbeRequest {
                    id: draft.value.id.clone(),
                    expected_revision: revision,
                    action,
                };
                let client = node.resource_client();
                runtime.spawn(async move {
                    work_viewmodel::config_requests::bounded(
                        "请求节点访问模型供应商",
                        client.provider_probe(request),
                    )
                    .await
                    .map_err(|error| provider_probe_error(error, locale))
                })
            }
            ProbeRoute::Desktop => {
                let api = draft.value.api;
                let base_url = draft.value.base_url.clone();
                let key = draft.key.clone();
                runtime.spawn(provider_probe::run(api, base_url, key, action))
            }
        };
        let abort = task.abort_handle();
        draft.error = None;
        draft.probe_status = None;
        let task = cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_else(|_| Err(interrupted.into()));
            let _ = this.update(cx, |shell, cx| {
                let Some(draft) = shell.provider_settings.definition_draft() else {
                    return;
                };
                draft.probe = None;
                draft.probe_status = Some(match result {
                    Ok(ProviderProbeOutput::Models(models)) => {
                        Ok(draft.discovery_status(models.into_iter().map(discovered_id).collect()))
                    }
                    Ok(ProviderProbeOutput::ModelsWithCapabilities(models)) => {
                        Ok(draft.discovery_status(models))
                    }
                    Ok(ProviderProbeOutput::Tested) => Ok(ProbeStatus::ModelPassed),
                    Ok(ProviderProbeOutput::Failed(error)) | Err(error) => Err(error),
                });
                cx.notify();
            });
        });
        draft.probe = Some(ProbeJob {
            _task: task,
            abort,
            loading_models: list,
        });
        self.focus_provider_modal(window, cx);
        cx.notify();
    }

    fn fetch_models_button(&self, draft: &Draft, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        self.provider_button(
            "fetch-provider-models",
            self.tr("获取模型列表", "Fetch Models"),
        )
        .when(draft.probe.is_some(), |b| b.opacity(0.55).tab_stop(false))
        .when(draft.probe.is_none(), |b| {
            b.on_click(
                cx.listener(|shell, _, window, cx| shell.run_provider_probe(true, window, cx)),
            )
        })
    }

    fn add_model_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        self.provider_button("provider-add-model", self.tr("手动添加", "Add Manually"))
            .on_click(cx.listener(|shell, _, window, cx| {
                shell.show_provider_model(ModelSelection::Manual, window, cx)
            }))
    }

    fn provider_probe_status(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        div()
            .when_some(draft.probe.as_ref(), |row, job| {
                row.child(
                    self.provider_focus_region(
                        "provider-probe-region",
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(self.text(
                                if job.loading_models {
                                    self.tr("正在获取模型列表…", "Fetching model list…")
                                } else {
                                    self.tr("正在测试模型…", "Testing model…")
                                },
                                13.0,
                                palette.muted,
                            ))
                            .child(
                                self.provider_button(
                                    "cancel-provider-probe",
                                    self.tr("取消请求", "Cancel Request"),
                                )
                                .on_click(cx.listener(
                                    |shell, _, window, cx| {
                                        if let Some(draft) =
                                            shell.provider_settings.definition_draft()
                                        {
                                            draft.clear_probe_feedback();
                                        }
                                        shell.focus_provider_modal(window, cx);
                                        cx.notify();
                                    },
                                )),
                            ),
                        cx,
                    ),
                )
            })
            .when_some(draft.probe_status.as_ref(), |row, status| {
                let (text, color) = match status {
                    Ok(ProbeStatus::ModelPassed) => (
                        self.tr("模型调用测试成功。", "The model call passed.")
                            .to_owned(),
                        palette.success,
                    ),
                    Ok(ProbeStatus::NoModels) => (
                        self.tr(
                            "服务未返回可用模型。",
                            "The endpoint returned no usable models.",
                        )
                        .to_owned(),
                        palette.muted,
                    ),
                    Ok(ProbeStatus::ModelsFetched) => (
                        self.tr("已获取模型列表。", "Model list fetched.")
                            .to_owned(),
                        palette.success,
                    ),
                    Err(error) => (error.clone(), palette.danger),
                };
                row.child(self.text(text, 13.0, color))
            })
    }

    fn discovered_models(&self, draft: &Draft, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let query = self
            .provider_settings
            .search_query(ProviderSearch::Discovery);
        let results = draft.discovery_matches(&query);
        let can_add = draft.model_count() < MAX_MODELS;
        let can_select_more = results.iter().any(|id| {
            !draft.selected.contains(id.as_str()) && draft.can_select_discovered(id, can_add)
        });
        let clear_matching = !can_select_more
            && results
                .iter()
                .any(|id| draft.selected.contains(id.as_str()));
        let can_toggle = clear_matching || can_select_more;
        let pages = results.len().div_ceil(DISCOVERY_PAGE);
        let page = draft.discovered_page.min(pages.saturating_sub(1));
        let filters = div()
            .flex()
            .items_center()
            .max_w_full()
            .flex_wrap()
            .gap(px(3.))
            .p(px(3.))
            .rounded(px(8.))
            .bg(palette.subtle)
            .children(
                [
                    (false, false, self.tr("全部", "All")),
                    (true, false, self.tr("未添加", "Not added")),
                    (false, true, self.tr("已选", "Selected")),
                ]
                .into_iter()
                .enumerate()
                .filter_map(|(index, (new_only, selected_only, label))| {
                    if new_only && draft.value.models.is_empty() {
                        return None;
                    }
                    let active = if selected_only {
                        draft.only_selected
                    } else {
                        !draft.only_selected && draft.hide_configured == new_only
                    };
                    let enabled = !selected_only || !draft.selected.is_empty();
                    Some(
                        self.button(("discovery-filter", index), "")
                            .px_3()
                            .h(px(30.))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .focus(|b| b.border_color(palette.strong_line))
                            .when(active, |b| b.bg(palette.bg).shadow_sm())
                            .child(
                                self.text(
                                    label,
                                    13.,
                                    if active { palette.text } else { palette.muted },
                                )
                                .when(active, |t| t.font_weight(FontWeight::MEDIUM)),
                            )
                            .when(!enabled, |b| b.cursor_default().opacity(0.5))
                            .when(enabled, |b| {
                                b.tab_index(0).on_click(cx.listener(move |shell, _, _, cx| {
                                    if let Some(d) = shell.provider_settings.definition_draft() {
                                        d.hide_configured = new_only;
                                        d.only_selected = selected_only;
                                        d.discovered_page = 0;
                                        cx.notify();
                                    }
                                }))
                            }),
                    )
                }),
            );
        let actions = div()
            .flex()
            .items_center()
            .gap_3()
            .child(self.text(
                format!("{} {}", results.len(), self.tr("个结果", "results")),
                12.,
                palette.muted,
            ))
            .child(
                self.provider_button(
                    "toggle-matching-provider-models",
                    if clear_matching {
                        self.tr("取消全选", "Deselect results")
                    } else {
                        self.tr("全选结果", "Select results")
                    },
                )
                .px_3()
                .when(!can_toggle, |b| {
                    b.opacity(0.55).tab_stop(false).cursor_default()
                })
                .when(can_toggle, |b| {
                    b.on_click(cx.listener(|shell, _, _, cx| {
                        let query = shell
                            .provider_settings
                            .search_query(ProviderSearch::Discovery);
                        if let Some(d) = shell.provider_settings.definition_draft() {
                            d.toggle_matching_models(&query);
                            cx.notify();
                        }
                    }))
                }),
            );
        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap_3()
            .child(filters)
            .child(actions);
        div()
            .id("discovered-provider-models")
            .flex()
            .flex_col()
            .gap_1()
            .child(self.provider_search(ProviderSearch::Discovery, cx))
            .child(
                self.provider_focus_region("discovered-model-batch-region", toolbar, cx)
                    .pt_2()
                    .pb_3()
                    .mb_1()
                    .border_b_1()
                    .border_color(palette.line),
            )
            .when(!can_add, |list| {
                list.child(self.text(
                    self.tr(
                        "每个服务商最多可配置 128 个模型。",
                        "Each provider can have at most 128 models.",
                    ),
                    12.0,
                    palette.muted,
                ))
            })
            .when(results.is_empty(), |list| {
                list.child(self.text(
                    self.tr("没有匹配的模型。", "No matching models."),
                    13.0,
                    palette.muted,
                ))
            })
            .children(
                results
                    .iter()
                    .skip(page * DISCOVERY_PAGE)
                    .take(DISCOVERY_PAGE)
                    .map(|id| {
                        let added = draft.has_model(id);
                        let selected = draft.selected.contains(id.as_str());
                        let enabled = selected || draft.can_select_discovered(id, can_add);
                        let id = (*id).clone();
                        let row_id =
                            gpui::SharedString::from(format!("discovered-provider-model-{id}"));
                        let row = self
                            .button(row_id.clone(), "")
                            .w_full()
                            .h_auto()
                            .min_h(px(40.0))
                            .py_1()
                            .justify_start()
                            .gap_2()
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .when(selected, |button| button.bg(palette.subtle))
                            .when(enabled, |button| {
                                button
                                    .tab_index(0)
                                    .focus(|button| button.border_color(palette.strong_line))
                            })
                            .when(!enabled, |button| button.opacity(0.65))
                            .child(
                                crate::icons::icon(
                                    if selected || added && !enabled {
                                        "check"
                                    } else {
                                        "square"
                                    },
                                    14.0,
                                    if selected {
                                        palette.text
                                    } else {
                                        palette.muted
                                    },
                                )
                                .flex_none(),
                            )
                            .child(self.provider_model_identity(&merged_model(
                                &draft.discovered[&id],
                                None,
                            )))
                            .when(added, |row| {
                                row.child(
                                    self.text(
                                        if enabled {
                                            self.tr("更新参数", "Update details")
                                        } else {
                                            self.tr("已添加", "Added")
                                        },
                                        12.0,
                                        palette.muted,
                                    )
                                    .flex_none(),
                                )
                            });
                        let row = self.navigation_tooltip(
                            row.when(enabled, |row| {
                                row.on_click(cx.listener({
                                    let id = id.clone();
                                    move |shell, _, _, cx| {
                                        if let Some(draft) =
                                            shell.provider_settings.definition_draft()
                                        {
                                            draft.toggle_discovered(&id);
                                            cx.notify();
                                        }
                                    }
                                }))
                            }),
                            id,
                        );
                        self.provider_focus_region(
                            gpui::SharedString::from(format!("discovery-region-{row_id}")),
                            row,
                            cx,
                        )
                    }),
            )
            .when(pages > 1, |list| {
                let buttons = self.provider_page_controls(
                    super::cards::ModelList::Discovery,
                    results.len(),
                    page,
                    cx,
                );
                list.child(
                    self.provider_focus_region("discovered-model-pages-region", buttons, cx)
                        .mt_1()
                        .pt_3()
                        .border_t_1()
                        .border_color(palette.line),
                )
            })
    }

    pub(super) fn provider_definition_submit_label(&self, editor: &Editor) -> Option<&'static str> {
        match editor {
            Editor::Manage(_) => None,
            Editor::Remove(_) => Some(self.tr("确认移除服务商", "Remove Provider")),
            Editor::Definition(draft) if draft.model.is_none() => Some(if draft.level_only() {
                self.tr("应用到当前会话", "Apply to session")
            } else if draft.switch_candidate().is_some()
                && self.can_choose_config(work_viewmodel::config_requests::ConfigField::Model)
            {
                self.tr("仅保存", "Save Only")
            } else {
                self.tr("保存更改", "Save Changes")
            }),
            Editor::Definition(_) => Some(self.tr("完成模型编辑", "Done Editing Model")),
        }
    }

    pub(super) fn provider_definition_actions(
        &self,
        entry: &ProviderEntry,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if !entry.configured {
            return None;
        }
        let id = entry.id.clone();
        Some(
            self.provider_button("remove-provider-definition", "")
                .border_color(self.palette.danger)
                .child(self.text(
                    self.tr("移除服务商", "Remove Provider"),
                    12.0,
                    self.palette.danger,
                ))
                .when(!enabled, |button| button.opacity(0.55).tab_stop(false))
                .when(enabled, |button| {
                    button.on_click(cx.listener(move |shell, _, window, cx| {
                        if shell.provider_settings.begin_management_action(&id) {
                            shell.open_provider_editor(Editor::Remove(id.clone()), window, cx);
                        }
                    }))
                }),
        )
    }

    fn library_header(
        &self,
        entry: &ProviderEntry,
        draft: Option<&Draft>,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = &entry.id;
        let editable = draft.is_some();
        let expanded = draft.map_or(self.provider_settings.credentials_open, |d| {
            d.connection_expanded
        });
        let button = self
            .provider_button(
                "edit-provider-connection",
                if expanded {
                    self.tr("返回模型管理", "Back to Models")
                } else {
                    self.tr("连接与授权", "Connection and Authorization")
                },
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                if editable {
                    if expanded && !shell.commit_provider_fields() {
                        cx.notify();
                        return;
                    }
                    if let Some(d) = shell.provider_settings.definition_draft() {
                        d.connection_expanded = !expanded;
                    }
                } else {
                    shell.provider_settings.credentials_open = !expanded;
                }
                shell
                    .provider_settings
                    .modal_scroll
                    .set_offset(gpui::point(px(0.), px(0.)));
                shell.focus_provider_modal(window, cx);
                cx.notify()
            }));
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .justify_between()
            .child(
                self.provider_management_heading(id, quick_setup::entry_name(id, Some(entry)))
                    .flex_1()
                    .min_w(px(136.)),
            )
            .child(button)
            .when_some(draft.filter(|_| !expanded), |header, draft| {
                header.child(self.fetch_models_button(draft, cx))
            })
            .when(!editable && !expanded && self.node.is_some(), |header| {
                let id = id.to_owned();
                header.child(
                    self.provider_button(
                        "refresh-provider-models",
                        self.tr("刷新模型列表", "Refresh Models"),
                    )
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        let panel = &mut shell.provider_settings;
                        panel.leave();
                        panel.models_after_read = Some(id.clone());
                        shell.focus_settings_title(window);
                        shell.read_provider_catalog(cx);
                    })),
                )
            })
    }

    pub(super) fn edit_saved_provider_model(
        &mut self,
        id: &str,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.provider_settings.editing() {
            return;
        }
        self.open_provider_management(id, window, cx);
        self.show_provider_model(ModelSelection::Existing(index), window, cx);
    }

    fn stage_discovered_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        let Some(draft) = panel.definition_draft() else {
            return;
        };
        let first = match draft.stage_selection() {
            Ok(index) => index,
            Err(error) => {
                draft.error = Some(error);
                cx.notify();
                return;
            }
        };
        let provider = draft.value.id.clone();
        panel.locate_model(&provider, first);
        self.focus_provider_modal(window, cx);
        cx.notify()
    }

    pub(super) fn leave_discovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.provider_settings;
        if let Some(d) = panel.definition_draft() {
            d.reset_connection_probe();
            d.error = None;
        }
        panel.modal_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.focus_provider_modal(window, cx);
        cx.notify()
    }

    pub(super) fn provider_definition_form(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let body = div().flex().flex_col().gap_3();
        let draft = match editor {
            Editor::Definition(draft) => draft,
            Editor::Manage(id) => {
                let Some(entry) = self.provider_settings.provider_entry(id) else {
                    return body;
                };
                let header = self.library_header(entry, None, cx);
                return body
                    .child(header)
                    .when(self.provider_settings.credentials_open, |body| {
                        body.when_some(entry.definition.as_ref(), |body, d| {
                            body.child(self.provider_connection_summary(d))
                        })
                        .child(self.provider_management_actions(entry, cx))
                    })
                    .when(!self.provider_settings.credentials_open, |body| {
                        body.children(self.provider_session_summary(id))
                            .child(self.provider_search(ProviderSearch::Configured, cx))
                            .child(
                                self.provider_models(
                                    entry,
                                    &self
                                        .provider_settings
                                        .search_query(ProviderSearch::Configured),
                                    cx,
                                ),
                            )
                    })
                    .when_some(entry.diagnostic.as_ref(), |body, diagnostic| {
                        body.child(self.text(diagnostic.clone(), 13.0, palette.danger))
                    })
                    .child(
                        div().flex().justify_end().child(
                            self.provider_button(
                                "close-provider-management",
                                self.tr("关闭", "Close"),
                            )
                            .on_click(cx.listener(
                                |shell, _, window, cx| shell.cancel_provider_edit(window, cx),
                            )),
                        ),
                    );
            }
            Editor::Remove(id) => {
                let entry = self
                    .provider_settings
                    .catalog
                    .as_ref()
                    .and_then(|catalog| catalog.as_ref().ok())
                    .and_then(|catalog| catalog.providers.iter().find(|entry| entry.id == *id));
                let name = entry
                    .and_then(|entry| entry.definition.as_ref())
                    .map(|definition| definition.name.trim())
                    .filter(|name| !name.is_empty())
                    .unwrap_or(id);
                let current = self
                    .composer
                    .config
                    .observed
                    .as_ref()
                    .is_some_and(|observed| {
                        observed.runtime.provider.as_deref() == Some(id.as_str())
                    });
                return body
                    .child(self.text(self.tr("移除服务商", "Remove Provider"), 16.0, palette.text)
                        .font_weight(FontWeight::SEMIBOLD))
                    .child(self.text(format!("{name} · {id}"), 14.0, palette.text).min_w_0())
                    .child(self.text(
                        self.tr(
                            "将从节点配置中删除此服务商的自定义连接、所有自定义模型及配置中的 API Key。此操作无法在界面中撤销。",
                            "This deletes the provider’s custom connection, all custom models and the API key in its configuration. This cannot be undone here.",
                        ),
                        13.0,
                        palette.muted,
                    ))
                    .child(self.text(
                        self.tr(
                            "单独保存的授权凭据、环境变量和内置服务商不会删除；删除自定义覆盖配置后，内置模型仍可能可用。",
                            "Separately saved authorization, environment variables and built-in providers remain. Built-in models may still be available after this custom override is removed.",
                        ),
                        13.0,
                        palette.muted,
                    ))
                    .when(current, |form| {
                        form.child(self.text(
                            self.tr(
                                "此服务商正在被本会话使用。确认移除不会立即切换会话；重载节点空闲会话宿主后，自定义模型调用可能失败。请先取消并切换到其他可用服务商，或确认移除并暂停相关调用。",
                                "This session uses this provider. Removal does not switch the session immediately; custom model calls may fail after idle node session hosts reload. Cancel and switch to another available provider, or confirm removal and pause affected calls.",
                            ),
                            13.0,
                            palette.danger,
                        ))
                    });
            }
        };
        let body = body
            .when_some(draft.error, |form, error| {
                form.child(self.text(
                    provider_form_error(error, self.preferences.locale),
                    13.0,
                    palette.danger,
                ))
            })
            .when(
                draft.model.is_none()
                    && draft.discovered.is_empty()
                    && self.provider_settings.definition_dirty(),
                |form| {
                    form.child(self.text(
                        self.tr("有未应用的更改", "Unapplied changes"),
                        12.0,
                        palette.muted,
                    ))
                },
            );
        if let Some(batch) = &draft.batch {
            self.model_batch_form(body, draft, batch, cx)
        } else if draft.model.is_some() {
            self.provider_model_form(body, draft, cx)
        } else {
            let entry = draft
                .original
                .as_ref()
                .and_then(|original| self.provider_settings.provider_entry(&original.id));
            if !draft.discovered.is_empty() {
                return body
                    .child(
                        self.text(
                            format!(
                                "{} · {}",
                                draft.value.id,
                                self.tr("获取模型列表", "Fetch Models")
                            ),
                            17.,
                            palette.text,
                        )
                        .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(self.provider_probe_status(draft, cx))
                    .child(self.discovered_models(draft, cx));
            }
            let body = if let Some(entry) = entry {
                let body = body.child(self.library_header(entry, Some(draft), cx));
                if draft.connection_expanded {
                    return body
                        .child(self.provider_connection_fields(draft, cx))
                        .child(self.provider_management_actions(entry, cx));
                }
                body.children(self.provider_session_summary(&entry.id))
            } else {
                body.child(
                    self.text(
                        self.tr("高级模式 · 自定义供应商", "Advanced · Custom Provider"),
                        16.,
                        palette.text,
                    )
                    .font_weight(FontWeight::SEMIBOLD),
                )
                .child(self.provider_connection_fields(draft, cx))
            };
            body.when(draft.changed() || draft.level_only(), |body| {
                let candidate = draft
                    .switch_candidate()
                    .filter(|id| self.provider_session_model(&draft.value.id) != Some(*id))
                    .and_then(|id| draft.value.models.iter().find(|m| m.id == id));
                if let Some(model) = candidate {
                    body.child(
                        self.text(
                            format!("{} · {}", self.tr("切换目标", "Switch to"), model.id),
                            12.,
                            palette.muted,
                        )
                        .truncate(),
                    )
                } else {
                    body
                }
            })
            .when(entry.is_none() || draft.value.models.is_empty(), |body| {
                body.child(
                    self.provider_focus_region(
                        "provider-model-actions-region",
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .when(entry.is_none(), |bar| {
                                bar.child(self.fetch_models_button(draft, cx))
                            })
                            .when(draft.value.models.is_empty(), |bar| {
                                bar.child(self.add_model_button(cx))
                            }),
                        cx,
                    ),
                )
            })
            .child(self.provider_probe_status(draft, cx))
            .when(draft.value.models.is_empty(), |form| {
                form.child(self.text(
                    self.tr(
                        "获取供应商的模型列表，或手动添加模型 ID。",
                        "Fetch the provider’s model list or add a model ID manually.",
                    ),
                    13.,
                    palette.muted,
                ))
            })
            .when_some(draft.removed_model.as_ref(), |form, (_, model, _)| {
                form.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            self.text(
                                format!("{} {}", self.tr("待移除：", "Removal pending:"), model.id),
                                12.0,
                                palette.muted,
                            )
                            .min_w_0(),
                        )
                        .child(
                            self.provider_button(
                                "undo-provider-model-removal",
                                self.tr("撤销移除", "Undo Removal"),
                            )
                            .on_click(cx.listener(
                                |shell, _, _, cx| {
                                    if let Some(draft) = shell.provider_settings.definition_draft()
                                    {
                                        draft.undo_model_removal();
                                        cx.notify();
                                    }
                                },
                            )),
                        ),
                )
            })
            .when(!draft.value.models.is_empty(), |form| {
                form.child(self.configured_model_list(draft, cx))
            })
        }
    }

    fn provider_management_heading(&self, id: &str, name: &str) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(self.provider_logo(id))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        self.text(name.to_owned(), 16.0, self.palette.text)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(self.text(
                        self.tr("模型管理", "Manage Models"),
                        12.0,
                        self.palette.muted,
                    )),
            )
    }

    fn provider_connection_fields(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        div().flex().flex_col().gap_3()
            .child(self.text(
                self.tr("连接信息", "Connection"), 14.0, palette.text,
            ).font_weight(FontWeight::SEMIBOLD))
            .child(self.provider_field(draft, Field::Id, draft.original.is_none() && draft.preset_id.is_none(), cx))
            .child(self.provider_field(draft, Field::Name, true, cx))
            .child(self.text(self.tr("API 协议", "API Protocol"), 13.0, palette.text))
            .child(
                div().flex().flex_wrap().gap_2().children(
                    [
                        (
                            "provider-api-completions",
                            "OpenAI Completions",
                            ProviderApi::OpenaiCompletions,
                        ),
                        (
                            "provider-api-responses",
                            "OpenAI Responses",
                            ProviderApi::OpenaiResponses,
                        ),
                        (
                            "provider-api-anthropic",
                            "Anthropic Messages",
                            ProviderApi::AnthropicMessages,
                        ),
                    ]
                    .map(|(id, label, api)| {
                        self.provider_button(id, label)
                            .when(draft.value.api == api, |button| {
                                button.bg(palette.subtle).border_color(palette.strong_line)
                            })
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                if let Some(draft) = shell.provider_settings.definition_draft()
                                    && draft.value.api != api
                                {
                                    draft.value.api = api;
                                    draft.reset_connection_probe();
                                    cx.notify();
                                }
                            }))
                    }),
                ),
            )
            .child(self.provider_field(draft, Field::Endpoint, true, cx))
            .child(self.provider_field(draft, Field::Key, true, cx))
            .child(self.text(
                if draft.original.is_some() {
                    self.tr(
                        "留空会沿用节点保存的授权。输入新 Key 会替换服务商定义中的 Key。修改地址或协议后，请先保存更改再使用节点授权。",
                        "Leave the key blank to use the node’s saved authorization. Enter a new key to replace the key in the provider definition. Save URL or protocol changes before using saved authorization.",
                    )
                } else {
                    self.tr(
                        "保存更改时将 API Key 写入节点。公开接口可留空。",
                        "Saving changes stores the API key on the node. A public endpoint can use a blank key.",
                    )
                },
                12.0,
                palette.muted,
            ))
    }

    fn provider_edit_model_row(
        &self,
        index: usize,
        model: &ProviderModel,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        self.navigation_tooltip(
            self.button(("provider-model", index), "")
                .w_full()
                .min_w_0()
                .h_auto()
                .min_h(px(52.0))
                .py_2()
                .justify_between()
                .gap_2()
                .rounded_none()
                .tab_index(0)
                .focus(|button| button.bg(palette.hover))
                .child(self.provider_model_identity(model))
                .child(
                    self.text(self.tr("编辑", "Edit"), 12.0, palette.muted)
                        .flex_none(),
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.show_provider_model(ModelSelection::Existing(index), window, cx)
                })),
            self.model_details(model),
        )
    }

    fn switch_level_selector(
        &self,
        draft: &Draft,
        model: &ProviderModel,
        cx: &Context<Self>,
    ) -> Option<Div> {
        use work_viewmodel::config_requests::ConfigField;
        if !self.can_choose_config(ConfigField::Model)
            || !self.can_choose_config(ConfigField::Thinking)
        {
            return None;
        }
        let current = self.composer.config.displayed_observation().filter(|o| {
            o.runtime.provider.as_ref() == Some(&draft.value.id)
                && o.runtime.model_id.as_ref() == Some(&model.id)
        });
        let levels = self.model_thinking_levels(Some(model), current.is_some());
        if levels.is_empty() {
            return None;
        }
        let active = current.and_then(|o| o.runtime.thinking_level.as_ref());
        let initial = active.cloned();
        let bar = self.thinking_choices(
            &levels,
            draft.switch_level.as_ref().or(active).map(String::as_str),
            move |panel, key| {
                if let Some(draft) = panel.definition_draft() {
                    draft.select_switch_level(key, initial.as_deref());
                }
            },
            cx,
        );
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(self.text(
                    self.tr("思考等级", "Thinking level"),
                    13.,
                    self.palette.text,
                ))
                .child(bar),
        )
    }

    fn provider_model_form(&self, body: Div, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let model = draft.model();
        let id_editable = draft.model.is_some_and(|index| index >= draft.saved_models);
        body.child(
            self.text(self.tr("编辑模型", "Edit Model"), 16.0, palette.text)
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(self.text(
            format!("{} · {}", self.tr("所属服务商", "Provider"), draft.value.id),
            12.0,
            palette.muted,
        ).min_w_0())
        .child(self.provider_field(draft, Field::ModelId, id_editable, cx))
        .when(!id_editable, |form| {
            form.child(self.text(
                self.tr("已保存的 Model ID 不可修改；如需更换，请添加新模型。", "A saved Model ID cannot be changed. Add a new model to use another ID."),
                12.0,
                palette.muted,
            ))
        })
        .child(self.provider_field(draft, Field::ModelName, true, cx))
        .child(div().flex().flex_wrap().gap_3()
            .child(self.provider_field(draft, Field::ContextWindow, true, cx).min_w(px(180.)).flex_1())
            .child(self.provider_field(draft, Field::MaxTokens, true, cx).min_w(px(180.)).flex_1()))
        .children(self.switch_level_selector(draft, model, cx))
        .child(self.text(
            self.tr("能力参数来自此配置，请按服务商文档填写；未知时可留空。", "These capabilities come from this configuration. Use values from the provider’s documentation, or leave unknown values blank."),
            12.0,
            palette.muted,
        ))
        .child(self.text(
            self.tr("测试会发起一次实际模型请求，可能产生费用。", "Testing makes a real model request and may incur a charge."),
            12.0,
            palette.muted,
        ))
        .child(self.provider_probe_status(draft, cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    self.provider_button(
                        "provider-model-reasoning",
                        match model.reasoning {
                            Some(true) => self.tr("推理能力 · 开", "Reasoning · On"),
                            Some(false) => self.tr("推理能力 · 关", "Reasoning · Off"),
                            None => self.tr("推理能力 · 未指定", "Reasoning · Unspecified"),
                        },
                    )
                    .on_click(cx.listener(|shell, _, _, cx| {
                        if let Some(draft) = shell.provider_settings.definition_draft() {
                            let model = draft.model_mut();
                            model.reasoning = Some(!model.reasoning.unwrap_or(false));
                            draft.switch_level = None;
                            cx.notify();
                        }
                    })),
                )
                .when(draft.model_capabilities, |row| row.child(
                    self.provider_button("provider-model-image-input", match &model.input {
                        Some(inputs) if inputs.iter().any(|input| input == "image") => self.tr("图像输入 · 开", "Image input · On"),
                        Some(_) => self.tr("图像输入 · 关", "Image input · Off"),
                        None => self.tr("图像输入 · 未指定", "Image input · Unspecified"),
                    })
                    .on_click(cx.listener(|shell, _, _, cx| {
                        if let Some(draft) = shell.provider_settings.definition_draft() {
                            toggle_image_input(draft.model_mut());
                            cx.notify();
                        }
                    })),
                ))
                .child(
                    self.provider_button("test-provider-model", self.tr("检测连接并测试模型", "Test connection and model"))
                        .when(draft.probe.is_some(), |button| button.opacity(0.55).tab_stop(false))
                        .when(draft.probe.is_none(), |button| button.on_click(cx.listener(|shell, _, window, cx| {
                            shell.run_provider_probe(false, window, cx)
                        }))),
                )
                .when(!draft.confirm_model_removal, |actions| {
                    actions.child(
                        self.provider_button("provider-remove-model", "")
                            .border_color(palette.danger)
                            .child(self.text(self.tr("移除模型", "Remove Model"), 12.0, palette.danger))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.close_provider_model(true, window, cx)
                            })),
                    )
                }),
        )
        .when(draft.confirm_model_removal, |form| {
            form.child(
                div().flex().flex_col().gap_2().p_3()
                    .border_1().border_color(palette.danger).rounded(px(8.0))
                    .child(self.text(
                        format!("{} {}", self.tr("移除模型：", "Remove model:"), model.id),
                        13.0,
                        palette.text,
                    ).min_w_0())
                    .when(draft.error.is_some(), |confirmation| {
                        confirmation.child(self.text(
                            self.tr("有字段未通过校验。移除并撤销时保留有效输入，无效字段恢复为之前的值。", "Some fields are invalid. Removing and undoing will preserve valid edits and restore the previous values for invalid fields."),
                            12.0,
                            palette.danger,
                        ))
                    })
                    .child(self.text(
                        self.tr("移除只修改本次草稿，保存更改后才会写入节点。返回服务商后可撤销本次移除；取消整个编辑也会保留已保存的模型。", "Removal changes only this draft until you save it. You can undo it on the provider form, or cancel this edit to keep the saved model."),
                        12.0,
                        palette.muted,
                    ))
                    .child(
                        div().flex().flex_wrap().justify_end().gap_2()
                            .child(self.provider_button("keep-provider-model", self.tr("继续编辑", "Keep Editing"))
                                .on_click(cx.listener(|shell, _, _, cx| {
                                    if let Some(draft) = shell.provider_settings.definition_draft() {
                                        draft.confirm_model_removal = false;
                                        cx.notify();
                                    }
                                })))
                            .child(self.provider_button("confirm-provider-model-removal", "")
                                .border_color(palette.danger)
                                .child(self.text(self.tr("确认移除模型", "Remove Model"), 12.0, palette.danger))
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    shell.close_provider_model(true, window, cx)
                                }))),
                    ),
            )
        })
        .child(self.text(
            self.tr("完成编辑后返回模型管理。应用到当前会话时，也会更新全局默认值。", "Finish editing to return to model management. Applying to this session also updates global defaults."),
            12.0,
            palette.muted,
        ))
    }

    fn provider_field(
        &self,
        draft: &Draft,
        field: Field,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = self.palette;
        let label = if field == Field::Key && draft.original.is_none() {
            "API Key"
        } else {
            field.label(self.preferences.locale)
        };
        let row =
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(self.text(label, 13.0, palette.text));
        if editable {
            self.provider_focus_region(
                ("provider-definition-field-region", field as usize),
                row.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .child(self.provider_definition_input(field, cx)),
                ),
                cx,
            )
        } else {
            let value = draft.value(field);
            let copied = value.clone();
            row.child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        self.text(value.clone(), 13.0, palette.muted)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        self.navigation_tooltip(
                            self.provider_button(
                                ("copy-provider-definition-field", field as usize),
                                self.tr("复制", "Copy"),
                            )
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copied.clone(),
                                    ));
                                },
                            )),
                            value,
                        ),
                    ),
            )
        }
    }

    pub(super) fn provider_definition_footer(
        &self,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        if let Some(Editor::Definition(d)) = &self.provider_settings.definition
            && let Some(batch) = &d.batch
        {
            return self.model_batch_footer(batch, cx);
        }
        if let Some(Editor::Definition(d)) = &self.provider_settings.definition
            && d.model.is_none()
            && !d.discovered.is_empty()
        {
            let active = !d.selected.is_empty();
            let buttons = div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    self.provider_button("cancel-provider-discovery", self.tr("返回", "Back"))
                        .px_4()
                        .on_click(
                            cx.listener(|shell, _, window, cx| shell.leave_discovery(window, cx)),
                        ),
                )
                .child(
                    self.dialog_button(
                        "stage-provider-models",
                        self.tr("加入草稿", "Add to Draft"),
                        active,
                        true,
                    )
                    .h(Self::FORM_ACTION_HEIGHT)
                    .px_4()
                    .when(active, |b| {
                        b.tab_index(0).on_click(cx.listener(|shell, _, window, cx| {
                            shell.stage_discovered_models(window, cx)
                        }))
                    }),
                );
            return div()
                .flex()
                .flex_wrap()
                .gap_3()
                .items_center()
                .justify_between()
                .child(self.text(
                    format!(
                        "{} {}",
                        d.selected.len(),
                        self.tr("个模型已选", "models selected")
                    ),
                    13.,
                    self.palette.muted,
                ))
                .child(buttons);
        }
        use work_viewmodel::config_requests::ConfigField;
        let level_only = matches!(&self.provider_settings.definition, Some(Editor::Definition(d)) if d.level_only());
        let can_switch = self.can_choose_config(ConfigField::Model);
        let candidate = match &self.provider_settings.definition {
            Some(Editor::Definition(d)) if can_switch && !level_only => d.switch_candidate(),
            _ => None,
        };
        let removing = matches!(self.provider_settings.definition, Some(Editor::Remove(_)));
        let locate = match &self.provider_settings.definition {
            Some(Editor::Definition(d))
                if d.model.is_none() && !d.connection_expanded && self.session.is_some() =>
            {
                self.provider_session_model(&d.value.id)
                    .and_then(|id| d.value.models.iter().position(|model| model.id == id))
                    .map(|index| (d.value.id.clone(), index))
            }
            _ => None,
        };
        let show_apply = !matches!(&self.provider_settings.definition,
            Some(Editor::Definition(draft)) if draft.original.is_some() && draft.model.is_none() && !self.provider_settings.definition_dirty());
        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .max_w_full()
            .gap(px(8.))
            .child(
                self.provider_button(
                    "cancel-provider-definition",
                    if show_apply {
                        self.tr("取消", "Cancel")
                    } else {
                        self.tr("关闭", "Close")
                    },
                )
                .px_3()
                .on_click(
                    cx.listener(|shell, _, window, cx| shell.cancel_provider_edit(window, cx)),
                ),
            );
        if show_apply {
            let enabled =
                !level_only || (can_switch && self.can_choose_config(ConfigField::Thinking));
            let save = self
                .dialog_button(
                    "save-provider-definition",
                    label,
                    enabled,
                    enabled
                        && !removing
                        && candidate.is_none()
                        && self.provider_settings.definition_can_save(),
                )
                .h(Self::FORM_ACTION_HEIGHT)
                .px_3()
                .when(removing, |b| {
                    b.border_color(self.palette.danger)
                        .text_color(self.palette.danger)
                })
                .when(enabled, |b| {
                    b.tab_index(0).on_click(cx.listener(|shell, _, window, cx| {
                        shell.save_provider_definition(false, window, cx)
                    }))
                });
            actions = actions.child(save);
            if let Some(id) = candidate {
                actions = actions.child(
                    self.navigation_tooltip(
                        self.dialog_button(
                            "save-and-switch-model",
                            self.tr("保存并切换到当前会话", "Save and switch this session"),
                            true,
                            true,
                        )
                        .h(Self::FORM_ACTION_HEIGHT)
                        .px_3()
                        .tab_index(0)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.save_provider_definition(true, window, cx)
                        })),
                        format!(
                            "{} · {id}",
                            self.tr("也会更新全局默认模型", "Also updates the global default")
                        ),
                    ),
                );
            }
        }
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .when(locate.is_some(), |row| row.justify_between())
            .when(locate.is_none(), |row| row.justify_end())
            .when_some(locate, |row, (id, index)| {
                row.child(
                    self.provider_button(
                        "locate-current-model",
                        self.tr("定位当前模型", "Find Current Model"),
                    )
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.provider_settings.locate_model(&id, index);
                        cx.notify();
                    })),
                )
            })
            .child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use work_core::api::{ProviderCatalog, StoredCredential};

    fn definition_with_models() -> ProviderDefinition {
        ProviderDefinition {
            id: "fixture".into(),
            name: "Fixture".into(),
            api: ProviderApi::OpenaiResponses,
            base_url: "https://fixture.invalid/v1".into(),
            models: ["first", "second"]
                .map(|id| ProviderModel {
                    id: id.into(),
                    name: id.into(),
                    reasoning: Some(false),
                    input: None,
                    supported_thinking_levels: None,
                    context_window: Some(8192),
                    max_tokens: Some(1024),
                })
                .to_vec(),
        }
    }

    #[test]
    fn setup_drafts_use_the_original_entry_not_the_typed_provider_id() {
        let mut custom = Draft::new(None);
        custom.value.id = "fixture".into();
        let existing = Draft::new(Some(definition_with_models()));
        let preset = Draft::from_preset("fixture");
        assert!(custom.setup_target() == SetupTarget::Custom);
        assert!(custom.setup_target() != existing.setup_target());
        assert!(preset.setup_target() != existing.setup_target());
        assert!(preset.setup_target() != custom.setup_target());
    }

    #[test]
    fn changing_only_the_session_level_does_not_require_a_provider_write() {
        let mut definition = definition_with_models();
        definition.models[0].reasoning = Some(true);
        let mut draft = Draft::new(Some(definition.clone()));
        draft.model = Some(0);
        draft.select_switch_level("high".into(), Some("high"));
        assert!(draft.switch_level.is_none());
        draft.select_switch_level("medium".into(), Some("high"));
        assert!(!draft.level_only());
        assert_eq!(draft.switch_candidate(), None);
        draft.model = None;
        draft.last_edited = Some("first".into());
        assert!(draft.level_only());
        assert!(!draft.changed());
        assert_eq!(draft.value, definition);
        draft.value.models[0].context_window = Some(4096);
        assert!(!draft.level_only());
        assert!(draft.changed());
        draft.select_switch_level("high".into(), Some("high"));
        assert!(draft.switch_level.is_none());
    }

    #[test]
    fn removing_the_edited_model_discards_its_session_level() {
        let mut draft = Draft::new(Some(definition_with_models()));
        draft.last_edited = Some("second".into());
        draft.select_switch_level("medium".into(), None);
        draft.remove_model(1);
        assert!(draft.switch_level.is_none());
        assert_eq!(draft.switch_candidate(), None);
    }

    #[test]
    fn local_preset_only_needs_a_service_url_and_starts_clean() {
        let mut draft = Draft::from_preset("llama-cpp");
        assert_eq!(draft.value.id, "llama-cpp");
        assert_eq!(draft.value.name, "llama.cpp");
        assert!(!draft.changed());
        assert!(draft.submission_definition().is_err());
        draft
            .set(Field::Endpoint, "http://127.0.0.1:8080/v1".into())
            .unwrap();
        assert!(draft.changed());
        assert!(draft.submission_definition().is_ok());
        assert!(draft.key_to_save().is_none());
        assert_eq!(draft.probe_route(true), Ok(ProbeRoute::Desktop));
        assert!(draft.probe_route(false).is_err());
        let saved = Draft::new(Some(draft.value));
        assert_eq!(saved.probe_route(false), Ok(ProbeRoute::Node));
    }

    #[test]
    fn removing_and_undoing_a_saved_model_restores_order_and_identity() {
        let original = definition_with_models();
        let mut draft = Draft::new(Some(original.clone()));
        draft.remove_model(0);
        assert_eq!(draft.saved_models, 1);
        assert_eq!(draft.value.models[0].id, "second");
        assert!(draft.changed());

        draft.undo_model_removal();
        assert_eq!(draft.saved_models, 2);
        assert_eq!(draft.value, original);
        assert!(!draft.changed());
        assert!(draft.removed_model.is_none());
    }

    #[test]
    fn removal_undo_preserves_latest_valid_model_input() {
        let mut draft = Draft::new(Some(definition_with_models()));
        draft.model = Some(0);
        draft.stage_model_inputs([
            "first".into(),
            "Latest display name".into(),
            "16384".into(),
            "2048".into(),
        ]);
        draft.remove_model(0);
        draft.model = None;
        draft.undo_model_removal();
        let model = &draft.value.models[0];
        assert_eq!(model.name, "Latest display name");
        assert_eq!(model.context_window, Some(16384));
        assert_eq!(model.max_tokens, Some(2048));
        assert_eq!(draft.saved_models, 2);
    }

    #[test]
    fn invalid_new_model_can_be_removed_without_losing_other_valid_fields() {
        let mut draft = Draft::new(None);
        draft
            .value
            .models
            .push(definition_with_models().models.remove(0));
        draft.model = Some(0);
        draft.stage_model_inputs([
            "".into(),
            "New name".into(),
            "invalid".into(),
            "2048".into(),
        ]);
        assert!(draft.error.is_some());
        draft.remove_model(0);
        assert!(draft.value.models.is_empty());
        draft.model = None;
        draft.undo_model_removal();
        assert!(draft.value.models[0].id.is_empty());
        assert_eq!(draft.value.models[0].name, "New name");
        assert_eq!(draft.value.models[0].context_window, Some(8192));
        assert_eq!(draft.value.models[0].max_tokens, Some(2048));
        assert_eq!(draft.saved_models, 0);
    }

    #[test]
    fn undoing_a_new_model_removal_keeps_saved_ids_read_only() {
        let mut draft = Draft::new(Some(definition_with_models()));
        let mut added = draft.value.models[0].clone();
        added.id = "new".into();
        draft.value.models.push(added.clone());
        draft.remove_model(2);
        assert_eq!(draft.saved_models, 2);
        draft.undo_model_removal();
        assert_eq!(draft.saved_models, 2);
        assert_eq!(draft.value.models[2], added);
        assert!(draft.changed());
    }

    #[test]
    fn undoing_removal_at_the_model_limit_preserves_the_draft_and_undo_record() {
        let mut original = definition_with_models();
        let template = original.models[0].clone();
        original.models = (0..MAX_MODELS)
            .map(|index| ProviderModel {
                id: format!("model-{index}"),
                ..template.clone()
            })
            .collect();
        let mut draft = Draft::new(Some(original));
        draft.remove_model(0);
        draft.value.models.push(ProviderModel {
            id: "replacement".into(),
            ..template
        });
        let before_undo = draft.value.clone();

        draft.undo_model_removal();

        assert_eq!(draft.value, before_undo);
        assert_eq!(draft.saved_models, MAX_MODELS - 1);
        assert_eq!(draft.removed_model.as_ref().unwrap().1.id, "model-0");
        assert!(draft.error.is_some());
        assert!(draft.submission_definition().is_ok());
    }

    #[test]
    fn validation_enforces_the_nodes_model_limit() {
        let mut definition = definition_with_models();
        let template = definition.models[0].clone();
        definition.models = (0..MAX_MODELS)
            .map(|index| ProviderModel {
                id: format!("model-{index}"),
                ..template.clone()
            })
            .collect();
        let mut draft = Draft::new(Some(definition));
        assert!(draft.submission_definition().is_ok());

        draft.value.models.push(ProviderModel {
            id: "overflow".into(),
            ..template
        });
        assert!(draft.submission_definition().is_err());
    }

    #[test]
    fn untouched_key_is_blank_and_submission_recovery_clears_new_key() {
        let mut draft = Draft::new(Some(definition_with_models()));
        assert!(draft.key.is_empty());
        assert!(!draft.changed());
        draft.set(Field::Key, "fixture-new-key".into()).unwrap();
        assert!(draft.changed());
        draft.clear_submission();
        assert!(draft.key.is_empty());
        assert!(!draft.changed());
    }

    #[test]
    fn blank_key_routes_saved_public_and_authorized_connections_through_the_node() {
        let original = definition_with_models();
        let mut draft = Draft::new(Some(original.clone()));
        assert_eq!(draft.probe_route(true), Ok(ProbeRoute::Node));
        draft.value.name = "Renamed".into();
        assert_eq!(draft.probe_route(true), Ok(ProbeRoute::Node));
        draft.value.api = ProviderApi::AnthropicMessages;
        assert_eq!(draft.probe_route(true), Err(APPLY_CONNECTION_FIRST));
        draft.value.api = original.api;
        draft.value.base_url = "https://other.invalid/v1".into();
        assert_eq!(draft.probe_route(true), Err(APPLY_CONNECTION_FIRST));
        draft.set(Field::Key, "replacement-key".into()).unwrap();
        assert_eq!(draft.probe_route(true), Ok(ProbeRoute::Desktop));
        assert_eq!(draft.key_to_save(), Some("replacement-key"));
        draft.set(Field::Key, String::new()).unwrap();
        assert_eq!(draft.probe_route(true), Err(APPLY_CONNECTION_FIRST));
        assert_eq!(Draft::new(None).probe_route(true), Ok(ProbeRoute::Desktop));
    }

    #[test]
    fn batch_selection_uses_all_filtered_results_and_keeps_other_selections() {
        let mut draft = Draft::new(Some(definition_with_models()));
        let mut discovered: Vec<_> = (0..25).map(|index| format!("match-{index:02}")).collect();
        discovered.extend(["first", "match-00", "other"].map(String::from));
        draft.replace_discovered(discovered.into_iter().map(discovered_id).collect());
        draft.toggle_discovered("other");
        draft.toggle_matching_models("match");
        assert_eq!(draft.selected.len(), 26);
        draft.toggle_matching_models("match");
        assert_eq!(draft.selected, BTreeSet::from(["other".to_owned()]));
        draft.toggle_discovered("first");
        draft.replace_discovered(vec![discovered_id("fresh".into())]);
        assert!(draft.discovered.contains_key("other"));
        assert!(draft.changed());
        let submitted = draft.submission_definition().unwrap();
        assert_eq!(submitted.models.last().unwrap().id, "other");
        assert_eq!(submitted.models.len(), 3);
    }

    #[test]
    fn rejected_refresh_can_be_deselected_before_retrying_other_changes() {
        let mut draft = Draft::new(Some(definition_with_models()));
        draft.value.models[0].name = "Edited name".into();
        let before = draft.value.clone();
        draft.replace_discovered(vec![
            DiscoveredProviderModel {
                id: "first".into(),
                context_window: Some(512), // Smaller than the existing output limit.
                ..Default::default()
            },
            discovered_id("new".into()),
        ]);
        draft.toggle_matching_models("");
        draft.only_selected = true;
        assert_eq!(
            draft.submission_definition().unwrap_err(),
            "最大输出 Token 不能超过上下文窗口。"
        );
        assert_eq!(draft.value, before);
        assert!(draft.only_selected);
        assert_eq!(draft.discovery_matches(""), ["first", "new"]);

        draft.toggle_discovered("first");
        let submitted = draft.submission_definition().unwrap();
        assert_eq!(&submitted.models[..2], before.models.as_slice());
        assert_eq!(submitted.models[2].id, "new");
    }

    #[test]
    fn discovery_prefers_new_models_but_existing_results_remain_reachable() {
        let mut draft = Draft::new(Some(definition_with_models()));
        draft.discovery_status(vec![
            discovered_id("first".into()),
            discovered_id("new".into()),
        ]);
        assert_eq!(draft.discovery_matches(""), ["new"]);
        draft.hide_configured = false;
        assert_eq!(draft.discovery_matches(""), ["first", "new"]);
        draft.discovery_status(vec![discovered_id("first".into())]);
        assert_eq!(draft.discovery_matches(""), ["first"]);
    }

    #[test]
    fn staging_selection_preserves_saved_models_and_keeps_invalid_picks_for_correction() {
        let original = definition_with_models();
        let mut draft = Draft::new(Some(original.clone()));
        draft.replace_discovered(vec![discovered_id("new".into())]);
        draft.toggle_discovered("new");
        draft.value.base_url.clear();
        assert!(draft.stage_selection().is_err());
        assert!(draft.selected.contains("new"));
        assert!(!draft.has_model("new"));
        draft.value.base_url.clone_from(&original.base_url);
        assert_eq!(draft.stage_selection(), Ok(2));
        assert_eq!(draft.original.as_ref(), Some(&original));
        assert!(draft.has_model("new"));
        assert!(draft.discovered.is_empty() && draft.selected.is_empty());
        assert_eq!(draft.last_edited.as_deref(), Some("new"));
        assert!(draft.changed());
    }

    #[test]
    fn selected_discovery_updates_only_declared_fields_and_keeps_exact_ids() {
        let mut original = definition_with_models();
        original.models[0].id = "route/First.v2".into();
        original.models[0].reasoning = Some(true);
        original.models[0].supported_thinking_levels = Some(vec!["high".into()]);
        let mut draft = Draft::new(Some(original.clone()));
        let refresh = DiscoveredProviderModel {
            id: "route/First.v2".into(),
            reasoning: Some(false),
            context_window: Some(16384),
            ..Default::default()
        };
        let levels = [
            "Minimal",
            "low",
            "medium",
            "high",
            "xhigh",
            "ultra",
            "persistent",
        ];
        let add = DiscoveredProviderModel {
            id: "route-First.v2".into(),
            input: Some(vec!["text".into(), "image".into()]),
            supported_thinking_levels: Some(levels.map(String::from).to_vec()),
            ..Default::default()
        };
        draft.replace_discovered(vec![refresh, add, discovered_id("unselected".into())]);
        assert!(!draft.changed());
        draft.toggle_discovered("route/First.v2");
        draft.toggle_discovered("route-First.v2");
        assert_eq!(draft.model_count(), 3);
        assert_eq!(draft.value, original);
        let submitted = draft.submission_definition().unwrap();
        let expected = ProviderModel {
            reasoning: Some(false),
            context_window: Some(16384),
            ..original.models[0].clone()
        };
        assert_eq!(submitted.models[0], expected);
        assert_eq!(submitted.models[1], original.models[1]);
        let added = &submitted.models[2];
        assert_eq!(added.id, "route-First.v2");
        assert_eq!(added.reasoning, None);
        assert_eq!(added.input.as_ref().unwrap(), &["text", "image"]);
        assert_eq!(added.supported_thinking_levels.as_ref().unwrap(), &levels);
        assert_eq!(submitted.models.len(), 3);
    }

    #[tokio::test]
    async fn unsaved_desktop_provider_imports_the_advertised_capabilities() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut draft = Draft::from_preset("llama-cpp");
        draft.value.base_url = format!("http://{}/v1", server.local_addr().unwrap());
        let levels = [
            "minimal",
            "low",
            "medium",
            "high",
            "xhigh",
            "ultra",
            "persistent",
        ];
        let endpoint = tokio::spawn(async move {
            let (mut stream, _) = server.accept().await.unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "GET /v1/models HTTP/1.1\r\n");
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            let efforts: Vec<_> = levels
                .iter()
                .map(|level| serde_json::json!({"effort":level}))
                .collect();
            let body = serde_json::json!({"data":[{"id":"provider/Model", "supported_reasoning_levels":efforts,
                "input_modalities":["text","image"], "context_window":272000}]}).to_string();
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        });
        assert_eq!(draft.probe_route(true), Ok(ProbeRoute::Desktop));
        let result = provider_probe::run(
            draft.value.api,
            draft.value.base_url.clone(),
            draft.key.clone(),
            draft.probe_action(true).unwrap(),
        )
        .await
        .unwrap();
        endpoint.await.unwrap();
        let ProviderProbeOutput::ModelsWithCapabilities(models) = result else {
            panic!("expected model capabilities")
        };
        draft.discovery_status(models);
        draft.toggle_discovered("provider/Model");
        let submitted = draft.submission_definition().unwrap();
        let model = &submitted.models[0];
        assert_eq!(model.supported_thinking_levels.as_ref().unwrap(), &levels);
        assert_eq!(model.input.as_ref().unwrap(), &["text", "image"]);
        assert_eq!(model.context_window, Some(272000));
        assert_eq!(model.max_tokens, None);
        assert_eq!(model.reasoning, None);
    }

    #[test]
    fn old_nodes_keep_supported_scalar_updates_and_id_only_discovery() {
        let mut draft = Draft::new(Some(definition_with_models()));
        draft.model_capabilities = false;
        draft.replace_discovered(vec![
            DiscoveredProviderModel {
                id: "first".into(),
                reasoning: Some(true),
                input: Some(vec!["image".into()]),
                supported_thinking_levels: Some(vec!["persistent".into()]),
                ..Default::default()
            },
            discovered_id("legacy-id".into()),
        ]);
        draft.toggle_matching_models("");
        let submitted = draft.submission_definition().unwrap();
        let first = &submitted.models[0];
        assert_eq!(first.reasoning, Some(true));
        assert_eq!(first.input, None);
        assert_eq!(first.supported_thinking_levels, None);
        assert!(submitted.models.iter().any(|model| model.id == "legacy-id"));
    }

    #[test]
    fn existing_models_can_refresh_at_capacity_and_changed_results_need_reselection() {
        let mut original = definition_with_models();
        original.models = (0..MAX_MODELS)
            .map(|n| new_model(format!("saved-{n}")))
            .collect();
        let mut draft = Draft::new(Some(original));
        let mut update = DiscoveredProviderModel {
            id: "saved-0".into(),
            max_tokens: Some(1024),
            ..Default::default()
        };
        draft.replace_discovered(vec![update.clone(), discovered_id("new".into())]);
        draft.toggle_matching_models("");
        assert_eq!(draft.selected, BTreeSet::from([update.id.clone()]));
        assert_eq!(draft.model_count(), MAX_MODELS);
        draft.toggle_matching_models("");
        assert!(!draft.changed());
        draft.toggle_discovered(&update.id);
        update.max_tokens = Some(2048);
        draft.replace_discovered(vec![update]);
        assert!(!draft.changed());
        draft.toggle_discovered("saved-0");
        let submitted = draft.submission_definition().unwrap();
        assert_eq!(submitted.models[0].max_tokens, Some(2048));
        assert_eq!(draft.model_count(), MAX_MODELS);
    }

    #[test]
    fn editing_image_input_keeps_other_modalities() {
        let mut model = new_model("manual".into());
        toggle_image_input(&mut model);
        assert_eq!(model.input.as_ref().unwrap(), &["text", "image"]);
        toggle_image_input(&mut model);
        assert_eq!(model.input.as_ref().unwrap(), &["text"]);
    }

    #[test]
    fn changing_the_connection_clears_fetched_picks_and_keeps_manual_models() {
        let mut draft = Draft::new(Some(definition_with_models()));
        draft
            .value
            .models
            .push(new_model("manually-entered".into()));
        draft.replace_discovered(
            ["selected", "unselected"]
                .map(|id| discovered_id(id.into()))
                .to_vec(),
        );
        draft.toggle_discovered("selected");
        draft.only_selected = true;
        assert_eq!(draft.discovery_matches(""), vec!["selected"]);

        draft
            .set(Field::Endpoint, "https://new.example.invalid/v1".into())
            .unwrap();
        assert!(draft.selected.is_empty());
        assert!(draft.discovered.is_empty());
        assert!(!draft.only_selected);
        assert!(draft.has_model("manually-entered"));
    }

    #[test]
    fn batch_selection_obeys_the_model_limit_and_can_be_cleared_at_capacity() {
        let mut original = definition_with_models();
        original.models = (0..MAX_MODELS - 2)
            .map(|index| new_model(format!("saved-{index}")))
            .collect();
        let mut draft = Draft::new(Some(original));
        draft.replace_discovered(
            ["first", "second", "third", "saved-0"]
                .map(|id| discovered_id(id.into()))
                .to_vec(),
        );
        draft.toggle_matching_models("");
        assert_eq!(
            draft.selected,
            BTreeSet::from(["first".to_owned(), "second".to_owned()])
        );
        assert_eq!(draft.model_count(), MAX_MODELS);
        draft.toggle_discovered("third");
        assert!(!draft.selected.contains("third"));
        draft.toggle_matching_models("");
        assert!(draft.selected.is_empty());
        assert!(!draft.changed());
    }

    #[test]
    fn clearing_the_last_pending_model_restores_the_full_discovery_list() {
        let mut draft = Draft::new(None);
        draft
            .value
            .models
            .push(new_model("auto-gpt-6-2-sol".into()));
        draft.replace_discovered(
            ["auto/gpt-6.2-sol", "auto-gpt-6-2-sol"]
                .map(|id| discovered_id(id.into()))
                .to_vec(),
        );
        for batch in [false, true] {
            draft.toggle_matching_models("");
            assert_eq!(draft.selected.len(), 1);
            draft.only_selected = true;
            assert_eq!(draft.discovery_matches(""), ["auto/gpt-6.2-sol"]);
            if batch {
                draft.toggle_matching_models("");
            } else {
                draft.toggle_discovered("auto/gpt-6.2-sol");
            }
            assert!(!draft.only_selected);
            assert_eq!(draft.discovery_matches("").len(), 2);
            assert_eq!(draft.value.models.len(), 1);
        }
    }

    #[test]
    fn discovery_can_hide_saved_models_and_switch_only_an_unambiguous_selection() {
        let mut d = Draft::new(Some(definition_with_models()));
        d.hide_configured = true;
        d.replace_discovered(
            ["first", "third", "fourth"]
                .map(|id| discovered_id(id.into()))
                .to_vec(),
        );
        assert_eq!(d.discovery_matches(""), ["fourth", "third"]);
        d.toggle_discovered("third");
        assert_eq!(d.switch_candidate(), Some("third"));
        d.toggle_discovered("fourth");
        assert_eq!(d.switch_candidate(), None);
        d.hide_configured = false;
        assert_eq!(d.discovery_matches("").len(), 3);
    }

    #[test]
    fn changing_model_id_discards_previous_probe_success() {
        let mut draft = Draft::new(Some(definition_with_models()));
        draft.model = Some(0);
        draft.probe_status = Some(Ok(ProbeStatus::ModelPassed));
        draft.set(Field::ModelId, "different".into()).unwrap();
        assert!(draft.probe_status.is_none());
    }

    #[test]
    fn unconfirmed_edit_can_resume_only_against_its_original_definition() {
        let original = ProviderDefinition {
            id: "fixture".into(),
            name: "Original".into(),
            api: ProviderApi::OpenaiResponses,
            base_url: "https://fixture.invalid".into(),
            models: Vec::new(),
        };
        let mut draft = Draft::new(Some(original.clone()));
        draft.value.name = "Edited".into();
        let mut panel = Panel {
            unconfirmed_definition: Some(Box::new(draft)),
            needs_refresh: true,
            catalog: Some(Ok(ProviderCatalog {
                model_capabilities: true,
                defaults: None,
                available_models: Vec::new(),
                revision: "latest".into(),
                providers: vec![ProviderEntry {
                    id: original.id.clone(),
                    definition: Some(original),
                    configured: true,
                    config_key_present: false,
                    stored_credential: StoredCredential::None,
                    diagnostic: None,
                }],
            })),
            ..Panel::default()
        };
        assert!(!panel.can_resume_definition());
        panel.needs_refresh = false;
        assert!(panel.can_resume_definition());
        let catalog = panel.catalog.as_mut().unwrap().as_mut().unwrap();
        catalog.providers[0].definition.as_mut().unwrap().name = "Other writer".into();
        assert!(!panel.can_resume_definition());
    }
}
