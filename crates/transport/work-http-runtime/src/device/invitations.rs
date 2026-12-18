use super::{DeviceRegistry, State, CAPACITY};
use axum::http::StatusCode;
use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

// Each pending invitation needs its own temporary bridge registration.
const MAX_PENDING: usize = 8;
const MAX_TIMESTAMP: u64 = 253_402_300_799;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Invitation {
    pub(super) issuer: Option<String>,
    pub(super) expires_at: Option<u64>,
    pub(super) access_seconds: Option<u64>,
    pub(super) channel: String,
}

#[derive(Clone, Serialize)]
pub struct InvitationBridge {
    pub url: String,
    pub channel: String,
}

pub struct InvitationEndpoint {
    pub address: String,
    pub certificate_sha256: String,
    pub bridge: InvitationBridge,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InvitationDurations {
    #[serde(deserialize_with = "explicit_duration")]
    pub invite_seconds: Option<u64>,
    #[serde(deserialize_with = "explicit_duration")]
    pub access_seconds: Option<u64>,
}

fn explicit_duration<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    Option::deserialize(d)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum InvitationRequest {
    List,
    Create {
        #[serde(rename = "inviteSeconds", deserialize_with = "explicit_duration")]
        invite_seconds: Option<u64>,
        #[serde(rename = "accessSeconds", deserialize_with = "explicit_duration")]
        access_seconds: Option<u64>,
    },
    RevokeInvite {
        id: String,
    },
    RevokeDevice {
        id: String,
    },
}

pub(super) fn now_seconds() -> Result<u64, StatusCode> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn ceiling(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(a), Some(b)) => Some(a.min(b)),
        _ => left.or(right),
    }
}

fn deadline(seconds: Option<u64>, now: u64) -> Result<Option<u64>, StatusCode> {
    seconds
        .map(|seconds| {
            now.checked_add(seconds)
                .filter(|expiry| seconds > 0 && *expiry <= MAX_TIMESTAMP)
                .ok_or(StatusCode::UNPROCESSABLE_ENTITY)
        })
        .transpose()
}

pub(super) fn invitation_id(ticket: &str) -> Option<String> {
    if ticket.len() != 64
        || !ticket
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    Some(crate::hex(&Sha256::digest(ticket.as_bytes())))
}

impl State {
    pub(super) fn issuer_expiry(
        &self,
        id: Option<&str>,
        now: u64,
    ) -> Result<Option<u64>, StatusCode> {
        match id {
            Some(id) => self
                .devices
                .get(id)
                .filter(|device| device.expires_at.is_none_or(|expiry| expiry > now))
                .map(|device| device.expires_at)
                .ok_or(StatusCode::UNAUTHORIZED),
            None => Ok(None),
        }
    }

    pub(super) fn invitation_expiry(
        &self,
        invite: &Invitation,
        now: u64,
    ) -> Result<Option<u64>, StatusCode> {
        if invite.expires_at.is_some_and(|expiry| expiry <= now) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let issuer = self.issuer_expiry(invite.issuer.as_deref(), now)?;
        let requested = invite
            .access_seconds
            .map(|seconds| now.saturating_add(seconds).min(MAX_TIMESTAMP));
        Ok(ceiling(requested, issuer))
    }
}

impl DeviceRegistry {
    pub fn invitation_channels(&self) -> Vec<String> {
        let (Ok(state), Ok(now)) = (self.state.lock(), now_seconds()) else {
            return Vec::new();
        };
        state
            .invitations
            .values()
            .filter(|invite| state.invitation_expiry(invite, now).is_ok())
            .map(|invite| invite.channel.clone())
            .collect()
    }

    pub(crate) fn manage_invitations(
        &self,
        endpoint: &InvitationEndpoint,
        node_id: &str,
        issuer: Option<&str>,
        request: InvitationRequest,
    ) -> Result<Value, StatusCode> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let now = now_seconds()?;
        let issuer_expiry = state.issuer_expiry(issuer, now)?;
        match request {
            InvitationRequest::List => {
                let invitations: Vec<_> = state.invitations.iter()
                    .filter(|(_, invite)| (issuer.is_none() || invite.issuer.as_deref() == issuer)
                        && state.invitation_expiry(invite, now).is_ok())
                    .map(|(id, invite)| json!({"id":id,"inviteExpiresAt":invite.expires_at,"accessSeconds":invite.access_seconds}))
                    .collect();
                let devices: Vec<_> = state.devices.iter()
                    .filter(|(_, device)| device.invited && (issuer.is_none() || device.issuer.as_deref() == issuer))
                    .map(|(id, device)| json!({"id":id,"deviceName":device.device_name,"expiresAt":device.expires_at}))
                    .collect();
                Ok(
                    json!({"accessExpiresAt":issuer_expiry,"invitations":invitations,"devices":devices}),
                )
            }
            InvitationRequest::Create {
                invite_seconds,
                access_seconds,
            } => {
                let expires_at = ceiling(deadline(invite_seconds, now)?, issuer_expiry);
                let access_seconds = ceiling(deadline(access_seconds, now)?, issuer_expiry)
                    .map(|expiry| expiry - now);
                let mut invites = state.invitations.clone();
                invites.retain(|_, invite| state.invitation_expiry(invite, now).is_ok());
                if invites.len() >= MAX_PENDING || state.devices.len() >= CAPACITY {
                    return Err(StatusCode::CONFLICT);
                }
                let random =
                    || crate::random_secret().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
                let ticket = random()?;
                let id = invitation_id(&ticket).ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
                let channel = random()?;
                let payload = json!({
                    "v":1, "type":"workrpi-invitation", "address":endpoint.address,
                    "nodeId":node_id, "certSha256":endpoint.certificate_sha256, "ticket":ticket,
                    "expiresAt":expires_at, "bridge":{"url":endpoint.bridge.url,"channel":channel}
                });
                let link = format!(
                    "workrpi://pair#{}",
                    BASE64URL_NOPAD.encode(payload.to_string().as_bytes())
                );
                invites.insert(
                    id.clone(),
                    Invitation {
                        issuer: issuer.map(str::to_owned),
                        expires_at,
                        access_seconds,
                        channel,
                    },
                );
                self.save(&state.devices, &invites)
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                state.invitations = invites;
                Ok(json!({"link":link,"id":id,"inviteExpiresAt":expires_at}))
            }
            InvitationRequest::RevokeInvite { id } => {
                let Some(invite) = state.invitations.get(&id) else {
                    return Err(StatusCode::NOT_FOUND);
                };
                if issuer.is_some() && invite.issuer.as_deref() != issuer {
                    return Err(StatusCode::NOT_FOUND);
                }
                let mut invites = state.invitations.clone();
                invites.remove(&id);
                self.save(&state.devices, &invites)
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                state.invitations = invites;
                Ok(json!({}))
            }
            InvitationRequest::RevokeDevice { id } => {
                let Some(device) = state.devices.get(&id) else {
                    return Err(StatusCode::NOT_FOUND);
                };
                if !device.invited || (issuer.is_some() && device.issuer.as_deref() != issuer) {
                    return Err(StatusCode::NOT_FOUND);
                }
                self.revoke_locked(&mut state, Some(&id))
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                Ok(json!({}))
            }
        }
    }
}
