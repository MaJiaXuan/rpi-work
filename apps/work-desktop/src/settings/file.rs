use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use work_update::native::gpui::NetworkSettings;

use super::super::navigation::{Layout, SessionOrder};
use super::{Locale, MessageWidth, Preferences, avatars::Avatars};
use crate::theme::{self, CustomThemes};

const MAX_BYTES: u64 = 1024 * 1024;

pub(super) struct SettingsFile {
    pub path: Option<PathBuf>,
    pub revision: u64,
    pub problem: Option<String>,
    contents: Option<Vec<u8>>,
    baseline: Value,
}

impl SettingsFile {
    pub fn load(path: Option<PathBuf>) -> (Self, Preferences) {
        let mut preferences = Preferences::default();
        let mut file = Self {
            path,
            revision: 0,
            problem: None,
            contents: None,
            baseline: preferences.value(),
        };
        if let Some(path) = file.path.clone() {
            file.reload(Self::read(&path), &mut preferences);
            if file.problem.is_some() {
                // Match the node even when a different preference fails validation.
                preferences.update_network = NetworkSettings::read_desktop(&path);
                file.baseline = preferences.value();
            }
        }
        (file, preferences)
    }

    pub fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !metadata.is_file() {
            return Err(invalid("设置路径必须指向普通文件。"));
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid("设置文件超过 1 MiB。"));
        }
        Ok(Some(bytes))
    }

    pub fn reload(
        &mut self,
        read: io::Result<Option<Vec<u8>>>,
        preferences: &mut Preferences,
    ) -> bool {
        if self.problem.is_none() && read.as_ref().is_ok_and(|bytes| *bytes == self.contents) {
            return false;
        }
        let document = read.and_then(|bytes| {
            let value = parse(bytes.as_deref())?;
            let baseline = Preferences::from_value(&value).value();
            let mut effective = baseline.clone();
            merge_changes(&mut effective, &self.baseline, &preferences.value());
            validate(&effective)?;
            Ok((bytes, baseline, Preferences::from_value(&effective)))
        });
        let (bytes, baseline, effective) = match document {
            Ok(document) => document,
            Err(error) => {
                let problem = error.to_string();
                let changed = self.problem.as_ref() != Some(&problem);
                self.problem = Some(problem);
                return changed;
            }
        };
        *preferences = effective;
        self.baseline = baseline;
        self.contents = bytes;
        self.problem = None;
        true
    }

    pub fn has_pending_changes(&self, preferences: &Preferences) -> bool {
        preferences.value() != self.baseline
    }

    pub fn open(&mut self, preferences: &Preferences) -> io::Result<PathBuf> {
        let path = self.path.clone().ok_or(io::ErrorKind::NotFound)?;
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(invalid("设置路径必须指向普通文件。")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let value = preferences.value();
                let bytes = encode(&value)?;
                match temporary(&path, &bytes)?.persist_noclobber(&path) {
                    Ok(_) => self.record_write(bytes, value),
                    Err(error)
                        if error.error.kind() == io::ErrorKind::AlreadyExists
                            && fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) => {}
                    Err(error) => return Err(error.error),
                }
            }
            Err(error) => return Err(error),
        }
        Ok(path)
    }

    pub fn save(&mut self, preferences: &mut Preferences) -> io::Result<()> {
        let path = self.path.as_deref().ok_or(io::ErrorKind::NotFound)?;
        let original = Self::read(path)?;
        let current = parse(original.as_deref())?;
        let mut document = if original.is_some() {
            current.clone()
        } else {
            Preferences::default().value()
        };
        merge_changes(&mut document, &self.baseline, &preferences.value());
        validate(&document)?;
        let bytes = if let Some(bytes) = original.as_ref().filter(|_| current == document) {
            bytes.clone()
        } else {
            let bytes = encode(&document)?;
            if let Some(original) = &original {
                write_existing(path, original, &bytes)?;
            } else {
                temporary(path, &bytes)?
                    .persist_noclobber(path)
                    .map_err(|error| error.error)?;
            }
            bytes
        };
        *preferences = Preferences::from_value(&document);
        self.record_write(bytes, preferences.value());
        Ok(())
    }

    pub fn save_text(&mut self, original: &[u8], bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid("设置文件超过 1 MiB。"));
        }
        parse(Some(bytes))?;
        let path = self.path.as_deref().ok_or(io::ErrorKind::NotFound)?;
        write_existing(path, original, bytes)?;
        self.revision += 1;
        Ok(())
    }

    fn record_write(&mut self, contents: Vec<u8>, baseline: Value) {
        self.contents = Some(contents);
        self.baseline = baseline;
        self.problem = None;
        self.revision += 1;
    }
}

fn parse(bytes: Option<&[u8]>) -> io::Result<Value> {
    let Some(bytes) = bytes else {
        return Ok(json!({}));
    };
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let value: Value = serde_json::from_slice(bytes).map_err(|error| {
        invalid(format!(
            "JSON 格式错误（第 {} 行，第 {} 列）。",
            error.line(),
            error.column()
        ))
    })?;
    validate(&value)?;
    Ok(value)
}

pub(super) fn valid_cli_path(path: &str) -> bool {
    Path::new(path).is_absolute() && !path.chars().any(char::is_control)
}

pub(super) fn validate(value: &Value) -> io::Result<()> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("设置文件必须是 JSON 对象。"))?;
    for key in [
        "classic",
        "largeText",
        "compact",
        "expandToolActivity",
        "codeNumbers",
        "wrapCode",
        "showContext",
        "openSessionsInNewTabs",
        "closeToTray",
        "automaticUpdates",
        "showUpdateNotices",
        "detachedReview",
        "notifyFinish",
        "strictCollaborationSecurity",
        "forgetClosedWebpages",
    ] {
        if object.get(key).is_some_and(|value| !value.is_boolean()) {
            return Err(invalid(format!("{key} 必须是 true 或 false。")));
        }
    }
    if object
        .get("disabledDesktopActions")
        .is_some_and(|items| !string_list(items))
    {
        return Err(invalid(
            "disabledDesktopActions 必须是动作 ID 的字符串数组。",
        ));
    }
    for key in ["favoriteModels", "recentModels"] {
        if object.get(key).is_some_and(|items| {
            serde_json::from_value::<Vec<(String, String, String)>>(items.clone()).is_err()
        }) {
            return Err(invalid(format!(
                "{key} 的每条记录应包含节点、服务商和模型 ID。"
            )));
        }
    }
    one_of(value, "color", &["system", "light", "dark"])?;
    one_of(value, "locale", &Locale::OPTIONS.map(Locale::id))?;
    if let Some(backend) = object.get("agentBackend")
        && !backend
            .as_str()
            .is_some_and(|id| !id.is_empty() && id == id.trim())
    {
        return Err(invalid("agentBackend 必须是非空的后端 ID。"));
    }
    if let Some(paths) = object.get("agentCliPaths")
        && !paths.as_object().is_some_and(|paths| {
            paths.iter().all(|(id, path)| {
                !id.is_empty() && id == id.trim() && path.as_str().is_some_and(valid_cli_path)
            })
        })
    {
        return Err(invalid("agentCliPaths 必须是后端 ID 到绝对路径的映射。"));
    }
    if object.get("scratchProjectDirectory").is_some_and(|path| {
        !path.is_null()
            && !path
                .as_str()
                .is_some_and(super::super::help::valid_directory_path)
    }) {
        return Err(invalid("scratchProjectDirectory 必须是绝对路径或 null。"));
    }
    one_of(
        value,
        "messageWidth",
        &MessageWidth::OPTIONS.map(MessageWidth::id),
    )?;
    Avatars::parse(value.get("avatars")).map_err(invalid)?;
    read_update_network(value.get("updateNetwork"))?;
    work_host::remote_access::Settings::from_json(value.get("remoteAccess")).map_err(invalid)?;
    let themes = CustomThemes::parse(value.get("customThemes")).map_err(invalid)?;
    if let Some(selected) = value.get("theme")
        && !selected
            .as_str()
            .is_some_and(|id| theme::preset(id).is_some() || themes.get(id).is_some())
    {
        return Err(invalid("theme 必须是有效的主题 ID。"));
    }
    if let Some(panel) = object.get("gitPanel") {
        if !panel.is_object() {
            return Err(invalid("gitPanel 必须是 JSON 对象。"));
        }
        read_commit_model(panel.get("commitModel"))?;
        if panel
            .get("commitInstructions")
            .is_some_and(|value| !value.as_str().is_some_and(valid_commit_instructions))
        {
            return Err(invalid(
                "gitPanel.commitInstructions 必须为最多 8192 个 UTF-8 字节且不包含 NUL 的字符串。",
            ));
        }
        for key in ["treeView", "showDirectory"] {
            if panel.get(key).is_some_and(|value| !value.is_boolean()) {
                return Err(invalid(format!("gitPanel.{key} 必须是 true 或 false。")));
            }
        }
    }
    if let Some(navigation) = value.get("navigation") {
        if !navigation.is_object() {
            return Err(invalid("navigation 必须是 JSON 对象。"));
        }
        one_of(navigation, "layout", &Layout::ALL.map(Layout::key))?;
        one_of(
            navigation,
            "sessionOrder",
            &SessionOrder::ALL.map(SessionOrder::key),
        )?;
        for key in ["collapsedSections", "collapsedNodes"] {
            if navigation.get(key).is_some_and(|value| !string_list(value)) {
                return Err(invalid(format!("navigation.{key} 必须是字符串数组。")));
            }
        }
        for key in ["pinnedProjects", "archivedProjects"] {
            if navigation.get(key).is_some_and(|value| {
                !value
                    .as_object()
                    .is_some_and(|projects| projects.values().all(string_list))
            }) {
                return Err(invalid(format!(
                    "navigation.{key} 的每个节点必须对应字符串数组。"
                )));
            }
        }
        if navigation.get("nodeNames").is_some_and(|value| {
            value.as_object().is_none_or(|names| {
                names.values().any(|name| {
                    name.as_str().is_none_or(|name| {
                        name.trim().is_empty()
                            || name.chars().count() > 50
                            || name.chars().any(char::is_control)
                    })
                })
            })
        }) {
            return Err(invalid(
                "navigation.nodeNames 必须将节点映射到 1–50 个字符的名称。",
            ));
        }
    }
    Ok(())
}

pub(super) fn valid_commit_instructions(text: &str) -> bool {
    text.len() <= 8192 && !text.contains('\0')
}

pub(super) fn read_commit_model(value: Option<&Value>) -> io::Result<Option<(String, String)>> {
    let Some(model) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let part = |key: &str| {
        model[key]
            .as_str()
            .filter(|id| !id.is_empty() && *id == id.trim() && !id.chars().any(char::is_control))
    };
    let (Some(provider), Some(id)) = (part("provider"), part("id")) else {
        return Err(invalid(
            "gitPanel.commitModel 必须为 null 或包含有效 provider 和 id 的对象。",
        ));
    };
    Ok(Some((provider.to_owned(), id.to_owned())))
}

pub(super) fn read_update_network(value: Option<&Value>) -> io::Result<NetworkSettings> {
    NetworkSettings::from_json(value).map_err(invalid)
}

fn one_of(object: &Value, key: &str, options: &[&str]) -> io::Result<()> {
    if let Some(value) = object.get(key)
        && !value.as_str().is_some_and(|value| options.contains(&value))
    {
        return Err(invalid(format!(
            "{key} 的可选值为 {}。",
            options.join("、")
        )));
    }
    Ok(())
}

fn string_list(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn encode(value: &Value) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid("设置文件超过 1 MiB。"));
    }
    Ok(bytes)
}

fn write_existing(path: &Path, original: &[u8], bytes: &[u8]) -> io::Result<()> {
    let conflicted = || io::Error::new(io::ErrorKind::AlreadyExists, "磁盘上的设置文件已变更。");
    if SettingsFile::read(path)?.as_deref() != Some(original) {
        return Err(conflicted());
    }
    // Replace the target while keeping any settings symlink intact.
    let target = fs::canonicalize(path)?;
    let temp = temporary(&target, bytes)?;
    if SettingsFile::read(path)?.as_deref() != Some(original) || fs::canonicalize(path)? != target {
        return Err(conflicted());
    }
    temp.persist(target).map_err(|error| error.error)?;
    Ok(())
}

fn temporary(path: &Path, bytes: &[u8]) -> io::Result<tempfile::NamedTempFile> {
    let parent = path.parent().ok_or(io::ErrorKind::NotFound)?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    Ok(temp)
}

// Apply only the choices changed in this window to the latest document on disk.
fn merge_changes(document: &mut Value, baseline: &Value, edited: &Value) {
    if baseline == edited {
        return;
    }
    // Merge navigation sets and custom theme definitions as whole entries.
    if let Some(edited) = edited.as_array() {
        let baseline = baseline.as_array().map_or(&[][..], Vec::as_slice);
        let mut values = document.as_array().cloned().unwrap_or_default();
        values.retain(|value| !baseline.contains(value) || edited.contains(value));
        for value in edited.iter().filter(|value| !baseline.contains(value)) {
            if !values.contains(value) {
                values.push(value.clone());
            }
        }
        *document = Value::Array(values);
        return;
    }
    let (Some(baseline), Some(edited)) = (baseline.as_object(), edited.as_object()) else {
        *document = edited.clone();
        return;
    };
    if !document.is_object() {
        *document = json!({});
    }
    let document = document.as_object_mut().expect("settings object");
    for key in baseline.keys().filter(|key| !edited.contains_key(*key)) {
        document.remove(key);
    }
    for (key, edited) in edited {
        let baseline = baseline.get(key).unwrap_or(&Value::Null);
        if key == "commitModel" && baseline != edited {
            // A provider and its model ID are one selection across concurrent edits.
            document.insert(key.clone(), edited.clone());
        } else if baseline != edited {
            merge_changes(
                document.entry(key.clone()).or_insert(Value::Null),
                baseline,
                edited,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use work_viewmodel::theme::theme_contract;

    #[test]
    fn model_history_distinguishes_nodes_and_providers() {
        let mut prefs = Preferences::default();
        for (node, provider) in [("local", "a"), ("local", "b"), ("remote", "a")] {
            let key = (node.to_string(), provider.to_string(), "shared".to_string());
            prefs.favorite_models.insert(key.clone());
            prefs.recent_models.push(key);
        }
        let mut saved = prefs.value();
        validate(&saved).unwrap();
        let loaded = Preferences::from_value(&saved);
        assert_eq!(loaded.favorite_models, prefs.favorite_models);
        assert_eq!(loaded.recent_models, prefs.recent_models);
        saved["recentModels"] = json!([["a", "shared"]]);
        assert!(validate(&saved).is_err());
    }

    #[test]
    fn automatic_browser_history_cleanup_is_opt_in_and_persists() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let (mut file, mut prefs) = SettingsFile::load(Some(path.clone()));
        assert!(!prefs.forget_closed_webpages);
        prefs.forget_closed_webpages = true;
        file.save(&mut prefs).unwrap();
        assert!(SettingsFile::load(Some(path)).1.forget_closed_webpages);
        assert!(validate(&json!({"forgetClosedWebpages": "true"})).is_err());
    }

    #[test]
    fn desktop_actions_default_to_enabled_and_merge_per_action() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        fs::write(&path, br#"{"otherSetting":42}"#).unwrap();
        let (mut first, mut a) = SettingsFile::load(Some(path.clone()));
        let (mut second, mut b) = SettingsFile::load(Some(path.clone()));
        assert!(a.disabled_desktop_actions.is_empty());
        a.disabled_desktop_actions.insert("browser.click".into());
        first.save(&mut a).unwrap();
        b.disabled_desktop_actions.insert("files.save".into());
        second.save(&mut b).unwrap();
        let (_, restored) = SettingsFile::load(Some(path.clone()));
        assert_eq!(
            restored.disabled_desktop_actions,
            ["browser.click".to_owned(), "files.save".to_owned()].into()
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["otherSetting"],
            42
        );
        assert!(validate(&json!({"disabledDesktopActions":[7]})).is_err());
    }

    #[test]
    fn remote_access_toggle_preserves_the_relay_edited_in_json() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        fs::write(&path, b"{}").unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert!(!preferences.remote_access.enabled);
        assert_eq!(preferences.remote_access.discoverable, None);

        let relay = "wss://relay.example/easytier";
        fs::write(
            &path,
            json!({"remoteAccess": {"relay": relay}, "otherSetting": 42}).to_string(),
        )
        .unwrap();
        preferences.remote_access.enabled = true;
        preferences.remote_access.discoverable = Some(true);
        file.save(&mut preferences).unwrap();
        let document = parse(SettingsFile::read(&path).unwrap().as_deref()).unwrap();
        assert_eq!(
            document["remoteAccess"],
            json!({"enabled": true, "discoverable": true, "relay": relay})
        );
        assert!(preferences.remote_access.allows_roaming());
        assert_eq!(document["otherSetting"], 42);

        preferences.remote_access.enabled = false;
        file.save(&mut preferences).unwrap();
        let (_, restored) = SettingsFile::load(Some(path));
        assert!(!restored.remote_access.allows_roaming());
        assert_eq!(restored.remote_access.discoverable, Some(true));
        assert_eq!(restored.remote_access.routes[0].url, relay);
    }

    #[test]
    fn git_panel_defaults_to_a_flat_list_with_directories_and_round_trips() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, b"{}").unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert!(!preferences.git_panel.tree_view);
        assert!(preferences.git_panel.show_directory);

        preferences.git_panel.tree_view = true;
        file.save(&mut preferences).unwrap();
        let (_, reloaded) = SettingsFile::load(Some(path.clone()));
        assert!(reloaded.git_panel.tree_view);
        assert!(reloaded.git_panel.show_directory);

        preferences.git_panel.show_directory = false;
        file.save(&mut preferences).unwrap();
        let document = parse(SettingsFile::read(&path).unwrap().as_deref()).unwrap();
        assert_eq!(
            document["gitPanel"],
            json!({"treeView": true, "showDirectory": false})
        );
        let (_, reloaded) = SettingsFile::load(Some(path));
        assert!(reloaded.git_panel.tree_view);
        assert!(!reloaded.git_panel.show_directory);
    }

    #[test]
    fn git_draft_preferences_round_trip_merge_and_clear() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, br#"{"gitPanel":{"treeView":true},"future":17}"#).unwrap();
        let (mut file, mut prefs) = SettingsFile::load(Some(path.clone()));
        assert!(prefs.git_panel.commit_instructions.is_empty());
        assert_eq!(prefs.git_panel.commit_model, None);

        prefs.git_panel.commit_instructions = "中文标题\n\nDescribe the change.".into();
        prefs.git_panel.commit_model = Some(("gateway".into(), "vendor/model/v2".into()));
        file.save(&mut prefs).unwrap();
        let (mut other_file, mut other) = SettingsFile::load(Some(path.clone()));
        assert_eq!(
            other.git_panel.commit_instructions,
            "中文标题\n\nDescribe the change."
        );
        assert_eq!(
            other.git_panel.commit_model,
            Some(("gateway".into(), "vendor/model/v2".into()))
        );
        other.git_panel.commit_model = Some(("second".into(), "external".into()));
        other.git_panel.show_directory = false;
        other_file.save(&mut other).unwrap();

        // A stale window selecting a different ID on the original provider wins the whole pair.
        prefs.git_panel.commit_model = Some(("gateway".into(), "org/new".into()));
        file.save(&mut prefs).unwrap();
        let document = parse(SettingsFile::read(&path).unwrap().as_deref()).unwrap();
        assert_eq!(
            document["gitPanel"]["commitModel"],
            json!({"provider":"gateway", "id":"org/new"})
        );
        assert_eq!(document["future"], 17);
        assert!(prefs.git_panel.tree_view);
        assert!(!prefs.git_panel.show_directory);

        prefs.git_panel.commit_model = None;
        prefs.git_panel.commit_instructions.clear();
        file.save(&mut prefs).unwrap();
        let (_, restored) = SettingsFile::load(Some(path));
        assert_eq!(restored.git_panel.commit_model, None);
        assert!(restored.git_panel.commit_instructions.is_empty());
    }

    #[test]
    fn git_draft_validation_requires_text_and_a_complete_model_pair() {
        for model in [
            json!("p/id"),
            json!(["p", "id"]),
            json!({"provider":"p"}),
            json!({"id":"org/id"}),
            json!({"provider":" ", "id":"m"}),
            json!({"provider":"p", "id":"line\nbreak"}),
        ] {
            assert!(validate(&json!({"gitPanel":{"commitModel":model}})).is_err());
        }
        for invalid in [json!(false), json!("bad\0value"), json!("文".repeat(2731))] {
            assert!(validate(&json!({"gitPanel":{"commitInstructions":invalid}})).is_err());
        }
        assert!(validate(&json!({"gitPanel":{"commitInstructions":"a".repeat(8192)}})).is_ok());
        assert!(validate(&json!({"gitPanel":{"commitModel":null}})).is_ok());
    }

    #[test]
    fn message_width_persists_and_fits_the_available_space() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, b"{}").unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert_eq!(preferences.message_width(1400.0), 720.0);

        for (width, expected) in MessageWidth::OPTIONS
            .into_iter()
            .zip([560.0, 720.0, 960.0, 1400.0])
        {
            preferences.message_width = width;
            file.save(&mut preferences).unwrap();
            let (_, reloaded) = SettingsFile::load(Some(path.clone()));
            assert_eq!(reloaded.message_width, width);
            assert_eq!(reloaded.message_width(1400.0), expected);
            assert_eq!(reloaded.message_width(420.0), 420.0);
            assert_eq!(reloaded.message_width(-1.0), 0.0);
        }

        let original = fs::read(&path).unwrap();
        assert!(
            file.save_text(&original, br#"{"messageWidth":"unknown"}"#)
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn update_network_persists_and_can_be_cleared() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, br#"{"automaticUpdates":false}"#).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert!(preferences.update_network == NetworkSettings::default());
        let network = NetworkSettings::parse(
            "http://127.0.0.1:7890",
            "https://cdn.example.test/rpi-work/releases",
            "https://gh-proxy.com/",
        )
        .unwrap();
        preferences.update_network = network.clone();
        file.save(&mut preferences).unwrap();
        assert_eq!(NetworkSettings::read_desktop(&path), network);

        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert!(preferences.update_network == network);
        assert!(!preferences.automatic_updates);
        assert!(file.reload(
            Ok(Some(
                br#"{"updateNetwork":{"cdn":"http://cdn.example.test"}}"#.to_vec()
            )),
            &mut preferences,
        ));
        assert!(file.problem.is_some());
        assert!(preferences.update_network == network);

        preferences.update_network = NetworkSettings::direct();
        file.save(&mut preferences).unwrap();
        let (_, preferences) = SettingsFile::load(Some(path));
        assert_eq!(preferences.update_network, NetworkSettings::direct());
        assert!(!preferences.automatic_updates);
    }

    #[test]
    fn custom_theme_persists_and_invalid_external_edits_keep_the_active_theme() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, br#"{"theme":"ocean","future":{"value":7}}"#).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        let mut custom = theme::preset("paper").unwrap().clone();
        custom.id = "mocha".into();
        preferences.custom_themes.insert(custom.clone()).unwrap();
        preferences.theme.clone_from(&custom.id);
        file.save(&mut preferences).unwrap();
        let persisted = fs::read(&path).unwrap();
        let value = parse(Some(&persisted)).unwrap();
        assert_eq!(value["future"]["value"], 7);
        assert_eq!(
            value["customThemes"][0],
            theme_contract::theme_value(&custom)
        );
        let (mut file, mut preferences) = SettingsFile::load(Some(path));
        assert_eq!(preferences.theme_definition(), &custom);

        let mut invalid = value.clone();
        invalid["customThemes"] = json!([]);
        assert!(file.reload(Ok(Some(encode(&invalid).unwrap())), &mut preferences));
        assert!(file.problem.is_some());
        assert_eq!(preferences.theme_definition(), &custom);

        let mut edited = value;
        edited["customThemes"][0]["name"] = json!("Mocha");
        assert!(file.reload(Ok(Some(encode(&edited).unwrap())), &mut preferences));
        assert!(file.problem.is_none());
        assert_eq!(preferences.theme_definition().name, "Mocha");
    }

    #[test]
    fn simultaneous_imports_with_the_same_id_cannot_corrupt_the_settings() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let (mut first, mut a) = SettingsFile::load(Some(path.clone()));
        let (mut second, mut b) = SettingsFile::load(Some(path.clone()));
        let mut custom = theme::preset("paper").unwrap().clone();
        custom.id = "mocha".into();
        a.custom_themes.insert(custom.clone()).unwrap();
        a.theme.clone_from(&custom.id);
        first.save(&mut a).unwrap();
        let original = fs::read(&path).unwrap();
        custom.name = "Another Mocha".into();
        b.custom_themes.insert(custom.clone()).unwrap();
        b.theme = custom.id;
        assert!(second.save(&mut b).is_err());
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn locale_persists_and_legacy_settings_default_to_chinese() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, br#"{"color":"dark"}"#).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert_eq!(preferences.locale.id(), "zh-CN");

        preferences.locale = Locale::EnUs;
        file.save(&mut preferences).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert_eq!(preferences.locale.id(), "en-US");
        assert_eq!(preferences.value()["color"], "dark");

        let original = fs::read(&path).unwrap();
        assert!(
            file.save_text(&original, br#"{"locale":"unknown"}"#)
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), original);

        preferences.locale = Locale::ZhCn;
        file.save(&mut preferences).unwrap();
        let (_, restored) = SettingsFile::load(Some(path));
        assert_eq!(restored.locale.id(), "zh-CN");
    }

    #[test]
    fn default_agent_backend_persists_and_defaults_to_rpi() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, br#"{"color":"dark"}"#).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert_eq!(preferences.agent_backend, "rpi");

        fs::write(&path, br#"{"agentBackend":"  "}"#).unwrap();
        assert_eq!(
            SettingsFile::load(Some(path.clone())).1.agent_backend,
            "rpi"
        );
        fs::write(&path, br#"{"color":"dark"}"#).unwrap();
        preferences.agent_backend = "pi".into();
        file.save(&mut preferences).unwrap();
        let (mut file, loaded) = SettingsFile::load(Some(path.clone()));
        assert_eq!(loaded.agent_backend, "pi");
        assert_eq!(loaded.value()["color"], "dark");

        let original = fs::read(path).unwrap();
        assert!(
            file.save_text(&original, br#"{"agentBackend":" "}"#)
                .is_err()
        );
    }

    #[test]
    fn agent_cli_paths_persist_and_reset_independently() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let claude = directory.path().join("Claude ACP");
        let codex = directory.path().join("Codex ACP");
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        preferences.agent_backend = "codex".into();
        preferences
            .agent_cli_paths
            .insert("claude".into(), claude.to_str().unwrap().into());
        preferences
            .agent_cli_paths
            .insert("codex".into(), codex.to_str().unwrap().into());
        file.save(&mut preferences).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        assert_eq!(
            preferences
                .agent_cli_paths
                .get("claude")
                .map(String::as_str),
            claude.to_str()
        );
        preferences.agent_cli_paths.remove("claude");
        file.save(&mut preferences).unwrap();
        let (_, preferences) = SettingsFile::load(Some(path));
        assert_eq!(preferences.agent_backend, "codex");
        assert!(!preferences.agent_cli_paths.contains_key("claude"));
        assert_eq!(
            preferences.agent_cli_paths.get("codex").map(String::as_str),
            codex.to_str()
        );
        assert!(validate(&json!({"agentCliPaths": {"codex": "./codex-acp"}})).is_err());
    }

    #[test]
    fn scratch_directory_persists_and_can_be_reset() {
        let root = tempfile::tempdir().unwrap();
        let settings = root.path().join("settings.json");
        let scratch = root.path().join("another drive").join("Scratch");
        let (mut file, mut preferences) = SettingsFile::load(Some(settings.clone()));
        assert!(preferences.scratch_project_directory.is_none());
        preferences.scratch_project_directory = Some(scratch.to_str().unwrap().into());
        file.save(&mut preferences).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(settings.clone()));
        assert_eq!(
            preferences.scratch_project_directory.as_deref(),
            scratch.to_str()
        );
        preferences.scratch_project_directory = None;
        file.save(&mut preferences).unwrap();
        assert!(
            SettingsFile::load(Some(settings))
                .1
                .scratch_project_directory
                .is_none()
        );
        assert!(validate(&json!({"scratchProjectDirectory": "relative/folder"})).is_err());
    }

    #[test]
    fn edit_creates_a_readable_default_file_and_leaves_existing_bytes_alone() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config/settings.json");
        let (mut file, preferences) = SettingsFile::load(Some(path.clone()));
        assert_eq!(file.open(&preferences).unwrap(), path);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\n  \"theme\": \"codex\""));
        assert!(text.ends_with('\n'));

        let authored = b"{\"color\": \"dark\", \"future\": true}\n";
        fs::write(&path, authored).unwrap();
        file.open(&preferences).unwrap();
        assert_eq!(fs::read(path).unwrap(), authored);
    }

    #[test]
    fn editor_save_validates_and_preserves_externally_changed_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let initial = br#"{"color":"light","extra":1}"#;
        fs::write(&path, initial).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));

        assert!(file.save_text(initial, br#"{"color":true}"#).is_err());
        assert_eq!(fs::read(&path).unwrap(), initial);
        let edited = b"{\n  \"color\": \"dark\",\n  \"extra\": 1\n}\n";
        let revision = file.revision;
        file.save_text(initial, edited).unwrap();
        assert_eq!(file.revision, revision + 1);
        assert_eq!(fs::read(&path).unwrap(), edited);
        assert!(file.reload(Ok(Some(edited.to_vec())), &mut preferences));
        assert_eq!(preferences.value()["color"], "dark");

        let external = br#"{"color":"system"}"#;
        fs::write(&path, external).unwrap();
        assert_eq!(
            file.save_text(edited, initial).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(path).unwrap(), external);
    }

    #[test]
    fn ui_save_merges_external_edits_and_navigation_ids() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, br#"{"navigation":{"collapsedNodes":["old"]}}"#).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        let mut edited = preferences.value();
        edited["navigation"]["collapsedNodes"] = json!(["ui"]);
        edited["showContext"] = json!(false);
        preferences = Preferences::from_value(&edited);

        fs::write(&path, br#"{"color":"dark","future":{"value":42},"navigation":{"collapsedNodes":["old","external"],"custom":true}}"#).unwrap();
        file.save(&mut preferences).unwrap();
        let saved = parse(SettingsFile::read(&path).unwrap().as_deref()).unwrap();
        assert_eq!(saved["color"], "dark");
        assert_eq!(saved["future"]["value"], 42);
        assert_eq!(saved["navigation"]["custom"], true);
        assert_eq!(
            saved["navigation"]["collapsedNodes"],
            json!(["external", "ui"])
        );
        assert_eq!(saved["showContext"], false);
        assert_eq!(preferences.value()["color"], "dark");
        assert!(!file.reload(SettingsFile::read(&path), &mut preferences));
    }

    #[test]
    fn malformed_edits_keep_previous_settings_and_can_be_fixed_before_retry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, br#"{"theme":"ocean","color":"dark"}"#).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        let broken = b"{\n  \"color\":\n}";
        fs::write(&path, broken).unwrap();
        assert!(file.reload(SettingsFile::read(&path), &mut preferences));
        assert!(file.problem.as_deref().unwrap().contains("第 3 行"));
        assert_eq!(preferences.value()["theme"], "ocean");
        preferences.notify_finish = true;
        assert!(file.save(&mut preferences).is_err());
        assert_eq!(fs::read(&path).unwrap(), broken);

        fs::write(&path, br#"{"color":"system","largeText":true}"#).unwrap();
        assert!(file.reload(SettingsFile::read(&path), &mut preferences));
        assert!(file.problem.is_none());
        assert_eq!(preferences.value()["color"], "system");
        assert_eq!(preferences.value()["theme"], "codex");
        assert_eq!(preferences.font_size(), 18.0);
        assert!(file.has_pending_changes(&preferences));
        file.save(&mut preferences).unwrap();
        assert!(
            parse(SettingsFile::read(&path).unwrap().as_deref()).unwrap()["notifyFinish"] == true
        );
    }

    #[test]
    fn close_to_tray_preserves_platform_defaults_and_round_trips() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, br#"{"showContext":false}"#).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Some(path.clone()));
        let default = !cfg!(target_os = "linux");
        assert_eq!(preferences.close_to_tray, default);
        for enabled in [!default, default] {
            preferences.close_to_tray = enabled;
            file.save(&mut preferences).unwrap();
            let (_, saved) = SettingsFile::load(Some(path.clone()));
            assert_eq!(saved.close_to_tray, enabled);
            assert!(!saved.show_context);
        }
    }

    #[test]
    fn settings_accept_partial_documents_and_report_mistyped_fields() {
        let defaults = parse(Some(b"\xef\xbb\xbf{}\n")).unwrap();
        assert!(!Preferences::from_value(&defaults).expand_tool_activity);
        assert!(!Preferences::from_value(&defaults).open_sessions_in_new_tabs);
        let tabs = parse(Some(br#"{"openSessionsInNewTabs":true}"#)).unwrap();
        assert_eq!(
            Preferences::from_value(&tabs).value()["openSessionsInNewTabs"],
            true
        );
        let expanded = parse(Some(br#"{"expandToolActivity":true}"#)).unwrap();
        assert_eq!(
            Preferences::from_value(&expanded).value()["expandToolActivity"],
            true
        );
        for (input, key) in [
            (r#"{"theme":"missing"}"#, "theme"),
            (r#"{"compact":"true"}"#, "compact"),
            (r#"{"openSessionsInNewTabs":1}"#, "openSessionsInNewTabs"),
            (r#"{"closeToTray":"false"}"#, "closeToTray"),
            (r#"{"expandToolActivity":"true"}"#, "expandToolActivity"),
            (r#"{"gitPanel":false}"#, "gitPanel"),
            (r#"{"gitPanel":{"treeView":1}}"#, "gitPanel.treeView"),
            (
                r#"{"gitPanel":{"showDirectory":null}}"#,
                "gitPanel.showDirectory",
            ),
            (r#"{"navigation":{"layout":"list"}}"#, "layout"),
            (
                r#"{"navigation":{"pinnedProjects":{"node":[1]}}}"#,
                "pinnedProjects",
            ),
        ] {
            assert!(
                parse(Some(input.as_bytes()))
                    .unwrap_err()
                    .to_string()
                    .contains(key)
            );
        }
    }
}
