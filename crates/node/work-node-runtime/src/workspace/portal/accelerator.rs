//! Older rpi builds ignore `RPI_GITHUB_DOWNLOAD_PREFIX`. Give those installers
//! publisher-authenticated metadata on loopback and redirect only its ZIPs.
//! The native installer still selects the target and checks size and SHA-256.
use super::{
    NetworkSettings, Url, Value, WorkspaceError, client, failure, fetch, request_failure,
    unavailable,
};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

const MANIFEST_LIMIT: usize = 64 * 1024;

async fn read_manifest(
    http: &reqwest::Client,
    url: Url,
    network: Option<&NetworkSettings>,
) -> Result<Vec<u8>, WorkspaceError> {
    let mut response = http
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| request_failure(&error, network))?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| request_failure(&error, network))?
    {
        if chunk.len() + bytes.len() > MANIFEST_LIMIT {
            return Err(unavailable(failure::INVALID_RELEASE));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

// An accelerator must never be the authority for both the checksum and the archive.
// If github.com is unavailable, authenticate the manifest via api.github.com.
async fn publisher_manifest(
    origin: &Url,
    accelerated: Url,
    network: &NetworkSettings,
) -> Option<Vec<u8>> {
    let http = network
        .configure(reqwest::Client::builder())
        .ok()?
        .https_only(true)
        .user_agent(concat!("rpi-work/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(6))
        .build()
        .ok()?;
    if let Ok(bytes) = read_manifest(&http, origin.clone(), Some(network)).await {
        return Some(bytes);
    }
    let parts: Vec<_> = origin.path_segments()?.collect();
    let [owner, repo, "releases", "download", tag, name] = parts.as_slice() else {
        return None;
    };
    let api = format!("https://api.github.com/repos/{owner}/{repo}/releases/tags/{tag}");
    let metadata: Value = fetch(client(Some(network)).ok()?.get(api), Some(network))
        .await
        .ok()?;
    let asset = metadata["assets"]
        .as_array()?
        .iter()
        .find(|asset| asset["name"] == *name)?;
    let bytes = read_manifest(&http, accelerated, Some(network))
        .await
        .ok()?;
    authenticated(bytes, asset["digest"].as_str()?)
}

fn authenticated(bytes: Vec<u8>, digest: &str) -> Option<Vec<u8>> {
    (digest == format!("sha256:{:x}", Sha256::digest(&bytes))).then_some(bytes)
}

fn archive_metadata(data: &Value) -> Option<(&str, u64, &str)> {
    let archive = if let Some(targets) = data.get("targets") {
        let suffix = match std::env::consts::OS {
            "macos" => "apple-darwin",
            "windows" => "pc-windows-msvc",
            "linux" if cfg!(target_env = "musl") => "unknown-linux-musl",
            "linux" => "unknown-linux-gnu",
            _ => return None,
        };
        targets.get(format!("{}-{suffix}", std::env::consts::ARCH))?
    } else {
        data
    };
    let name = archive["asset"].as_str()?;
    let size = archive["bytes"].as_u64()?;
    let hash = archive["sha256"].as_str()?;
    (valid_zip(name)
        && (1..=64 * 1024 * 1024).contains(&size)
        && hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some((name, size, hash))
}

fn valid_zip(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.+".contains(&c))
}

pub(super) struct Relay {
    listener: TcpListener,
    pub(super) url: Url,
    manifest: Vec<u8>,
    redirects: HashMap<String, Url>,
    cached: Option<(String, Vec<u8>)>,
}

impl Relay {
    pub(super) async fn prepare(
        origin: &Url,
        network: Option<&NetworkSettings>,
        attempted: &[Url],
    ) -> Option<Self> {
        let standalone;
        let network = if let Some(network) = network {
            network
        } else {
            let prefix = work_downloads::optional_url("RPI_GITHUB_DOWNLOAD_PREFIX").ok()??;
            standalone = NetworkSettings::parse("", "", prefix.as_str()).ok()?;
            &standalone
        };
        let mirror = network.mirror_asset(origin)?;
        if attempted.contains(&mirror) {
            return None;
        }
        let bytes = timeout(
            Duration::from_secs(16),
            publisher_manifest(origin, mirror, network),
        )
        .await
        .ok()??;
        Self::bind(origin, network, bytes).await
    }

    async fn bind(origin: &Url, network: &NetworkSettings, manifest: Vec<u8>) -> Option<Self> {
        let data: Value = serde_json::from_slice(&manifest).ok()?;
        let archives: Vec<_> = data["targets"]
            .as_object()
            .map_or_else(|| vec![&data], |targets| targets.values().collect());
        let mut redirects = HashMap::new();
        for archive in archives {
            let name = archive["asset"].as_str()?;
            if !valid_zip(name) {
                return None;
            }
            redirects.insert(
                format!("/{name}"),
                network.mirror_asset(&origin.join(name).ok()?)?,
            );
        }
        Self::listen(manifest, redirects, None).await
    }

    // Older hosts hard-limit ZIP transfer to 45 seconds. Only retry slow
    // official downloads here, or prefetch both files under exclusive TLS.
    pub(super) async fn buffered(
        origin: &Url,
        network: Option<&NetworkSettings>,
        request: &super::PortalInstall,
        download: Option<&super::Lease<'_>>,
    ) -> Result<Self, WorkspaceError> {
        let http = client(network)?;
        let invalid = || unavailable(failure::INVALID_RELEASE);
        let manifest = read_manifest(&http, origin.clone(), network).await?;
        let data: Value = serde_json::from_slice(&manifest).map_err(|_| invalid())?;
        if data["name"] != request.name || data["version"] != request.version {
            return Err(invalid());
        }
        let (name, size, hash) = archive_metadata(&data).ok_or_else(invalid)?;
        let mut response = http
            .get(origin.join(name).map_err(|_| invalid())?)
            .timeout(Duration::from_secs(240))
            .send()
            .await
            .map_err(|error| request_failure(&error, network))?;
        if response.status() != reqwest::StatusCode::OK
            || response
                .content_length()
                .is_some_and(|length| length != size)
        {
            return Err(unavailable(failure::INTEGRITY));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| request_failure(&error, network))?
        {
            if (bytes.len() + chunk.len()) as u64 > size {
                return Err(unavailable(failure::INTEGRITY));
            }
            bytes.extend_from_slice(&chunk);
            if let Some(job) = download {
                job.report(super::Progress::Transferring {
                    received: bytes.len() as u64,
                    total: size,
                });
            }
        }
        if bytes.len() as u64 != size || format!("{:x}", Sha256::digest(&bytes)) != hash {
            return Err(unavailable(failure::INTEGRITY));
        }
        let path = format!("/{name}");
        Self::listen(manifest, HashMap::new(), Some((path, bytes)))
            .await
            .ok_or_else(|| unavailable(failure::NETWORK))
    }

    async fn listen(
        manifest: Vec<u8>,
        redirects: HashMap<String, Url>,
        cached: Option<(String, Vec<u8>)>,
    ) -> Option<Self> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .ok()?;
        let url = Url::parse(&format!(
            "http://{}/release.json",
            listener.local_addr().ok()?
        ))
        .ok()?;
        Some(Self {
            listener,
            url,
            manifest,
            redirects,
            cached,
        })
    }

    // Driven by the same select as the child. No detached server outlives
    // cancellation, timeout, or the isolated acquisition.
    pub(super) async fn serve(&self) {
        while let Ok((socket, _)) = self.listener.accept().await {
            let _ = timeout(Duration::from_secs(2), self.respond(socket)).await;
        }
    }

    async fn respond(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut request = [0; 4096];
        let mut len = 0;
        while !request[..len].ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut request[len..]).await?;
            if n == 0 {
                return Ok(());
            }
            len += n;
        }
        let path = std::str::from_utf8(&request[..len])
            .ok()
            .and_then(|text| text.lines().next()?.strip_prefix("GET ")?.split_once(' '))
            .map(|(path, _)| path);
        let cached = self
            .cached
            .as_ref()
            .filter(|(name, _)| Some(name.as_str()) == path);
        let header = if let Some((_, bytes)) = cached {
            format!(
                "200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}",
                bytes.len()
            )
        } else if path == Some("/release.json") {
            format!(
                "200 OK\r\nContent-Type: application/json\r\nContent-Length: {}",
                self.manifest.len()
            )
        } else if let Some(url) = path.and_then(|path| self.redirects.get(path)) {
            format!("302 Found\r\nLocation: {url}\r\nContent-Length: 0")
        } else {
            "404 Not Found\r\nContent-Length: 0".to_owned()
        };
        stream
            .write_all(format!("HTTP/1.1 {header}\r\nConnection: close\r\n\r\n").as_bytes())
            .await?;
        if path == Some("/release.json") {
            stream.write_all(&self.manifest).await?;
        } else if let Some((_, bytes)) = cached {
            stream.write_all(bytes).await?;
        }
        stream.shutdown().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn publisher() -> Url {
        Url::parse(
            "https://github.com/pi-rust/rpi-package/releases/download/demo-v1.2.3/release.json",
        )
        .unwrap()
    }

    #[test]
    fn mirror_metadata_must_match_the_publishers_digest() {
        let digest = format!("sha256:{:x}", Sha256::digest(b"release"));
        assert_eq!(
            authenticated(b"release".to_vec(), &digest).unwrap(),
            b"release"
        );
        assert!(authenticated(b"other".to_vec(), &digest).is_none());
        assert!(authenticated(Vec::new(), "").is_none());
    }

    #[tokio::test]
    async fn direct_and_already_attempted_sources_do_not_create_relays() {
        let url = publisher();
        let settings = NetworkSettings::default();
        assert!(
            Relay::prepare(&url, Some(&NetworkSettings::direct()), &[])
                .await
                .is_none()
        );
        let prior = settings.mirror_asset(&url).unwrap();
        assert!(
            Relay::prepare(&url, Some(&settings), &[prior])
                .await
                .is_none()
        );
        let unsafe_json = br#"{"asset":"../other.zip"}"#.to_vec();
        assert!(Relay::bind(&url, &settings, unsafe_json).await.is_none());
    }

    #[tokio::test]
    async fn relay_only_redirects_declared_archives_and_stops_on_drop() {
        let settings = NetworkSettings::parse("", "", "https://accelerator.test/base/").unwrap();
        for bytes in [
            br#"{"asset":"demo-1.2.3.zip"}"#.as_slice(),
            br#"{"targets":{"mac":{"asset":"demo-1.2.3.zip"}}}"#.as_slice(),
        ] {
            let relay = Relay::bind(&publisher(), &settings, bytes.to_vec())
                .await
                .unwrap();
            let manifest = relay.url.clone();
            let http = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            tokio::select! {
                () = relay.serve() => panic!("relay stopped"),
                () = async {
                    let data = http.get(manifest.clone()).send().await.unwrap().bytes().await.unwrap();
                    assert_eq!(data.as_ref(), bytes);
                    let response = http.get(manifest.join("demo-1.2.3.zip").unwrap()).send().await.unwrap();
                    assert_eq!(response.status(), 302);
                    assert_eq!(response.headers()["location"], "https://accelerator.test/base/https://github.com/pi-rust/rpi-package/releases/download/demo-v1.2.3/demo-1.2.3.zip");
                    let different = http.get(manifest.join("other.zip").unwrap()).send().await.unwrap();
                    assert_eq!(different.status(), 404);
                } => {}
            }
            drop(relay);
            assert!(http.get(manifest).send().await.is_err());
        }
    }
    #[tokio::test]
    async fn buffered_copy_requires_the_expected_package_size_and_hash() {
        let mut request = super::super::tests::request();
        request.kind = Some(super::super::NativeKind::Package);
        let bytes = b"contents";
        let mut metadata = serde_json::json!({
            "name": request.name, "version": request.version, "asset":"demo.zip",
            "bytes": bytes.len(), "sha256": format!("{:x}", Sha256::digest(bytes))
        });
        for (variant, success) in [
            ("valid", true),
            ("wrong-hash", false),
            ("wrong-size", false),
            ("wrong-version", false),
        ] {
            let mut data = metadata.clone();
            match variant {
                "wrong-hash" => data["sha256"] = "0".repeat(64).into(),
                "wrong-size" => data["bytes"] = 2.into(),
                "wrong-version" => data["version"] = "9.9.9".into(),
                _ => {}
            }
            let source = Relay::listen(
                serde_json::to_vec(&data).unwrap(),
                HashMap::new(),
                Some(("/demo.zip".to_owned(), bytes.to_vec())),
            )
            .await
            .unwrap();
            let downloads = super::super::Downloads::default();
            let id = "a".repeat(64);
            let job = downloads.register(&id, "local").unwrap();
            let copy = tokio::select! {
                () = source.serve() => panic!("test server stopped"),
                result = Relay::buffered(&source.url,None,&request,Some(&job)) => result,
            };
            assert_eq!(copy.is_ok(), success);
            if let Ok(copy) = copy {
                assert_eq!(copy.cached.unwrap().1, bytes);
                assert_eq!(
                    downloads.progress(&id, "local").unwrap(),
                    Some(super::super::Progress::Transferring {
                        received: 8,
                        total: 8
                    })
                );
            }
        }
        metadata["bytes"] = (64 * 1024 * 1024 + 1).into();
        assert!(archive_metadata(&metadata).is_none());
    }
}
