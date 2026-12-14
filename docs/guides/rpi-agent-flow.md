# Local worker sessions for rpi-agent-flow

**English** · [简体中文](rpi-agent-flow.zh-CN.md)

The preview host adds four local desktop actions to the inspector protocol. Each action requires an archive grant, a session-scoped inspector and the local node. The desktop derives the project path, session ID, plugin ID and archive digest from the live binding. Panels never supply shell commands, worktree paths or arbitrary session IDs.

| Capability | Request | Result |
| --- | --- | --- |
| `desktop.startAgentFlow` | `{goal, parallel, tasks:[{role,task,deps}]}` | Native review followed by a batch ID. Start is a write. Do not automatically retry an unconfirmed request. |
| `desktop.observeAgentFlow` | `{subscribe:true}` | Initial `agentFlow` projection and subsequent `hostState` updates through the existing grant-checked bridge. False unsubscribes. |
| `desktop.controlAgentFlow` | `{id,index,attempt,operation,text?,task?}` | Submit one reviewed worker control request. |
| `desktop.observeAgentFlow` | `{history:true}` | List up to 24 recent valid checkpoint summaries without changing subscriptions. |
| `desktop.controlAgentFlow` | `{operation:"restore",id}` | Review a saved batch and reserve it for reconciliation. The receipt identifies the batch. Follow the subscription for results. |
| `desktop.openAgentFlowWorker` | `{id,index}` | Open the zero-based worker in the caller's latest batch. The destination comes from the registry. |

Plans are limited to 2400 UTF-8 bytes, 1–8 tasks and 1–6 concurrent workers. Dependencies are unique one-based references to earlier tasks. The desktop confirms a batch before dispatch. A native sheet can temporarily suspend the panel. The window revalidates navigation, ownership and the archive grant after confirmation. A task gets a new branch and worktree at the batch's original HEAD, a registered local project and a native RPI session with the new project's defaults. Worktrees are not security boundaries. Upstream reports and paths are data for downstream tasks. No commits, merges or destructive cleanups are automated.

The workspace client owns native event cursors, connection recovery and transcript access. The desktop observes each managed prompt through `SessionConnection`, including tool state and public text. The bridge coalesces visible changes every 250 ms. It excludes reasoning, tool arguments and raw tool output. Main-lane settlement is required for success. A failed or unconfirmed predecessor prevents dependent dispatch. A 30-minute observation timeout does not abort the worker. Check the native conversation before starting another attempt.

The in-memory registry keeps at most 16 batches per desktop node, one latest batch per owner. A panel remount can resume viewing the batch while the node remains connected. Sessions and Git worktrees persist separately. Relaunching the desktop leaves the queue paused.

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

Run `cargo test --locked --manifest-path apps/work-desktop/Cargo.toml --bin work-desktop data::agent_flow`. Pass the resulting test executable and a local rpi path to `python3 tests/e2e/agent-flow.py <test-executable> <rpi>`. The test uses a loopback provider and separate temporary directories. It verifies concurrent workers, streamed text before completion, four distinct branches, parent edits excluded from each checkout, question and answer in the same session, delivery of both reports, new work after dispatch, steering, stopping and retry in the original workspace. A second run reopens the local workspace, counts model requests and checks stale confirmations, malformed dependencies, unknown outcomes and a changed branch.
