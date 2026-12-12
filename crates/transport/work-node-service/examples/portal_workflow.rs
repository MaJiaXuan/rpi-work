//! Opt-in online-install acceptance host. Explicit binary and isolated roots only.
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
};
use work_node_runtime::workspace::LocalWorkspace;
use work_node_service::{HttpServer, ServerConfig};

fn reviewed_binary(path: PathBuf, digest_env: &str) -> PathBuf {
    assert!(path.is_absolute() && path.is_file());
    let expected = std::env::var(digest_env).expect("reviewed binary digest required");
    assert_eq!(
        format!("{:x}", Sha256::digest(std::fs::read(&path).unwrap())),
        expected
    );
    path
}

async fn serve() {
    let root =
        PathBuf::from(std::env::var_os("WORK_PORTAL_TEST_ROOT").expect("isolated root required"));
    assert!(root.is_absolute() && root.is_dir());
    let bin = reviewed_binary(
        PathBuf::from(
            std::env::var_os("WORK_PORTAL_NATIVE_BIN")
                .expect("explicit native executable required"),
        ),
        "WORK_PORTAL_NATIVE_SHA256",
    );
    let agent = PathBuf::from(
        std::env::var_os("RPI_CODING_AGENT_DIR").expect("isolated agent root required"),
    );
    assert!(agent.starts_with(&root));
    let owner = Arc::new(
        if let Some(launcher) = std::env::var_os("WORK_PORTAL_TEST_LAUNCHER") {
            let launcher = reviewed_binary(launcher.into(), "WORK_PORTAL_TEST_LAUNCHER_SHA256");
            LocalWorkspace::with_runtime_launcher(bin, root.join("node"), launcher)
        } else {
            LocalWorkspace::with_session_dir(bin, root.join("node"), Some(root.join("sessions")))
        }
        .unwrap(),
    );
    std::fs::create_dir_all(root.join("project")).unwrap();
    let project = owner
        .create_project("Portal acceptance", root.join("project").to_str(), false)
        .await
        .unwrap();
    let mut server = HttpServer::start(
        owner.clone(),
        ServerConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            password: "portal-loopback-only".into(),
            allowed_hosts: vec![],
            node_id: "isolated-portal-test".into(),
            assets: std::env::var_os("WORK_PORTAL_ASSETS").map(PathBuf::from),
            web_proxy: false,
            allow_sharing: true,
        },
    )
    .unwrap();
    println!(
        "{}",
        serde_json::json!({"url":format!("http://{}", server.address()), "projectId":project.id})
    );
    io::stdout().flush().unwrap();
    let (done, wait) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        let _ = done.send(());
    });
    let _ = wait.await;
    server.drain().await.unwrap();
    owner.shutdown().await;
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    tokio::task::LocalSet::new().run_until(serve()).await;
}
