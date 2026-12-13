use super::{HEARTBEAT, Outcome, Peer, Rate, SETUP, STREAMS, config, valid_key};
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    task::JoinSet,
    time::{Instant, interval_at, sleep, timeout},
};
use tokio_tungstenite::{
    accept_hdr_async_with_config,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
        http::StatusCode,
    },
};

type Socket = Peer<TcpStream>;
type Shared = Arc<Mutex<Registry>>;

const CONNECTIONS: usize = 512;
const ROUTES: usize = 128;
const PENDING: usize = 64;

#[derive(Default)]
struct Registry {
    routes: HashMap<String, Route>,
    pending: HashMap<String, oneshot::Sender<Socket>>,
}

struct Route {
    requests: mpsc::Sender<String>,
    streams: Arc<Semaphore>,
    rate: Rate,
}

/// Run the plaintext WebSocket broker behind a TLS-terminating reverse proxy.
/// Dropping this future aborts all owned connections and discards the registry.
pub async fn serve(listener: TcpListener, path: &str) -> io::Result<()> {
    if !path.starts_with('/') || path.contains(['?', '#']) || path.chars().any(char::is_whitespace)
    {
        return Err(io::Error::other("invalid bridge path"));
    }
    let path: Arc<str> = path.into();
    let registry = Shared::default();
    let mut tasks = JoinSet::new();
    let mut rate = Rate::new();
    loop {
        tokio::select! {
            Some(_) = tasks.join_next(), if !tasks.is_empty() => (),
            result = listener.accept() => {
                let Ok((tcp, _)) = result else {
                    sleep(Duration::from_millis(100)).await;
                    continue;
                };
                if tasks.len() < CONNECTIONS && rate.allow(128) {
                    tasks.spawn(handle(tcp, path.clone(), registry.clone()));
                }
            }
        }
    }
}

async fn handle(tcp: TcpStream, path: Arc<str>, registry: Shared) -> Outcome {
    let _ = tcp.set_nodelay(true);
    let (mut peer, command) = timeout(SETUP, async {
        #[allow(
            clippy::result_large_err,
            reason = "Tungstenite requires an unboxed HTTP response"
        )]
        let check = |req: &Request, res: Response| {
            if req.uri().path_and_query().map(|value| value.as_str()) != Some(&*path) {
                let mut error = tokio_tungstenite::tungstenite::http::Response::new(None);
                *error.status_mut() = StatusCode::NOT_FOUND;
                return Err(error);
            }
            Ok(res)
        };
        let socket = accept_hdr_async_with_config(tcp, check, Some(config()))
            .await
            .map_err(|_| ())?;
        let mut peer = Peer::new(socket);
        let Message::Text(command) = peer.receive().await? else {
            return Err(());
        };
        Ok((peer, command))
    })
    .await
    .map_err(|_| ())??;
    let (verb, key) = command
        .split_once(' ')
        .filter(|(_, key)| valid_key(key))
        .ok_or(())?;
    match verb {
        "listen" => register(&mut peer, key, &registry).await,
        "join" => join(&mut peer, key, &registry).await,
        "attach" | "reject" => {
            // Consume the ticket exactly once. Dropping the sender reports failure immediately.
            let sender = registry.lock().unwrap().pending.remove(key).ok_or(())?;
            if verb == "attach" {
                return sender.send(peer).map_err(|_| ());
            }
            drop(sender);
        }
        _ => (),
    }
    peer.send(Message::Close(None)).await
}

async fn register(peer: &mut Socket, channel: &str, registry: &Shared) {
    let (requests, mut incoming) = mpsc::channel(STREAMS);
    {
        let mut state = registry.lock().unwrap();
        if state.routes.len() >= ROUTES || state.routes.contains_key(channel) {
            return;
        }
        state.routes.insert(
            channel.into(),
            Route {
                requests,
                streams: Arc::new(Semaphore::new(STREAMS)),
                rate: Rate::new(),
            },
        );
    }
    let _ = control(peer, &mut incoming, registry).await;
    registry.lock().unwrap().routes.remove(channel);
}

async fn control(
    peer: &mut Socket,
    incoming: &mut mpsc::Receiver<String>,
    registry: &Shared,
) -> Outcome {
    peer.send(Message::text("listening")).await?;
    let mut ping = interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
    loop {
        tokio::select! {
            _ = ping.tick() => peer.send(Message::Ping(Default::default())).await?,
            ticket = incoming.recv() => {
                let ticket = ticket.ok_or(())?;
                if registry.lock().unwrap().pending.contains_key(&ticket) {
                    peer.send(Message::text(format!("open {ticket}"))).await?;
                }
            }
            reply = peer.receive() => {
                let Message::Text(reply) = reply? else { return Err(()); };
                let ticket = reply.strip_prefix("reject ").filter(|s| valid_key(s)).ok_or(())?;
                registry.lock().unwrap().pending.remove(ticket);
            }
        }
    }
}

struct Pending {
    ticket: String,
    control: mpsc::Sender<String>,
    socket: oneshot::Receiver<Socket>,
    _permit: OwnedSemaphorePermit,
}

impl Registry {
    fn request(&mut self, channel: &str) -> Option<Pending> {
        if self.pending.len() >= PENDING {
            return None;
        }
        let route = self.routes.get_mut(channel)?;
        if !route.rate.allow(32) {
            return None;
        }
        let permit = route.streams.clone().try_acquire_owned().ok()?;
        let ticket = format!(
            "{:032x}{:032x}",
            rand::random::<u128>(),
            rand::random::<u128>()
        );
        let (sender, socket) = oneshot::channel();
        route.requests.try_send(ticket.clone()).ok()?;
        self.pending.insert(ticket.clone(), sender);
        Some(Pending {
            ticket,
            control: route.requests.clone(),
            socket,
            _permit: permit,
        })
    }
}

async fn join(client: &mut Socket, channel: &str, registry: &Shared) {
    let Some(mut pending) = registry.lock().unwrap().request(channel) else {
        return;
    };
    let result = tokio::select! {
        socket = &mut pending.socket => socket.ok(),
        _ = pending.control.closed() => None,
        _ = sleep(SETUP) => None,
        // Disconnect or data before ready cancels the reservation.
        _ = client.receive() => None,
    };
    registry.lock().unwrap().pending.remove(&pending.ticket);
    if let Some(mut node) = result {
        tokio::select! {
            _ = pending.control.closed() => (),
            _ = relay(client, &mut node) => (),
        }
        let _ = node.send(Message::Close(None)).await;
    }
}

async fn relay(client: &mut Socket, node: &mut Socket) -> Outcome {
    client.send(Message::text("ready")).await?;
    let mut ping = interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
    loop {
        tokio::select! {
            _ = ping.tick() => {
                client.send(Message::Ping(Default::default())).await?;
                node.send(Message::Ping(Default::default())).await?;
            }
            message = client.receive() => {
                let Message::Binary(bytes) = message? else { return Err(()); };
                node.send(Message::Binary(bytes)).await?;
            }
            message = node.receive() => {
                let Message::Binary(bytes) = message? else { return Err(()); };
                client.send(Message::Binary(bytes)).await?;
            }
        }
    }
}
