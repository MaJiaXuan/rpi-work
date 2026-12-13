# Collaboration networking and verification

**English** · [简体中文](collaboration-network.zh-CN.md)

## Pair before remote discovery

Follow [connection and QR instructions](node-connection.md). Desktop and phone share the node's projects, sessions and history. Collaboration and browser access have independent switches. Pausing collaboration invalidates external sessions and subscriptions. Turning it off also revokes bindings and disables automatic startup. Local work continues.

- Nearby discovery uses LAN mDNS. Pairing tries direct App HTTPS first, then a configured bridge. The client verifies the certificate and node identity before exchanging a single-use 120-second ticket.
- Under **Settings → Collaboration → Remote Discovery**, enable **Allow Remote Pairing and Reconnection** and restart when prompted. With a working pairing service, Android and iOS can pair over Wi-Fi or mobile data. The phone saves its device key in secure storage and renews access automatically. Revoke individual devices on the computer by binding ID.
- Android opens paired nodes from Recents. First connections try HTTPS directly for about two seconds and allow about 30 seconds for roaming if needed. Paths share fingerprint, address and identity. Password login as `work` may require the displayed fingerprint and six-digit TOTP after HTTP `428`. Ordinary logins provide no roaming credential.
- Read cached data during outages. Revalidate identity and login before switching nodes. HTTPS carries reads and commands. WebSocket subscriptions resume using snapshots and event sequence numbers. Inspect uncertain sends before retrying.

## Routes and deployment

Desktop and Android share `rpi-node` connectivity. `rpi-node-discovery` resolves authenticated endpoints by binding ID without LAN broadcasts of bindings. The [mobile SDK](../../apps/work-mobile/README.md#local-build) handles forwarding, pinning, timeouts and recovery. Configure `remoteAccess.routes` for ordered hole punching, relay or auto. The default has one rendezvous entry. [Change endpoints](node-connection.md#configure-routes-and-change-domains) through the authenticated node.

Remaining stages share the time budget and release previous forwarding on transition. Reconnects can prefer the last verified route. Certificate mismatch stops connection. Diagnostics report the verified mode and entry index. Confirm actual traffic separately in C09.

## Device isolation

Forwarding listens only on loopback. Tunnel TCP targets the paired virtual address `10.201.17.2` and actual App TLS port. Replies pass while unsolicited inbound, peer traffic, other ports and subnet forwarding are blocked. Without `isolation = app-tls-only-v1` in the extension's private control directory, desktop disables EasyTier and its credentials. LAN login remains. Update each phone. Rules cover the private tunnel and preserve normal networking and node permissions.

## Acceptance cases

Use two isolated nodes, two phones and independent networks or Android cellular service. For successful routes check project listing, original history and one streamed settlement. Record paths, timing, failure stage and node ID without tickets, cookies or private keys.

| ID | Exercise and expected result |
| --- | --- |
| C01 | Toggle discovery, connections and Web on wired and wireless networks. Expect one entry per node, known-address access without discovery and independent Web and local tasks. |
| C02 | Pair on mobile data with direct access blocked. Verify success through the bridge and failure when it stops. Repeat with an invalid pin and verify rejection. |
| C03 | Try camera, gallery and desktop import. Reject expired, reused, mismatched certificate and wrong identity codes before exchange as applicable. |
| C04 | Test valid and invalid pins, leading-zero TOTP and Bitwarden. Check HTTP 428, a custom explicit port and nearby prefill of 13033. |
| C05 | Pair on Wi-Fi, close and reopen over cellular. Verify HTTPS and WebSocket continuity. A login-only control has only cache if direct access fails. |
| C06 | Switch Wi-Fi to cellular and back during generation, background once and disconnect immediately after send. Expect replay and settlement without duplicates or automatic resend. |
| C07 | Revoke phone A, leave B active, restart and retest. Check LAN login, session expiry, credential expiry and re-pairing independently. |
| C08 | Keep B online while A fails, expires or changes identity. Cancel switching and verify late results cannot displace B. |
| C09 | Isolate direct, each of two P2P entries and one relay. Check connection types and forwarding counters. Rendezvous entries forward no application traffic. Total outage leaves cache readable. |
| C10 | Check simultaneous phones over direct and relayed connections. Both reach App TLS and WebSocket. Peer access, inbound and other ports fail. A reachable control stays available. |
| C11 | An older extension without isolation disables EasyTier. Direct access and the separate bridge remain available. |
| C12 | Refresh a domain via the original verified route. Retire it and restart. Keep the binding ID, ignore mismatches and retry failed storage writes without dropping login. |

## Automation

Run Rust checks from the root.

```sh
cargo test --locked -p work-node-host mdns --lib
cargo test --locked -p work-host --features test-fixtures --test setup_flow
cargo test --locked -p work-http-runtime
cargo test --locked -p work-node-service \
  --test qr_auth --test mobile_tls --test independent_entrances \
  --test realtime_ws --test realtime_client_safety
```

Run Flutter checks under `apps/work-mobile`.

```sh
flutter test test/pairing_code_test.dart test/pairing_ui_test.dart \
  test/pinned_transport_test.dart test/node_client_test.dart \
  test/workspace_ui_test.dart
```

Build both [integration fixtures](../../apps/work-mobile/README.md#real-node-protocol-tests) first. The [EasyTier script](../../tools/review/smoke-easytier.py) checks isolated relay, credentials, HTTPS, WebSocket and revocation. Add `--p2p` for loopback peers. [Test commands](../../tests/README.md). C02–C07, autofill, persistent storage and C09 need device and network evidence.

## Historical baseline on 2026-12-12

Before multiple routes, `4dd3520b` with macOS ARM64 `rpi-node v0.1.6` recorded 66 Rust passes, two skipped runtime installs, 250 Flutter passes, clean analysis and an isolated integration pass. Relay reconnects took 10.55 and 10.68 seconds. Three relay runs passed with `aes-gcm`, revocation and direct fallback. Public entries returned 101 only. Android devices, four-stage switching and official relay traffic remained unverified. [Review](../reviews/collaboration-gaps.md)
