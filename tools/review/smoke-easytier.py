#!/usr/bin/env python3
"""Verify WorkrPi device isolation and App TLS over a local EasyTier relay or direct peers."""

import argparse
import base64
from contextlib import ExitStack, closing
import ctypes
import hashlib
import http.client
import json
import os
import queue
from pathlib import Path
import secrets
import select
import socket
import ssl
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit


DESKTOP_IP = "10.201.17.2"
# Deterministic virtual addresses let us probe both directions. Production uses DHCP.
FIRST_IP = "10.201.17.3"
SECOND_IP = "10.201.17.4"
CONTROL_IP = "10.201.17.5"


def bound_socket():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    sock.listen()
    return sock


def free_ports(count):
    # Hold all reservations until we have a distinct listener for every path.
    with ExitStack() as stack:
        return [stack.enter_context(closing(bound_socket())).getsockname()[1] for _ in range(count)]


def stop(process):
    if process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def start_peer(stack, binary, folder, name, config):
    path = folder / f"{name}.toml"
    path.write_text(f'instance_name = "{name}"\n' + config, encoding="utf-8")
    # EasyTier prints the configuration on startup, including the network key.
    environment = {name: value for name, value in os.environ.items() if not name.startswith("ET_")}
    process = subprocess.Popen(
        [binary, "-c", path, "--rpc-portal", "0", "--secure-mode", "true"],
        cwd=folder,
        env=environment,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    stack.callback(stop, process)
    return process


def peer_config(
    ip, listeners, network, key, relay=None, *, credential=None, storage=None,
    mode="relay", encryption_algorithm=None,
):
    address = f'ipv4 = "{ip}"' if ip else "dhcp = true"
    config = f"{address}\nlisteners = {json.dumps(listeners)}\n"
    if storage is not None:
        config += f"credential_file = {json.dumps(str(storage))}\n"
    config += f'\n[network_identity]\nnetwork_name = "{network}"\n'
    if key is not None:
        config += f'network_secret = "{key}"\n'
    config += "\n[secure_mode]\nenabled = true\n"
    if credential is not None:
        config += f'local_private_key = "{credential}"\n'
    config += """
[flags]
no_tun = true
enable_ipv6 = false
disable_kcp_input = true
disable_quic_input = true
"""
    if mode == "relay":
        config += "disable_p2p = true\n"
    elif mode == "p2p":
        config += "p2p_only = true\n"
    if encryption_algorithm is not None:
        config += f"encryption_algorithm = {json.dumps(encryption_algorithm)}\n"
    if storage is not None or credential is not None:
        config += "disable_relay_data = true\n"
    if relay is not None:
        config += f'\n[[peer]]\nuri = "{relay}"\n'

    return config


def forward(listen_port, target_port, destination=DESKTOP_IP):
    return f'''
[[port_forward]]
bind_addr = "127.0.0.1:{listen_port}"
dst_addr = "{destination}:{target_port}"
proto = "tcp"
'''


class SDK:
    def __init__(self, path):
        self.library = ctypes.CDLL(str(path))
        self.library.run_network_instance.argtypes = [ctypes.c_char_p]
        self.library.retain_network_instance.argtypes = [ctypes.POINTER(ctypes.c_char_p), ctypes.c_size_t]
        self.library.workrpi_easytier_credentials.argtypes = [ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t]
        self.library.workrpi_easytier_credentials.restype = ctypes.c_ssize_t

    def start(self, name, config):
        assert self.library.run_network_instance(f'instance_name = "{name}"\n{config}'.encode()) == 0, name

    def retain(self, *names):
        array = (ctypes.c_char_p * len(names))(*(name.encode() for name in names))
        assert self.library.retain_network_instance(array if names else None, len(names)) == 0

    def credentials(self, op, **arguments):
        output = ctypes.create_string_buffer(8192)
        body = json.dumps({"op": op, **arguments}).encode()
        size = self.library.workrpi_easytier_credentials(body, output, len(output))
        if size < 0:
            raise OSError("EasyTier credential service unavailable")
        return json.loads(output.raw[:size])


def eventually(action, timeout=35):
    deadline = time.monotonic() + timeout
    while True:
        try:
            return action()
        except (OSError, http.client.HTTPException):
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.25)


class PinnedConnection(http.client.HTTPSConnection):
    def __init__(self, origin, dial_port, pin):
        super().__init__(origin.hostname, origin.port, timeout=3)
        self.dial_port = dial_port
        self.pin = pin

    def connect(self):
        # Preserve the real WorkrPi authority while dialing a local TCP forward.
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        with socket.create_connection(("127.0.0.1", self.dial_port), timeout=self.timeout) as raw:
            tls = context.wrap_socket(raw, server_hostname=self.host)
        if hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest() != self.pin:
            tls.close()
            raise AssertionError("WorkrPi certificate fingerprint mismatch")
        self.sock = tls


def get_json(client, method, path, expected=200, body=None, headers=None):
    client.request(method, path, body, {"X-RPI-Web": "1", **(headers or {})})
    response = client.getresponse()
    assert response.status == expected, f"{method} {path}: HTTP {response.status}"
    return json.loads(response.read()), response.headers


def check_websocket(client, cookie, transport):
    key = base64.b64encode(secrets.token_bytes(16)).decode()
    client.request(
        "GET", transport["path"], headers={
            "Cookie": cookie,
            "X-RPI-Web": "1",
            "Connection": "Upgrade",
            "Upgrade": "websocket",
            "Sec-WebSocket-Version": "13",
            "Sec-WebSocket-Key": key,
            "Sec-WebSocket-Protocol": transport["subprotocol"],
        },
    )
    response = client.getresponse()
    assert response.status == 101, f"WebSocket upgrade: HTTP {response.status}"
    assert response.getheader("Sec-WebSocket-Protocol") == transport["subprotocol"]
    assert response.fp is not None
    opcode, length_byte = response.fp.read(2)
    assert opcode == 0x81 and length_byte <= 126, "Expected server text frame"
    size = length_byte if length_byte < 126 else int.from_bytes(response.fp.read(2), "big")
    assert json.loads(response.fp.read(size))["type"] == "hello"
    response.close()


def verify(args):
    with ExitStack() as stack:
        folder = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="work-easytier-smoke-")))
        # Reserve ports without listening to keep the simulated offline
        # origin and contact unavailable throughout the mobile SDK check.
        def offline_port():
            reserved = stack.enter_context(closing(socket.socket()))
            reserved.bind(("127.0.0.1", 0))
            return reserved.getsockname()[1]
        unavailable, no_peer = offline_port(), offline_port()
        fixture = subprocess.Popen(
            [args.node, args.rpc, "--web-proxy", "--mobile-tls"],
            cwd=folder,
            env={**os.environ, "WORK_FIXTURE_TLS_HOST": "127.0.0.1", "TMPDIR": str(folder),
                 "WORK_FIXTURE_ALLOWED_HOST": f"127.0.0.1:{unavailable}"},
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )
        stack.callback(stop, fixture)
        output = queue.Queue(maxsize=1)
        assert fixture.stdout is not None
        threading.Thread(target=lambda: output.put(fixture.stdout.readline()), daemon=True).start()
        try:
            ready = json.loads(output.get(timeout=12))
        except queue.Empty as error:
            raise RuntimeError("WorkrPi fixture did not start") from error
        origin = urlsplit(ready["tlsUrl"])
        pin = ready["certSha256"]
        with closing(PinnedConnection(origin, origin.port, pin)) as client:
            health, _ = get_json(client, "GET", "/api/v1/health")
            assert health["nodeId"] == ready["nodeId"]
            _, headers = get_json(
                client, "POST", "/api/v1/auth/qr/redeem",
                body=json.dumps({"ticket": ready["tlsTicket"]}),
                headers={"Content-Type": "application/json"},
            )
            cookie = headers["Set-Cookie"].split(";", 1)[0]

        unrelated = stack.enter_context(closing(bound_socket()))
        (
            relay_port, allowed_port, second_port, outsider_port, denied_port, old_key_port,
            to_first, to_second, to_control, from_admin, control_port,
        ) = free_ports(11)
        relay = f"tcp://127.0.0.1:{relay_port}"
        network, key = f"work-{secrets.token_hex(16)}", secrets.token_hex(32)
        # In P2P mode the desktop itself listens on loopback. There is no relay
        # process, and the clients cannot fall back to a relayed data path.
        mode = "p2p" if args.p2p else "relay"
        desktop_config = peer_config(
            DESKTOP_IP, [relay] if args.p2p else [], network, key,
            None if args.p2p else relay, storage=folder / "credentials.json",
            mode="auto", encryption_algorithm="aes-gcm",
        ) + f'''
[[acl.acl_v1.chains]]
name = "workrpi_tls"
chain_type = 1
enabled = true
default_action = 2

[[acl.acl_v1.chains.rules]]
name = "allow_workrpi_app"
priority = 1000
protocol = 1
ports = ["{origin.port}"]
action = 1
enabled = true
destination_ips = ["{DESKTOP_IP}/32"]

[[acl.acl_v1.chains]]
name = "no_subnets"
chain_type = 3
enabled = true
default_action = 2
'''
        # Test-only probes. The same local TLS fixture is reachable at the
        # same port on an unfiltered control peer but not on either phone.
        desktop_config += forward(from_admin, origin.port, FIRST_IP)
        desktop_config += forward(to_control, origin.port, CONTROL_IP)
        if not args.p2p:
            relay_config = peer_config("10.201.17.1", [relay], "work-relay", "")
            shared = start_peer(stack, args.easytier, folder, "relay", relay_config)

            def check_relay_listener():
                assert shared.poll() is None, "Shared EasyTier relay exited during startup"
                with socket.create_connection(("127.0.0.1", relay_port), timeout=1):
                    pass

            eventually(check_relay_listener)
        sdk = SDK(args.sdk)
        stack.callback(sdk.retain)
        sdk.start("work-node", desktop_config)
        if args.network_sdk:
            # Exercise the mobile native ABI, real userspace SDK and pinned
            # HTTPS+WS. The original port and the first P2P contact are down.
            device = eventually(lambda: sdk.credentials("issue"))
            data = {
                "origin": f"https://127.0.0.1:{unavailable}",
                "pin": pin, "cookie": cookie, "expected": f"{mode}-2",
                "binding": {
                    "id": device["id"], "credential": device["credential"],
                    "network": network, "port": origin.port,
                    "routes": [
                        {"url": f"tcp://127.0.0.1:{no_peer}", "mode": "p2p"},
                        {"url": relay, "mode": mode},
                    ],
                },
            }
            subprocess.run(
                ["dart", "tool/smoke_node_network.dart", args.network_sdk, args.sdk],
                cwd=Path(__file__).resolve().parents[2] / "apps/work-mobile",
                input=json.dumps(data).encode(), check=True, timeout=70,
            )
            sdk.credentials("revoke", id=device["id"])
            print(f"Verified rpi-node mobile SDK fallback to {mode}, HTTPS and WebSocket.", flush=True)
        first = eventually(lambda: sdk.credentials("issue"))
        second = sdk.credentials("issue")
        assert first["id"] != second["id"] and first["credential"] != second["credential"]
        assert len(sdk.credentials("list")) == 2

        def app_config(credential, port, address=None):
            # Use fixed IPs and extra test listeners for negative isolation probes.
            client = peer_config(address, [], network, None, relay, credential=credential, mode=mode)
            return client + forward(port, origin.port) + f'''
[[acl.acl_v1.chains]]
name = "no_inbound"
chain_type = 1
enabled = true
default_action = 2

[[acl.acl_v1.chains]]
name = "no_subnets"
chain_type = 3
enabled = true
default_action = 2

[[acl.acl_v1.chains]]
name = "desktop_only"
chain_type = 2
enabled = true
default_action = 2

[[acl.acl_v1.chains.rules]]
name = "allow_desktop_tls"
priority = 1000
protocol = 1
destination_ips = ["{DESKTOP_IP}/32"]
ports = ["{origin.port}"]
action = 1
enabled = true
'''

        def verify_https(port):
            with closing(PinnedConnection(origin, port, pin)) as client:
                transport, _ = get_json(client, "GET", "/api/v1/transports", headers={"Cookie": cookie})
                check_websocket(client, cookie, transport)

        def blocked(port):
            with closing(PinnedConnection(origin, port, pin)) as client:
                try:
                    get_json(client, "GET", "/api/v1/health")
                except (OSError, http.client.HTTPException):
                    return True
            return False

        sdk.start("app", app_config(first["credential"], allowed_port, FIRST_IP)
                  + forward(to_second, origin.port, SECOND_IP))
        eventually(lambda: verify_https(allowed_port))
        sdk.start("second", app_config(second["credential"], second_port, SECOND_IP)
                  + forward(to_first, origin.port, FIRST_IP))
        eventually(lambda: verify_https(second_port))

        # The control has no client ACL. It must be able to receive a connection
        # and reach App TLS, but the desktop must still block its other ports.
        control = sdk.credentials("issue")
        sdk.start("control", peer_config(CONTROL_IP, [], network, None, relay,
                                         credential=control["credential"], mode=mode)
                  + forward(control_port, origin.port)
                  + forward(denied_port, unrelated.getsockname()[1]))
        eventually(lambda: verify_https(to_control))
        eventually(lambda: verify_https(control_port))
        for port, label in [(from_admin, "desktop to phone"), (to_first, "B to A"), (to_second, "A to B")]:
            # A missing or unbound local forward must not count as isolation.
            with socket.create_connection(("127.0.0.1", port), timeout=3):
                pass
            assert blocked(port), f"Unsolicited connection succeeded: {label}"
        with socket.create_connection(("127.0.0.1", denied_port), timeout=3) as connection:
            connection.sendall(b"unexpected service")
            assert not select.select([unrelated], [], [], 2)[0], "EasyTier reached another host port"
        # Confirm the failures above did not coincide with the mesh going down.
        for port in (allowed_port, second_port, to_control):
            verify_https(port)
        sdk.credentials("revoke", id=control["id"])
        if args.p2p:
            print("Verified isolated phones and App TLS over direct EasyTier peers.")
            return

        unknown = base64.b64encode(secrets.token_bytes(32)).decode()
        sdk.start("outsider", app_config(unknown, outsider_port))
        sdk.start("old-key", peer_config(None, [], network, secrets.token_hex(32), relay)
                  + forward(old_key_port, origin.port))
        assert shared.poll() is None, "Shared EasyTier relay exited"
        for _ in range(3):
            assert blocked(outsider_port), "An unregistered EasyTier credential reached App TLS"
        assert blocked(old_key_port), "An invalid network secret reached App TLS"

        sdk.credentials("revoke", id=first["id"])
        assert {entry["id"] for entry in sdk.credentials("list")} == {second["id"]}
        def check_revoked():
            if not blocked(allowed_port):
                raise OSError("Revoked credential still active")
        eventually(check_revoked)
        eventually(lambda: verify_https(second_port))

        sdk.retain()
        sdk.start("work-node", desktop_config)
        remaining = eventually(lambda: sdk.credentials("list"))
        assert {entry["id"] for entry in remaining} == {second["id"]}
        sdk.start("returning", app_config(second["credential"], second_port))
        eventually(lambda: verify_https(second_port))
        sdk.start("revoked", app_config(first["credential"], allowed_port))
        assert blocked(allowed_port), "Revoked credential rejoined after restart"

        stop(shared)
        assert blocked(second_port), "The paired client reached App TLS after the relay stopped"

        # Opening a direct socket again must keep the same session credentials.
        with closing(PinnedConnection(origin, origin.port, pin)) as client:
            direct_transport, _ = get_json(
                client, "GET", "/api/v1/transports", headers={"Cookie": cookie}
            )
            check_websocket(client, cookie, direct_transport)

        print("Verified isolated phones, App TLS only, HTTPS and WebSocket over the relay, "
              "credential revocation and restart, relay dependency, and direct access.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--p2p", action="store_true", help="Test isolation with direct loopback peers")
    parser.add_argument("--network-sdk", type=lambda value: Path(value).resolve(strict=True),
                        help="Host build of the rpi-node mobile library for Dart integration")
    parser.add_argument("easytier", type=lambda value: Path(value).resolve(strict=True))
    parser.add_argument("node", type=lambda value: Path(value).resolve(strict=True))
    parser.add_argument("rpc", type=lambda value: Path(value).resolve(strict=True))
    parser.add_argument("sdk", type=lambda value: Path(value).resolve(strict=True))
    verify(parser.parse_args())


if __name__ == "__main__":
    main()
