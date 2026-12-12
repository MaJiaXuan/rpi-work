//! Node-owned native provider configuration and probing. Secrets are write-only;
//! the catalog describes saved files, never remote authentication or a live runtime reload.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderApi {
    #[serde(rename = "anthropic-messages")]
    AnthropicMessages,
    #[serde(rename = "openai-completions")]
    OpenaiCompletions,
    #[serde(rename = "openai-responses")]
    OpenaiResponses,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderModel {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_thinking_levels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Vec<String>>,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDefinition {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub api: ProviderApi,
    pub base_url: String,
    pub models: Vec<ProviderModel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoredCredential {
    None,
    ApiKey,
    OAuth,
    Other,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderEntry {
    pub id: String,
    /// None for an auth-only record or an unsupported advanced definition.
    pub definition: Option<ProviderDefinition>,
    pub configured: bool,
    pub config_key_present: bool,
    pub stored_credential: StoredCredential,
    pub diagnostic: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCatalog {
    /// The node can save per-model input modalities and provider-defined thinking levels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub model_capabilities: bool,
    /// Opaque owner-scoped revision for provider configuration and native defaults.
    pub revision: String,
    pub providers: Vec<ProviderEntry>,
    /// Absent on older nodes or when native settings cannot be read safely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<ProviderDefaults>,
    /// Runtime models available in addition to saved provider definitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_models: Vec<ProviderModelRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProviderModelRef {
    pub provider: String,
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDefaults {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_set_thinking: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialLocation {
    Stored,
    Config,
}

// Deliberately no Debug: secret-bearing requests must not enter diagnostic logs.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderMutation {
    pub expected_revision: String,
    pub action: ProviderAction,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProviderAction {
    SetDefaultModel {
        /// Omitted for model-only changes and for older nodes.
        #[serde(
            default,
            rename = "thinkingLevel",
            skip_serializing_if = "Option::is_none"
        )]
        thinking_level: Option<String>,
        id: String,
        model: String,
    },
    Upsert {
        definition: ProviderDefinition,
    },
    /// Saves the definition and an explicit API key in the same config write.
    /// The catalog confirms the key through `config_key_present`.
    UpsertWithKey {
        definition: ProviderDefinition,
        key: String,
    },
    /// Removes the custom definition only. Stored credentials remain visible and
    /// must be cleared explicitly; deleting an override does not uninstall builtins.
    RemoveConfig {
        id: String,
    },
    SetKey {
        id: String,
        key: String,
    },
    /// Removes only the selected saved source, not environment/CLI credentials or
    /// a remote OAuth grant. No multi-file atomicity is falsely promised.
    ClearCredential {
        id: String,
        location: CredentialLocation,
    },
}

/// Capability declarations returned by the provider's model list. An absent
/// field means the probe found no usable declaration for that capability.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredProviderModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_thinking_levels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
}

/// Probes the provider configuration saved at the specified catalog revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderProbeRequest {
    pub id: String,
    pub expected_revision: String,
    pub action: ProviderProbeAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ProviderProbeAction {
    Models,
    ModelsWithCapabilities,
    Test(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum ProviderProbeOutput {
    Models(Vec<String>),
    ModelsWithCapabilities(Vec<DiscoveredProviderModel>),
    Tested,
    /// Safe diagnostic produced by the node.
    Failed(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReceipt {
    pub catalog: ProviderCatalog,
    pub requires_restart: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubscriptionProvider {
    OpenaiCodex,
    Antigravity,
}

impl SubscriptionProvider {
    pub const fn id(self) -> &'static str {
        match self {
            Self::OpenaiCodex => "openai-codex",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn accepts_authorization_url(self, url: &str) -> bool {
        let prefix = match self {
            Self::OpenaiCodex => "https://auth.openai.com/oauth/authorize?",
            Self::Antigravity => "https://accounts.google.com/o/oauth2/v2/auth?",
        };
        url.len() <= 8192
            && url
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && byte != b'#')
            && url
                .strip_prefix(prefix)
                .is_some_and(|query| !query.is_empty())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionStart {
    pub provider: SubscriptionProvider,
    pub expected_revision: String,
}

// The flow identifier and callback are write-only and should not appear in logs.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionChallenge {
    pub flow_id: String,
    pub url: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionExchange {
    pub flow_id: String,
    pub callback: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionCancel {
    pub flow_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderExtensionInstall {
    pub trusted: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderExtensionStatus {
    Installed { version: String },
    AlreadyInstalled,
}

#[cfg(test)]
mod tests {
    use super::ProviderAction;
    use serde_json::json;

    #[test]
    fn upsert_actions_have_distinct_wire_formats() {
        let definition = json!({
            "id": "example",
            "name": "Example",
            "api": "openai-completions",
            "baseUrl": "https://example.invalid/v1",
            "models": []
        });
        let plain = json!({"type": "upsert", "definition": definition});
        let keyed = json!({
            "type": "upsertWithKey",
            "definition": definition,
            "key": "wire-fixture-key"
        });
        for source in [plain, keyed.clone()] {
            let action: ProviderAction = serde_json::from_value(source.clone()).unwrap();
            assert_eq!(serde_json::to_value(action).unwrap(), source);
        }
        let mut invalid = keyed;
        invalid["type"] = json!("upsert");
        assert!(serde_json::from_value::<ProviderAction>(invalid).is_err());
    }
}
