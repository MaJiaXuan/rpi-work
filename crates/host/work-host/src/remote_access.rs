//! Desktop preferences for the Android `EasyTier` fallback.
use std::{fs::File, io::Read, path::Path, process::Command};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

pub const DEFAULT_RELAY: &str = "wss://rpi-net.bigfisharc.cn";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    /// An absent choice prompts for consent when opening QR authorization.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discoverable: Option<bool>,
    pub relay: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_peer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub official_relay: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            discoverable: None,
            relay: DEFAULT_RELAY.into(),
            private_peer: None,
            official_relay: None,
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
        let settings: Self = serde_json::from_value(value.clone())
            .map_err(|_| "remoteAccess.enabled 和 remoteAccess.discoverable 必须是布尔值，remoteAccess.relay 必须是字符串。")?;
        if !valid_relay(&settings.relay) {
            return Err("remoteAccess.relay 必须是 wss:// 地址，或带端口的 tcp://、udp:// 地址。");
        }
        let mut seen = vec![&settings.relay];
        for endpoint in [&settings.private_peer, &settings.official_relay]
            .into_iter()
            .flatten()
        {
            if !valid_relay(endpoint) || seen.contains(&endpoint) {
                return Err("漫游入口地址无效或重复。");
            }
            seen.push(endpoint);
        }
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
        for (name, value) in [
            ("RPI_NODE_EASYTIER_PRIVATE_PEER", &self.private_peer),
            ("RPI_NODE_EASYTIER_OFFICIAL_RELAY", &self.official_relay),
        ] {
            command.env_remove(name);
            if let Some(address) = value.as_ref().filter(|_| roaming) {
                command.env(name, address);
            }
        }
        if roaming {
            command.env("RPI_NODE_EASYTIER_RELAY", &self.relay);
        } else {
            command.env_remove("RPI_NODE_EASYTIER_RELAY");
        }
    }
}

fn valid_relay(value: &str) -> bool {
    if value.len() > 512
        || value.chars().any(char::is_whitespace)
        || value.chars().any(char::is_control)
        || value.contains('\\')
    {
        return false;
    }
    let Some((scheme, authority_and_path)) = value.split_once("://") else {
        return false;
    };
    let authority = authority_and_path.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if !url.has_host() || url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    match scheme {
        "wss" => url.port_or_known_default().is_some_and(|port| port != 0),
        "tcp" | "udp" => url.port().is_some_and(|port| port != 0) && url.path().is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn separate_roaming_contacts_require_consent_and_distinct_urls() {
        let mut s=Settings::from_json(Some(&json!({"enabled":true,"privatePeer":"tcp://private.test:1234","officialRelay":"wss://relay.test"}))).unwrap();
        let mut cmd = Command::new("node");
        s.apply(&mut cmd);
        assert!(
            !cmd.get_envs()
                .any(|(name, val)| name == "RPI_NODE_EASYTIER_PRIVATE_PEER" && val.is_some())
        );
        s.discoverable = Some(true);
        s.apply(&mut cmd);
        assert!(
            cmd.get_envs()
                .any(|(name, val)| name == "RPI_NODE_EASYTIER_OFFICIAL_RELAY" && val.is_some())
        );
        assert!(Settings::from_json(Some(&json!({"privatePeer":DEFAULT_RELAY}))).is_err());
        assert!(Settings::from_json(Some(&json!({"officialRelay":"http://example.com"}))).is_err());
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
        assert!(valid_relay("wss://relay.example:8443/easytier"));
        assert!(valid_relay("udp://[2001:db8::1]:11010"));
    }
}
