use super::NetworkSettings;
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

fn bundle(path: &Path) -> Result<Vec<CertificateDer<'static>>, &'static str> {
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
        .map(|der| der.map_err(|_| INVALID))
        .collect::<Result<Vec<_>, _>>()?;
    if certs.is_empty() {
        return Err(INVALID);
    }
    Ok(certs)
}

/// A process-enforced policy cannot be weakened by desktop settings.
pub fn environment_exclusive() -> Result<bool, &'static str> {
    match std::env::var_os("RPI_WORK_TLS_TRUST") {
        None => Ok(false),
        Some(mode) if mode == "exclusive" => Ok(true),
        Some(_) => Err("Invalid RPI_WORK_TLS_TRUST. Set it to exclusive or unset it."),
    }
}

pub fn exclusive(settings: Option<&NetworkSettings>) -> Result<bool, &'static str> {
    Ok(environment_exclusive()? || settings.is_some_and(NetworkSettings::strict_security_mode))
}

pub fn validate_bundle(path: &Path) -> Result<(), &'static str> {
    strict_roots(path).map(drop)
}

fn strict_roots(path: &Path) -> Result<rustls::RootCertStore, &'static str> {
    let mut roots = rustls::RootCertStore::empty();
    for cert in bundle(path)? {
        roots.add(cert).map_err(|_| INVALID)?;
    }
    Ok(roots)
}

pub const EXTERNAL_DOWNLOAD: &str =
    "Download blocked. The external installer cannot enforce exclusive CA trust.";
pub const REJECTED: &str = "Connection refused. The server certificate failed verification. Possible HTTPS interception or certificate misconfiguration.";

/// External downloaders have their own trust stores. Forwarding SSL_CERT_FILE
/// cannot guarantee they will ignore the platform or their embedded roots.
pub fn allow_external_download(settings: Option<&NetworkSettings>) -> Result<(), &'static str> {
    if exclusive(settings)? {
        Err(EXTERNAL_DOWNLOAD)
    } else {
        Ok(())
    }
}

pub(super) fn configure(
    settings: Option<&NetworkSettings>,
    mut builder: reqwest::ClientBuilder,
) -> Result<reqwest::ClientBuilder, &'static str> {
    let path = std::env::var_os("RPI_CA_BUNDLE_FILE");
    if exclusive(settings)? {
        let selected = settings
            .map(NetworkSettings::ca_bundle_file)
            .filter(|p| !p.is_empty());
        let bundle_path = if environment_exclusive()? {
            path.as_deref().map(Path::new)
        } else {
            selected
                .map(Path::new)
                .or_else(|| path.as_deref().map(Path::new))
        };
        let roots =
            strict_roots(bundle_path.ok_or("Exclusive TLS trust requires RPI_CA_BUNDLE_FILE")?)?;
        // Replace even a caller-supplied verifier or additional roots. Never
        // consult SSL_CERT_FILE, SSL_CERT_DIR, the OS or the WebPKI root list.
        let config = rustls::ClientConfig::builder_with_provider(
            rustls::crypto::ring::default_provider().into(),
        )
        .with_safe_default_protocol_versions()
        .map_err(|_| "Cannot initialize exclusive TLS trust")?
        .with_root_certificates(roots)
        .with_no_client_auth();
        return Ok(builder
            .https_only(true)
            .tls_built_in_root_certs(false)
            .use_preconfigured_tls(config));
    }
    if let Some(path) = path {
        for cert in bundle(Path::new(&path))? {
            builder = builder.add_root_certificate(root(&cert)?);
        }
    }
    for der in rustls_native_certs::load_native_certs().certs {
        if let Ok(cert) = root(&der) {
            builder = builder.add_root_certificate(cert);
        }
    }
    Ok(builder)
}

/// Find a TLS failure without exposing URLs, credentials or certificate data.
pub fn failure(error: &reqwest::Error) -> Option<&rustls::Error> {
    let mut cause: &(dyn std::error::Error + 'static) = error;
    loop {
        if let Some(tls) = cause.downcast_ref::<rustls::Error>() {
            return Some(tls);
        }
        // io::Error::source skips the wrapped error itself.
        cause = cause
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
            .map(|inner| inner as &dyn std::error::Error)
            .or_else(|| cause.source())?;
    }
}

pub fn certificate_rejected(error: &reqwest::Error) -> bool {
    matches!(
        failure(error),
        Some(rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented)
    )
}
