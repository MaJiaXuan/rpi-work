//! Desktop preferences for the Android `EasyTier` fallback.
use std::{fs::File, io::Read, path::Path, process::Command};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use work_node_host::roaming::validate;
pub use work_node_host::roaming::{Mode, Route};

pub use work_node_host::roaming::DEFAULT_RELAY;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    /// Older installations without explicit consent remain local only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discoverable: Option<bool>,
    pub routes: Vec<Route>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            discoverable: None,
            routes: vec![Route {
                mode: Mode::P2p,
                url: DEFAULT_RELAY.into(),
            }],
        }
    }
}

impl Settings {
    /// # Errors
    /// Returns a validation error for malformed settings or duplicate endpoints.
    pub fn from_json(value: Option<&Value>) -> Result<Self, &'static str> {
        let Some(value) = value else {
            return Ok(Self::default());
        };
        if !value.is_object() {
            return Err("remoteAccess 必须是 JSON 对象。");
        }
        let mut settings: Self = serde_json::from_value(value.clone())
            .map_err(|_| "请检查漫游开关及 routes 列表中的 url 和 mode（p2p、relay、auto）。")?;
        let legacy = ["relay", "privatePeer", "officialRelay"];
        if legacy.iter().any(|k| value.get(k).is_some()) {
            if value.get("routes").is_some() {
                return Err("使用 routes 时请移除旧版 relay、privatePeer、officialRelay 字段。");
            }
            // One-time translation for the old single-relay and staged layouts.
            let mut urls = Vec::new();
            for key in legacy {
                urls.push(
                    value
                        .get(key)
                        .map(|v| v.as_str().ok_or("旧版漫游地址必须是字符串。"))
                        .transpose()?,
                );
            }
            let first = urls[0].unwrap_or(DEFAULT_RELAY);
            let auto = first != DEFAULT_RELAY && urls[1].is_none() && urls[2].is_none();
            settings.routes = vec![Route {
                mode: if auto { Mode::Auto } else { Mode::P2p },
                url: first.into(),
            }];
            for (url, mode) in [(urls[1], Mode::P2p), (urls[2], Mode::Relay)] {
                if let Some(url) = url {
                    settings.routes.push(Route {
                        mode,
                        url: url.into(),
                    });
                }
            }
        }
        validate(&settings.routes)?;
        Ok(settings)
    }

    pub(crate) fn read_desktop(path: &Path) -> Self {
        const MAX_BYTES: u64 = 1024 * 1024;
        let Ok(file) = File::open(path) else {
            return Self::default();
        };
        let mut bytes = Vec::new();
        if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
            || bytes.len() as u64 > MAX_BYTES
        {
            return Self::default();
        }
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        serde_json::from_slice::<Value>(bytes)
            .ok()
            .and_then(|document| Self::from_json(document.get("remoteAccess")).ok())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn allows_roaming(&self) -> bool {
        self.enabled && self.discoverable == Some(true)
    }

    pub(crate) fn apply(&self, command: &mut Command) {
        let roaming = self.allows_roaming();
        command.env("RPI_NODE_EASYTIER", if roaming { "1" } else { "0" });
        for key in [
            "RPI_NODE_EASYTIER_RELAY",
            "RPI_NODE_EASYTIER_PEERS",
            "RPI_WORK_ROAMING_MODES",
            "RPI_NODE_EASYTIER_PRIVATE_PEER",
            "RPI_NODE_EASYTIER_OFFICIAL_RELAY",
        ] {
            command.env_remove(key);
        }
        // An explicit private deployment never silently contacts the public bridge.
        let bridge = "RPI_WORK_PAIR_BRIDGE_URL";
        command.env_remove(bridge);
        if roaming {
            if let Some(url) = std::env::var_os(bridge) {
                command.env(bridge, url);
            } else if self.routes.iter().any(|r| r.url == DEFAULT_RELAY) {
                command.env(bridge, format!("{DEFAULT_RELAY}/workrpi/v1/bridge"));
            }
            let peers: Vec<_> = self
                .routes
                .iter()
                .map(|r| work_node_host::roaming::dial_peer(&r.url))
                .collect();
            let modes: Vec<_> = self.routes.iter().map(|r| r.mode).collect();
            command.env(
                "RPI_NODE_EASYTIER_PEERS",
                serde_json::json!(peers).to_string(),
            );
            command.env(
                "RPI_WORK_ROAMING_MODES",
                serde_json::json!(modes).to_string(),
            );
            if let [single] = peers.as_slice() {
                command.env("RPI_NODE_EASYTIER_RELAY", single);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_work_assigns_modes_and_the_extension_gets_addresses_in_order() {
        let mut s = Settings::from_json(Some(&json!({"enabled":true,"routes":[
            {"url":"wss://renamed.example/a","mode":"p2p"},
            {"url":"tcp://custom.example:1234","mode":"relay"},
            {"url":"wss://fallback.example","mode":"auto"}
        ]})))
        .unwrap();
        let mut cmd = Command::new("node");
        s.apply(&mut cmd);
        assert!(
            !cmd.get_envs()
                .any(|(name, val)| name == "RPI_NODE_EASYTIER_PEERS" && val.is_some())
        );
        s.discoverable = Some(true);
        s.apply(&mut cmd);
        let env: std::collections::BTreeMap<_, _> = cmd.get_envs().collect();
        for (name, expected) in [
            (
                "RPI_NODE_EASYTIER_PEERS",
                json!([
                    "wss://renamed.example/a",
                    "tcp://custom.example:1234",
                    "wss://fallback.example"
                ]),
            ),
            ("RPI_WORK_ROAMING_MODES", json!(["p2p", "relay", "auto"])),
        ] {
            let raw = env[std::ffi::OsStr::new(name)].unwrap().to_str().unwrap();
            assert_eq!(serde_json::from_str::<Value>(raw).unwrap(), expected);
        }
    }

    #[test]
    fn legacy_settings_migrate_and_invalid_or_ambiguous_routes_fail() {
        let legacy = Settings::from_json(Some(
            &json!({"privatePeer":"tcp://private.test:1234","officialRelay":"wss://relay.test"}),
        ))
        .unwrap();
        assert_eq!(
            legacy.routes.iter().map(|r| r.mode).collect::<Vec<_>>(),
            [Mode::P2p, Mode::P2p, Mode::Relay]
        );
        for invalid in [
            json!({"privatePeer":DEFAULT_RELAY}),
            json!({"officialRelay":"http://example.com"}),
            json!({"routes":[]}),
            json!({"routes":[{"mode":"x","url":"wss://x"}]}),
            json!({"relay":"wss://x","routes":[{"mode":"auto","url":"wss://y"}]}),
            json!({"routes":[{"mode":"p2p","url":"wss://x"},{"mode":"relay","url":"wss://X/"}]}),
        ] {
            assert!(Settings::from_json(Some(&invalid)).is_err());
        }
    }

    #[test]
    fn desktop_remote_access_is_opt_in_and_accepts_a_relay_override() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        assert!(!Settings::read_desktop(&path).enabled);
        std::fs::write(&path, br#"{"remoteAccess":{"enabled":true}}"#).unwrap();
        assert_eq!(
            Settings::read_desktop(&path),
            Settings {
                enabled: true,
                ..Settings::default()
            }
        );
        assert!(!Settings::read_desktop(&path).allows_roaming());
        std::fs::write(&path, b"\xef\xbb\xbf{\"remoteAccess\":{\"enabled\":true,\"discoverable\":true,\"relay\":\"tcp://relay.example:11010\"}}").unwrap();
        let mut command = Command::new("rpi");
        Settings::read_desktop(&path).apply(&mut command);
        let env: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        assert_eq!(
            env[std::ffi::OsStr::new("RPI_NODE_EASYTIER")],
            Some("1".as_ref())
        );
        assert_eq!(
            env[std::ffi::OsStr::new("RPI_NODE_EASYTIER_RELAY")],
            Some("tcp://relay.example:11010".as_ref())
        );
        Settings::default().apply(&mut command);
        let env: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        assert_eq!(
            env[std::ffi::OsStr::new("RPI_NODE_EASYTIER")],
            Some("0".as_ref())
        );
        assert_eq!(env[std::ffi::OsStr::new("RPI_NODE_EASYTIER_RELAY")], None);
    }

    #[test]
    fn rejects_relays_that_the_app_cannot_use() {
        for relay in [
            "https://relay.example",
            "ws://relay.example",
            "wss:/relay.example",
            "wss:///relay.example",
            "wss://user@relay.example",
            "wss://relay.example?token=x",
            "wss://relay.example:0",
            "tcp://relay.example",
            "udp://relay.example:11010/extra",
        ] {
            assert!(
                Settings::from_json(Some(&json!({"relay": relay}))).is_err(),
                "{relay}"
            );
        }
        assert!(
            Settings::from_json(Some(&json!({"relay":"wss://relay.example:8443/easytier"})))
                .is_ok()
        );
        assert!(Settings::from_json(Some(&json!({"relay":"udp://[2001:db8::1]:11010"}))).is_ok());
    }
}
