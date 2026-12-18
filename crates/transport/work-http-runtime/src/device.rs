//! Durable public keys and relay associations. Challenges and sessions are memory-only.
use crate::{pairing::Pairing, security::SessionEntry, sharing::Access, AccessState};
use axum::http::StatusCode;
use data_encoding::HEXLOWER;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

mod invitations;
use invitations::{invitation_id, now_seconds, Invitation};
pub use invitations::{
    InvitationBridge, InvitationDurations, InvitationEndpoint, InvitationRequest,
};

const FILE_NAME: &str = "signing-devices-v1.json";
const TTL: Duration = Duration::from_secs(60);
const CAPACITY: usize = 256;
const UNAVAILABLE: &str = "Device registry unavailable";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Device {
    public_key: String,
    device_name: String,
    issued_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    invited: bool,
    relay_ids: Vec<String>,
    #[serde(skip)]
    sessions: Vec<Weak<SessionEntry>>,
}

struct Challenge {
    device_id: String,
    listener: Weak<Pairing>,
    access: Access,
    until: Instant,
}

#[derive(Default)]
struct State {
    devices: BTreeMap<String, Device>,
    invitations: BTreeMap<String, Invitation>,
    challenges: HashMap<String, Challenge>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredRegistry {
    Current {
        devices: BTreeMap<String, Device>,
        invitations: BTreeMap<String, Invitation>,
    },
    Legacy(BTreeMap<String, Device>),
}

#[derive(Serialize)]
struct RegistrySnapshot<'a> {
    devices: &'a BTreeMap<String, Device>,
    invitations: &'a BTreeMap<String, Invitation>,
}

/// One registry per owner directory. Shared listeners revoke the same live leases.
pub struct DeviceRegistry {
    directory: PathBuf,
    _lock: File,
    state: Mutex<State>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Renewal {
    device_id: String,
    challenge: String,
    signature: String,
    easy_tier: bool,
}

pub(crate) enum Proof<'a> {
    Enroll {
        key: &'a str,
        name: &'a str,
        easy_tier: bool,
    },
    Invite {
        ticket: &'a str,
        key: &'a str,
        name: &'a str,
    },
    Renew(&'a Renewal),
}

pub(crate) struct Grant {
    pub id: String,
    pub relay: Option<Value>,
}

fn public_key(hex: &str) -> Option<(String, VerifyingKey)> {
    let bytes: [u8; 32] = HEXLOWER.decode(hex.as_bytes()).ok()?.try_into().ok()?;
    let key = VerifyingKey::from_bytes(&bytes).ok()?;
    (!key.is_weak()).then(|| (crate::hex(&Sha256::digest(bytes)), key))
}

impl DeviceRegistry {
    pub fn open(directory: &Path) -> Result<Arc<Self>, String> {
        // Never load an independent stale snapshot over another listener's revocations.
        static OPEN: Mutex<BTreeMap<PathBuf, Weak<DeviceRegistry>>> = Mutex::new(BTreeMap::new());
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        let directory = directory.canonicalize().map_err(|e| e.to_string())?;
        let mut open = OPEN.lock().map_err(|_| UNAVAILABLE)?;
        open.retain(|_, registry| registry.strong_count() != 0);
        if let Some(registry) = open.get(&directory).and_then(Weak::upgrade) {
            return Ok(registry);
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("signing-devices-v1.lock"))
            .map_err(|e| e.to_string())?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|e| e.to_string())?;
        let (devices, invitations) = match fs::read(directory.join(FILE_NAME)) {
            Ok(data) => match serde_json::from_slice(&data).map_err(|_| UNAVAILABLE)? {
                StoredRegistry::Current {
                    devices,
                    invitations,
                } => (devices, invitations),
                StoredRegistry::Legacy(devices) => (devices, BTreeMap::new()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (BTreeMap::new(), BTreeMap::new())
            }
            Err(e) => return Err(e.to_string()),
        };
        for (id, device) in &devices {
            if !public_key(&device.public_key).is_some_and(|(digest, _)| digest == *id) {
                return Err(UNAVAILABLE.into());
            }
        }
        let registry = Arc::new(Self {
            directory: directory.clone(),
            _lock: lock,
            state: Mutex::new(State {
                devices,
                invitations,
                ..State::default()
            }),
        });
        open.insert(directory, Arc::downgrade(&registry));
        Ok(registry)
    }

    fn save(
        &self,
        devices: &BTreeMap<String, Device>,
        invitations: &BTreeMap<String, Invitation>,
    ) -> Result<(), String> {
        let temp = tempfile::NamedTempFile::new_in(&self.directory).map_err(|e| e.to_string())?;
        if invitations.is_empty() && !devices.values().any(|device| device.invited) {
            serde_json::to_writer(temp.as_file(), devices)
        } else {
            serde_json::to_writer(
                temp.as_file(),
                &RegistrySnapshot {
                    devices,
                    invitations,
                },
            )
        }
        .map_err(|e| e.to_string())?;
        temp.as_file().sync_all().map_err(|e| e.to_string())?;
        temp.persist(self.directory.join(FILE_NAME))
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        let _ = File::open(&self.directory).and_then(|dir| dir.sync_all());
        Ok(())
    }

    pub fn devices(&self, revoke: Option<&str>) -> Result<Value, String> {
        if let Some(id) = revoke {
            self.revoke_device(id)?;
        }
        let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        Ok(Value::Array(
            state
                .devices
                .iter()
                .map(|(id, d)| json!({"id":id,"deviceName":d.device_name,"issuedAt":d.issued_at}))
                .collect(),
        ))
    }

    pub fn relay_ids(&self, id: &str) -> Vec<String> {
        self.state
            .lock()
            .ok()
            .and_then(|s| s.devices.get(id).map(|d| d.relay_ids.clone()))
            .unwrap_or_default()
    }

    /// Remove a device and take all its issued relay IDs in one critical section.
    pub fn revoke_device(&self, id: &str) -> Result<Vec<String>, String> {
        self.revoke(Some(id))
    }

    pub fn revoke_all(&self) -> Result<(), String> {
        self.revoke(None).map(drop)
    }

    fn revoke(&self, id: Option<&str>) -> Result<Vec<String>, String> {
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        self.revoke_locked(&mut state, id)
    }

    fn revoke_locked(&self, state: &mut State, id: Option<&str>) -> Result<Vec<String>, String> {
        let mut remaining = state.devices.clone();
        remaining.retain(|key, _| id.is_some_and(|id| key != id));
        loop {
            let before = remaining.len();
            let remaining_ids: BTreeSet<_> = remaining.keys().cloned().collect();
            remaining.retain(|_, device| {
                device
                    .issuer
                    .as_ref()
                    .is_none_or(|id| remaining_ids.contains(id))
            });
            if remaining.len() == before {
                break;
            }
        }
        let mut invitations = state.invitations.clone();
        invitations.retain(|_, invite| {
            id.is_some()
                && invite
                    .issuer
                    .as_ref()
                    .is_none_or(|id| remaining.contains_key(id))
        });
        if remaining.len() == state.devices.len() && invitations.len() == state.invitations.len() {
            return Ok(Vec::new());
        }
        self.save(&remaining, &invitations)?;
        state.invitations = invitations;
        let mut ids = Vec::new();
        state
            .challenges
            .retain(|_, c| remaining.contains_key(&c.device_id));
        for (key, device) in &state.devices {
            if !remaining.contains_key(key) {
                for session in device.sessions.iter().filter_map(Weak::upgrade) {
                    session.revoke();
                }
                ids.extend_from_slice(&device.relay_ids);
            }
        }
        state.devices = remaining;
        Ok(ids)
    }

    pub(crate) fn challenge(
        &self,
        listener: &Arc<Pairing>,
        access: Access,
        id: String,
    ) -> Result<String, StatusCode> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        state.issuer_expiry(Some(&id), now_seconds()?)?;
        let now = Instant::now();
        let listener = Arc::downgrade(listener);
        state.challenges.retain(|_, c| {
            c.until > now
                && c.listener.strong_count() > 0
                && (!c.listener.ptr_eq(&listener) || c.access == access)
        });
        if state.challenges.len() >= CAPACITY
            || state
                .challenges
                .values()
                .filter(|c| c.device_id == id)
                .count()
                >= 8
        {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let nonce = crate::random_secret().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        state.challenges.insert(
            nonce.clone(),
            Challenge {
                device_id: id,
                listener,
                access,
                until: now + TTL,
            },
        );
        Ok(nonce)
    }

    // Caller holds the session store and sharing epoch. Keep the registry locked
    // from proof verification through relay issuance and session registration.
    pub(crate) fn authorize(
        &self,
        server: &AccessState,
        access: Access,
        proof: Proof<'_>,
        session: &Arc<SessionEntry>,
    ) -> Result<Grant, StatusCode> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let now = now_seconds()?;
        let enrolling = !matches!(proof, Proof::Renew(_));
        let mut redeemed = None;
        let (id, mut device, easy_tier) = match proof {
            Proof::Invite { ticket, key, name } => {
                let invite_id = invitation_id(ticket).ok_or(StatusCode::UNAUTHORIZED)?;
                let invite = state
                    .invitations
                    .get(&invite_id)
                    .ok_or(StatusCode::UNAUTHORIZED)?;
                let expires_at = state.invitation_expiry(invite, now)?;
                let (id, _) = public_key(key).ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
                if state.devices.contains_key(&id) || state.devices.len() >= CAPACITY {
                    return Err(StatusCode::CONFLICT);
                }
                redeemed = Some(invite_id);
                (
                    id,
                    Device {
                        public_key: key.to_owned(),
                        device_name: name.to_owned(),
                        issued_at: now,
                        issuer: invite.issuer.clone(),
                        expires_at,
                        invited: true,
                        relay_ids: Vec::new(),
                        sessions: Vec::new(),
                    },
                    false,
                )
            }
            Proof::Enroll {
                key,
                name,
                easy_tier,
            } => {
                let (id, _) = public_key(key).ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
                let previous = state.devices.get(&id);
                if previous.is_some_and(|device| device.invited)
                    || (previous.is_none() && state.devices.len() >= CAPACITY)
                {
                    return Err(StatusCode::CONFLICT);
                }
                let device = Device {
                    public_key: key.to_owned(),
                    device_name: name.to_owned(),
                    issued_at: now,
                    issuer: None,
                    expires_at: None,
                    invited: false,
                    relay_ids: previous.map(|d| d.relay_ids.clone()).unwrap_or_default(),
                    sessions: Vec::new(),
                };
                (id, device, easy_tier)
            }
            Proof::Renew(request) => {
                let challenge = state
                    .challenges
                    .remove(&request.challenge)
                    .ok_or(StatusCode::UNAUTHORIZED)?;
                if challenge.until <= Instant::now()
                    || challenge.access != access
                    || challenge.device_id != request.device_id
                    || !challenge.listener.ptr_eq(&Arc::downgrade(&server.pairing))
                {
                    return Err(StatusCode::UNAUTHORIZED);
                }
                state.issuer_expiry(Some(&request.device_id), now)?;
                let device = state
                    .devices
                    .get(&request.device_id)
                    .ok_or(StatusCode::UNAUTHORIZED)?;
                let (_, key) = public_key(&device.public_key).ok_or(StatusCode::UNAUTHORIZED)?;
                let bytes = HEXLOWER
                    .decode(request.signature.as_bytes())
                    .map_err(|_| StatusCode::UNAUTHORIZED)?;
                let signature =
                    Signature::from_slice(&bytes).map_err(|_| StatusCode::UNAUTHORIZED)?;
                let message = format!(
                    "workrpi-device-v1\n{}\n{}\n{}\n{}",
                    server.node_id,
                    request.device_id,
                    request.challenge,
                    u8::from(request.easy_tier)
                );
                key.verify_strict(message.as_bytes(), &signature)
                    .map_err(|_| StatusCode::UNAUTHORIZED)?;
                (request.device_id.clone(), device.clone(), request.easy_tier)
            }
        };
        let relay = if easy_tier && !device.invited {
            server.pairing.issue_relay(Some(&device.device_name))
        } else {
            None
        };
        if let Some(profile) = &relay {
            let relay_id = profile["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
            if !device.relay_ids.iter().any(|known| known == relay_id) {
                device.relay_ids.push(relay_id.to_owned());
            }
        }
        // Reconnects rotate the cookie. Otherwise switching networks can exhaust
        // the shared login quota before the old cookies expire.
        session.bind_device(id.clone(), device.invited, device.expires_at);
        device.sessions = vec![Arc::downgrade(session)];
        let previous = state.devices.insert(id.clone(), device);
        let redeemed =
            redeemed.and_then(|id| state.invitations.remove(&id).map(|invite| (id, invite)));
        if (enrolling || relay.is_some()) && self.save(&state.devices, &state.invitations).is_err()
        {
            if let Some((id, invite)) = redeemed {
                state.invitations.insert(id, invite);
            }
            if let Some(previous) = previous {
                state.devices.insert(id, previous);
            } else {
                state.devices.remove(&id);
            }
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        if let Some(previous) = previous {
            for old in previous.sessions.into_iter().filter_map(|s| s.upgrade()) {
                old.revoke();
            }
        }
        Ok(Grant { id, relay })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Security, SharingControl};
    use ed25519_dalek::{Signer, SigningKey};

    fn server() -> AccessState {
        AccessState {
            security: Security::new("test", vec![], "node").unwrap(),
            shutdown: tokio::sync::watch::channel(false).1,
            node_id: "node".into(),
            sharing: SharingControl::new(true),
            pairing: Arc::new(Pairing::new("node".into())),
        }
    }

    fn session(access: Access) -> Arc<SessionEntry> {
        Arc::new(SessionEntry::new(
            "test-cookie",
            Instant::now() + TTL,
            access,
        ))
    }

    fn enroll(registry: &DeviceRegistry, server: &AccessState, key: &SigningKey) -> String {
        let access = server.sharing.snapshot();
        let key = crate::hex(key.verifying_key().as_bytes());
        registry
            .authorize(
                server,
                access,
                Proof::Enroll {
                    key: &key,
                    name: "Phone",
                    easy_tier: true,
                },
                &session(access),
            )
            .unwrap()
            .id
    }

    fn request(
        registry: &DeviceRegistry,
        server: &AccessState,
        id: &str,
        key: &SigningKey,
    ) -> Renewal {
        let challenge = registry
            .challenge(&server.pairing, server.sharing.snapshot(), id.into())
            .unwrap();
        let message = format!("workrpi-device-v1\nnode\n{id}\n{challenge}\n1");
        Renewal {
            device_id: id.into(),
            challenge,
            signature: crate::hex(&key.sign(message.as_bytes()).to_bytes()),
            easy_tier: true,
        }
    }

    #[test]
    fn invitations_persist_cap_descendants_and_revoke_the_entire_branch() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = crate::InvitationEndpoint {
            address: "https://node.test".into(),
            certificate_sha256: "d".repeat(64),
            bridge: crate::InvitationBridge {
                url: "wss://bridge.test/workrpi".into(),
                channel: "b".repeat(64),
            },
        };
        let server = server();
        let access = server.sharing.snapshot();
        let create = |registry: &DeviceRegistry, issuer: Option<&str>, seconds| {
            let response = registry
                .manage_invitations(
                    &endpoint,
                    "node",
                    issuer,
                    InvitationRequest::Create {
                        invite_seconds: None,
                        access_seconds: seconds,
                    },
                )
                .unwrap();
            let encoded = response["link"]
                .as_str()
                .unwrap()
                .strip_prefix("workrpi://pair#")
                .unwrap();
            let payload: Value = serde_json::from_slice(
                &data_encoding::BASE64URL_NOPAD
                    .decode(encoded.as_bytes())
                    .unwrap(),
            )
            .unwrap();
            assert_ne!(payload["bridge"]["channel"], endpoint.bridge.channel);
            assert_eq!(payload["expiresAt"], response["inviteExpiresAt"]);
            (
                response["id"].as_str().unwrap().to_owned(),
                payload["ticket"].as_str().unwrap().to_owned(),
            )
        };
        let redeem = |registry: &DeviceRegistry, ticket: &str, seed| {
            let key = crate::hex(
                SigningKey::from_bytes(&[seed; 32])
                    .verifying_key()
                    .as_bytes(),
            );
            let session = session(access);
            registry
                .authorize(
                    &server,
                    access,
                    Proof::Invite {
                        ticket,
                        key: &key,
                        name: "Invited phone",
                    },
                    &session,
                )
                .map(|grant| (grant.id, session))
        };
        let registry = DeviceRegistry::open(dir.path()).unwrap();
        let (_, first_ticket) = create(&registry, None, Some(3_600));
        let snapshot = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(!snapshot.contains(&first_ticket));
        assert_eq!(registry.invitation_channels().len(), 1);
        drop(registry);
        let registry = DeviceRegistry::open(dir.path()).unwrap();
        assert_eq!(registry.invitation_channels().len(), 1);
        let (a, a_session) = redeem(&registry, &first_ticket, 42).unwrap();
        assert_eq!(
            redeem(&registry, &first_ticket, 43).err(),
            Some(StatusCode::UNAUTHORIZED)
        );
        let (_, next_ticket) = create(&registry, Some(&a), None);
        let (b, b_session) = redeem(&registry, &next_ticket, 43).unwrap();
        let (pending_id, pending_ticket) = create(&registry, Some(&b), Some(7_200));
        let unrelated = enroll(&registry, &server, &SigningKey::from_bytes(&[44; 32]));
        assert_eq!(
            registry.manage_invitations(
                &endpoint,
                "node",
                Some(&unrelated),
                InvitationRequest::RevokeInvite {
                    id: pending_id.clone()
                }
            ),
            Err(StatusCode::NOT_FOUND)
        );
        assert_eq!(
            registry.manage_invitations(
                &endpoint,
                "node",
                Some(&unrelated),
                InvitationRequest::RevokeDevice { id: a.clone() }
            ),
            Err(StatusCode::NOT_FOUND)
        );
        {
            let state = registry.state.lock().unwrap();
            assert!(state.devices[&a].expires_at.is_some());
            assert_eq!(state.devices[&b].expires_at, state.devices[&a].expires_at);
            assert_eq!(
                state.invitations[&pending_id].expires_at,
                state.devices[&a].expires_at
            );
        }
        assert!(a_session.is_live() && b_session.is_live());
        registry.revoke_device(&a).unwrap();
        assert!(!a_session.is_live() && !b_session.is_live());
        assert_eq!(
            redeem(&registry, &pending_ticket, 45).err(),
            Some(StatusCode::UNAUTHORIZED)
        );
        assert!(registry.challenge(&server.pairing, access, b).is_err());
        assert_eq!(registry.devices(None).unwrap()[0]["id"], unrelated);
    }

    #[test]
    fn reopening_preserves_only_public_metadata_and_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let registry = DeviceRegistry::open(dir.path()).unwrap();
        assert!(Arc::ptr_eq(
            &registry,
            &DeviceRegistry::open(dir.path()).unwrap()
        ));
        let state = server();
        let key = SigningKey::from_bytes(&[17; 32]);
        state.pairing.set_relay_issuer(Arc::new(|| {
            Some(json!({"id":"relay", "credential":"not-on-disk"}))
        }));
        let id = enroll(&registry, &state, &key);
        let pending = request(&registry, &state, &id, &key);
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved,
            json!({(id.clone()):{
                "publicKey":crate::hex(key.verifying_key().as_bytes()), "deviceName":"Phone",
                "issuedAt":registry.devices(None).unwrap()[0]["issuedAt"], "relayIds":["relay"]
            }})
        );
        drop(registry);
        let registry = DeviceRegistry::open(dir.path()).unwrap();
        let access = state.sharing.snapshot();
        assert!(registry
            .authorize(&state, access, Proof::Renew(&pending), &session(access))
            .is_err());
        let fresh = request(&registry, &state, &id, &key);
        assert!(registry
            .authorize(&state, access, Proof::Renew(&fresh), &session(access))
            .is_ok());
        assert_eq!(registry.relay_ids(&id), ["relay"]);
        assert_eq!(registry.devices(Some(&id)).unwrap(), json!([]));
        drop(registry);
        assert_eq!(
            DeviceRegistry::open(dir.path())
                .unwrap()
                .devices(None)
                .unwrap(),
            json!([])
        );
        fs::write(&path, b"broken").unwrap();
        assert!(DeviceRegistry::open(dir.path()).is_err());
        assert_eq!(fs::read(path).unwrap(), b"broken");
    }

    #[test]
    fn challenges_are_bounded_expire_and_bind_to_listener_and_node() {
        let dir = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::open(dir.path()).unwrap();
        let mut node = server();
        let key = SigningKey::from_bytes(&[35; 32]);
        let id = enroll(&registry, &node, &key);
        let access = node.sharing.snapshot();
        let rejected = |server: &AccessState, req: &Renewal| {
            assert_eq!(
                registry
                    .authorize(server, access, Proof::Renew(req), &session(access))
                    .err(),
                Some(StatusCode::UNAUTHORIZED)
            );
        };
        let expired = request(&registry, &node, &id, &key);
        registry
            .state
            .lock()
            .unwrap()
            .challenges
            .get_mut(&expired.challenge)
            .unwrap()
            .until = Instant::now();
        rejected(&node, &expired);
        rejected(&server(), &request(&registry, &node, &id, &key));
        let wrong_node = request(&registry, &node, &id, &key);
        node.node_id = "other".into();
        rejected(&node, &wrong_node);
        node.node_id = "node".into();
        let mut wrong_case = request(&registry, &node, &id, &key);
        wrong_case.signature.make_ascii_uppercase();
        rejected(&node, &wrong_case);
        for _ in 0..8 {
            registry
                .challenge(&node.pairing, access, id.clone())
                .unwrap();
        }
        assert_eq!(
            registry.challenge(&node.pairing, access, id.clone()),
            Err(StatusCode::TOO_MANY_REQUESTS)
        );
        node.sharing.revoke_access();
        assert!(registry
            .challenge(&node.pairing, node.sharing.snapshot(), id)
            .is_ok());
    }

    #[test]
    fn revoke_waits_for_inflight_relay_and_collects_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::open(dir.path()).unwrap();
        let node = server();
        let key = SigningKey::from_bytes(&[56; 32]);
        let id = enroll(&registry, &node, &key);
        let signed = request(&registry, &node, &id, &key);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let issuer = barrier.clone();
        node.pairing.set_relay_issuer(Arc::new(move || {
            issuer.wait();
            issuer.wait();
            Some(json!({"id":"last-relay"}))
        }));
        let access = node.sharing.snapshot();
        let entry = session(access);
        std::thread::scope(|scope| {
            let renew =
                scope.spawn(|| registry.authorize(&node, access, Proof::Renew(&signed), &entry));
            barrier.wait();
            let revoke = scope.spawn(|| registry.revoke_device(&id));
            barrier.wait();
            assert!(renew.join().unwrap().is_ok());
            assert_eq!(revoke.join().unwrap().unwrap(), ["last-relay"]);
        });
        assert!(registry.relay_ids(&id).is_empty());
        assert!(registry.challenge(&node.pairing, access, id).is_err());
    }
}
