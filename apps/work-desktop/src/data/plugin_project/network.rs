//! Resolve once and pin an approved public address. Never forward cookies or redirects.
use reqwest::Url;
use serde_json::{Value, json};
use std::{net::Ipv4Addr, time::Duration};

pub(super) fn parse(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|_| "Invalid URL")?;
    if raw.len() > 1024
        || url.as_str() != raw
        || url.scheme() != "https"
        || url.port().is_some()
        || url.fragment().is_some()
        || raw
            .split('/')
            .nth(2)
            .is_none_or(|authority| authority.contains('@'))
        || !url
            .domain()
            .is_some_and(|d| d.contains('.') && !d.ends_with(".localhost"))
    {
        return Err("Expected a canonical public HTTPS URL".into());
    }
    Ok(url)
}
fn public(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 0 | 168, ..]
            | [192, 88, 99, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}
pub(super) async fn get(raw: &str) -> Result<Value, String> {
    let url = parse(raw)?;
    let host = url.domain().ok_or("Missing domain")?;
    let addr = tokio::net::lookup_host((host, 443))
        .await
        .map_err(|_| "DNS lookup failed")?
        .find(|a| matches!(a.ip(),std::net::IpAddr::V4(ip) if public(ip)))
        .ok_or("No public IPv4 address")?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve(host, addr)
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| "HTTPS unavailable")?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "HTTPS request failed")?;
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "HTTPS response failed")?
    {
        if data.len() + chunk.len() > 32 * 1024 {
            return Err("Response exceeds 32 KiB".into());
        }
        data.extend_from_slice(&chunk);
    }
    let text = String::from_utf8(data).map_err(|_| "Expected UTF-8 response")?;
    Ok(json!({"status":response.status().as_u16(),"text":text}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_private_targets_and_ambiguous_urls() {
        for raw in [
            "http://example.org/",
            "https://user@example.org/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://foo.localhost/",
            "https://example.org:8080/",
            "https://example.org/#fragment",
            "https://example.org/a/../b",
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
        for ip in [
            "0.0.0.0",
            "10.0.1.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.100.1",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!public(ip.parse().unwrap()));
        }
        assert!(public("1.1.1.1".parse().unwrap()));
    }
}
