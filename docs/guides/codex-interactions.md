# Projects, sessions and messages

**English** · [简体中文](codex-interactions.zh-CN.md)

## Projects and conversations

The title shows the project and session, prefixed by the node for remote or multi-node work. Hover for the full path. Verify the target before editing, installing, committing, pushing or removing anything.

- Use **+** beside Projects to add a folder or node. Use the project row's **+** for a conversation. The header's **…** controls grouping and sorting. Recent sessions omit duplicates already in the tree.
- Expand the attention list for requests, approvals and unread failures. Opening a failure clears its alert. Outstanding requests remain until resolved.
- Press **⌘K** (Ctrl+K on Windows/Linux) to search projects and sessions across connected nodes. Type `>` for actions. Use **⌘F** or **Ctrl+F** for loaded messages, then **Search all history** for older messages or **Include tool output** for tool results. Enter and Shift+Enter move between matches.
- Use the session menu to rename, pin, archive or restore. Archives sync across devices. Recover hidden projects and archives at the bottom of the sidebar. Hiding affects only this device. Removing a project from the node hides it everywhere but keeps files and history. Add the same directory to regain access.
- Open **Context** below the composer for the current node and model. Open Settings via the gear or **⌘,** / **Ctrl+,**.
- Click **Help** beside **New Conversation** to start a regular local rpi session in **Scratch Project**. Each click starts a new session. The folder and history persist. Attach screenshots, copy replies, stop a run or use enabled desktop tools. Reopen, archive or delete the conversation from the sidebar.

Register an existing folder on the selected node. Adding the same folder reuses its project. A busy session prevents node removal of its project. Restore hidden projects from device settings on mobile. Sort sessions by update or creation. Branch, copy and permanent deletion depend on node support. Confirm permanent deletion carefully because the node record cannot be recovered.

## Welcome screen and defaults

Model and reasoning previews belong to the node and project's draft. Changing the model requires reselecting reasoning. First send creates a session and verifies those choices in order. If the draft changed or settings were unconfirmed, verify and send manually. Manual session switches update the corresponding node default and leave other sessions alone. Change the global model in desktop settings for future sessions. Mobile can follow the node or override it locally.

## Send and recover

Use Enter to send and Shift+Enter for a new line outside IME composition. Ordered content supports PNG, JPEG and UTF-8 attachments. Desktop accepts `@` references. Acceptance starts event tracking. Only settlement confirms completion. Reconnection restores snapshots and subscriptions. Uncertain writes retain drafts without automatic retries.

| During a run | Desktop | Mobile |
| --- | --- | --- |
| Queue text | Enter shows **Node · Queued** | **Add to message queue** |
| Send sooner | The up arrow sends text, text file contents and local project attachment paths to this run. Remote images wait for the next turn. **Sent · Awaiting processing** confirms delivery. A tool may finish first. | **Send now** sends queued plain text to the current task once the node confirms withdrawal. A tool may finish first. |
| Prioritize | Play button | **Send next** |
| Attachments, pending changes or earlier local items | **Local · Waiting** continues across session switches. | **Save on this device and send when idle** resumes after returning and syncing. |
| Restart | **Local · Review** | **Paused locally · Check delivery** |
| Uncertain delivery | **Verify Delivery** checks without resending. | **Go back** and check before choosing **Send anyway**. |

Desktop checks running and queued sessions about every two seconds. Node queues are shared across devices and claimed messages enter history. Each device holds up to 8 local follow-ups per session privately until sent. Failed saves retain drafts. Check history, queue and model before prioritizing, restoring or removing items. Stop, resume and approvals depend on capabilities and state.

## Goals and the desktop queue

When a session has `rpi-goal` loaded and the node supports reading goal state, the current goal appears above the composer. It shares a panel with follow-ups and stays visible below the list when you collapse or scroll the queue. Only messages count toward the queue total. Hover over a long title to read it in full.

Use pause or resume to control the goal. Paused time is excluded. The trash button asks for confirmation before clearing the goal. The pencil loads the goal into an empty composer for review and leaves existing drafts intact. Sending the edited command replaces the goal, restarts the timer and resets turn and time limits.

## Verification

[Desktop](desktop-user-guide.md) · [Providers](provider-management.md) · [Desktop limits](../../apps/work-desktop/README.md) · [Mobile limits](../../apps/work-mobile/README.md) · [Interaction rules](../architecture/session-interactions.md) · [Tests](../../tests/README.md) · [Historical Web behavior](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/codex-interactions.md)
