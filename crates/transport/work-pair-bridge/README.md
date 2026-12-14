# WorkrPi pair bridge

**English** · [简体中文](README.zh-CN.md)

One broker process pairs outbound WebSockets from nodes and mobile clients. The public proxy terminates outer WSS. The App TLS listener on the node terminates the inner TLS stream. Keep certificate pinning and all application authentication inside that stream. The proxy and broker can see routing capabilities, stream sizes and timing. Neither needs an App credential or the App TLS private key.

## Managed edge and key rotation

Caddy checks every WebSocket upgrade on the managed host. The bridge uses an Authorization header. EasyTier only accepts URLs, so it uses a separate derived path token that Caddy strips before forwarding. Keep the bridge on loopback and the EasyTier upstream private to the proxy. Protect proxy configuration, control files and logs. Direct public access to either upstream would bypass the gate. The managed EasyTier service uses `disable_relay_data = true` for signaling only. The bridge can still forward pinned TLS streams.

1. Generate 32 random bytes as 64 lowercase hexadecimal characters. Store this string without a newline in GitHub Actions secret `RPI_WORK_RELAY_PASSWORD` and its lowercase SHA-256 hex digest in Actions variable `RPI_WORK_RELAY_SHA256`. Keep a private backup. Use a dedicated secret independent of node passwords, device keys and signing keys.
2. Supply both values in the deployment environment. Run `python3 scripts/ci/relay-access.py --caddy-dir "$PRIVATE_DIR" --upstream "$EASYTIER_UPSTREAM"` with a hostname or IPv4 address and port. Install both private snippets under the managed Caddy host, remove the old open routes, validate and reload. Verify both endpoints reject missing and incorrect credentials and accept the current key.
3. Tag and manual builds check the fingerprint and verify the desktop, CLI and APK binaries. Rust uses the build environment and Flutter uses a temporary `--dart-define-from-file`. PR builds receive no release key. Rotation requires updating desktops and phones together. Custom hosts receive no managed credentials.

A shared key distributed in client binaries is extractable. Keep certificate pinning, device signatures, user authentication and rate limits enabled.

## Deployment

Build from the workspace root with `cargo build --release -p work-pair-bridge`. Run `target/release/work-pair-bridge` as an unprivileged service. The listener speaks plaintext HTTP Upgrade. Keep it private to the reverse proxy.

| Setting | Default | Meaning |
| --- | --- | --- |
| `RPI_WORK_BRIDGE_BIND` | `127.0.0.1:13034` | Literal socket address |
| `RPI_WORK_BRIDGE_PATH` | `/workrpi/v1/bridge` | Exact request path, including the leading slash |

Use a public certificate trusted by WebPKI. Route every connection for the endpoint to the same broker process. Tickets and registrations live only in memory. A broker restart closes active streams and nodes register again automatically. Clients must open fresh streams.

Example Nginx configuration for `wss://bridge.example.org/workrpi/v1/bridge` inside the `http` block

```nginx
limit_req_zone $binary_remote_addr zone=bridge_rate:10m rate=20r/s;
limit_conn_zone $binary_remote_addr zone=bridge_conns:10m;

server {
    listen 443 ssl;
    server_name bridge.example.org;
    ssl_certificate /etc/nginx/certs/bridge.fullchain.pem;
    ssl_certificate_key /etc/nginx/certs/bridge.key;
    access_log off;

    location = /workrpi/v1/bridge {
        limit_req zone=bridge_rate burst=40 nodelay;
        limit_conn bridge_conns 64;
        proxy_pass http://127.0.0.1:13034;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_set_header Host $host;
        proxy_buffering off;
        proxy_read_timeout 90s;
        proxy_send_timeout 90s;
    }
    location / { return 404; }
}
```

Set the same custom path on the proxy, broker and both clients if needed. Keep URLs free of query strings, userinfo and fragments. Disable request and frame tracing in the proxy and host, including verbose Tungstenite logging. Apply per-IP limits at the proxy where the source IP is known. Adjust the example for clients behind a shared NAT. The broker ignores forwarded IP headers.

## Connector and wire protocol

Call `work_pair_bridge::Connector::start(url, channel, target)` with the exact endpoint and the fixed local App TLS listener socket address. Wildcard addresses map to the corresponding loopback address. The connector binds its local TCP source to the target IP. Keep the returned handle for the listener lifetime. Startup validates configuration and starts a dedicated worker. Registration is asynchronous with jittered exponential retry up to 30 seconds. Dropping the handle stops the worker and closes its streams. Only literal loopback IPs may use `ws://` for local testing.

Generate a unique channel from 32 cryptographically random bytes per node, encoded as 64 lowercase hex digits. Protect it like a bearer capability. Anyone who learns it can join the route or attempt registration when it is offline. Rotate it on disclosure. Never put the channel, tickets or App credentials in request URLs or logs.

1. The node sends `listen <channel>` on a persistent control WebSocket. The broker replies `listening` and rejects duplicate registrations.
2. For each TCP stream, the mobile client opens a new WebSocket to the exact same URL, sends `join <channel>` as the first text message, and waits for `ready`. An unavailable or overloaded route closes the connection.
3. The broker sends `open <ticket>` to the node. The node opens another outbound WebSocket and connects to its fixed App TLS listener. It sends `attach <ticket>` on success or `reject <ticket>` on failure. Tickets are random, single-use and expire after 10 seconds.
4. After attachment the broker sends `ready` to the client. Start pinned TLS immediately. Carry only binary messages, each at most 256 KiB, treating their concatenation as a byte stream in each direction. WebSocket message boundaries need not match TLS records. Opening independent streams permits concurrent HTTP and WebSocket sessions.

The broker admits up to 128 new connections per second, 512 connection handlers, 128 registered channels and 64 pending joins. A paired handler owns both sockets. Each channel permits 16 pending or active streams and 32 joins per second. Both peers must support WebSocket ping/pong. The broker pings every 20 seconds. Connections with no incoming frames for 60 seconds, handshakes or writes stalled for 10 seconds, and streams whose registration ends are closed.

Run `cargo test -p work-pair-bridge` for the local loopback tests.
