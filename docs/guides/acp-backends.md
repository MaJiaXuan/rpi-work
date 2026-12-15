# ACP backends and session bindings

**English** · [简体中文](acp-backends.zh-CN.md)

Open **Settings → Agents → Default agent** on the desktop and select an agent advertised by the node. RPI is the initial default. Claude, Codex, OpenCode and Pi use their own `configOptions` for models and reasoning.

## Switching sessions

Save the local preference, then click the project's **+** or send your first welcome message. The agent starts in that project directory, including a Git worktree. Existing sessions retain their bindings. Workbench and agent session IDs are separate. If the selected backend is unavailable after switching nodes, choose another available backend.

The node workspace owns the agent process. Leaving the page keeps work running. Stop explicitly. Deleting removes the binding and managed process while agent-native history may remain. Local desktop and `work-node-service` share an owner. Check remote discovery, creation, configuration and reply capabilities. Unsupported requests fail without launching a client-side agent.

Installed means the executable was found. Test connection creates a blank temporary ACP session without a prompt. Availability confirms the handshake only. Sign in or configure models if prompted, retest and manually resend the retained draft.

Click the agent icon or model name in the composer to search agents, providers and models. Browse agents on the left, check the selected model on the right and adjust reasoning with the slider below. On desktop, the gear opens agent settings. New chats use RPI unless you set a different desktop default. Existing chats show the agent bound by the node.

On desktop and mobile, switching agents requires confirmation to start a new chat. Your existing chat and default agent stay unchanged and your draft stays unsent. ACP agents provide their models and reasoning levels after connection. ACP changes stay in that session and leave RPI defaults intact.

Recovery requires real load/resume support. Failures surface without inventing a replacement session. Workbench fork/clone is unavailable. Verify support for resources, queues, compaction, BTW restrictions and multimodal input independently.

## Installation

For local setup choose one-click installation. WorkrPi uses npm from [Node.js 22.19+](https://nodejs.org/en/download) under the desktop configuration's `agents/` directory, then rechecks after initialization. Explicit paths and environment overrides take priority. Expand the row to sign in, configure models or test a trusted executable.

### Pi model source

Use `/login` and `/model` in the terminal for independent Pi settings. Managed local Pi can reuse a saved custom provider with a standard API, key and model list after permission. OAuth, additional authentication headers and manual Pi executables are excluded. Newly started processes receive the key and children may inherit it. WorkrPi stores definitions and environment references separately. Switch to independent configuration to stop sharing with future processes. Running sessions continue.

### Manual and remote setup

Install and sign in on the actual node host. Expand the agent row for instructions.

| Agent | Installation | Entry point | Previously checked versions |
| --- | --- | --- | --- |
| Claude | `npm install -g @agentclientprotocol/claude-agent-acp` | `claude-agent-acp` | 0.99.1 / Claude Code 2.1.282 |
| Codex | `npm install -g @agentclientprotocol/codex-acp` | `codex-acp` | 2.5.0 / Codex CLI 0.154.0 |
| OpenCode | [Installer](https://opencode.ai/docs/#install) | `opencode acp` | 1.4.3 |
| Pi | `npm install -g @earendil-works/pi-coding-agent pi-acp` | `pi-acp` and `pi` on PATH | 0.0.35 / Pi 1.8.0 handshake |

For a global pnpm install, use e.g. `pnpm add -g @agentclientprotocol/claude-agent-acp`. Automatic detection checks managed installs and the node's PATH first, then `PNPM_HOME/bin` and `PNPM_HOME`. If `PNPM_HOME` is unset or relative, the defaults are `~/Library/pnpm` on macOS, `$XDG_DATA_HOME/pnpm` (normally `~/.local/share/pnpm`) on Linux and `%LOCALAPPDATA%\pnpm` on Windows. Check custom locations with `pnpm bin -g`. Clear stale overrides with **Restore auto-detection**, then choose **Recheck Agents** and **Test Connection**.

On Windows, known Claude, Codex and Pi entries referenced by standard pnpm shims are launched directly with `node.exe`. For other layouts configure the paths explicitly as described below.

Redetect agents. On Unix use `command -v` and select the executable with the folder button. Ensure `node` is available for `/usr/bin/env node`. Restart in the updated environment, for example `/Applications/WorkrPi.app/Contents/MacOS/WorkrPi` on macOS.

Set an absolute path or a single executable name in an absolute PATH directory. Arguments are JSON string arrays. OpenCode defaults to `["acp"]`.

| Backend | Executable | Arguments |
| --- | --- | --- |
| Claude | `RPI_WORK_CLAUDE_ACP_BIN` | `RPI_WORK_CLAUDE_ACP_ARGS` |
| Codex | `RPI_WORK_CODEX_ACP_BIN` | `RPI_WORK_CODEX_ACP_ARGS` |
| OpenCode | `RPI_WORK_OPENCODE_ACP_BIN` | `RPI_WORK_OPENCODE_ACP_ARGS` |
| Pi | `RPI_WORK_PI_ACP_BIN` | `RPI_WORK_PI_ACP_ARGS` |

### Windows

Select `opencode.exe` directly. For npm adapters configure `node.exe` and the installed entry file in PowerShell.

```powershell
$node = (Get-Command node.exe -ErrorAction Stop).Source
$packages = npm root -g

$env:RPI_WORK_CLAUDE_ACP_BIN = $node
$env:RPI_WORK_CLAUDE_ACP_ARGS = ConvertTo-Json -InputObject @((Join-Path $packages '@agentclientprotocol/claude-agent-acp/dist/index.js')) -Compress

$env:RPI_WORK_CODEX_ACP_BIN = $node
$env:RPI_WORK_CODEX_ACP_ARGS = ConvertTo-Json -InputObject @((Join-Path $packages '@agentclientprotocol/codex-acp/dist/index.js')) -Compress

$env:RPI_WORK_PI_ACP_BIN = $node
$env:RPI_WORK_PI_ACP_ARGS = ConvertTo-Json -InputObject @((Join-Path $packages 'pi-acp/dist/index.js')) -Compress
$env:Path = "$(npm prefix -g);$env:Path"
```

Restore automatic detection before using executable variables. Launch from this shell or configure and restart the node service.

## Persistence and permissions

- `<data>/rpc/agent-sessions.json` schema 1 stores bindings, summaries and plaintext history. Protect the directory. Commands and credentials are excluded.
- Text checkpoints occur at most every 250 ms. Permission, tool and turn events persist immediately. A crash can lose recent text. On restart interrupted output is marked failed once. Resume filters historical replay and cancels permission requests during restoration.
- Permission IDs distinguish session, process generation and numeric versus string IDs. Stale or duplicate replies fail. Agents receive original option IDs.
- Cancellation uses ACP notifications. Prompt deadlines are ten minutes and ordinary controls 30 seconds. Timeout or consumer failure cleans up the process. Agents run as the local user. Examine permission mode changes carefully. Connection tests do not approve tools.

## Connection results and verification scope

An earlier no-tools `ACP_OK` smoke run initialized Claude, Codex and OpenCode. Claude returned `ACP_OK` with `end_turn`. Codex and OpenCode exceeded 60 seconds for unknown reasons. Codex login passed and OpenCode had no saved provider credentials. See local `artifacts/acp-live-handshake.json` and `artifacts/acp-live-prompt.json`.

Build [acp-fixture](../../tests/README.md) for Rust and desktop checks. Use [smoke-acp-agents.mjs](../../tools/review/smoke-acp-agents.mjs) with explicit `--prompt` for a model call. Check `SessionAccess`, `SessionConfiguration` and actual node responses. Historical browser evidence and isolated HTTP tests do not establish current WebView, Android or model behavior. [Interactions](codex-interactions.md) · [Historical review](../archive/codex-visual-review.md)
