# Local worker sessions for rpi-agent-flow

**English** · [简体中文](rpi-agent-flow.zh-CN.md)

Use [project actions and sessions](work-plugin-spec.md#project-actions-and-sessions) for ordinary plugins. The legacy orchestration APIs below require `--features agent-flow-preview` in both desktop and installer builds. The default desktop omits this orchestration module and the Mess client.

The preview host adds four local desktop actions to the inspector protocol. Each action requires an archive grant, a session-scoped inspector and the local node. The desktop derives the project path, session ID, plugin ID and archive digest from the live binding. Panels never supply shell commands, worktree paths or arbitrary session IDs.

After approval via `desktop.openProjectSession`, a project panel can reference its conversation within that window using `source` formatted as `<key>:<tools>`. Pass it to `desktop.startAgentFlow` or `desktop.openAgentFlowWorker`. Use `desktop.observeAgentFlow` with `{source}` or `{source,history:true}` for a one-shot query. Unbound, archived, cross-project and stale registrations are rejected. Other operations remain session-scoped.

| Capability | Request | Result |
| --- | --- | --- |
| `desktop.startAgentFlow` | `{goal, parallel, tasks:[{role,task,deps}]}` | Native review followed by a batch ID. Start is a write. Do not automatically retry an unconfirmed request. |
| `desktop.observeAgentFlow` | `{subscribe:true}` | Initial `agentFlow` projection and subsequent `hostState` updates through the existing grant-checked bridge. False unsubscribes. |
| `desktop.controlAgentFlow` | `{id,index,attempt,operation,text?,task?}` | Submit one reviewed worker control request. |
| `desktop.observeAgentFlow` | `{history:true}` | List up to 24 recent valid checkpoint summaries without changing subscriptions. |
| `desktop.controlAgentFlow` | `{operation:"restore",id}` | Review a saved batch and reserve it for reconciliation. The receipt identifies the batch. Follow the subscription for results. |
| `desktop.openAgentFlowWorker` | `{id,index}` | Open the zero-based worker in the caller's latest batch. The destination comes from the registry. |

Plans are limited to 2400 UTF-8 bytes, 1–8 tasks and 1–6 concurrent workers. Dependencies are unique one-based references to earlier tasks. The desktop confirms a batch before dispatch. A native sheet can temporarily suspend the panel. The window revalidates navigation, ownership and the archive grant after confirmation. A task gets a new branch and worktree at the batch's original HEAD, a registered local project and a native RPI session with the selected model and tool policy. Unspecified settings use session defaults. Worktrees are not security boundaries. Upstream reports and paths are data for downstream tasks. No commits, merges or destructive cleanups are automated.

The workspace client owns native event cursors, connection recovery and transcript access. The desktop observes each managed prompt through `SessionConnection`, including tool state and public text. The bridge coalesces visible changes every 250 ms. It excludes reasoning, tool arguments and raw tool output. Main-lane settlement is required for success. A failed or unconfirmed predecessor prevents dependent dispatch. A 30-minute observation timeout does not abort the worker. Check the native conversation before starting another attempt.

The in-memory registry keeps at most 16 batches per desktop node, one latest batch per owner. A panel remount can resume viewing the batch while the node remains connected. Sessions and Git worktrees persist separately. Relaunching the desktop leaves the queue paused.

## Mess rooms and A2A

The desktop links the client and wire modules of `rpi-mess` 0.1.5 at the upstream release commit. The Mess server already supplies the `rpi-a2a-core` adapter. Agent Flow does not implement another HTTP listener, membership store or task queue. Human and agent memberships are loaded through the official client from the node user's state directory. The panel supplies a room UUID and kind only. Show the server origin, room, member and operation to the user before connecting or writing.

`desktop.controlAgentFlow` handles `roomBind`, `roomPost`, `roomClaim`, `roomFinish` and `roomLeave`. `desktop.observeAgentFlow` reads `roomPage` for the current batch and binding key. Omit `after` to show the latest eight messages. After an empty initial read, poll with `after: 0` to read from the beginning. For a positive `after`, pass the matching `messageId` as `anchor`. While `hasMore` is true, continue with the last message's sequence and UUID. The panel polls while the room view is open. The in-memory binding and claim are excluded from checkpoints. Worker transfers use the existing reviewed `continue` or `steer` paths. Posting does not finish a task. A confirmed result is visible via A2A `GetTask` for requests that entered through the Mess adapter. Use a dedicated agent membership to avoid competing with a standalone worker. If disconnected, check the room before reclaiming after lease expiry.

Before updating the plugin, finish pending claims and exchanges or disconnect the room. A changed archive digest prevents the new panel from managing the previous binding. If that binding blocks a new batch, use the original trusted archive to resolve pending work or disconnect. If the archive is unavailable, check that all batches are idle and save any temporary messages you need before fully quitting and reopening WorkrPi. This clears temporary rooms and pending reply links. For external rooms, verify task status in Mess and wait for lease expiry before reclaiming unfinished work.

Run `python3 tests/e2e/agent-flow-mess.py <desktop-test-bin> <rpi> <rpi-mess>` to exercise the official adapter and a temporary loopback model. The fixture creates disposable memberships and shuts down its listeners.

### Create a local team

The workflow icon beside the model selector opens Agent Flow. With an isolated batch open, choose Team communication and confirm the one-click local team action. `roomCreate` accepts only the batch ID and worker count. The native confirmation shows the current roster. The desktop starts its bundled `rpi-mess` on an ephemeral loopback port and uses the official invitations, `Client::join` and membership store. No room ID or invitation is needed. Each current worker gets its own Agent identity. Creating a room does not invoke a model or authorize automatic replies.

Closing the panel keeps the team available. Disconnecting, replacing the batch or exiting normally releases the temporary server and room data. Recreate the room to include workers added later. For queued tasks, A2A or persistent history, connect to an existing server. Older desktop builds use the text-only compatibility entry.

### Directed questions

A worker can finish its turn with `QUESTION: #2 Which platforms should we cover?`. Enroll the helper in the same room using a separate agent invitation. For that `rpi-mess join` invocation only, set `RPI_MESS_STATE_DIR` to `agent-flow/worker-2` under the original Mess state directory (default `~/.rpi/mess`). Use a distinct membership per number. Reconnect as a human to match the server origin and room roster. Duplicate identities are excluded. Check the roles because a room reuses numbered profiles across batches.

After confirmation, `roomAsk` sends a human mention to a helper who finished their assignment. The desktop resumes that session upon a matching receipt. Review the helper's reply and confirm `roomAnswer` to post a linked reply as the enrolled agent and resume the requester. Both actions use `desktop.controlAgentFlow`, check both worker attempts and the room binding, and accept up to 2400 UTF-8 bytes of editable public text. Each batch tracks one exchange in memory. Disconnecting or restarting drops the link without replay. If a worker changes attempts or fails, inspect the original sessions before disconnecting. Ordinary mentions and replies leave A2A task state unchanged.

A space, tab or newline may separate the worker number from the question. During peer exchanges the checkpoint keeps the helper’s original `deliveryReport` separate from the latest turn in `text`. Downstream prompts, report forwarding and summaries use the delivery. Coordinator review receives the latest peer turn separately. A busy `roomPage` returns `busy: true` without advancing the cursor. The next successful read clears transient read errors independently of send receipts.

### Automatic exchanges

With both workers already configured for no tools and the batch idle, open the directed question in Team communication. Select one to three rounds and confirm `roomAutomate` in the native `desktop.controlAgentFlow` dialog. The grant covers this batch, room, worker pair and current attempts. The host supplies the question. Edited drafts and workers with tools stay on the manual path. Each round reserves up to two model prompts without tools. Provider retries, billing, coordinator reviews and downstream tasks are separate. Existing model, tool and approval settings stay in effect.

The first directed question, same-direction follow-ups and the helper's `ANSWER:` text are public to the room. Each send requires a matching `Client::watch` event at the acknowledged sequence. Only settled local worker output can supply the next prompt. Incoming chat and A2A tasks cannot trigger execution. Identity changes, subscription failure, repeated content or invalid output stop automation for review. `roomRevoke` stops future steps. Submitted work may finish. Closing the panel leaves the grant active. Restarting the desktop discards it without replay.

## Team templates and model selection

In isolated mode, `desktop.observeAgentFlow` accepts `{models:true}` and returns a bounded list of `{provider,id}` pairs from the bound source session. The panel offers development, read-only audit and documentation presets. Presets populate an editable plan and have no independent execution authority. Each task, including a reviewed `add`, can specify `model` and `tools`. An optional `coordinatorModel` belongs to the plan. Each model includes both provider and ID. The same 2400-byte limit covers all options.

Omitted tools or `default` preserve the session configuration. `read` selects `read`, `edit` adds `edit` and `write`, `develop` also adds `bash`, and `none` selects zero tools. Explicit profiles start with exact native resources. Workers check the model-effective tool list before each managed prompt. The coordinator always uses `none`. The host verifies explicit model choices in each destination session, applies them without changing global defaults and reads the runtime state back. A missing model or mismatched policy prevents submission. The checkpoint preserves choices for pending and resumed tasks. Draft mode keeps its existing tool schema.

## Git delivery

Both operations use `desktop.controlAgentFlow` with separate native confirmations. `inspect` takes the batch `id` and returns `items` for completed workers once the batch is idle. The host computes the net change against the batch base, including non-ignored new files. Root `.rpi/` entries are excluded. Common sensitive paths, binary files, links and submodules can prevent review. Path filtering cannot identify secrets inside ordinary source files. Only complete nonempty previews include a SHA-256 digest. The desktop keeps the digests in memory and excludes patch bodies from batch snapshots and coordinator prompts.

`integrate` takes `id` and an ascending `selection` of `{index,attempt,digest}`. The host derives all paths and refs, verifies each linked checkout and recomputes every digest before creating a new integration branch and worktree at the batch base. Each selected patch must pass `git apply --check --index` before staging. A conflict preserves prior successful patches in the new checkout. The latest receipt includes its branch, path, applied one-based worker numbers, error and whitespace check status. Review `git diff --cached` and run project tests there. This workflow creates no commits and does not preserve individual worker commit history.

## Integration checks and repair suggestions

After a clean trial integration, `desktop.controlAgentFlow` accepts `{operation:"verify",id,token,suite}`. The single-use token comes from the latest integration receipt. The allowed suites are `git`, `cargo`, `npm` and `python`. The host shows the exact command and directory for every run. Commands run in the integration checkout with the local user's privileges and a 180-second limit. Project scripts may write files or access the network. Package manager offline flags do not sandbox tests.

The host checks the repository, branch, base commit, index tree and unexpected working changes before and after execution. The subscription reports the command, status, elapsed time and exit code. A bounded output tail is available in memory only. The checkpoint keeps the receipt without the log. Interrupted checks never restart automatically. New worker assignments invalidate the prior receipt.

After failure or conflict, `{operation:"diagnose",id,token,text}` requests one separately confirmed tool-free review. The model gets the reviewed excerpt, integration outcome and regular worker summaries. The excerpt becomes part of that session. Suggested responses and tasks require independent approval. Reinspect the worker changes, create a new integration and rerun checks after a repair. Run the ignored `data::agent_flow::verification::tests::local_suites` test separately with Cargo, npm and Python installed.

## Coordinator review

`desktop.controlAgentFlow` accepts `coordinate` and `pause` with the batch ID, reserved index `8` and the current `coordinator.revision` in `attempt`. `desktop.openAgentFlowWorker` opens that session at index `8`. The eight worker slots keep indices 0 through 7. The coordinator runs in the originating project with exact native resources and no model tools. Each review verifies the live effective tool list before sending a prompt.

Enabling review requires confirmation and permits up to three rounds. The scheduler sends one summary request when the dispatch queue becomes idle, including the task graph, attempts, outcomes and bounded public report excerpts. When a new dispatch supersedes a review, the old advice is discarded. Pausing affects future reviews. Recovery restores saved advice with automatic review disabled. Timeout, failed verification or invalid JSON pauses review. Suggestions only populate editable drafts. Sending a reply or adding a task still requires the normal native confirmation.

## Recovery

The local desktop atomically replaces a JSON checkpoint in `agent-flow-v1` in its config directory. The plugin ID, archive digest, project and originating conversation determine the storage scope. The most recent 24 valid records appear in the list. Older files remain on disk. Each file includes the plan, worker paths and branch names, session and project IDs, attempt counters, bounded public excerpts and up to 40 inbox entries, which can include instruction excerpts. The node owns the transcript. The desktop excludes reasoning, raw tool results and pending prompt bodies from its checkpoint. Changing the archive digest separates the history. Earlier in-memory versions have no checkpoints.

Restoration requires native confirmation. The desktop checks the file fingerprint again after confirmation. It validates the original workspace, linked repository, branch and session bindings. Confirmed questions and reports remain available. For an interrupted dispatch, the last user message must start with the exact batch, worker and attempt marker. A main-lane settlement is required to recover a result. A cold snapshot containing only `operation_finished` is insufficient. An uncertain result blocks its dependents. An active matching turn can be observed again. Only first-attempt tasks still waiting without a checkout or session can start on recovery, subject to their dependencies. The desktop never resends a pending control request. A checkpoint write failure before a prompt prevents submission.

| Control operation | Allowed state | Effect |
| --- | --- | --- |
| `steer` | Running | Queue text and await a nonempty steering receipt |
| `stop` | Running or awaiting approval | Request abort, then wait for settlement |
| `continue` | Completed, question, failed or stopped | Send an additional prompt in the same session |
| `retry` | Failed or stopped | Resume the existing workspace with the original task |
| `cancel` | Waiting without a session | Cancel undispatched work |
| `add` | Batch with a base commit | Append a validated task using the original concurrency limit and worktree base |

`desktop.controlAgentFlow` accepts `{id,index,attempt,operation,text?,task?}`. The index is zero-based. Attempts start at 1. For `add`, supply the next index, attempt 0 and a task with one-based dependencies. Each write requires a native confirmation and is revalidated after consent. A submitted operation is not a completion receipt. The host keeps a bounded inbox of 40 events, including steering admissions, questions, aborts and outcomes. A `QUESTION:` response stops that attempt and blocks descendants until answered. A requeued attempt can release previously blocked descendants but cannot automatically repeat completed work. The live session connection checks the prior settlement to avoid mistaking an earlier turn for the current one.

## Test

Run `cargo test --locked --manifest-path apps/work-desktop/Cargo.toml --features agent-flow-preview --bin work-desktop data::agent_flow`. Pass the resulting test executable and a local rpi path to `python3 tests/e2e/agent-flow.py <test-executable> <rpi>`. The test uses a loopback provider and separate temporary directories. It verifies concurrent workers, streamed text before completion, four distinct branches, parent edits excluded from each checkout, question and answer in the same session, delivery of both reports, new work after dispatch, steering, stopping and retry in the original workspace. A second run reopens the local workspace, counts model requests and checks stale confirmations, malformed dependencies, unknown outcomes and a changed branch.
