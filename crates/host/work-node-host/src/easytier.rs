//! Control channel for the private `EasyTier` instance owned by `rpi-node`.
use serde_json::{Value, json};
use std::{
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const PROTOCOL: &str = "workrpi-easytier-credentials-v1";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[test]
fn device_records_survive_restart_and_distinguish_revocation() {
    let d = tempfile::tempdir().unwrap();
    let open = || Tunnel {
        directory: d.path().into(),
        storage: active_storage(d.path()).unwrap(),
        port: 13033,
    };
    let a = "12345678-aaaa-bbbb-cccc-123456789abc";
    let b = "87654321-aaaa-bbbb-cccc-123456789abc";
    open()
        .persist(
            a,
            &json!({"deviceName":"Phone","generation":"mobile-easytier-v2","expiresAt":now()+60}),
        )
        .unwrap();
    open()
        .persist(
            b,
            &json!({"generation":"mobile-easytier-v2","expiresAt":now()-1}),
        )
        .unwrap();
    assert_eq!(open().metadata(a).unwrap()["deviceName"], "Phone");
    assert_eq!(open().status(a), None);
    assert_eq!(open().status(b), Some("expired"));
    assert_eq!(open().status("../invalid"), None);
    open().persist(b, &json!({"revoked":true})).unwrap();
    assert_eq!(open().status(b), Some("revoked"));
    retire_network(d.path()).unwrap();
    assert_eq!(open().status(a), Some("revoked"));
}

const ACTIVE: &str = "mobile-easytier-active";

fn active_storage(data: &Path) -> Result<PathBuf, String> {
    match std::fs::read_to_string(data.join(ACTIVE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(data.join("mobile-easytier-v2")),
        Ok(name)
            if name.starts_with("mobile-network-")
                && name.len() <= 64
                && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') =>
        {
            Ok(data.join(name))
        }
        _ => Err("无法读取当前漫游网络，已停止外网发现".into()),
    }
}

// Rotate the network secret and credential store together, including if the
// extension is currently stopped. The old instance can only write its old path.
pub(crate) fn retire_network(data: &Path) -> Result<(), String> {
    use std::io::Write;
    let next = tempfile::Builder::new()
        .prefix("mobile-network-")
        .tempdir_in(data)
        .map_err(|e| e.to_string())?;
    let name = next
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("无效的网络目录")?;
    let mut pointer = tempfile::NamedTempFile::new_in(data).map_err(|e| e.to_string())?;
    pointer
        .write_all(name.as_bytes())
        .and_then(|()| pointer.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    pointer
        .persist(data.join(ACTIVE))
        .map_err(|e| e.to_string())?;
    let _ = next.keep();
    #[cfg(unix)]
    std::fs::File::open(data)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[test]
fn closing_an_offline_tunnel_retires_all_previous_credentials() {
    let root = tempfile::tempdir().unwrap();
    let old = active_storage(root.path()).unwrap();
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("credentials.json"), b"two bindings").unwrap();
    retire_network(root.path()).unwrap();
    let next = active_storage(root.path()).unwrap();
    assert_ne!(next, old);
    assert!(next.is_dir() && !next.join("credentials.json").exists());
    retire_network(root.path()).unwrap();
    assert_ne!(next, active_storage(root.path()).unwrap());
    std::fs::write(root.path().join(ACTIVE), "../old").unwrap();
    assert!(active_storage(root.path()).is_err());
}

// Older credential-capable supervisors can still forward peer traffic.
// Fail closed for roaming only. Direct App TLS has its own listener.
fn require_isolation(directory: &Path) -> Result<(), String> {
    match std::fs::read_to_string(directory.join("isolation")).as_deref() {
        Ok("app-tls-only-v1") => Ok(()),
        _ => Err("请更新 rpi-node 以启用设备隔离和异地连接。".into()),
    }
}

#[test]
fn roaming_requires_explicit_device_isolation() {
    let control = tempfile::tempdir().unwrap();
    let path = control.path().join("isolation");
    assert!(require_isolation(control.path()).is_err());
    std::fs::write(&path, "unknown").unwrap();
    assert!(require_isolation(control.path()).is_err());
    std::fs::write(&path, "app-tls-only-v1").unwrap();
    require_isolation(control.path()).unwrap();
}

fn configured_peers() -> Vec<(&'static str, String)> {
    [
        ("privatePeer", "RPI_NODE_EASYTIER_PRIVATE_PEER"),
        ("officialRelay", "RPI_NODE_EASYTIER_OFFICIAL_RELAY"),
    ]
    .into_iter()
    .filter_map(|(key, var)| std::env::var(var).ok().map(|address| (key, address)))
    .collect()
}

pub(crate) struct Tunnel {
    directory: PathBuf,
    storage: PathBuf,
    port: u16,
}

impl Tunnel {
    pub(crate) fn configured(data: &Path, port: u16) -> Result<Option<Self>, String> {
        let Some(directory) = std::env::var_os("RPI_NODE_EASYTIER_CONTROL_DIR").map(PathBuf::from)
        else {
            return Ok(None);
        };
        if !directory.is_absolute() || !directory.is_dir() {
            return Err("rpi-node 的 EasyTier 控制目录无效".into());
        }
        if std::fs::read_to_string(directory.join("protocol"))
            .as_deref()
            .ok()
            != Some(PROTOCOL)
        {
            return Err("异地连接需要支持设备凭据的 rpi-node 版本".into());
        }
        require_isolation(&directory)?;
        let peers = configured_peers();
        if !peers.is_empty() {
            let expected: Vec<_> = peers.iter().map(|(_, address)| address).collect();
            let manifest = std::fs::read(directory.join("roaming-peers.json"))
                .ok()
                .and_then(|s| serde_json::from_slice::<Vec<String>>(&s).ok());
            if manifest.as_ref() != Some(&expected.into_iter().cloned().collect::<Vec<_>>()) {
                return Err("多入口漫游需要更新 rpi-node。".into());
            }
        }
        let storage = active_storage(data)?;
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .recursive(true)
            .create(&storage)
            .map_err(|error| error.to_string())?;
        let storage = storage.canonicalize().map_err(|error| error.to_string())?;
        // Windows canonical paths may use the extended-length prefix. A path
        // beneath the configured data directory works with both runtimes.
        Ok(Some(Self {
            directory,
            storage,
            port,
        }))
    }

    fn record(&self, id: &str) -> Option<PathBuf> {
        if id.len() != 36 || !id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
            return None;
        }
        Some(
            self.storage
                .parent()?
                .join("mobile-bindings")
                .join(format!("{id}.json")),
        )
    }

    fn persist(&self, id: &str, meta: &Value) -> Result<(), String> {
        let path = self.record(id).ok_or("无效的绑定 ID")?;
        let dir = path.parent().ok_or("无效的绑定目录")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer(file.as_file(), meta).map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        file.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn metadata(&self, id: &str) -> Option<Value> {
        let file = std::fs::File::open(self.record(id)?).ok()?;
        serde_json::from_reader(file.take(2048)).ok()
    }

    pub(crate) fn status(&self, id: &str) -> Option<&'static str> {
        let meta = self.metadata(id)?;
        if meta["revoked"] == true
            || meta["generation"].as_str() != self.storage.file_name()?.to_str()
        {
            return Some("revoked");
        }
        if meta["expiresAt"].as_u64()? <= now() {
            return Some("expired");
        }
        None
    }

    pub(crate) fn issue(&self, model: &str) -> Result<Value, String> {
        let issued = now();
        let mut profile = self.request(&json!({"op":"issue"}))?;
        let id = profile["id"].as_str().ok_or("未收到绑定 ID")?;
        let expires = issued + 30 * 86400;
        let meta = json!({"deviceName":model,"issuedAt":issued,"expiresAt":expires,
            "generation":self.storage.file_name().and_then(|s|s.to_str())});
        if let Err(e) = self.persist(id, &meta) {
            self.request(&json!({"op":"revoke","id":id}))?;
            return Err(e);
        }
        profile["expiresAt"] = json!(expires);
        for (key, address) in configured_peers() {
            profile[key] = json!(address);
        }
        Ok(profile)
    }

    pub(crate) fn devices(&self, revoke: Option<&str>) -> Result<Value, String> {
        if let Some(id) = revoke {
            self.request(&json!({"op":"revoke","id":id}))?;
        }
        let mut devices = self.request(&json!({"op":"list"}))?;
        let entries = devices.as_array_mut().ok_or("无效的设备列表")?;
        if let Some(id) = revoke
            && !entries.iter().any(|v| v["id"] == id)
        {
            self.persist(id, &json!({"revoked":true}))?;
        }
        for device in entries {
            if let Some(meta) = device["id"].as_str().and_then(|id| self.metadata(id)) {
                for key in ["deviceName", "issuedAt", "expiresAt"] {
                    if device[key].is_null() && !meta[key].is_null() {
                        device[key] = meta[key].clone();
                    }
                }
            }
        }
        Ok(devices)
    }

    pub(crate) fn start(&self) -> Result<(), String> {
        let path = self.directory.join("workrpi-secure.json");
        if path.is_file() {
            return Ok(());
        }
        let mut file =
            tempfile::NamedTempFile::new_in(&self.directory).map_err(|error| error.to_string())?;
        serde_json::to_writer(
            file.as_file_mut(),
            &json!({"storage": self.storage, "port": self.port}),
        )
        .map_err(|error| error.to_string())?;
        file.persist_noclobber(path)
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub(crate) fn request(&self, request: &Value) -> Result<Value, String> {
        const FAILED: &str = "EasyTier 设备凭据操作未完成";
        if !self.directory.join("workrpi-secure.json").is_file() {
            return Err("请先开启工作协同".into());
        }
        let directory = tempfile::Builder::new()
            .prefix("request-")
            .tempdir_in(&self.directory)
            .map_err(|_| FAILED)?;
        let mut file = tempfile::NamedTempFile::new_in(directory.path()).map_err(|_| FAILED)?;
        serde_json::to_writer(file.as_file_mut(), request).map_err(|_| FAILED)?;
        file.persist(directory.path().join("request.json"))
            .map_err(|_| FAILED)?;
        let response = directory.path().join("response.json");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match std::fs::File::open(&response) {
                Ok(file) => {
                    let mut value: Value =
                        serde_json::from_reader(file.take(8192)).map_err(|_| FAILED)?;
                    // Preserve explicit JSON null for a successful revoke.
                    return value
                        .as_object_mut()
                        .and_then(|object| object.remove("result"))
                        .ok_or_else(|| FAILED.into());
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => return Err(FAILED.into()),
            }
        }
    }

    pub(crate) fn stop(&self) {
        let _ = std::fs::remove_file(self.directory.join("workrpi-secure.json"));
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.stop();
    }
}
