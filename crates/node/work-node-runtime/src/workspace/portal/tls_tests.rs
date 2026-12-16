use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;

fn authority() -> (rcgen::Certificate, KeyPair) {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    (params.self_signed(&key).unwrap(), key)
}

fn pem(cert: &rcgen::Certificate) -> String {
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        STANDARD.encode(cert.der())
    )
}

async fn server(ca: &rcgen::Certificate, signer: &KeyPair, name: &str) -> u16 {
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec![name.to_owned()])
        .unwrap()
        .signed_by(&key, ca, signer)
        .unwrap();
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
    let acceptor = TlsAcceptor::from(std::sync::Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        if let Ok(mut stream) = acceptor.accept(socket).await {
            let mut request = [0; 1024];
            let mut used = 0;
            while !request[..used].ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut request[used..]).await.unwrap();
                assert!(n > 0);
                used += n;
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
            stream.shutdown().await.unwrap();
        }
    });
    port
}

// Run each client in a fresh process so neither trust settings nor proxy
// overrides can leak to other tests. No changes to the OS trust store.
#[tokio::test]
async fn portal_tls() {
    if let Ok(case) = std::env::var("WORK_TEST_PORTAL_TLS") {
        let port: u16 = std::env::var("WORK_TEST_PORTAL_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let network = NetworkSettings::direct();
        let result = client((case == "native").then_some(&network));
        let config_error = match case.as_str() {
            "missing" => Some("RPI_CA_BUNDLE_FILE cannot be read"),
            "large" => Some("RPI_CA_BUNDLE_FILE exceeds 4 MiB"),
            "invalid" | "empty" => Some("RPI_CA_BUNDLE_FILE must contain valid PEM certificates"),
            _ => None,
        };
        if let Some(expected) = config_error {
            let Err(WorkspaceError::Local(LocalError::PortalUnavailable(reason))) = result else {
                panic!("expected a configuration error")
            };
            assert_eq!(reason, expected);
            return;
        }
        let request = result
            .unwrap()
            .get(format!("https://127.0.0.1:{port}/private?token=secret"));
        let response = fetch::<Value>(request).await;
        match case.as_str() {
            "untrusted" | "wrong-name" => assert!(
                matches!(
                    response,
                    Err(WorkspaceError::Local(LocalError::PortalUnavailable(
                        CERTIFICATE_ERROR
                    )))
                ),
                "{response:?}"
            ),
            "native" | "bundle" => assert_eq!(response.unwrap(), json!({})),
            _ => panic!("unexpected TLS test case"),
        }
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let (ca, signer) = authority();
    let bundle = dir.path().join("private.pem");
    let invalid = dir.path().join("secret.pem");
    std::fs::write(&bundle, pem(&authority().0) + &pem(&ca)).unwrap();
    std::fs::write(
        &invalid,
        pem(&ca) + "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("empty"), b"").unwrap();
    std::fs::File::create(dir.path().join("large"))
        .unwrap()
        .set_len(4 * 1024 * 1024 + 1)
        .unwrap();
    for case in [
        "untrusted",
        "native",
        "bundle",
        "wrong-name",
        "invalid",
        "empty",
        "large",
        "missing",
    ] {
        let name = if case == "wrong-name" {
            "elsewhere.test"
        } else {
            "127.0.0.1"
        };
        let port = server(&ca, &signer, name).await;
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("WORK_TEST_PORTAL_TLS", case)
            .env("WORK_TEST_PORTAL_PORT", port.to_string())
            .env("NO_PROXY", "*")
            .env("no_proxy", "*")
            .env_remove("SSL_CERT_DIR")
            .env("SSL_CERT_FILE", dir.path().join("missing.pem"))
            .env_remove("RPI_CA_BUNDLE_FILE");
        match case {
            "native" => command.env("SSL_CERT_FILE", &bundle),
            "bundle" | "wrong-name" => command.env("RPI_CA_BUNDLE_FILE", &bundle),
            "invalid" => command.env("RPI_CA_BUNDLE_FILE", &invalid),
            "empty" | "large" | "missing" => {
                command.env("RPI_CA_BUNDLE_FILE", dir.path().join(case))
            }
            _ => &mut command,
        };
        let output = command.output().await.unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{case}: {output:?}"
        );
    }
}
