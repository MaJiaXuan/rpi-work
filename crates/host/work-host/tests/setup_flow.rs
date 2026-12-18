#![cfg(feature = "test-fixtures")]
use std::{path::Path, process::Command, sync::Mutex, time::Duration};
use work_host::setup::{DesktopSetup, Phase, Selection};

fn setup_app_tls(command: &mut Command, directory: &Path, mode: &str) {
    // Keep all reservations live while selecting addresses. Otherwise an
    // auto-bound HTTP or Web listener can take the App port first.
    let reserve_port = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (http, app, web) = (reserve_port(), reserve_port(), reserve_port());
    let port = |listener: &std::net::TcpListener| listener.local_addr().unwrap().port();
    let app_port = port(&app);
    let web_port = if matches!(mode, "app-tls-conflict" | "strict-tls-conflict") {
        app_port
    } else {
        port(&web)
    };
    command
        .env("RPI_WORK_HTTP_PORT", port(&http).to_string())
        .env("RPI_WORK_HTTP_PUBLIC_URL", "http://legacy.example")
        .env("RPI_WORK_HTTP_ALLOWED_HOSTS", "legacy.example")
        .env("RPI_WORK_HTTP_WEB_PORT", "1")
        .env_remove("RPI_WORK_WEB_PUBLIC_URL")
        .env("RPI_WORK_APP_TLS_PUBLIC_URL", "https://app.example")
        .env("RPI_WORK_APP_TLS_PORT", app_port.to_string())
        .env("RPI_WORK_WEB_LISTEN_PORT", web_port.to_string());
    if mode.starts_with("strict-tls") {
        command.env("RPI_WORK_HTTP_PUBLIC_URL", "obsolete-http-address");
    }
    if mode.starts_with("app-tls") && mode != "app-tls-conflict" {
        let control = directory.join("easytier-control");
        std::fs::create_dir(&control).unwrap();
        std::fs::write(control.join("protocol"), "workrpi-easytier-credentials-v1").unwrap();
        std::fs::write(control.join("relay"), "wss://fixture.example").unwrap();
        if mode == "app-tls" {
            command.env("RPI_WORK_PAIR_BRIDGE_URL", "ws://127.0.0.1:1/bridge");
            std::fs::write(control.join("isolation"), "app-tls-only-v1").unwrap();
        }
        command.env("RPI_NODE_EASYTIER_CONTROL_DIR", control);
    }
}

fn child(mode: &str) {
    // The App TLS worker releases reserved ports before the child binds them.
    // Keep other setup workers from auto-binding one of those ports first.
    static WORKERS: Mutex<()> = Mutex::new(());
    let _worker = WORKERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let directory = tempfile::tempdir().unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "setup_worker", "--nocapture"])
        .env("RPI_SETUP_TEST_MODE", mode)
        .env("RPI_SETUP_TEST_ROOT", directory.path())
        .env("HOME", directory.path())
        .env("USERPROFILE", directory.path())
        .env("LOCALAPPDATA", directory.path())
        .env("XDG_DATA_HOME", directory.path())
        .env("CARGO_HOME", directory.path().join("cargo"))
        .env_remove("RPI_WORK_HOME")
        .env("RPI_WORK_RPI_BIN", directory.path().join("missing-rpi"))
        .env("RPI_WORK_DATA_DIR", directory.path().join("node"))
        .env("RPI_CODING_AGENT_DIR", directory.path().join("agent"))
        .env("RPI_WORK_HTTP_BIND", "127.0.0.1")
        .env("RPI_WORK_HTTP_PORT", "0")
        .env_remove("RPI_WORK_HTTP_PASSWORD")
        .env_remove("RPI_HTTP_PASSWORD")
        .env_remove("RPI_WORK_HTTP_PUBLIC_URL")
        .env_remove("RPI_WORK_HTTP_ASSETS")
        .env_remove("RPI_WORK_HTTP_ALLOWED_HOSTS")
        .env_remove("RPI_WORK_HTTP_WEB_PORT")
        .env_remove("RPI_WORK_WEB_ALLOW_PROMPTS")
        .env_remove("RPI_NODE_EASYTIER_CONTROL_DIR")
        .env_remove("RPI_NODE_EASYTIER_PEERS")
        .env_remove("RPI_WORK_ROAMING_MODES")
        .env_remove("RPI_WORK_PAIR_BRIDGE_URL")
        .env(
            "RPI_SETUP_FIXTURE_MODE",
            match mode {
                "incompatible" => "invalid-rpc",
                "cancel" => "rpc-hang",
                _ => "",
            },
        )
        .env(
            "RPI_SETUP_FIXTURE_MARKER",
            directory.path().join("probe-location"),
        );
    if mode == "web-prompts" {
        command.env("RPI_WORK_WEB_LISTEN_PORT", "0").env(
            "RPI_SETUP_WEB_PROMPTS_MARKER",
            directory.path().join("web-launches"),
        );
    }
    if mode == "web-domain" {
        command
            .env("RPI_WORK_HTTP_WEB_PORT", "1")
            .env("RPI_WORK_WEB_LISTEN_PORT", "0")
            .env_remove("RPI_WORK_WEB_PUBLIC_URL");
    }
    if mode.starts_with("app-tls") || mode.starts_with("strict-tls") {
        setup_app_tls(&mut command, directory.path(), mode);
    }
    if matches!(mode, "missing" | "cancel-download") {
        command
            .env_remove("RPI_WORK_RPI_BIN")
            .env("PATH", directory.path());
    }
    if mode == "cancel-download" {
        command
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy");
    }
    if mode == "download" {
        command.env_remove("RPI_WORK_RPI_BIN");
        command
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit());
        #[cfg(windows)]
        {
            let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            command.env(
                "PATH",
                std::env::join_paths([system.join("System32"), system]).unwrap(),
            );
        }
        #[cfg(not(windows))]
        command.env("PATH", "/usr/bin:/bin");
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "worker {mode}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn missing_runtime_waits_for_an_explicit_choice() {
    child("missing");
}

#[test]
fn automatic_install_is_cancellable_after_local_lookup_misses() {
    child("cancel-download");
}

#[test]
fn invalid_override_can_be_repaired_and_reused_without_restart() {
    child("repair");
}

#[test]
fn incompatible_runtime_never_publishes_an_owner() {
    child("incompatible");
}

#[test]
fn custom_path_is_verified_before_staging_and_used_on_the_next_start() {
    child("stage-path");
}

#[test]
fn cancellation_terminates_the_probe_before_removing_its_directory() {
    child("cancel");
}

#[test]
fn failed_host_preparation_is_retryable_and_never_creates_two_owners() {
    child("retry-host");
}

#[test]
fn app_tls_uses_its_own_origin_and_issuer_and_preserves_the_web_port() {
    child("app-tls");
    child("app-tls-conflict");
}

#[test]
fn strict_collaboration_exposes_only_pinned_tls_and_never_falls_back_to_http() {
    child("strict-tls");
    child("strict-tls-conflict");
}

#[test]
fn old_extension_keeps_local_tls_but_cannot_start_unisolated_roaming() {
    child("app-tls-old-extension");
}

#[test]
fn web_prompt_permission_requires_a_saved_credential_and_persists() {
    child("web-prompts");
}

#[test]
fn saved_web_domain_is_advertised_after_node_restart() {
    child("web-domain");
}

#[test]
#[ignore = "downloads the official release into an isolated user directory"]
fn official_release_download_bootstraps_without_restart() {
    child("download");
}

#[test]
#[ignore = "requires RPI_SETUP_TEST_EXECUTABLE pointing to a verified real rpi"]
fn selected_official_runtime_passes_isolated_preflight() {
    assert!(std::env::var_os("RPI_SETUP_TEST_EXECUTABLE").is_some());
    child("real");
}

#[test]
#[allow(clippy::too_many_lines)] // One entry point dispatches the isolated setup scenarios.
fn setup_worker() {
    let Ok(mode) = std::env::var("RPI_SETUP_TEST_MODE") else {
        return;
    };
    let root = std::path::PathBuf::from(std::env::var_os("RPI_SETUP_TEST_ROOT").unwrap());
    let executable = if mode == "real" {
        std::path::PathBuf::from(std::env::var_os("RPI_SETUP_TEST_EXECUTABLE").unwrap())
    } else {
        std::path::PathBuf::from(env!("CARGO_BIN_EXE_setup-rpi-fixture"))
    };
    if mode == "retry-host" {
        for _ in 0..2 {
            let error = work_host::try_start_with(work_host::LaunchOverrides {
                rpi_bin: Some(root.join("missing")),
                ..Default::default()
            })
            .err()
            .unwrap();
            assert!(error.to_string().contains("RPI_WORK_RPI_BIN"), "{error}");
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    if matches!(
        mode.as_str(),
        "app-tls" | "app-tls-conflict" | "app-tls-old-extension"
    ) {
        runtime.block_on(check_app_tls(executable, mode == "app-tls-conflict"));
        return;
    }
    if mode.starts_with("strict-tls") {
        runtime.block_on(check_strict_tls(executable, mode == "strict-tls-conflict"));
        return;
    }
    if matches!(mode.as_str(), "web-prompts" | "reopen-web-prompts") {
        runtime.block_on(check_web_prompts(executable, mode == "reopen-web-prompts"));
        return;
    }
    if matches!(mode.as_str(), "web-domain" | "reopen-web-domain") {
        runtime.block_on(check_web_domain(executable, mode == "reopen-web-domain"));
        return;
    }
    if mode == "stage-path" {
        runtime.block_on(check_staged_path(&root, executable));
        return;
    }
    if mode == "reopen-staged-path" {
        runtime.block_on(async {
            let selected = root.join(executable.file_name().unwrap());
            let reopened = DesktopSetup::new();
            reopened.begin(Selection::Automatic);
            wait(&reopened, Phase::Ready).await;
            let active = reopened.snapshot();
            assert_eq!(active.path, Some(selected.canonicalize().unwrap()));
            assert_eq!(active.version.as_deref(), Some("0.24.0"));
            reopened.shutdown();
        });
        return;
    }
    runtime.block_on(async {
        let setup = DesktopSetup::new();
        if matches!(mode.as_str(), "missing" | "cancel-download") {
            let application = std::env::current_exe().unwrap();
            // The desktop lookup can still find a Homebrew or bundle-sibling runtime.
            if work_node_runtime::desktop::find_runtime("rpi", None, application.parent().unwrap())
                .is_some()
            {
                eprintln!("Skipping missing-runtime check because a local rpi is available");
                return;
            }
            let installation = work_update::native::rpi_runtime::install_dir().unwrap();
            if mode == "cancel-download" {
                setup.begin(Selection::AutomaticInstall);
                wait(&setup, Phase::Resolving).await;
                setup.cancel();
                wait(&setup, Phase::Cancelled).await;
                assert!(work_host::client().is_none());
                assert!(!installation.join("selection.json").exists());
                setup.shutdown();
                return;
            }
            for _ in 0..2 {
                setup.begin(Selection::Automatic);
                wait(&setup, Phase::NeedsRuntime).await;
                let status = setup.snapshot();
                assert!(!status.busy() && status.can_install);
                assert!(!installation.exists());
                assert!(work_host::client().is_none());
            }
            setup.shutdown();
            return;
        }
        if mode == "repair" {
            setup.begin(Selection::AutomaticInstall);
            wait(&setup, Phase::Failed).await;
            assert!(setup.snapshot().message.contains("missing-rpi"));
            assert!(work_host::client().is_none());
        }
        setup.begin(if mode == "download" {
            Selection::AutomaticInstall
        } else {
            Selection::File(executable.clone())
        });
        // A second simultaneous request must not replace or duplicate this attempt.
        setup.begin(Selection::File(root.join("must-not-run")));
        if mode == "cancel" {
            tokio::time::timeout(Duration::from_secs(10), async {
                while !root.join("probe-location").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            setup.cancel();
            wait(&setup, Phase::Cancelled).await;
            let probe_directory = std::fs::read_to_string(root.join("probe-location")).unwrap();
            assert!(
                !Path::new(&probe_directory).exists(),
                "cancel waits for process exit before cleanup"
            );
            assert!(work_host::client().is_none());
        } else if mode == "incompatible" {
            wait(&setup, Phase::Failed).await;
            assert!(setup.snapshot().message.contains("RPC"));
            assert!(setup.snapshot().can_install);
            assert!(work_host::client().is_none());
        } else {
            wait(&setup, Phase::Ready).await;
            let client = work_host::client().unwrap();
            assert!(client.is_local());
            client.health().await.unwrap();
            if mode == "download" {
                let status = setup.snapshot();
                assert!(semver::Version::parse(status.version.as_deref().unwrap()).is_ok());
                let binary = status.path.unwrap();
                assert!(
                    binary.starts_with(work_update::native::rpi_runtime::install_dir().unwrap())
                );
                assert!(std::fs::metadata(binary).unwrap().len() > 1_000_000);
            } else if mode == "real" {
                assert!(
                    semver::Version::parse(setup.snapshot().version.as_deref().unwrap()).is_ok()
                );
                assert!(
                    work_update::native::rpi_runtime::install_dir()
                        .unwrap()
                        .join("selection.json")
                        .exists()
                );
            } else {
                assert_eq!(setup.snapshot().version.as_deref(), Some("0.24.0"));
                assert!(
                    work_update::native::rpi_runtime::install_dir()
                        .unwrap()
                        .join("selection.json")
                        .exists()
                );
            }
            let error = work_host::try_start_with(work_host::LaunchOverrides {
                rpi_bin: Some(executable),
                ..Default::default()
            })
            .err()
            .unwrap();
            assert!(
                error.to_string().contains("only be started once"),
                "{error}"
            );
            setup.shutdown();
            assert!(client.health().await.is_err());
        }
        setup.shutdown();
    });
}

async fn check_web_prompts(executable: std::path::PathBuf, reopened: bool) {
    use serde_json::json;
    use work_host::http::sharing;

    let guard = work_host::try_start_with(work_host::LaunchOverrides {
        rpi_bin: Some(executable),
        ..Default::default()
    })
    .unwrap();
    let client = work_host::client().unwrap();
    let configure = |args| client.component_capability("node.sharing.configure", args);
    let info = sharing().await;
    assert_eq!(info.web_allow_prompts, Some(false));
    assert!(!info.web.enabled);
    if !reopened {
        assert!(configure(json!({"webAllowPrompts": true})).await.is_err());
        assert_eq!(sharing().await.web_allow_prompts, Some(false));
        configure(json!({"newPassword": "fixture-web-passphrase"}))
            .await
            .unwrap();
        work_node_host::http::set_shared(true).unwrap();
        let remote = work_client::WorkClient::new(&info.address).unwrap();
        assert!(
            remote
                .login("fixture-web-passphrase")
                .await
                .unwrap()
                .authenticated
        );
        assert!(
            remote
                .component_call(
                    "rpi-http",
                    work_component_api::Call {
                        action: "configure".into(),
                        arguments: json!({"webAllowPrompts": true}),
                        expected_sha256: None,
                    },
                )
                .await
                .is_err()
        );
        assert_eq!(sharing().await.web_allow_prompts, Some(false));

        async fn wait_for_web(allow_prompts: bool) {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let info = sharing().await;
                    assert_eq!(info.web_allow_prompts, Some(allow_prompts));
                    if info.web.listening {
                        break;
                    }
                    assert!(info.web.starting, "{}", info.web.status);
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            })
            .await
            .unwrap();
        }

        work_node_host::http::set_web_enabled(true).unwrap();
        wait_for_web(false).await;
        configure(json!({"webAllowPrompts": true})).await.unwrap();
        wait_for_web(true).await;
        configure(json!({"webTrustedHosts": ["work.example.com"]}))
            .await
            .unwrap();
        wait_for_web(true).await;
        configure(json!({"webAllowPrompts": false})).await.unwrap();
        wait_for_web(false).await;
        let marker = std::env::var_os("RPI_SETUP_WEB_PROMPTS_MARKER").unwrap();
        assert_eq!(
            std::fs::read_to_string(marker).unwrap(),
            "false\ntrue\ntrue\nfalse\n"
        );
        work_node_host::http::set_web_enabled(false).unwrap();
    }
    guard.checked_shutdown().unwrap();
    if !reopened {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "setup_worker", "--nocapture"])
            .env("RPI_SETUP_TEST_MODE", "reopen-web-prompts")
            .env("RPI_WORK_WEB_ALLOW_PROMPTS", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

async fn check_web_domain(executable: std::path::PathBuf, reopened: bool) {
    const ORIGIN: &str = "https://work.example.com/";
    let guard = work_host::try_start_with(work_host::LaunchOverrides {
        rpi_bin: Some(executable),
        ..Default::default()
    })
    .unwrap();
    let info = work_host::http::sharing().await;
    assert!(info.web.listening, "{}", info.web.status);
    assert_eq!(info.password_configured, Some(reopened));
    assert_eq!(
        info.password.len(),
        0,
        "sharing status must redact the password"
    );
    let status = info.web_public_url.unwrap();
    assert!(!status.overridden && !status.restart_required);
    if reopened {
        assert_eq!(status.configured, ORIGIN);
        assert_eq!(info.web.url, ORIGIN);
    } else {
        assert_eq!(status.configured, "");
        let value = work_host::client()
            .unwrap()
            .component_capability(
                "node.sharing.configure",
                serde_json::json!({"webPublicUrl": ORIGIN}),
            )
            .await
            .unwrap();
        assert_eq!(value["webPublicUrl"]["configured"], ORIGIN);
        assert_eq!(value["webPublicUrl"]["restartRequired"], true);
        assert_eq!(value["web"]["url"], info.web.url);
        // The Web-only form never submits or changes the shared password.
        let client = work_host::client().unwrap();
        let domains = serde_json::json!({"webTrustedHosts": ["work.example.com"]});
        let changed = client
            .component_capability("node.sharing.configure", domains)
            .await
            .unwrap();
        assert_eq!(changed["passwordConfigured"], false);
        let password = serde_json::json!({"newPassword": "fixture-only-new-passphrase"});
        let updated = client
            .component_capability("node.sharing.configure", password)
            .await
            .unwrap();
        assert_eq!(updated["passwordConfigured"], true);
        assert!(updated.get("password").is_none());
        assert_eq!(
            updated["webTrustedHosts"],
            serde_json::json!(["work.example.com"])
        );
    }
    guard.checked_shutdown().unwrap();
    if !reopened {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "setup_worker", "--nocapture"])
            .env("RPI_SETUP_TEST_MODE", "reopen-web-domain")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

async fn check_staged_path(root: &Path, executable: std::path::PathBuf) {
    use work_host::setup::{
        configured_runtime_path, runtime_executable, session_runtime_path, stage_runtime_path,
    };

    let setup = DesktopSetup::new();
    setup.begin(Selection::File(executable.clone()));
    wait(&setup, Phase::Ready).await;
    let active = setup.snapshot();

    let selected = root.join(executable.file_name().unwrap());
    std::fs::copy(&executable, &selected).unwrap();
    let staged = stage_runtime_path(selected.clone()).await.unwrap();
    assert_eq!(staged.path, selected.canonicalize().unwrap());
    assert_eq!(staged.version, "0.24.0");
    assert_eq!(configured_runtime_path().as_ref(), Some(&staged.path));
    assert_eq!(Some(runtime_executable().unwrap()), active.path);
    assert_eq!(setup.snapshot().phase, Phase::Ready);

    let launcher_dir = root.join("current-launcher");
    let extension = launcher_dir.join("agent-library");
    assert_eq!(
        session_runtime_path(executable.clone(), &extension),
        executable
    );
    let selection = work_update::native::rpi_runtime::install_dir()
        .unwrap()
        .join("selection.json");
    let mut preference: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&selection).unwrap()).unwrap();
    let installed = root
        .join("installed-update")
        .join(executable.file_name().unwrap());
    std::fs::create_dir(installed.parent().unwrap()).unwrap();
    std::fs::copy(&executable, &installed).unwrap();
    preference["session_update"] =
        serde_json::json!({"launcher_dir":launcher_dir,"path":installed});
    std::fs::write(&selection, serde_json::to_vec(&preference).unwrap()).unwrap();
    assert_eq!(
        session_runtime_path(executable.clone(), &extension),
        installed
    );
    assert_eq!(
        session_runtime_path(
            executable.clone(),
            &root.join("other-launcher/agent-library")
        ),
        executable
    );
    stage_runtime_path(selected).await.unwrap();
    assert_eq!(
        session_runtime_path(executable.clone(), &extension),
        installed
    );

    let invalid = root.join("not-rpi.txt");
    std::fs::write(&invalid, "not an executable").unwrap();
    assert!(stage_runtime_path(invalid).await.is_err());
    assert_eq!(configured_runtime_path().as_ref(), Some(&staged.path));
    work_host::client().unwrap().health().await.unwrap();
    setup.shutdown();

    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "setup_worker", "--nocapture"])
        .env("RPI_SETUP_TEST_MODE", "reopen-staged-path")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn check_app_tls(executable: std::path::PathBuf, port_conflict: bool) {
    use work_host::http::{
        issue_mobile_authorization, issue_mobile_authorization_with_relay, issue_qr_authorization,
        sharing,
    };

    const APP_URL: &str = "https://app.example/";
    const INITIAL_PASSWORD: &str = "setup-initial-passphrase";
    let guard = work_host::try_start_with(work_host::LaunchOverrides {
        rpi_bin: Some(executable),
        http: work_node_host::http::LaunchOverrides {
            password: Some(INITIAL_PASSWORD.into()),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let info = sharing().await;
    assert!(info.listening && info.web.listening);
    assert_eq!(info.password_configured, Some(true));
    assert_eq!(
        info.password.len(),
        0,
        "sharing status must redact the password"
    );
    assert_eq!(info.public_url, "http://legacy.example/");
    assert!(info.app_cert_sha256.is_none());
    assert!(issue_mobile_authorization(APP_URL).is_err());
    work_node_host::http::set_discovery_enabled(false).unwrap();
    work_node_host::http::set_shared(true).unwrap();
    let legacy = issue_qr_authorization().await.unwrap();
    let remote = work_client::WorkClient::new(&info.address).unwrap();
    let mut entrances = vec![remote.clone()];
    if port_conflict {
        assert_eq!(info.app_url, "");
        assert!(sharing().await.app_cert_sha256.is_none());
        let error = issue_mobile_authorization(APP_URL).err().unwrap();
        assert!(error.contains("App TLS"), "{error}");
    } else {
        assert_eq!(info.app_url, APP_URL, "{}", info.address_hint);
        assert!(issue_mobile_authorization(&info.public_url).is_err());
        assert!(issue_mobile_authorization("https://other.example/").is_err());
        let grant = issue_mobile_authorization("HTTPS://App.Example:443").unwrap();
        assert_eq!(grant.node_id, info.node_id);
        assert_eq!(grant.cert_sha256.len(), 64);
        assert_eq!(
            sharing().await.app_cert_sha256.as_deref(),
            Some(grant.cert_sha256.as_str())
        );
        let control =
            std::path::PathBuf::from(std::env::var_os("RPI_NODE_EASYTIER_CONTROL_DIR").unwrap());
        let isolated = control.join("isolation").is_file();
        assert_eq!(control.join("workrpi-secure.json").is_file(), isolated);
        assert_eq!(sharing().await.relay_available, isolated);
        assert!(!grant.allow_relay);
        assert!(grant.bridge.is_none());
        let relay_grant = issue_mobile_authorization_with_relay(APP_URL, true);
        if isolated {
            let relay_grant = relay_grant.unwrap();
            assert!(relay_grant.allow_relay);
            let encoded = serde_json::to_value(&relay_grant).unwrap();
            assert!(encoded.get("easyTier").is_none());
            assert_eq!(encoded["bridge"]["url"], "ws://127.0.0.1:1/bridge");
            assert_eq!(encoded["bridge"]["channel"].as_str().unwrap().len(), 64);
            check_device_revocation(control).await;
        } else {
            assert!(relay_grant.is_err());
        }
        assert!(remote.redeem_qr_authorization(&grant.ticket).await.is_err());
        let port = std::env::var("RPI_WORK_APP_TLS_PORT").unwrap();
        entrances.push(
            work_client::WorkClient::new_with_certificate_pin(
                &format!("https://127.0.0.1:{port}"),
                &grant.cert_sha256,
            )
            .unwrap(),
        );
    }
    remote
        .redeem_qr_authorization(&legacy.ticket)
        .await
        .unwrap();
    work_node_host::http::set_web_enabled(true).unwrap();
    let port = std::env::var("RPI_WORK_WEB_LISTEN_PORT").unwrap();
    entrances.push(work_client::WorkClient::new(&format!("http://127.0.0.1:{port}")).unwrap());
    verify_live_password_change(&entrances, INITIAL_PASSWORD).await;
    work_node_host::http::set_shared(false).unwrap();
    assert!(issue_mobile_authorization(APP_URL).is_err());
    let client = work_host::client().unwrap();
    for _ in 0..2 {
        client
            .component_capability(
                "node.sharing.write",
                serde_json::json!({"enabled":false,"revokeAll":true}),
            )
            .await
            .unwrap();
    }
    assert!(work_node_host::http::set_shared(true).is_err());
    assert!(sharing().await.web.enabled);
    guard.checked_shutdown().unwrap();
    assert_eq!(sharing().await.app_url, "");
    assert!(issue_mobile_authorization(APP_URL).is_err());
}

async fn check_strict_tls(executable: std::path::PathBuf, port_conflict: bool) {
    use work_client::WorkClient;
    use work_host::http::{issue_mobile_authorization, sharing};

    let guard = work_host::try_start_with(work_host::LaunchOverrides {
        rpi_bin: Some(executable),
        http: work_node_host::http::LaunchOverrides {
            strict_security_mode: true,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let old_port = std::env::var("RPI_WORK_HTTP_PORT").unwrap();
    let old_address = format!("127.0.0.1:{old_port}");
    assert_eq!(
        tokio::net::TcpStream::connect(&old_address)
            .await
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::ConnectionRefused
    );
    let info = sharing().await;
    assert!(info.web.listening);
    assert_eq!(info.discovery_enabled, None);
    work_host::client().unwrap().health().await.unwrap();
    if port_conflict {
        assert!(!info.listening && !info.enabled);
        assert!(info.status.contains("HTTPS"));
        assert!(work_node_host::http::set_shared(true).is_err());
    } else {
        assert!(info.listening, "{}", info.status);
        work_node_host::http::set_shared(true).unwrap();
        let info = sharing().await;
        let pin = info.app_cert_sha256.unwrap();
        assert_eq!(info.public_url, info.app_url);
        assert!(info.app_url.starts_with("https://"));
        assert!(work_host::http::issue_qr_authorization().await.is_err());
        let grant = issue_mobile_authorization(&info.app_url).unwrap();
        let wrong = WorkClient::new_with_certificate_pin(&info.address, &"0".repeat(64)).unwrap();
        assert!(wrong.redeem_qr_authorization(&grant.ticket).await.is_err());
        let trusted = WorkClient::new_with_certificate_pin(&info.address, &pin).unwrap();
        assert!(
            trusted
                .redeem_qr_authorization(&grant.ticket)
                .await
                .unwrap()
                .authenticated
        );
        trusted.projects().await.unwrap();
        work_node_host::http::set_shared(false).unwrap();
        assert!(trusted.projects().await.is_err());
    }
    guard.checked_shutdown().unwrap();
}

// Exercise the real owner-only capability against an isolated EasyTier control
// directory. Only the external extension's list/revoke responses are simulated.
async fn check_device_revocation(directory: std::path::PathBuf) {
    use serde_json::json;
    const A: &str = "21345678-aaaa-bbbb-cccc-123456789abc";
    const B: &str = "87654321-aaaa-bbbb-cccc-123456789abc";
    let responder = std::thread::spawn(move || {
        // Each request has a fresh temporary directory. The host may remove
        // response.json before request.json while cleaning up the last one.
        let mut handled = std::collections::HashSet::new();
        for (expected, result) in [
            (json!({"op":"list"}), json!([{"id": A},{"id": B}])),
            (json!({"op":"revoke","id":A}), serde_json::Value::Null),
            (json!({"op":"list"}), json!([{"id": B}])),
        ] {
            let deadline = std::time::Instant::now() + Duration::from_secs(4);
            loop {
                assert!(std::time::Instant::now() < deadline, "no device request");
                let request = std::fs::read_dir(&directory)
                    .unwrap()
                    .flatten()
                    .map(|entry| entry.path())
                    .find(|path| !handled.contains(path) && path.join("request.json").is_file());
                if let Some(path) = request {
                    let bytes = std::fs::read(path.join("request.json")).unwrap();
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                        expected
                    );
                    let tmp = path.join("fixture-response");
                    std::fs::write(&tmp, json!({"result":result}).to_string()).unwrap();
                    std::fs::rename(tmp, path.join("response.json")).unwrap();
                    handled.insert(path);
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    });
    let client = work_host::client().unwrap();
    let list = client
        .component_capability("node.easytier.credentials", json!({}))
        .await
        .unwrap();
    assert_eq!(list, json!([{"id":A},{"id":B}]));
    let remaining = client
        .component_capability("node.easytier.credentials", json!({"revoke":A}))
        .await
        .unwrap();
    assert_eq!(remaining, json!([{"id":B}]));
    responder.join().unwrap();
}

async fn verify_live_password_change(entrances: &[work_client::WorkClient], old: &str) {
    use work_node_host::http::{configuration, configure};

    let save_password = |password: &str| {
        configure(
            serde_json::from_value(serde_json::json!({
                "newPassword": password,
            }))
            .unwrap(),
        )
    };
    for client in entrances {
        assert!(client.login(old).await.unwrap().authenticated);
        assert!(client.projects().await.is_ok());
    }
    let ticket = work_node_host::http::issue_qr_authorization().unwrap();
    assert!(save_password("").is_err());
    assert!(entrances[0].projects().await.is_ok());

    let new = "setup-updated-passphrase";
    save_password(new).unwrap();
    assert!(!configuration().1);
    for client in entrances {
        assert!(!client.auth().await.unwrap().authenticated);
        assert!(client.projects().await.is_err());
        assert!(client.login(old).await.is_err());
        assert!(client.login(new).await.unwrap().authenticated);
        assert!(client.projects().await.is_ok());
    }
    assert!(
        entrances[0]
            .redeem_qr_authorization(&ticket.ticket)
            .await
            .is_err()
    );
}

async fn wait(setup: &DesktopSetup, phase: Phase) {
    let mut updates = setup.subscribe();
    let seconds = if std::env::var("RPI_SETUP_TEST_MODE").as_deref() == Ok("download") {
        480
    } else {
        30
    };
    let result = tokio::time::timeout(Duration::from_secs(seconds), async {
        let mut previous = None;
        loop {
            let current = updates.borrow_and_update().clone();
            let observed = (
                current.phase,
                current.received.saturating_mul(4) / current.total.max(1),
            );
            if seconds > 30 && previous != Some(observed) {
                eprintln!(
                    "runtime preparation {:?}, {}/{} bytes",
                    current.phase, current.received, current.total
                );
                previous = Some(observed);
            }
            if current.phase == phase {
                return;
            }
            assert!(
                !matches!(current.phase, Phase::Failed | Phase::Cancelled),
                "{current:?}"
            );
            updates.changed().await.unwrap();
        }
    })
    .await;
    assert!(
        result.is_ok(),
        "preparation timed out: {:?}",
        setup.snapshot()
    );
}
