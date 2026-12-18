//! Outbound bridge and owner-only device management for the App TLS listener.
use crate::easytier::{Tunnel, active_storage};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    net::SocketAddr,
    path::Path,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use work_http_component::PairingBridge;
use work_node_service::DeviceRegistry;
use work_pair_bridge::Connector;

pub(super) struct MobilePairing {
    pub registry: Arc<DeviceRegistry>,
    pub route: PairingBridge,
    target: SocketAddr,
    access_key: Option<Arc<str>>,
    connector: Option<Connector>,
    invitations: Option<InvitationRoutes>,
}

impl MobilePairing {
    pub fn configured(
        data: &Path,
        target: SocketAddr,
        private: Option<&Result<super::PrivatePairingServer, String>>,
    ) -> Result<Option<Self>, String> {
        if let Some(private) = private {
            let private = private.as_ref().map_err(Clone::clone)?;
            let mut pairing = Self::open(data, target, private.endpoint())?;
            pairing.access_key = Some(private.access_key().into());
            return Ok(Some(pairing));
        }
        let Some(url) = std::env::var_os("RPI_WORK_PAIR_BRIDGE_URL").filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let url = url.to_str().ok_or("无效的配对服务地址")?;
        work_pair_bridge::validate_endpoint(url)?;
        Self::open(data, target, url).map(Some)
    }

    fn open(data: &Path, target: SocketAddr, url: &str) -> Result<Self, String> {
        // Permanent shutdown rotates the generation even when roaming is currently off.
        let generation = active_storage(data)?;
        let directory = data
            .join("pairing")
            .join(generation.file_name().ok_or("无效的配对目录")?);
        let registry = DeviceRegistry::open(&directory)?;
        let file = directory.join("channel");
        let channel = match std::fs::read_to_string(&file) {
            Ok(id)
                if id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
            {
                id
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let id = work_node_service::random_secret()?;
                let mut temp =
                    tempfile::NamedTempFile::new_in(&directory).map_err(|e| e.to_string())?;
                temp.write_all(id.as_bytes())
                    .and_then(|()| temp.as_file().sync_all())
                    .map_err(|e| e.to_string())?;
                temp.persist_noclobber(file).map_err(|e| e.to_string())?;
                id
            }
            _ => return Err("无法读取配对通道".into()),
        };
        Ok(Self {
            registry,
            route: PairingBridge {
                url: url.to_owned(),
                channel,
            },
            target,
            access_key: None,
            connector: None,
            invitations: None,
        })
    }

    pub fn set_target(&mut self, target: SocketAddr) {
        self.target = target;
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.invitations = None;
            self.connector = None;
            return;
        }
        if self.connector.is_none() {
            match Connector::start_with_access_key(
                &self.route.url,
                &self.route.channel,
                self.target,
                self.access_key.as_deref(),
            ) {
                Ok(connector) => self.connector = Some(connector),
                Err(error) => eprintln!("跨网配对连接失败：{error}"),
            }
        }
        if self.invitations.is_none() {
            match InvitationRoutes::start(
                self.registry.clone(),
                self.route.url.clone(),
                self.target,
                self.access_key.clone(),
            ) {
                Ok(routes) => self.invitations = Some(routes),
                Err(error) => eprintln!("分享邀请连接失败：{error}"),
            }
        }
    }
}

struct InvitationRoutes {
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}

impl InvitationRoutes {
    fn start(
        registry: Arc<DeviceRegistry>,
        url: String,
        target: SocketAddr,
        access_key: Option<Arc<str>>,
    ) -> std::io::Result<Self> {
        let (stop, stopped) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("work-invitation-routes".into())
            .spawn(move || {
                let mut routes: HashMap<String, (Connector, Option<Instant>)> = HashMap::new();
                loop {
                    let channels: HashSet<_> = registry.invitation_channels().into_iter().collect();
                    let now = Instant::now();
                    routes.retain(|channel, (_, stale)| {
                        if channels.contains(channel) {
                            *stale = None;
                            true
                        } else {
                            // Permit a successful redemption response already in flight to reach the App.
                            now.duration_since(*stale.get_or_insert(now)) < Duration::from_secs(5)
                        }
                    });
                    for channel in channels {
                        if !routes.contains_key(&channel) && routes.len() < 24 {
                            if let Ok(connector) = Connector::start_with_access_key(
                                &url,
                                &channel,
                                target,
                                access_key.as_deref(),
                            ) {
                                routes.insert(channel, (connector, None));
                            }
                        }
                    }
                    if !matches!(
                        stopped.recv_timeout(Duration::from_millis(500)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for InvitationRoutes {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn devices(
    registry: Option<&DeviceRegistry>,
    tunnel: Option<&Tunnel>,
    revoke: Option<&str>,
) -> Result<Value, String> {
    let Some(registry) = registry else {
        return tunnel.ok_or("跨网连接未启用")?.devices(revoke);
    };
    let mut legacy = revoke;
    if let Some(id) = revoke.filter(|id| id.len() == 64) {
        let ids = registry.revoke_device(id)?;
        if let Some(tunnel) = tunnel {
            let mut failed = false;
            for relay in ids {
                failed |= tunnel.devices(Some(&relay)).is_err();
            }
            if failed {
                return Err("已撤销设备登录，部分网络凭据未撤销，请刷新设备列表后重试。".into());
            }
        }
        legacy = None;
    }
    let mut result = registry.devices(None)?;
    let entries = result.as_array_mut().ok_or("无效的设备列表")?;
    if let Some(tunnel) = tunnel {
        let linked: HashSet<_> = entries
            .iter()
            .filter_map(|v| v["id"].as_str())
            .flat_map(|id| registry.relay_ids(id))
            .collect();
        match tunnel.devices(legacy) {
            Ok(Value::Array(list)) => entries.extend(
                list.into_iter()
                    .filter(|v| v["id"].as_str().is_some_and(|id| !linked.contains(id))),
            ),
            Err(error) if legacy.is_some() || entries.is_empty() => return Err(error),
            _ => (),
        }
    } else if legacy.is_some() {
        return Err("EasyTier 未启用".into());
    }
    Ok(result)
}

#[test]
fn desktop_signaling_configuration_overrides_the_bridge_without_advertising_the_key() {
    let data = tempfile::tempdir().unwrap();
    let target = "127.0.0.1:13033".parse().unwrap();
    let key = "1".repeat(64);
    let custom =
        super::PrivatePairingServer::new("private.example:8443", &key).map_err(str::to_owned);
    let node = MobilePairing::configured(data.path(), target, Some(&custom))
        .unwrap()
        .unwrap();
    assert_eq!(
        node.route.url,
        "wss://private.example:8443/workrpi/v1/bridge"
    );
    assert_eq!(node.access_key.as_deref(), Some(key.as_str()));
    assert!(!serde_json::to_string(&node.route).unwrap().contains(&key));
    let invalid = Err("credential store unavailable".into());
    assert!(MobilePairing::configured(data.path(), target, Some(&invalid)).is_err());
}

#[test]
fn desktop_signaling_validates_the_wss_route_and_key() {
    use super::PrivatePairingServer;

    for invalid in [
        "ws://private.example",
        "https://private.example",
        "wss://@private.example",
        "wss://private.example:0",
        "wss://private.example/pair?k=1",
        "wss://private.example/pair#fragment",
    ] {
        assert!(PrivatePairingServer::new(invalid, "").is_err(), "{invalid}");
    }
    let custom = PrivatePairingServer::new("wss://private.example/pair", "").unwrap();
    assert_eq!(custom.endpoint(), "wss://private.example/pair");
    assert!(PrivatePairingServer::new("private.example", "invalid").is_err());
}

#[test]
fn pairing_channel_survives_pause_and_restart_but_not_retirement() {
    let data = tempfile::tempdir().unwrap();
    let open = || {
        MobilePairing::open(
            data.path(),
            "127.0.0.1:13033".parse().unwrap(),
            "ws://127.0.0.1:1/test",
        )
        .unwrap()
    };
    let mut pairing = open();
    pairing.set_enabled(true);
    assert!(pairing.connector.is_some());
    pairing.set_enabled(false);
    assert!(pairing.connector.is_none());
    let channel = pairing.route.channel.clone();
    drop(pairing);
    assert_eq!(open().route.channel, channel);
    crate::easytier::retire_network(data.path()).unwrap();
    assert_ne!(open().route.channel, channel);
}
