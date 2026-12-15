//! Exercise the settings check and node catalog in an isolated desktop environment.
#[cfg(unix)]
#[test]
fn pnpm_adapter_outside_desktop_path() {
    use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};
    use work_node_runtime::{
        managed_acp::{Check, check_connection, pi_providers},
        workspace::LocalWorkspace,
    };
    const CHILD: &str = "WORK_TEST_PNPM_ACP_CHILD";
    if let Some(base) = env::var_os(CHILD) {
        let base = std::path::PathBuf::from(base);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let workspace =
                    LocalWorkspace::new(env::current_exe().unwrap(), base.join("data")).unwrap();
                let agents = workspace.agent_backends().await.unwrap();
                let claude = agents.iter().find(|a| a.id == "claude").unwrap();
                if env::var_os("RPI_WORK_CLAUDE_ACP_BIN").is_some() {
                    assert!(
                        !claude.available,
                        "Broken override must not fall back to pnpm"
                    );
                    workspace.shutdown().await;
                    return;
                }
                assert!(claude.available, "{:?}", claude.reason);
                assert!(pi_providers(&base.join("settings.json")).unwrap().is_none());
                assert_eq!(
                    check_connection(&base.join("settings.json"), "claude").await,
                    Check::Ready
                );
                workspace.shutdown().await;
            });
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let custom = root.join("pnpm home");
    let default = root.join(if cfg!(target_os = "macos") {
        "Library/pnpm"
    } else {
        ".local/share/pnpm"
    });
    for bin in [custom.join("bin"), custom.clone(), default.join("bin")] {
        fs::create_dir_all(&bin).unwrap();
        let adapter = bin.join("claude-agent-acp");
        fs::write(&adapter, "#!/bin/sh\nexec pnpm-fixture-node\n").unwrap();
        let node = bin.join("pnpm-fixture-node");
        fs::write(&node, r#"#!/bin/sh
while read -r line; do
  case "$line" in
    *initialize*) echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}' ;;
    *session/new*) echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"pnpm-fixture"}}' ;;
  esac
done
"#).unwrap();
        for path in [&adapter, &node] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::copy(&adapter, bin.join("pi-acp")).unwrap();
        let mut child = Command::new(env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "pnpm_adapter_outside_desktop_path",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, &root)
            .env("HOME", &root)
            .env("TMPDIR", &root)
            .env("PATH", "/usr/bin:/bin");
        if bin.starts_with(&custom) {
            child.env("PNPM_HOME", &custom);
        }
        let result = child.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            child
                .env("RPI_WORK_CLAUDE_ACP_BIN", root.join("missing"))
                .status()
                .unwrap()
                .success()
        );
        fs::remove_file(bin.join("pi-acp")).unwrap();
        fs::remove_file(adapter).unwrap();
        fs::remove_file(node).unwrap();
    }
}
