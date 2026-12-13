# Connecting to a node

**English** · [简体中文](node-connection.zh-CN.md)

A node owns its projects, sessions and history. Clients on the same node see the same records. [Ownership](../design/node-session-ownership.md)

## Desktop connections

Run `task desktop` for the local workspace or `task desktop -- --connect HTTP(S)_ORIGIN` with `RPI_WORK_PASSWORD` for a running node. Install `rpi-node` when prompted. Nearby, manual, recent, QR and command-line connections all require it. Client-side sharing may stay off. Only verified LAN announcements appear nearby. Successful addresses enter local recents. Choose the node when adding a project. Resolve unsaved edits before removing a node. Remote tasks continue.

## Connect a computer or phone

On the host, open **Settings → Collaboration**, enable local collaboration, prepare `rpi-node` and restart as prompted. Turn on **Allow WorkrPi Connections**. Check the address and certificate fingerprint on the host.

- **Settings → Collaboration → Connect to Another Computer** offers nearby nodes, manual addresses, recent connections and QR images. Enable **LAN Discovery** on the host for local announcements. Disconnect to keep the recent entry. Removing the node from the sidebar also clears that entry, even offline. Saved passwords and remote data remain.
- For a one-time login, use **Connect a Phone → QR Authorization → Issue Code**. Scan with WorkrPi, check the address and tap **Authorize and open**. Each code works once for up to two minutes. The phone page also offers the Android download.
- For Android roaming, open **Settings → Collaboration → Remote Discovery**. Check **Requirements**, enable **Support Roaming** and **Allow Paired Devices to Find This Computer Remotely**, then restart if prompted. Choose **Manage Devices** if already paired, then **Bind Device**. Check **Allow This Device to Discover This Computer** and click **Issue Pairing Code**. Scan while the computer is reachable. Verify the address and tap **Bind and sign in**. Check the binding ID and saved status in **Connection diagnostics**. Reopen from **Recent connections** after changing networks. Credentials expire after 30 days or on revocation.
- Under **Sign-in and Security → Shared Password**, use **Set Password** or **Change Password**. Saving invalidates existing logins and unused codes immediately. For **Two-Factor Authentication**, scan with an authenticator and enter six digits. This applies to desktop and mobile password logins. QR and Web sign-in remain independent of 2FA.
- **Settings → Collaboration → Browser Access** controls Web access and **Web Trusted Domains** separately. Web uses the same password.

Pause connections to suspend client access. Turning local collaboration off also revokes all remote bindings and disables automatic startup. Local tasks and Web settings remain intact.

## One-time QR authorization

Use the phone camera or photo picker. On macOS, Windows or Linux import the QR image under Connect to Another Computer. Confirm the address. Clients check the TLS fingerprint and node identity before exchanging the ticket. Issue a fresh code per device or after expiry. Desktop image import requires direct access to the computer. A plain address QR only fills the address.

Desktop authorization lasts for this node window. After closing it, scan again or use the normal collaboration address and password. [Mobile](../../apps/work-mobile/README.md) can reopen cached sessions and resync. HTTPS defaults to `13033`. Set `RPI_WORK_APP_TLS_PUBLIC_URL` to a reachable HTTPS origin for forwarding or multiple interfaces. [HTTP settings](desktop-http.md)

## Shared password and two-factor authentication

Use account `work` on mobile. Check the app certificate under addresses and certificates. Enable 2FA in sign-in settings. Generate a binding QR if needed, scan with a TOTP app and save the six-digit code. To replace an authenticator, rebind and save a fresh code. This invalidates the old authenticator. For manual setup copy the secret or `otpauth://` link into a compatible app such as Bitwarden. Use TOTP, SHA-1, six digits and 30 seconds. CLI and `--connect` accept `RPI_WORK_VERIFICATION_CODE`.

## Roaming between networks

Pair on a reachable network such as the same Wi-Fi. Ordinary QR login, password login and iOS do not provision roaming. Android can use direct or configured roaming routes with the same pinned certificate. Revoke individual IDs on the computer. Forgetting on mobile only clears local data. If saving failed, revoke that ID before retrying. Renew expired app logins independently.

Each node has an EasyTier private network managed by `rpi-node`. Isolation defaults on. Update desktop, extension and Android together, restart and reconnect. Isolation upgrades alone need no new pairing. Without extension isolation support, roaming is disabled and LAN login remains. The tunnel permits application traffic only to the paired computer's App TLS port. Phones reject inbound peers and the computer does not forward to peers or the LAN. Ordinary Wi-Fi, Web and project permissions remain unchanged. [Network checks](collaboration-network.md)

### Configure routes and change domains

The default rendezvous address is `wss://rpi-net.bigfisharc.cn`. Edit `settings.json` under Settings → General → Advanced, substitute your deployment addresses and restart.

```json
{
  "remoteAccess": {
    "enabled": true,
    "discoverable": true,
    "routes": [
      {"mode": "p2p", "url": "wss://new.example/mesh"},
      {"mode": "p2p", "url": "udp://backup.example:11010"},
      {"mode": "relay", "url": "tcp://relay.example:11010"}
    ]
  }
}
```

- Supply 1–8 unique addresses in initial dial order. Use `p2p` for hole punching, `relay` for relay only or `auto` for EasyTier selection.
- Use a full `wss://` upgrade path or `tcp://` / `udp://` with port. Both ends need access and EasyTier secure mode. Remove legacy `relay`, `privatePeer` and `officialRelay` when migrating to `routes`.
- Update all three components for initial support. For later domain changes, add the new address first and keep the old until the phone reconnects. After fingerprint, identity, login and binding ID checks, secure storage updates the list. Credentials, expiry and App HTTPS address remain.
- If all old routes are gone, reconnect once over the original HTTPS address, for example from the LAN. Renew expired login first. Verify and bind again after identity or certificate changes.

Standalone extensions accept `--node=service --node-easytier` and `RPI_NODE_EASYTIER_PEERS` as an address array. Work stores modes independently. Legacy `RPI_NODE_EASYTIER_RELAY` still works.
