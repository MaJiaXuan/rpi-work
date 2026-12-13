use futures_util::{SinkExt, StreamExt};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::{sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use work_pair_bridge::{Connector, DEFAULT_PATH, serve};

type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;
const SHORT: Duration = Duration::from_secs(2);

async fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}

async fn broker(path: &'static str) -> (String, JoinHandle<std::io::Result<()>>) {
    let tcp = listener().await;
    let url = format!("ws://{}{path}", tcp.local_addr().unwrap());
    (url, tokio::spawn(serve(tcp, path)))
}

async fn command(url: &str, verb: &str, key: &str) -> Client {
    let (mut client, _) = connect_async(url).await.unwrap();
    client
        .send(Message::text(format!("{verb} {key}")))
        .await
        .unwrap();
    client
}

async fn closed(mut client: Client) {
    assert!(matches!(
        timeout(SHORT, client.next()).await.unwrap(),
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
}

async fn joined(url: &str, channel: &str) -> Client {
    // Connector::start is synchronous, registration on its worker is asynchronous.
    timeout(Duration::from_secs(4), async {
        loop {
            let mut client = command(url, "join", channel).await;
            if let Some(Ok(Message::Text(value))) = client.next().await {
                assert_eq!(value, "ready");
                return client;
            }
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("connector did not register")
}

async fn transfer(client: &mut Client, tcp: &mut TcpStream, tag: u8) {
    let payload = vec![tag; 62_000];
    client.send(Message::binary(payload.clone())).await.unwrap();
    let mut request = vec![0; payload.len()];
    tcp.read_exact(&mut request).await.unwrap();
    assert_eq!(request, payload);
    request[0] ^= 0xff;
    tcp.write_all(&request).await.unwrap();
    let mut response = Vec::new();
    while response.len() < request.len() {
        let Message::Binary(chunk) = client.next().await.unwrap().unwrap() else {
            panic!("expected binary data")
        };
        response.extend_from_slice(&chunk);
    }
    assert_eq!(response, request);
}

#[tokio::test]
async fn concurrent_streams_keep_bytes_separate_and_drop_closes_both_ends() {
    timeout(Duration::from_secs(8), async {
        let (url, server) = broker("/custom/Bridge%20Path").await;
        let app = listener().await;
        let channel = "a1".repeat(32);
        let connector = Connector::start(&url, &channel, app.local_addr().unwrap()).unwrap();
        let mut first = joined(&url, &channel).await;
        let (mut a, _) = app.accept().await.unwrap();
        let mut second = joined(&url, &channel).await;
        let (mut b, _) = app.accept().await.unwrap();
        tokio::join!(
            transfer(&mut first, &mut a, 0),
            transfer(&mut second, &mut b, 255)
        );
        drop(connector);
        for mut tcp in [a, b] {
            assert_eq!(tcp.read(&mut [0]).await.unwrap(), 0);
        }
        closed(first).await;
        closed(second).await;
        closed(command(&url, "join", &channel).await).await;
        server.abort();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn unavailable_routes_and_failed_local_connect_close_promptly() {
    let (url, server) = broker(DEFAULT_PATH).await;
    let channel = "12".repeat(32);
    closed(command(&url, "join", &channel).await).await;
    let app = listener().await;
    let _connector = Connector::start(&url, &channel, app.local_addr().unwrap()).unwrap();
    let client = joined(&url, &channel).await;
    let (tcp, _) = timeout(SHORT, app.accept()).await.unwrap().unwrap();
    drop(app);
    drop(tcp);
    closed(client).await;
    closed(command(&url, "join", &channel).await).await;
    server.abort();
}

#[tokio::test]
async fn exact_path_exclusive_registration_single_use_tickets_and_pending_cleanup() {
    timeout(Duration::from_secs(6), async {
        let (url, server) = broker(DEFAULT_PATH).await;
        assert!(connect_async(format!("{url}/")).await.is_err());
        assert!(connect_async(format!("{url}?q=1")).await.is_err());
        let channel = "b".repeat(64);
        closed(command(&url, "join", &channel.to_uppercase()).await).await;
        let mut control = command(&url, "listen", &channel).await;
        assert_eq!(
            control.next().await.unwrap().unwrap(),
            Message::text("listening")
        );
        closed(command(&url, "listen", &channel).await).await;
        let mut client = command(&url, "join", &channel).await;
        let open = control.next().await.unwrap().unwrap().into_text().unwrap();
        let ticket = open.strip_prefix("open ").unwrap();
        let node = command(&url, "attach", ticket).await;
        assert_eq!(
            client.next().await.unwrap().unwrap(),
            Message::text("ready")
        );
        closed(command(&url, "attach", ticket).await).await;
        client.send(Message::text("unexpected")).await.unwrap();
        closed(node).await;
        closed(client).await;
        let waiting = command(&url, "join", &channel).await;
        let open = control.next().await.unwrap().unwrap().into_text().unwrap();
        drop(control);
        closed(waiting).await;
        closed(command(&url, "attach", open.strip_prefix("open ").unwrap()).await).await;
        server.abort();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn reconnects_after_control_loss() {
    let tcp = listener().await;
    let url = format!("ws://{}{DEFAULT_PATH}", tcp.local_addr().unwrap());
    let app = listener().await;
    let channel = "ce".repeat(32);
    let _connector = Connector::start(&url, &channel, app.local_addr().unwrap()).unwrap();
    let (first, _) = timeout(SHORT, tcp.accept()).await.unwrap().unwrap();
    let mut control = tokio_tungstenite::accept_async(first).await.unwrap();
    assert!(matches!(control.next().await, Some(Ok(Message::Text(_)))));
    control.send(Message::text("listening")).await.unwrap();
    drop(control);
    let server = tokio::spawn(serve(tcp, DEFAULT_PATH));
    let _client = joined(&url, &channel).await;
    server.abort();
}

#[test]
fn rejects_invalid_endpoints_and_capabilities_before_starting_a_worker() {
    let target: SocketAddr = "127.0.0.1:13033".parse().unwrap();
    let channel = "01".repeat(32);
    for url in [
        "ws://localhost/bridge",
        "ws://example.org/bridge",
        "ws://192.0.2.1/bridge",
        "http://127.0.0.1/bridge",
        "wss://user@example.org/bridge",
        "wss://example.org/bridge?q",
        "wss://example.org/bridge#f",
        "wss://example.org:65536/bridge",
    ] {
        assert!(Connector::start(url, &channel, target).is_err());
    }
    for bad in [
        "a".repeat(63),
        "A".repeat(64),
        "g".repeat(64),
        "0".repeat(65),
    ] {
        assert!(Connector::start("wss://example.org/bridge", &bad, target).is_err());
    }
}

#[tokio::test]
async fn limits_pending_streams_and_frees_slots_on_cancellation() {
    timeout(Duration::from_secs(6), async {
        let (url, server) = broker(DEFAULT_PATH).await;
        let channel = "fe".repeat(32);
        let mut control = command(&url, "listen", &channel).await;
        assert_eq!(
            control.next().await.unwrap().unwrap(),
            Message::text("listening")
        );
        let mut pending = Vec::new();
        for _ in 0..16 {
            pending.push(command(&url, "join", &channel).await);
            let open = control.next().await.unwrap().unwrap().into_text().unwrap();
            assert!(open.starts_with("open "));
        }
        closed(command(&url, "join", &channel).await).await;
        let mut cancelled = pending.pop().unwrap();
        cancelled.send(Message::binary(vec![0])).await.unwrap();
        closed(cancelled).await;
        pending.push(command(&url, "join", &channel).await);
        let open = control.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(open.starts_with("open "));
        drop(control);
        for client in pending {
            closed(client).await;
        }
        server.abort();
    })
    .await
    .unwrap();
}
