use super::{Outcome, Peer, Rate, SETUP, STREAMS, config, valid_key};
use rustls::{ClientConfig, RootCertStore, crypto::ring, pki_types::ServerName};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, TcpStream},
    runtime::Builder,
    sync::oneshot,
    task::JoinSet,
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{
    Connector as TlsConnector, MaybeTlsStream, client_async_tls_with_config,
    tungstenite::{Message, client::IntoClientRequest, http::Uri},
};

/// Owns one outbound registration and all streams opened under it.
#[must_use = "dropping the connector shuts down the bridge"]
pub struct Connector {
    stop: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Connector {
    /// Starts a reconnecting worker. Success means the worker started, not that the broker is online.
    /// Pass the actual local App TLS listener address and a unique, random 32-byte hex channel.
    pub fn start(url: &str, channel: &str, target: SocketAddr) -> Result<Self, String> {
        Self::start_with_access_key(url, channel, target, None)
    }

    /// An explicit key is used only at this WSS endpoint. An empty key selects anonymous access.
    pub fn start_with_access_key(
        url: &str,
        channel: &str,
        mut target: SocketAddr,
        key: Option<&str>,
    ) -> Result<Self, String> {
        if !valid_key(channel) {
            return Err("invalid bridge channel".into());
        }
        if target.port() == 0 || target.ip().is_multicast() {
            return Err("invalid App TLS listener".into());
        }
        if target.ip().is_unspecified() {
            target.set_ip(if target.is_ipv4() {
                Ipv4Addr::LOCALHOST.into()
            } else {
                Ipv6Addr::LOCALHOST.into()
            });
        }
        let mut endpoint = Endpoint::new(url)?;
        endpoint.authorization = match key {
            Some(key) if endpoint.uri.scheme_str() == Some("wss") => {
                super::access::private_bridge_authorization(key)?
            }
            Some(_) => return Err("private bridge requires WSS".into()),
            None => super::access::bridge_authorization(url),
        };
        let endpoint = Arc::new(endpoint);
        let channel = channel.to_owned();
        let runtime = Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(4)
            .build()
            .map_err(|_| "cannot create bridge runtime")?;
        let (stop, stopped) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("work-pair-bridge".into())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = stopped => (),
                        _ = reconnect(endpoint, channel, target) => (),
                    }
                });
                // Drop sockets and cancel tasks even if an OS resolver call is still blocked.
                runtime.shutdown_timeout(Duration::from_millis(200));
            })
            .map_err(|_| "cannot start bridge worker")?;
        Ok(Self {
            stop: Some(stop),
            worker: Some(worker),
        })
    }
}

impl Drop for Connector {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Endpoint {
    uri: Uri,
    host: String,
    port: u16,
    tls: Arc<ClientConfig>,
    authorization: Option<String>,
}

impl Endpoint {
    fn new(url: &str) -> Result<Self, &'static str> {
        const INVALID: &str = "invalid bridge WebSocket endpoint";
        if url.contains('#') || url.chars().any(char::is_whitespace) {
            return Err(INVALID);
        }
        let uri: Uri = url.parse().map_err(|_| INVALID)?;
        let authority = uri.authority().ok_or(INVALID)?;
        let raw = authority.host();
        let host = raw
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(raw);
        ServerName::try_from(host).map_err(|_| INVALID)?;
        let default_port = match uri.scheme_str() {
            Some("wss") => 443,
            Some("ws") if host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) => 80,
            _ => return Err(INVALID),
        };
        // Require an exact path, without userinfo, query credentials or ambiguous ports.
        let port = uri.port_u16().unwrap_or(default_port);
        if port == 0
            || uri.query().is_some()
            || !uri.path().starts_with('/')
            || (authority.as_str() != raw && authority.as_str() != format!("{raw}:{port}"))
        {
            return Err(INVALID);
        }
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| "bridge TLS configuration failed")?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            host: host.to_owned(),
            uri,
            port,
            tls: Arc::new(tls),
            authorization: None,
        })
    }

    async fn connect(&self) -> Outcome<Peer<MaybeTlsStream<TcpStream>>> {
        let tcp = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|_| ())?;
        let _ = tcp.set_nodelay(true);
        let tls = TlsConnector::Rustls(self.tls.clone());
        let mut request = self.uri.clone().into_client_request().map_err(|_| ())?;
        if let Some(value) = &self.authorization {
            let mut header = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(value)
                .map_err(|_| ())?;
            header.set_sensitive(true);
            request.headers_mut().insert("Authorization", header);
        }
        let (socket, _) = client_async_tls_with_config(request, tcp, Some(config()), Some(tls))
            .await
            .map_err(|_| ())?;
        Ok(Peer::new(socket))
    }
}

async fn reconnect(endpoint: Arc<Endpoint>, channel: String, target: SocketAddr) {
    let mut delay = 250_u64;
    loop {
        let started = Instant::now();
        let _ = registration(&endpoint, &channel, target).await;
        if started.elapsed() >= Duration::from_secs(30) {
            delay = 250;
        }
        sleep(Duration::from_millis(rand::random_range(delay / 2..=delay))).await;
        delay = (delay * 2).min(30_000);
    }
}

async fn registration(endpoint: &Arc<Endpoint>, channel: &str, target: SocketAddr) -> Outcome {
    let mut control = timeout(SETUP, async {
        let mut peer = endpoint.connect().await?;
        peer.send(Message::text(format!("listen {channel}")))
            .await?;
        if peer.receive().await? != Message::text("listening") {
            return Err(());
        }
        Ok(peer)
    })
    .await
    .map_err(|_| ())??;
    let mut streams = JoinSet::new();
    let mut rate = Rate::new();
    loop {
        tokio::select! {
            Some(_) = streams.join_next(), if !streams.is_empty() => (),
            request = control.receive() => {
                let Message::Text(request) = request? else { return Err(()); };
                let ticket = request.strip_prefix("open ").filter(|s| valid_key(s)).ok_or(())?;
                if streams.len() >= STREAMS || !rate.allow(32) {
                    control.send(Message::text(format!("reject {ticket}"))).await?;
                    continue;
                }
                streams.spawn(forward(endpoint.clone(), ticket.to_owned(), target));
            }
        }
    }
}

async fn local_stream(target: SocketAddr) -> std::io::Result<TcpStream> {
    let socket = if target.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    // For a listener bound to a specific LAN interface, require that address to be local.
    let mut source = target;
    source.set_port(0);
    socket.bind(source)?;
    let stream = socket.connect(target).await?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

async fn forward(endpoint: Arc<Endpoint>, ticket: String, target: SocketAddr) -> Outcome {
    let (mut peer, mut tcp) = timeout(SETUP, async {
        let mut peer = endpoint.connect().await?;
        let Ok(tcp) = local_stream(target).await else {
            peer.send(Message::text(format!("reject {ticket}"))).await?;
            return Err(());
        };
        peer.send(Message::text(format!("attach {ticket}"))).await?;
        Ok((peer, tcp))
    })
    .await
    .map_err(|_| ())??;
    let mut buf = [0; 16 * 1024];
    loop {
        tokio::select! {
            message = peer.receive() => {
                let Message::Binary(data) = message? else { return Err(()); };
                timeout(SETUP, tcp.write_all(&data)).await.map_err(|_| ())?.map_err(|_| ())?;
            }
            count = tcp.read(&mut buf) => {
                let count = count.map_err(|_| ())?;
                if count == 0 { return peer.send(Message::Close(None)).await; }
                peer.send(Message::binary(buf[..count].to_vec())).await?;
            }
        }
    }
}

/// Validate the advertised route without starting a network connection.
pub fn validate_endpoint(url: &str) -> Result<(), String> {
    Endpoint::new(url).map(drop).map_err(str::to_owned)
}
