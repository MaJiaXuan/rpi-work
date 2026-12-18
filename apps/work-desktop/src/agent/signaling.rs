//! Desktop signaling settings live in the operating system credential store.
use serde_json::json;
use work_host::http::PrivatePairingServer;
use zeroize::Zeroizing;

const SERVICE: &str = "com.pirust.rpiwork.signaling";
const ACCOUNT: &str = "private-pairing";

pub(crate) fn load() -> Result<Option<PrivatePairingServer>, String> {
    let entry = keyring::Entry::new(SERVICE, ACCOUNT).map_err(|_| read_error())?;
    let payload = match entry.get_password() {
        Ok(payload) => Zeroizing::new(payload),
        Err(keyring::Error::NoEntry) => return Ok(None),
        Err(_) => return Err(read_error()),
    };
    let (endpoint, key): (&str, &str) = serde_json::from_str(&payload).map_err(|_| read_error())?;
    PrivatePairingServer::new(endpoint, key)
        .map(Some)
        .map_err(|_| read_error())
}

pub(crate) fn save(server: Option<&PrivatePairingServer>) -> Result<(), ()> {
    let entry = keyring::Entry::new(SERVICE, ACCOUNT).map_err(|_| ())?;
    if let Some(server) = server {
        let payload = Zeroizing::new(json!([server.endpoint(), server.access_key()]).to_string());
        return entry.set_password(&payload).map_err(|_| ());
    }
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(()),
    }
}

fn read_error() -> String {
    "无法从系统凭据库读取私有信令设置".into()
}
