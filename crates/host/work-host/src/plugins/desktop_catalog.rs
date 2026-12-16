//! Desktop portal browsing and verified release discovery.

use std::{collections::BTreeMap, time::Duration};

use futures_util::{StreamExt, stream};
use reqwest::Client;
use semver::Version;
use serde::Deserialize;
use work_downloads::{Url, append_path};
use work_plugin_api::{canonical_plugin_id, is_plugin_id};

use super::{
    Catalog, Entry, MAX_INDEX_BYTES, archive_url, cdn_indexes, download, fetch_preferred_index,
    source,
};

const RELEASES: &str = "RPI_WORK_PLUGIN_RELEASES_API_URL";
const OFFICIAL_REPOSITORY: &str = "https://github.com/pi-rust/rpi-plugins";
const PAGE_SIZE: usize = 24;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
}

impl Release {
    fn plugin_version(&self) -> Option<(&str, Version)> {
        let (id, version) = self.tag_name.rsplit_once("-v")?;
        let version = Version::parse(version).ok()?;
        (!self.draft
            && !self.prerelease
            && is_plugin_id(id)
            && version.pre.is_empty()
            && version.build.is_empty()
            && self
                .assets
                .iter()
                .any(|asset| asset.name == "plugin-index.json"))
        .then_some((canonical_plugin_id(id), version))
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalPlugin {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub name_zh: String,
    #[serde(default)]
    pub name_en: String,
    #[serde(default)]
    description: Option<String>,
    description_zh: Option<String>,
    description_en: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    repository: Option<String>,
    #[serde(default)]
    official: bool,
    #[serde(skip)]
    pub page: Option<Url>,
}

impl PortalPlugin {
    #[must_use]
    pub fn description(&self, lang: &str) -> Option<&str> {
        let localized = if lang == "zh" {
            &self.description_zh
        } else {
            &self.description_en
        };
        [localized, &self.description]
            .into_iter()
            .filter_map(|value| value.as_deref())
            .find(|text| !text.trim().is_empty())
    }

    #[must_use]
    pub fn has_official_release(&self) -> bool {
        self.official
            && self
                .repository
                .as_deref()
                .is_some_and(|repo| repo.trim_end_matches('/') == OFFICIAL_REPOSITORY)
            && is_plugin_id(&self.name)
            && super::stable_version(&self.version)
    }
}

#[derive(Deserialize)]
pub struct PortalPage {
    pub items: Vec<PortalPlugin>,
    meta: PageMeta,
}

#[derive(Deserialize)]
struct PageMeta {
    total: usize,
    page: u32,
    #[serde(alias = "perPage")]
    per_page: usize,
}

impl PortalPage {
    #[must_use]
    pub fn page(&self) -> u32 {
        self.meta.page
    }

    #[must_use]
    pub fn pages(&self) -> usize {
        self.meta.total.div_ceil(self.meta.per_page)
    }
}

#[must_use]
pub fn is_official_source(value: &str) -> bool {
    ["github", "cdn"]
        .into_iter()
        .any(|kind| source(Some(kind), None).is_ok_and(|url| value == url.as_str()))
}

pub async fn desktop_index(client: &Client) -> Result<(Url, Catalog), String> {
    desktop_index_with_network(client, &work_downloads::NetworkSettings::default()).await
}

pub async fn desktop_index_with_network(
    client: &Client,
    network: &work_downloads::NetworkSettings,
) -> Result<(Url, Catalog), String> {
    let github = work_downloads::bundled_url("RPI_WORK_PLUGIN_INDEX_URL")?;
    let publisher = network
        .url("RPI_WORK_PLUGIN_INDEX_URL")?
        .unwrap_or_else(|| github.clone());
    if work_downloads::tls::exclusive(Some(network))? {
        // Keep discovery and archive acquisition on one authenticated source.
        let index =
            if publisher == github && network.url_override("RPI_WORK_PLUGIN_INDEX_URL").is_none() {
                super::cdn_index(network)?.unwrap_or(publisher)
            } else {
                publisher
            };
        return Catalog::fetch(client, &index)
            .await
            .map(|catalog| (index, catalog));
    }
    let cdn = cdn_indexes(network)?;
    if (publisher != github || network.url_override("RPI_WORK_PLUGIN_INDEX_URL").is_some())
        && let Ok(catalog) = Catalog::fetch(client, &publisher).await
    {
        return Ok((publisher, catalog));
    }
    let fallback = work_downloads::bundled_url(RELEASES)?;
    let release_api = network.url(RELEASES).ok().flatten();
    discover_desktop_index(client, github, &cdn, release_api.as_ref(), &fallback).await
}

async fn discover_desktop_index(
    client: &Client,
    github: Url,
    cdn: &[Url],
    release_api: Option<&Url>,
    fallback: &Url,
) -> Result<(Url, Catalog), String> {
    let discover_releases = async {
        if let Some(api) = release_api.filter(|api| *api != fallback) {
            let (entries, complete) = release_indexes(client, &github, cdn, api).await;
            if complete || !entries.is_empty() {
                return (entries, complete);
            }
        }
        release_indexes(client, &github, cdn, fallback).await
    };
    // The latest index and the portal can omit independently tagged releases.
    let (legacy, (releases, complete)) = tokio::join!(
        fetch_preferred_index(client, cdn.iter().cloned(), github.clone()),
        discover_releases,
    );
    let partial = legacy.is_err() || !complete;
    let (url, mut catalog) = match legacy {
        Ok(value) => value,
        Err(error) if releases.is_empty() => return Err(error),
        Err(_) => (github, empty_catalog()),
    };
    merge_entries(&mut catalog, releases);
    catalog.desktop_partial = partial;
    Ok((url, catalog))
}

async fn release_indexes(
    client: &Client,
    github: &Url,
    cdn: &[Url],
    api: &Url,
) -> (Vec<Entry>, bool) {
    let mut found = BTreeMap::new();
    let collect = async {
        let mut complete = true;
        for number in 1_usize.. {
            let mut url = api.clone();
            url.query_pairs_mut()
                .append_pair("per_page", "100")
                .append_pair("page", &number.to_string());
            let bytes = download(client, url, 4 * 1024 * 1024, "plugin releases").await?;
            let releases: Vec<Release> =
                serde_json::from_slice(&bytes).map_err(|_| "Invalid plugin release list")?;
            let last = releases.len() < 100;
            let mut groups = BTreeMap::<String, Vec<(Version, String)>>::new();
            for release in releases {
                let Some((id, version)) = release.plugin_version() else {
                    continue;
                };
                if found.get(id).is_none_or(|(current, _)| &version > current) {
                    groups
                        .entry(id.to_owned())
                        .or_default()
                        .push((version, release.tag_name));
                }
            }
            let mut jobs = stream::iter(groups)
                .map(|(id, mut versions)| async move {
                    versions.sort_unstable_by(|lhs, rhs| rhs.cmp(lhs));
                    let mut complete = true;
                    for (version, tag) in versions {
                        if let Some(entry) = release_entry(client, github, cdn, &tag).await {
                            return (id, Some((version, entry)), complete);
                        }
                        complete = false;
                    }
                    (id, None, complete)
                })
                .buffer_unordered(6);
            while let Some((id, entry, verified)) = jobs.next().await {
                complete &= verified;
                if let Some(entry) = entry {
                    found.insert(id, entry);
                }
            }
            if last {
                break;
            }
        }
        Ok::<_, String>(complete)
    };
    // Publish indexes as each plugin completes. A slow release must not erase the others.
    let complete = matches!(
        tokio::time::timeout(Duration::from_secs(12), collect).await,
        Ok(Ok(true))
    );
    (
        found.into_values().map(|(_, entry)| entry).collect(),
        complete,
    )
}

async fn release_entry(client: &Client, github: &Url, cdn: &[Url], tag: &str) -> Option<Entry> {
    let index = archive_url(github, Some(tag), "plugin-index.json").ok()?;
    let mirrors = cdn
        .iter()
        .filter_map(|base| archive_url(base, Some(tag), "plugin-index.json").ok());
    for url in mirrors.chain([index]) {
        let Ok(mut catalog) = Catalog::fetch(client, &url).await else {
            continue;
        };
        if catalog.release_tag.as_deref() != Some(tag) || catalog.plugins.len() != 1 {
            continue;
        }
        let mut entry = catalog.plugins.pop()?;
        if tag == format!("{}-v{}", entry.id, entry.version) {
            entry.desktop_release_tag = Some(tag.to_owned());
            return Some(entry);
        }
    }
    None
}

pub async fn desktop_portal_page(
    client: &Client,
    query: &str,
    page: u32,
    lang: &str,
    network: &work_downloads::NetworkSettings,
) -> Result<PortalPage, String> {
    let bundled = work_downloads::bundled_url("RPI_PORTAL_URL")?;
    let root = network
        .url("RPI_PORTAL_URL")?
        .unwrap_or_else(|| bundled.clone());
    let exclusive = work_downloads::tls::exclusive(Some(network))?;
    tokio::time::timeout(Duration::from_secs(12), async {
        if exclusive {
            return portal_page(client, root, query, page, lang).await;
        }
        if root != bundled
            && let Ok(Ok(result)) = tokio::time::timeout(
                Duration::from_secs(6),
                portal_page(client, root, query, page, lang),
            )
            .await
        {
            return Ok(result);
        }
        portal_page(client, bundled, query, page, lang).await
    })
    .await
    .map_err(|_| "The official plugin catalog timed out")?
}

async fn portal_page(
    client: &Client,
    root: Url,
    query: &str,
    number: u32,
    lang: &str,
) -> Result<PortalPage, String> {
    let mut url = append_path(root.clone(), &["api", "packages"]);
    url.query_pairs_mut()
        .append_pair("type", "plugin")
        .append_pair("perPage", &PAGE_SIZE.to_string())
        .append_pair("page", &number.to_string())
        .append_pair("sort", "name")
        .append_pair("lang", lang)
        .append_pair("q", query);
    let bytes = download(client, url, MAX_INDEX_BYTES, "official plugin portal").await?;
    parse_portal_page(&bytes, &root, number)
}

fn parse_portal_page(bytes: &[u8], root: &Url, number: u32) -> Result<PortalPage, String> {
    let mut result: PortalPage =
        serde_json::from_slice(bytes).map_err(|_| "Invalid plugin portal page")?;
    if result.meta.page != number
        || result.meta.per_page == 0
        || result.meta.per_page > PAGE_SIZE
        || result.items.len() > result.meta.per_page
    {
        return Err("Invalid plugin portal pagination".into());
    }
    result.items.retain_mut(|plugin| {
        if plugin.kind != "plugin" || plugin.name.trim().is_empty() {
            return false;
        }
        let mut page = append_path(root.clone(), &["plugin.html"]);
        page.query_pairs_mut().append_pair("name", &plugin.name);
        plugin.page = Some(page);
        true
    });
    Ok(result)
}

pub async fn desktop_portal_archive(
    client: &Client,
    plugin: &PortalPlugin,
    host_version: &str,
    network: &work_downloads::NetworkSettings,
) -> Result<(Url, work_plugin_api::Archive, Vec<u8>), String> {
    if !plugin.has_official_release() {
        return Err(
            "No verified official release source for this plugin. See the catalog page.".into(),
        );
    }
    let github = source(Some("github"), None)?;
    let tag = format!("{}-v{}", canonical_plugin_id(&plugin.name), plugin.version);
    let cdn = cdn_indexes(network)?;
    let entry = tokio::time::timeout(Duration::from_secs(12), async {
        if let Ok(Some(entry)) = tokio::time::timeout(
            Duration::from_secs(4),
            release_entry(client, &github, &cdn, &tag),
        ).await {
            return Some(entry);
        }
        release_entry(client, &github, &[], &tag).await
    })
    .await
    .ok()
    .flatten()
    .ok_or("Could not verify an installation package for this plugin version. See the official plugin page.")?;
    let (archive, bytes) = empty_catalog()
        .desktop_archive(client, &github, &entry, host_version, network)
        .await?;
    Ok((github, archive, bytes))
}

fn empty_catalog() -> Catalog {
    Catalog {
        schema_version: 1,
        release_tag: None,
        plugins: Vec::new(),
        desktop_partial: false,
    }
}

fn merge_entries(catalog: &mut Catalog, releases: Vec<Entry>) {
    let mut indexed = BTreeMap::<String, Entry>::new();
    for entry in std::mem::take(&mut catalog.plugins)
        .into_iter()
        .chain(releases)
    {
        let key = canonical_plugin_id(&entry.id).to_owned();
        if indexed.get(&key).is_none_or(|previous| {
            Version::parse(&entry.version).ok() > Version::parse(&previous.version).ok()
        }) {
            indexed.insert(key, entry);
        }
    }
    catalog.plugins = indexed.into_values().collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, version: &str, tag: Option<&str>) -> Entry {
        Entry {
            id: id.into(),
            version: version.into(),
            sha256: "a".repeat(64),
            size: 1024,
            desktop_release_tag: tag.map(str::to_owned),
        }
    }

    #[test]
    fn combines_stable_releases_without_duplicate_install_entries() {
        let mut catalog = Catalog {
            schema_version: 1,
            release_tag: Some("v0.1.1".into()),
            plugins: vec![entry("pi-rust.review-workbench", "0.1.1", None)],
            desktop_partial: false,
        };
        merge_entries(
            &mut catalog,
            vec![
                entry("agent-group-chat", "0.3.2", Some("agent-group-chat-v0.3.2")),
                entry("agent-group-chat", "0.3.1", Some("agent-group-chat-v0.3.1")),
            ],
        );
        let ids: Vec<_> = catalog
            .plugins
            .iter()
            .map(|entry| (entry.id.as_str(), entry.version.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("agent-group-chat", "0.3.2"),
                ("pi-rust.review-workbench", "0.1.1")
            ]
        );
        let root = Url::parse(
            "https://github.com/pi-rust/rpi-plugins/releases/latest/download/plugin-index.json",
        )
        .unwrap();
        assert_eq!(
            archive_url(
                &root,
                catalog.plugins[0].desktop_release_tag.as_deref(),
                "agent-group-chat-0.3.2.tar"
            )
            .unwrap()
            .path(),
            "/pi-rust/rpi-plugins/releases/download/agent-group-chat-v0.3.2/agent-group-chat-0.3.2.tar"
        );
    }

    #[test]
    fn portal_page_lists_all_publishers_but_only_installs_verified_official_releases() {
        let root = Url::parse("https://example.com").unwrap();
        let page = serde_json::json!({
            "items": [
                {"name":"job-scheduler","version":"1.0.0","type":"plugin","repository": OFFICIAL_REPOSITORY,"official":true},
                {"name":"other","version":"1.0.0","type":"plugin","repository": "https://github.com/example/plugins","official":false,"description":"From the portal","descriptionZh":"来自官网"}
            ],
            "meta": {"page":2,"per_page":10,"total":52}
        }).to_string();
        let result = parse_portal_page(page.as_bytes(), &root, 2).unwrap();
        assert_eq!((result.page(), result.pages()), (2, 6));
        assert_eq!(result.items.len(), 2);
        assert!(result.items[0].has_official_release());
        assert!(!result.items[1].has_official_release());
        assert_eq!(result.items[1].description("zh"), Some("来自官网"));
        assert_eq!(result.items[1].description("en"), Some("From the portal"));
        assert_eq!(
            result.items[0].page.as_ref().unwrap().as_str(),
            "https://example.com/plugin.html?name=job-scheduler"
        );
        assert!(parse_portal_page(page.as_bytes(), &root, 1).is_err());
    }

    #[tokio::test]
    async fn merges_independent_releases_even_with_a_valid_latest_index() {
        use serde_json::json;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let api = base.join("api").unwrap();
        let github = base
            .join("releases/latest/download/plugin-index.json")
            .unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = requests.clone();
        let server = tokio::spawn(async move {
            let release = |tag: String| json!({"tag_name":tag,"draft":false,"prerelease":false,"assets":[{"name":"plugin-index.json"}]});
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let path = line.split_whitespace().nth(1).unwrap();
                log.lock().unwrap().push(path.to_owned());
                let body = match path {
                    "/releases/latest/download/plugin-index.json" => {
                        json!({"schemaVersion":1,"releaseTag":"v1.0.0","plugins":[{"id":"alpha","version":"1.0.0","size":512,"sha256":"a".repeat(64)}]})
                    }
                    "/api?per_page=100&page=1" => json!((0..100).map(|n| release(format!("alpha-v1.0.{n}"))).collect::<Vec<_>>()),
                    "/api?per_page=100&page=2" => json!([release("beta-v2.0.0".into()), release("broken-v1.0.0".into())]),
                    "/releases/download/alpha-v1.0.99/plugin-index.json" |
                    "/releases/download/beta-v2.0.0/plugin-index.json" => {
                        let tag = path.split('/').nth(3).unwrap();
                        let (id, version) = tag.rsplit_once("-v").unwrap();
                        json!({"schemaVersion":1,"releaseTag":tag,"plugins":[{"id":id,"version":version,"size":512,"sha256":"a".repeat(64)}]})
                    }
                    _ => json!({}),
                }.to_string();
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let (url, catalog) = discover_desktop_index(&client, github.clone(), &[], None, &api)
            .await
            .unwrap();
        server.abort();
        assert_eq!(url, github);
        assert!(catalog.desktop_partial);
        assert_eq!(requests.lock().unwrap().len(), 6);
        assert_eq!(
            catalog
                .plugins
                .iter()
                .map(|e| (&*e.id, &*e.version))
                .collect::<Vec<_>>(),
            [("alpha", "1.0.99"), ("beta", "2.0.0")]
        );
    }

    #[test]
    fn release_discovery_excludes_previews_and_non_plugin_tags() {
        for (tag, draft, prerelease, expected) in [
            ("agent-group-chat-v0.3.2", false, false, true),
            ("job-scheduler-v0.2.2-preview", false, true, false),
            ("session-trace-v0.2.0", true, false, false),
            ("v0.1.1", false, false, false),
            ("some/path-v1.0.0", false, false, false),
        ] {
            let release = Release {
                tag_name: tag.into(),
                draft,
                prerelease,
                assets: vec![Asset {
                    name: "plugin-index.json".into(),
                }],
            };
            assert_eq!(release.plugin_version().is_some(), expected, "{tag}");
        }
    }
}
