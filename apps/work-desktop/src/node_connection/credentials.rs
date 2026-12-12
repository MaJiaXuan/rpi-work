//! Node passwords live in the operating system's credential store.

use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use serde_json::json;
use zeroize::Zeroizing;

pub(super) struct Saved {
    pub(super) node_id: String,
    pub(super) value: Zeroizing<String>,
}

pub(super) const SUPPORTED: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux"
));

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const SERVICE: &str = "com.pirust.rpiwork.node-password";

// Only the desktop UI thread promotes verified credentials to the session cache.
// Background prefill and submit share one lookup, including a missing or denied entry.
thread_local! {
    static VERIFIED: RefCell<HashMap<String, Arc<Lookup>>> = RefCell::default();
}

pub(super) struct Lookup {
    address: String,
    saved: OnceLock<Option<Saved>>,
}

impl Lookup {
    pub(super) fn for_address(address: &str) -> Arc<Self> {
        VERIFIED
            .with_borrow(|entries| entries.get(address).cloned())
            .unwrap_or_else(|| {
                Arc::new(Self {
                    address: address.to_owned(),
                    saved: OnceLock::new(),
                })
            })
    }

    pub(super) fn matches(&self, address: &str) -> bool {
        self.address == address
    }

    pub(super) fn read(&self) -> Option<&Saved> {
        self.read_with(read_entry)
    }

    fn read_with(&self, read: impl FnOnce(&str) -> Option<String>) -> Option<&Saved> {
        self.saved
            .get_or_init(|| {
                let payload = Zeroizing::new(read(&self.address)?);
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Entry {
                    node_id: String,
                    value: String,
                }
                let Entry { node_id, value } = serde_json::from_str(&payload).ok()?;
                let value = Zeroizing::new(value);
                (!node_id.is_empty() && !value.is_empty()).then_some(Saved { node_id, value })
            })
            .as_ref()
    }

    pub(super) fn remember(address: &str, node_id: &str, value: &str) {
        let saved = Saved {
            node_id: node_id.to_owned(),
            value: Zeroizing::new(value.to_owned()),
        };
        let lookup = Self {
            address: address.to_owned(),
            saved: OnceLock::from(Some(saved)),
        };
        VERIFIED.with_borrow_mut(|entries| {
            entries.insert(address.to_owned(), Arc::new(lookup));
        });
    }

    pub(super) fn invalidate(address: &str) {
        VERIFIED.with_borrow_mut(|entries| {
            entries.remove(address);
        });
    }
}

pub(super) fn save(address: &str, node_id: &str, value: &str) -> Result<(), ()> {
    let payload = json!({ "nodeId": node_id, "value": value }).to_string();
    save_entry(address, &payload)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn read_entry(address: &str) -> Option<String> {
    keyring::Entry::new(SERVICE, address)
        .ok()?
        .get_password()
        .ok()
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn save_entry(address: &str, payload: &str) -> Result<(), ()> {
    keyring::Entry::new(SERVICE, address)
        .and_then(|entry| entry.set_password(payload))
        .map_err(|_| ())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(super) fn forget(address: &str) -> Result<(), ()> {
    match keyring::Entry::new(SERVICE, address).and_then(|entry| entry.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(()),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn read_entry(_: &str) -> Option<String> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn save_entry(_: &str, _: &str) -> Result<(), ()> {
    Err(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub(super) fn forget(_: &str) -> Result<(), ()> {
    Err(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefill_and_submit_share_one_lookup_even_if_denied() {
        let lookup = Lookup::for_address("https://missing.test");
        assert!(lookup.read_with(|_| None).is_none());
        assert!(lookup.read_with(|_| panic!("duplicate read")).is_none());
        let lookup = Lookup::for_address("https://saved.test");
        let submit = lookup.clone();
        assert!(
            lookup
                .read_with(|_| Some(json!({"nodeId":"a", "value":"fixture"}).to_string()))
                .is_some()
        );
        assert_eq!(
            submit
                .read_with(|_| panic!("duplicate read"))
                .unwrap()
                .node_id,
            "a"
        );
    }

    #[test]
    fn verified_credentials_are_address_scoped_and_can_be_invalidated() {
        let address = "https://verified.test";
        Lookup::remember(address, "a", "fixture");
        let cached = Lookup::for_address(address);
        assert_eq!(
            cached
                .read_with(|_| panic!("unexpected keychain read"))
                .unwrap()
                .node_id,
            "a"
        );
        assert!(
            Lookup::for_address("https://other.test")
                .read_with(|_| None)
                .is_none()
        );
        Lookup::invalidate(address);
        assert!(Lookup::for_address(address).read_with(|_| None).is_none());
    }
}
