# Chat with a running node

**English** · [简体中文](live-chat.zh-CN.md)

Run `task desktop` at the repository root for local detection and startup. Use `task desktop -- --sample` for a layout sample. Add a node in settings or connect directly.

```sh
task desktop -- --connect http://127.0.0.1:13031
```

Set `RPI_WORK_PASSWORD` when prompted for authentication. Desktop tasks load the root `.env.local`. [Node connections](node-connection.md)

## Choose a runtime

- `task`, `task dev`, `task dev:desktop` and `task desktop` launch desktop for local or remote work.
- `rpi-work serve` starts a foreground [headless node](headless-node.md).
- `task node` starts independent upstream `rpi-http` on port `13030` with its own data.

## Check progress

Create a session in a project and send a message. Acceptance, first output and settlement are separate stages. After disconnection the client restores subscriptions and reconciles snapshots. Check state and receipts before retrying uncertain writes. [Interactions](codex-interactions.md) · [Realtime protocol](../architecture/realtime.md)

## Local verification

Use the [workspace, desktop or mobile tests](../../tests/README.md). Isolated fixtures check authentication, events and receipts without calling a model.
