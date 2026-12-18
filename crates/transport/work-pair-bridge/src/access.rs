//! Build-time access to the managed edge. Never send it to user-supplied hosts.
use sha2::{Digest, Sha256};

pub const DEFAULT_RELAY: &str = "wss://rpi-net.bigfisharc.cn";
const PASSWORD: Option<&str> = option_env!("RPI_WORK_RELAY_PASSWORD");

fn token(scope: &str, password: Option<&str>) -> Option<String> {
    let password = password.filter(|p| super::valid_key(p))?;
    let digest = Sha256::digest(format!("workrpi-{scope}-v1:{password}"));
    Some(format!("{digest:x}"))
}

pub(crate) fn private_bridge_authorization(key: &str) -> Result<Option<String>, String> {
    if key.is_empty() {
        return Ok(None);
    }
    token("bridge", Some(key))
        .map(|value| Some(format!("Bearer {value}")))
        .ok_or_else(|| "invalid bridge access key".into())
}

pub(crate) fn bridge_authorization(url: &str) -> Option<String> {
    if url != format!("{DEFAULT_RELAY}{}", super::DEFAULT_PATH)
        && url != format!("{DEFAULT_RELAY}:443{}", super::DEFAULT_PATH)
    {
        return None;
    }
    token("bridge", PASSWORD).map(|value| format!("Bearer {value}"))
}

/// EasyTier accepts a WSS path but does not expose custom Upgrade headers.
#[must_use]
pub fn dial_peer(url: &str) -> String {
    if matches!(
        url.strip_prefix(DEFAULT_RELAY),
        Some("" | "/" | ":443" | ":443/")
    ) && let Some(value) = token("data", PASSWORD)
    {
        return format!("{DEFAULT_RELAY}/workrpi/v1/data/{value}");
    }
    url.to_owned()
}

#[must_use]
pub fn advertised_peer(url: String) -> String {
    if url == dial_peer(DEFAULT_RELAY) {
        DEFAULT_RELAY.to_owned()
    } else {
        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_tokens_stay_on_the_managed_routes() {
        assert!(token("data", None).is_none());
        assert!(token("data", Some("")).is_none());
        let password = "0".repeat(64);
        assert_eq!(
            token("data", Some(&password)).unwrap(),
            "6417325bb538ae3a863cad94f8a54de8f0261e7f2079409dff1a258ffb875a10"
        );
        assert_eq!(
            token("bridge", Some(&password)).unwrap(),
            "3b51a67d0c131e8be4f2f2050ce39fd8a73f267d3517a0885f9ee0d19a8ba82c"
        );
        assert_eq!(
            private_bridge_authorization(&password).unwrap().as_deref(),
            Some("Bearer 3b51a67d0c131e8be4f2f2050ce39fd8a73f267d3517a0885f9ee0d19a8ba82c")
        );
        assert_eq!(private_bridge_authorization("").unwrap(), None);
        assert!(private_bridge_authorization("invalid").is_err());
        assert_eq!(advertised_peer(dial_peer(DEFAULT_RELAY)), DEFAULT_RELAY);
        for other in [
            "wss://rpi-net.bigfisharc.cn.other.org",
            "wss://rpi-net.bigfisharc.cn/a",
            "wss://rpi-net.bigfisharc.cn:8443/workrpi/v1/bridge",
        ] {
            assert_eq!(dial_peer(other), other);
            assert!(bridge_authorization(other).is_none());
        }
    }
}
