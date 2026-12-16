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
    serve_responses(ca, signer, name, vec![b"{}".to_vec()]).await
}

async fn serve_responses(
    ca: &rcgen::Certificate,
    signer: &KeyPair,
    name: &str,
    responses: Vec<Vec<u8>>,
) -> u16 {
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
        for body in responses {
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
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                stream.write_all(&body).await.unwrap();
                stream.shutdown().await.unwrap();
            }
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
        let response = fetch::<Value>(request, None).await;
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
            .env_remove("RPI_WORK_TLS_TRUST")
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

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise each launch policy against independent local TLS endpoints"
)]
async fn exclusive_trust_rejects_platform_roots_and_fails_closed() {
    if let Ok(case) = std::env::var("WORK_TEST_EXCLUSIVE_TLS") {
        return check_exclusive(&case).await;
    }
    let dir = tempfile::tempdir().unwrap();
    let (own, key) = authority();
    let (other, other_key) = authority();
    let bundle = dir.path().join("own.pem");
    let system = dir.path().join("platform.pem");
    std::fs::write(&bundle, pem(&own)).unwrap();
    std::fs::write(&system, pem(&other)).unwrap();
    let invalid = dir.path().join("malformed.pem");
    std::fs::write(
        &invalid,
        pem(&own) + "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    for case in [
        "own",
        "system",
        "wrong-name",
        "no-file",
        "malformed",
        "typo",
        "http",
        "installer",
        "package",
        "injected",
        "saved-own",
        "saved-system",
        "saved-no-file",
    ] {
        let port = match case {
            "system" | "saved-system" | "injected" => server(&other, &other_key, "127.0.0.1").await,
            "package" => {
                let request = super::tests::request();
                let bytes = b"verified bytes".to_vec();
                let manifest = json!({"name":request.name,"version":request.version,"asset":"demo.zip","bytes":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes))});
                serve_responses(
                    &own,
                    &key,
                    "127.0.0.1",
                    vec![serde_json::to_vec(&manifest).unwrap(), bytes],
                )
                .await
            }
            "wrong-name" => server(&own, &key, "elsewhere.test").await,
            _ => server(&own, &key, "127.0.0.1").await,
        };
        let fallback = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", std::thread::current().name().unwrap()])
            .env("WORK_TEST_EXCLUSIVE_TLS", case)
            .env("RPI_WORK_TLS_TRUST", "exclusive")
            .env("RPI_CA_BUNDLE_FILE", &bundle)
            .env("SSL_CERT_FILE", &system)
            .env_remove("SSL_CERT_DIR")
            .env("NO_PROXY", "*")
            .env("no_proxy", "*")
            .env(
                "RPI_WORK_EXTENSIONS_PORTAL_URL",
                format!("https://127.0.0.1:{port}"),
            )
            .env(
                "RPI_PORTAL_URL",
                format!("https://{}", fallback.local_addr().unwrap()),
            )
            .kill_on_drop(true);
        if case.starts_with("saved-") {
            let settings = dir.path().join("settings.json");
            let ca_file = if case == "saved-no-file" {
                ""
            } else {
                bundle.to_str().unwrap()
            };
            std::fs::write(
                &settings,
                serde_json::to_vec(&json!({
                    "updateNetwork": {"strictSecurityMode":true,"caBundleFile":ca_file}
                }))
                .unwrap(),
            )
            .unwrap();
            cmd.env(work_downloads::DESKTOP_SETTINGS_ENV, settings)
                .env_remove("RPI_WORK_TLS_TRUST")
                .env_remove("RPI_CA_BUNDLE_FILE");
        }
        match case {
            "no-file" => cmd.env_remove("RPI_CA_BUNDLE_FILE"),
            "malformed" => cmd.env("RPI_CA_BUNDLE_FILE", &invalid),
            "typo" => cmd.env("RPI_WORK_TLS_TRUST", "exclusiv"),
            "http" => cmd.env(
                "RPI_WORK_EXTENSIONS_PORTAL_URL",
                format!("http://{}", fallback.local_addr().unwrap()),
            ),
            _ => &mut cmd,
        };
        let output = tokio::select! {
            _ = fallback.accept() => panic!("{case}: contacted forbidden endpoint"),
            result = tokio::time::timeout(Duration::from_secs(10),cmd.output()) => result.unwrap().unwrap(),
        };
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{case}: {output:?}"
        );
    }
}

async fn check_exclusive(case: &str) {
    let mut settings = if case.starts_with("saved-") {
        let saved = NetworkSettings::for_node().unwrap();
        assert!(saved.strict_security_mode());
        saved
    } else {
        NetworkSettings::direct()
    };
    settings
        .set_url(
            "RPI_WORK_EXTENSIONS_PORTAL_URL",
            &std::env::var("RPI_WORK_EXTENSIONS_PORTAL_URL").unwrap(),
        )
        .unwrap();
    if case == "injected" {
        let pem = std::fs::read(std::env::var_os("SSL_CERT_FILE").unwrap()).unwrap();
        let builder = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(&pem).unwrap());
        let http = settings.configure(builder).unwrap().build().unwrap();
        let url = settings
            .url_override("RPI_WORK_EXTENSIONS_PORTAL_URL")
            .unwrap();
        let err = http.get(url.clone()).send().await.unwrap_err();
        assert!(tls::certificate_rejected(&err));
        return;
    }
    if case == "package" {
        return check_package(&settings).await;
    }
    if case == "installer" {
        let request = super::tests::request();
        let path = Path::new("unused");
        let remote = Url::parse("https://example.invalid/release.json").unwrap();
        for manifest in [None, Some(&remote)] {
            assert!(matches!(
                installer(path, path, &request, manifest, None, Some(&settings)),
                Err(WorkspaceError::Local(LocalError::PortalUnavailable(
                    tls::EXTERNAL_DOWNLOAD
                )))
            ));
        }
        return;
    }
    // Also exercise headless reads with no desktop network settings.
    let response = fetch_portal::<Value>(
        "extension",
        None,
        &[],
        (case != "system").then_some(&settings),
    )
    .await;
    if matches!(case, "own" | "saved-own") {
        assert_eq!(response.unwrap(), json!({}));
        return;
    }
    let Err(WorkspaceError::Local(LocalError::PortalUnavailable(reason))) = response else {
        panic!("{case}: {response:?}")
    };
    match case {
        "system" | "wrong-name" | "saved-system" => assert_eq!(reason, tls::REJECTED),
        "no-file" | "saved-no-file" => {
            assert_eq!(reason, "Exclusive TLS trust requires RPI_CA_BUNDLE_FILE");
        }
        "malformed" => assert_eq!(
            reason,
            "RPI_CA_BUNDLE_FILE must contain valid PEM certificates"
        ),
        "typo" => assert!(reason.starts_with("Invalid RPI_WORK_TLS_TRUST")),
        "http" => assert_eq!(reason, "Exclusive TLS trust requires HTTPS"),
        _ => panic!("unexpected case"),
    }
}

async fn check_package(settings: &NetworkSettings) {
    let mut request = super::tests::request();
    request.kind = Some(NativeKind::Package);
    let origin = settings
        .url_override("RPI_WORK_EXTENSIONS_PORTAL_URL")
        .unwrap()
        .join("release.json")
        .unwrap();
    let relay = accelerator::Relay::buffered(&origin, Some(settings), &request, None)
        .await
        .unwrap();
    let path = Path::new("unused");
    let command = installer(path, path, &request, Some(&relay.url), None, Some(settings)).unwrap();
    assert!(
        !command
            .as_std()
            .get_envs()
            .any(|(key, _)| key == "HTTPS_PROXY" || key == "SSL_CERT_FILE")
    );
    let archive = relay.url.join("demo.zip").unwrap();
    tokio::select! {
        ()=relay.serve()=>panic!("relay stopped"),
        ()=async {
            let bytes=reqwest::Client::builder().no_proxy().build().unwrap().get(archive).send().await.unwrap().bytes().await.unwrap();
            assert_eq!(&bytes[..],b"verified bytes");
        }=>{}
    }
}
