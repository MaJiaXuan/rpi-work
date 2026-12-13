//! Isolated native owner for the browser E2E. Reads test commands on stdin;
//! never opens a user directory or installed rpi. Shutdown is cooperative.
//! Usage: `desktop_fixture` <rpc-fixture> <Web-assets-directory|--web-proxy> [--mobile-tls].
//! Proxy mode declares hosted metadata without serving assets on this listener.
#[path = "../../../../tests/support/legacy_fixture.rs"]
mod legacy_fixture;
use serde_json::{Value, json};
use std::{
    io::{BufRead, Write},
    path::PathBuf,
    sync::Arc,
};
use work_node_runtime::workspace::LocalWorkspace;
use work_node_service::{HttpServer, MobileTlsIdentity, ServerConfig};
#[allow(clippy::needless_pass_by_value)]
fn emit(value: Value) {
    println!("{value}");
    let _ = std::io::stdout().flush();
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    tokio::task::LocalSet::new().run_until(async{
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let (rpc_fixture, web, mobile_tls) = match args.as_slice() {
            [rpc_fixture, web] => (rpc_fixture, web, false),
            [rpc_fixture, web, flag] if flag == "--mobile-tls" => (rpc_fixture, web, true),
            _ => panic!("expected fixture binary and Web assets directory or --web-proxy, optionally followed by --mobile-tls"),
        };
        let web_proxy = web == "--web-proxy";
        let assets = (!web_proxy).then(|| PathBuf::from(web));
        let root = tempfile::tempdir().unwrap();
        let owner = Arc::new(
            LocalWorkspace::with_session_dir(
                PathBuf::from(rpc_fixture),
                root.path().join("data"),
                Some(root.path().join("transcripts")),
            )
            .unwrap(),
        );
        let project=owner.create_project("Desktop owner fixture",None,false).await.unwrap();
        // Seed an explicit legacy fixture, as the protocol-only child does not
        // advertise the native CLI resource capability needed for new sessions.
        let session=legacy_fixture::seed_legacy(&root.path().join("data"),&project.id,"browser-owner-session");
        owner.rename_session(&session,"Shared desktop session").await.unwrap();
        let password=std::env::var("WORK_FIXTURE_PASSWORD").unwrap_or_else(|_| "111111".into());
        let node_id=std::env::var("WORK_FIXTURE_NODE_ID").unwrap_or_else(|_| "browser-native-owner-fixture".into());
        let allowed_hosts=std::env::var("WORK_FIXTURE_ALLOWED_HOST").into_iter().collect();
        let config = ServerConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            password,
            allowed_hosts,
            node_id: node_id.clone(),
            allow_sharing: true,
            assets,
            web_proxy,
        };
        let mut server = HttpServer::start(owner.clone(), config.clone()).unwrap();
        let sharing = server.sharing_control();
        let mut ready = json!({
            "ready": true,
            "url": format!("http://{}/", server.address()),
            "nodeId": node_id,
            "sessionId": session,
            "projectId": project.id,
            "webProxy": web_proxy,
        });
        let mut connector = None;
        let mut devices = None;
        let bridge = if mobile_tls && std::env::var_os("WORK_FIXTURE_PAIR_BRIDGE").is_some() {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/bridge", listener.local_addr().unwrap());
            tokio::spawn(work_pair_bridge::serve(listener, "/bridge"));
            Some(url)
        } else { None };
        let mut tls_server = mobile_tls.then(|| {
            let (tls, link) = start_mobile(owner.clone(), config, root.path(), sharing.clone(), bridge, &mut ready);
            if let Some((registry, worker)) = link {
                devices = Some(registry);
                connector = Some(worker);
            }
            tls
        });
        emit(ready);
        let (send,mut commands)=tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move||{for line in std::io::stdin().lock().lines().map_while(Result::ok){if send.send(line).is_err(){break;}}});
        while let Some(line)=commands.recv().await{
            let Ok(command)=serde_json::from_str::<Value>(&line)else{continue;};
            let result=match command["op"].as_str().unwrap_or(""){
                "sharing"=>{sharing.set_enabled(command["enabled"].as_bool().unwrap());json!({"enabled":sharing.enabled()})},
                "revoke"=>devices.as_ref().unwrap().devices(command["deviceId"].as_str()).unwrap(),
                "catalog"=>json!({"sessions":owner.sessions().await.unwrap()}),
                "rename"=>json!(owner.rename_session(&session,command["title"].as_str().unwrap()).await.unwrap()),
                "shutdown"=>{break;},
                _=>json!({"error":"unknown fixture control"}),
            };
            emit(json!({"id":command["id"],"result":result}));
        }
        drop(connector);
        let (http_drained, tls_drained) = tokio::join!(server.drain(), async {
            match &mut tls_server {
                Some(tls) => tls.drain().await,
                None => Ok(()),
            }
        });
        owner.shutdown().await;
        http_drained.unwrap();
        tls_drained.unwrap();
        drop(tls_server);
        drop(server);
    }).await;
}

type PairingLink = (
    Arc<work_node_service::DeviceRegistry>,
    work_pair_bridge::Connector,
);

fn start_mobile(
    owner: Arc<LocalWorkspace>,
    mut config: ServerConfig,
    root: &std::path::Path,
    sharing: work_node_service::SharingControl,
    bridge: Option<String>,
    ready: &mut Value,
) -> (HttpServer, Option<PairingLink>) {
    let mut link = None;

    config.assets = None;
    config.web_proxy = false;
    if let Ok(host) = std::env::var("WORK_FIXTURE_TLS_HOST") {
        // Bind only the interface used by the Flutter integration test.
        let ip: std::net::Ipv4Addr = host.parse().expect("invalid fixture TLS IPv4 address");
        config.bind.set_ip(ip.into());
    }
    if bridge.is_some() {
        config.allowed_hosts.push("workrpi.invalid:13033".into());
    }
    let identity = MobileTlsIdentity::load_or_create(root).unwrap();
    ready["certSha256"] = json!(identity.certificate_sha256());
    let tls = HttpServer::start_mobile_tls(owner, config, None, sharing, identity).unwrap();
    let authorization = if let Some(url) = bridge {
        let registry = work_node_service::DeviceRegistry::open(root).unwrap();
        tls.set_device_registry(registry.clone());

        let channel = work_node_service::random_secret().unwrap();
        link = Some((
            registry,
            work_pair_bridge::Connector::start(&url, &channel, tls.address()).unwrap(),
        ));
        ready["bridge"] = json!({"url":url,"channel":channel});
        tls.qr_authorization_issuer_with_relay(true)().unwrap()
    } else {
        tls.issue_qr_authorization().unwrap()
    };
    ready["tlsUrl"] = json!(format!("https://{}/", tls.address()));
    ready["tlsTicket"] = json!(authorization.ticket);
    ready["tlsExpiresAt"] = json!(authorization.expires_at);
    (tls, link)
}
