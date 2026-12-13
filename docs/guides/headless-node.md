# Headless node and CLI

**English** · [简体中文](headless-node.zh-CN.md)

Desktop and `rpi-work serve` use the same workspace implementation. Both clean up owned work and child processes on normal exit. Use `task desktop -- --connect http://127.0.0.1:13031/` for a client window that leaves the external node running.

**Use one owner per data directory.** Connect and authenticate explicitly to an existing node. An occupied port cannot establish identity. Independent directories do not synchronize.

## Start the foreground node

```shell
cargo build --locked -p work-cli --bin rpi-work
```

Inject a nonempty `RPI_WORK_HTTP_PASSWORD` securely through the process environment or a credential manager. If unset, `RPI_HTTP_PASSWORD` is accepted. Missing passwords fail before directory creation. Use one of these commands for an installed binary or a source checkout.

```shell
rpi-work serve
cargo run --locked -p work-cli --bin rpi-work -- serve
```

- Set `RPI_WORK_RPI_BIN` or allow lookup beside the executable, on PATH, in macOS Homebrew prefixes, managed installs and Cargo's user directory. Missing runtimes report searched paths without downloading.
- Default storage is `~/.rpi/workrpi/data/node` or an existing platform directory. `RPI_WORK_HOME` sets the root and `RPI_WORK_DATA_DIR` overrides data. The owner shares `node.lock`, `rpc/`, `node-id` and `sharing.json` with desktop.
- `RPI_WORK_PROJECTS_ROOT` must be absolute. Invalid values fail startup. Browsing and creation default to `<data>/managed-projects`. `folders [PATH]` accepts explicit paths.
- See [HTTP configuration](desktop-http.md#configuration). Binding defaults to `0.0.0.0:13031` with sharing and Web off on first use. Set `RPI_WORK_HTTP_BIND=127.0.0.1` for local use. Limit plain HTTP to trusted networks. Use same-origin HTTPS publicly. Provide `RPI_WORK_HTTP_ASSETS` or declare an existing same-origin proxy with `RPI_WORK_HTTP_WEB_PORT` for Web. Configure network access separately.
- HTTP setup failure releases ownership and exits nonzero. Desktop can still use local RPC after an HTTP failure.

### Readiness

Wait for one complete LF-terminated JSON line on stdout.

```json
{"ready":true,"address":"http://127.0.0.1:13031/","nodeId":"persistent-node-id","sharingEnabled":true,"webHosted":false,"webEnabled":false,"webUrl":""}
```

`address` is the bound origin. Check actual reachability separately. `ready` covers HTTP startup only. Disabled or damaged preferences can produce `sharingEnabled:false` and 403 responses. Stop the owner before restoring `sharing.json` through trusted local administration. It contains `allow_sharing` only. Running processes do not reload file edits.

Nonblocking pipe publication has one 15-second deadline including retries and partial writes. Ignore incomplete prefixes. Corrupt preferences may include a fixed `warning`. Failed publication cleans up and exits nonzero. Fatal stderr output is best effort. Synchronous file or device stalls are outside this guarantee. Runtime, path and lock errors report JSON `kind`, `message`, optional `searched` and `canInstall` without credentials.

## Graceful shutdown

Use Ctrl+C or Unix SIGTERM. With `rpi-work serve --shutdown-stdin`, a supervisor can close stdin to stop. Default mode ignores EOF. There is no HTTP shutdown command.

Shutdown stops HTTP acceptance, drains accepted requests, waits for workspace children, releases the executor and finally the lock. After 10 seconds unconfirmed cleanup returns an error and holds resources until cleanup or exit. Allow sufficient time and manage the process tree externally. Forced termination cannot guarantee cleanup. Service installation, daemonization, startup, restarts and log rotation are external responsibilities.

## Connect with the CLI

HTTP defaults to `http://127.0.0.1:13031/`. `--url` or `--node` overrides `RPI_WORK_URL`. Use an HTTP(S) origin without credentials, paths, query or fragment. For independent upstream `rpi-http`, use `--url http://127.0.0.1:13030/`. Invalid UTF-8 in effective target or transport fails before credentials or connection. Help and serve ignore client environment.

Set `RPI_WORK_PASSWORD` securely or use higher-priority `--password-stdin` with one UTF-8 line (4096 bytes including newline) followed by EOF within 15 seconds. Each command authenticates independently. Cookies live only in memory. `auth` does not persist login and `logout` affects only this credential. `required:false` alone cannot prove authentication.

```shell
rpi-work --help
rpi-work auth
rpi-work projects
rpi-work project-create "Demo" "/absolute/project/path"
rpi-work session-create PROJECT_ID
rpi-work session-rename SESSION_ID "New title"
rpi-work prompt SESSION_ID "Hello"
rpi-work state SESSION_ID
rpi-work history SESSION_ID
rpi-work watch SESSION_ID
rpi-work abort SESSION_ID
rpi-work dialog-reply SESSION_ID REQUEST_ID 'true'
rpi-work --node https://node.example/ sessions
```

Also available are `health`, `capabilities`, `folders [PATH]`, `sessions`, `models SESSION_ID` and `tools SESSION_ID`. Project creation defaults to `initGit=false`. Check node and session capabilities. RPC and ACP validate replies independently, including outstanding requests, generations and options for ACP.

Output is JSON or JSONL for `watch`. Errors use stderr and nonzero status. Help and invalid commands run before connection. Authentication and individual actions have 15-second deadlines. Ctrl+C stops watching without aborting a task. A prompt ACK means accepted. After a write timeout check state before any retry.

### Native diagnostics

Select direct RPC or ACP explicitly for legacy diagnostics.

```shell
RPI_WORK_TRANSPORT=rpc rpi-work agent-info
RPI_WORK_TRANSPORT=rpc rpi-work state
RPI_WORK_TRANSPORT=acp rpi-work load-session SESSION_ID
```

In PowerShell set `$env:RPI_WORK_TRANSPORT='rpc'` and remove it afterward. HTTP state, history, models, tools and prompt require session IDs. Check `--help`. Unknown transports fail. `serve` remains a host command.

## Verification

Run from the root with isolated data, home, random loopback ports and protocol fixtures to check authentication, locking, readiness, shutdown and restart.

```shell
cargo build --locked -p work-cli -p work-node-service --bin rpi-work --bin work-server-rpc-fixture
python3 tests/e2e/verify-headless-node.py
```

Verify platform signals, native UI, services and Android devices separately.
