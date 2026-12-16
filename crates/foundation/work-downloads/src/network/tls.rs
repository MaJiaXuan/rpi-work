use rustls::pki_types::{CertificateDer, pem::PemObject};
use std::{fs::File, io::Read, path::Path};

const MAX_BUNDLE: u64 = 4 * 1024 * 1024;
const UNREADABLE: &str = "RPI_CA_BUNDLE_FILE cannot be read";
const INVALID: &str = "RPI_CA_BUNDLE_FILE must contain valid PEM certificates";

fn root(der: &CertificateDer<'_>) -> Result<reqwest::Certificate, &'static str> {
    // reqwest defers DER validation until build(). Check each anchor separately
    // so one obsolete system certificate cannot disable all downloads.
    rustls::RootCertStore::empty()
        .add(der.as_ref().into())
        .map_err(|_| INVALID)?;
    reqwest::Certificate::from_der(der.as_ref()).map_err(|_| INVALID)
}

fn bundle(path: &Path) -> Result<Vec<reqwest::Certificate>, &'static str> {
    if !path.is_absolute() {
        return Err("RPI_CA_BUNDLE_FILE requires an absolute path");
    }
    if !path.is_file() {
        return Err(UNREADABLE);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_BUNDLE + 1).read_to_end(&mut bytes))
        .map_err(|_| UNREADABLE)?;
    if bytes.len() as u64 > MAX_BUNDLE {
        return Err("RPI_CA_BUNDLE_FILE exceeds 4 MiB");
    }
    let certs = CertificateDer::pem_slice_iter(&bytes)
        .map(|der| root(&der.map_err(|_| INVALID)?))
        .collect::<Result<Vec<_>, _>>()?;
    if certs.is_empty() {
        return Err(INVALID);
    }
    Ok(certs)
}

pub(super) fn configure(
    mut builder: reqwest::ClientBuilder,
) -> Result<reqwest::ClientBuilder, &'static str> {
    // Keep reqwest's bundled WebPKI roots. Adding platform roots here instead
    // of a reqwest feature scopes trust changes to download clients.
    if let Some(path) = std::env::var_os("RPI_CA_BUNDLE_FILE") {
        for cert in bundle(Path::new(&path))? {
            builder = builder.add_root_certificate(cert);
        }
    }
    for der in rustls_native_certs::load_native_certs().certs {
        if let Ok(cert) = root(&der) {
            builder = builder.add_root_certificate(cert);
        }
    }
    Ok(builder)
}
