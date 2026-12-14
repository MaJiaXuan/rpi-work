//! Work-specific dial policy. The node extension receives addresses only.
use serde::{Deserialize, Serialize};
use url::Url;
pub use work_pair_bridge::access::{DEFAULT_RELAY, dial_peer};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    P2p,
    Relay,
    Auto,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub mode: Mode,
    pub url: String,
}

pub fn validate(routes: &[Route]) -> Result<(), &'static str> {
    if !(1..=8).contains(&routes.len()) {
        return Err("remoteAccess.routes 需要 1 至 8 个入口。");
    }
    let mut seen = std::collections::HashSet::new();
    for route in routes {
        if !valid_relay(&route.url) {
            return Err("漫游入口必须为 wss:// 地址或带端口的 tcp://、udp:// 地址。");
        }
        let url = Url::parse(&route.url).map_err(|_| "漫游入口地址无效。")?;
        if !seen.insert(url) {
            return Err("漫游入口地址重复。");
        }
    }
    Ok(())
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
