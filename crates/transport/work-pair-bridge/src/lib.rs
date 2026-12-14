//! Rendezvous for opaque, end-to-end pinned App TLS streams.

pub mod access;
mod broker;
mod connector;

pub use broker::serve;
pub use connector::{Connector, validate_endpoint};

use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
};

pub const DEFAULT_PATH: &str = "/workrpi/v1/bridge";
const STREAMS: usize = 16;
const SETUP: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(60);
const MAX_MESSAGE: usize = 256 * 1024;

// Peer errors end one connection. Never propagate a handshake, frame or URL to logs.
type Outcome<T = ()> = Result<T, ()>;

fn valid_key(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_MESSAGE * 2)
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
}

struct Rate {
    start: Instant,
    count: usize,
}

impl Rate {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            count: 0,
        }
    }

    fn allow(&mut self, limit: usize) -> bool {
        if self.start.elapsed() >= Duration::from_secs(1) {
            *self = Self::new();
        }
        if self.count >= limit {
            return false;
        }
        self.count += 1;
        true
    }
}

struct Peer<S> {
    socket: WebSocketStream<S>,
    deadline: Instant,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Peer<S> {
    fn new(socket: WebSocketStream<S>) -> Self {
        Self {
            socket,
            deadline: Instant::now() + SILENCE,
        }
    }

    async fn send(&mut self, message: Message) -> Outcome {
        timeout(SETUP, self.socket.send(message))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())
    }

    async fn receive(&mut self) -> Outcome<Message> {
        loop {
            let message = timeout_at(self.deadline, self.socket.next())
                .await
                .map_err(|_| ())?
                .ok_or(())?
                .map_err(|_| ())?;
            self.deadline = Instant::now() + SILENCE;
            match message {
                // Tungstenite queues the matching pong and flushes it on the next poll.
                Message::Ping(_) | Message::Pong(_) => continue,
                Message::Text(_) | Message::Binary(_) => return Ok(message),
                _ => return Err(()),
            }
        }
    }
}
