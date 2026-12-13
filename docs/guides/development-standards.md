# Development standards

**English** · [简体中文](development-standards.zh-CN.md)

Use source, [session ownership](../design/node-session-ownership.md), [transport](../architecture/transport.md) and [extension contracts](../architecture/extensions.md) to determine implemented behavior. Treat [migration history](../archive/node-session-migration.md), prototypes, reserved types and fixtures separately.

## 1. Responsibilities and dependencies

Follow the [project layout](project-structure.md). `work-node-api` owns typed DTOs and contracts. `work-core::api` reexports them and `work-core` normalizes events and projects runs. `work-client` handles authentication, transport and projection. Use `WorkspaceClient` for local and remote work. Keep `AgentClient` and `prepare_agent_session` for compatibility only.

`work-node-runtime` owns one workspace, RPC/ACP, bindings and resource services. `work-node-service` adapts that same owner to HTTP/WebSocket with `work-http-runtime` authentication and sharing. Local calls stay in process. `work-node-host` handles initialization, registry, HTTP configuration, lock and shutdown. `work-host` composes the facade. Desktop and headless share this lifecycle. A remote client must never take ownership on connection failure. New CLI work uses typed node methods. Direct agent execution is explicit diagnostics only.

Keep platform UI in `apps/work-desktop/src/` and `apps/work-mobile/lib/`. Share contracts and reusable presentation logic and prefer pure state decisions. Exclude design prototypes, fixtures, neighboring repositories and local-only assets from production.

### Session layering

- Follow client → node application service → runtime or capability adapter. Define typed workflows first. Route session open, queue, configuration, send, recovery, stop, permissions and statistics through `WorkspaceClient` and `NodeApi`. Keep raw dispatch, process launching, agent handles and transport-specific branching out of UI.
- Read exact commands, `snapshot_limit` and `dialog_reply` from the bound `SessionAccess` and negotiated options from `SessionConfiguration`. Unknown states, failures and 401/404 responses disable the affected action with recovery guidance. Node-wide capabilities, handles and `for_agent(None)` cannot establish support or authorization.
- Keep application futures and event ports object-safe without requiring `Send`. Respect current-thread and LocalSet executors. Default unsupported operations to `Unsupported`. Reuse extcore, RPC and ACP. Check pinned `rpi-extcore` revisions in manifests and locks on upgrades. Avoid new crates, schedulers and plugin engines without a supported workflow and upstream contract.

### Consistency and lifetime

- Match callbacks against node/session scope, generation, connection epoch and relevant tickets or revisions. Reobserve even the same address. Ignore stale results.
- Track acceptance separately from settlement for prompts, resume, compaction and abort. Preserve early settlement, pending echoes, deduplication and draft revisions. Clear only the accepted submission. Keep unknown sends for review. Check ordered blocks and image capabilities before sending attachments.
- Configuration uses a 15-second deadline, authoritative readback, `requiresRestart`, original provider/model IDs and negotiated IDs and values. Timeouts stop local waiting only. Lock uncertain outcomes pending verification. Observation refresh must preserve in-flight failure cleanup.
- The node validates ACP binding, generation, terminal state and outstanding permissions, then maps original options. Reject raw JSON-RPC bypasses and historical journal replies. Preserve permission allowlists.
- Subscribe locally before taking snapshots and filter covered sequences. Subscribe remotely at the snapshot cursor. Preserve ACP replay, message identities, gaps and resync. Never deduplicate globally by body text.
- Navigation must preserve owner lifetime, shutdown order, locks, child cleanup and background policies. Keep node identity, authentication, receipts and permissions consistent across GPUI and Flutter. Authenticate each target separately. Scope passwords, cookies and tickets and retain Host/Origin and secure storage checks.

## 2. Independent agent and UI extensions

Support `agent-only`, `ui-only` and `combined` designs with independent states. Execution and permission checks belong to the node. A generic tool card can represent an agent without custom UI. `extension.design.json` is an inert preview. Keep it outside agent pins. Component bundles require installation, explicit grants and isolated frames. Hiding a contribution changes presentation only. Tool and permission declarations are requests. Verify build, installation, loading and execution independently.

## 3. State ownership

- Desired state uses pinned IDs and versions for legacy designs. Exact sessions use typed native apply with operation ID, revision and node/session scope.
- Observed facts carry the target node identity. Preserve unknown status until observed. Tool lists alone cannot prove installation.
- Applied state requires native results, fresh readback and matching host generation. Historical settings alone cannot prove readiness.
- UI preferences are local per device, version and contribution. Keep them out of session revisions, prompts, catalogs, grants and published content.

Report unsupported actions explicitly. Avoid endpoint guessing and silent transport fallback. Reject unsupported design imports without disabling installed agents. Future live UI negotiation should allow generic rendering.

## 4. Runtime configuration lock

Allow editing only when all conditions hold.

1. The selected session has a current synchronized projection.
2. Transport and projection are both online, outside reconnect or resync.
3. Phase is explicitly Ready or settled.
4. No question, submission, pending reply or outstanding run event remains.

Missing projections, cleared sending flags and successful HTTP acknowledgments cannot establish idle state. Reuse the shared lock decision (`app/runtime.rs::extension_config_locked` in the original UI). Keep read-only previews and visibility controls available. Retain node CAS, authorization and native admission. Use separate typed recovery for pending or blocked operations.

## 5. Imports, recovery and immutable versions

Validate schema, identity, lengths, counts, IDs, progress and relative paths before one atomic library update. Match inner and outer IDs and versions. Check the entry exists without assuming it is safe. Restore declarations from immutable canonical sources. Ignore cached manifests and `node_installed` flags as evidence.

Identical content can be reimported. Changed bytes require a new version. Preserve session pins and unresolved references until explicit removal. Legacy entry-only designs remain inert. Reject unknown modern schemas, widgets and runtimes. Snapshot desired revision, exact versions and unresolved status separately from actual application.

## 6. Declarative UI boundaries

Allow only bounded, host-rendered widgets, slots and schemas including restricted `host-value`. Escape text. Reject custom HTML, JS, CSS, URLs, event handlers and executable actions in designs. `composer-action` remains design intent until implemented.

Independent HTML bundles use MessageChannel and require declaration, grant and host policy checks. Keep the iframe separate from same-origin access, parent DOM and node credentials. Generic installation must avoid component-specific forms and node host DLL downloads. Define session ownership, correlation IDs, compatibility and failure reporting for new actions.

## 7. Testing and review

Cover local and remote typed behavior, unsupported actions, permission mapping, stale requests, pending dialogs, cursor replay, generation, shutdown, same-address reconnection, delayed callbacks, reordered ACK and settlement, readback, timeout, uncertain queues and retained drafts. Use isolated fixtures without real credentials.

Test extension combinations, round trips, legacy compatibility, atomic rejection, version pins, scope isolation, unresolved versions, canonical recovery, original bytes and unchanged agent state after hiding UI. Check lock behavior during missing projections, offline, reconnect, resync, submission, delayed events, questions and cancellation. Confirm unlock at verified idle or settlement. Test escaping, preference restoration and 390/320 px layouts.

Prefer a failing regression before a minimal fix. Test production state decisions beyond harness toggles. For native work run the [isolated demo](extension-demo.md), record host and SDK versions, library hash, tool terminal state and `agent_settled` outcome. Clean up startup and execution failures as well as normal exits. Verify removal with a new host. Keep demo tokens and adapters out of production.

Run relevant [Rust, GPUI and Flutter checks](../../tests/README.md). Distinguish compilation, widgets, browser, emulator, APK signing, upgrades and real device input, focus, missing capabilities, camera and safe areas. Record unavailable environments.

## 8. Documentation and delivery

Follow the [theme contract](theme-design.md). Use semantic colors, type roles, `--type-scale` and `--space-*`. Preserve theme round trips, cancel, density, reduced motion and 16 px mobile input and 44 px touch minimums. Test computed styles and actual consumers.

Update English defaults and matching `.zh-CN.md` files for [desktop](desktop-user-guide.md), [mobile](../../apps/work-mobile/README.md), topics and [bundled help](../../apps/work-desktop/agent-extension/src/desktop-docs.md) when controls, defaults or recovery change. Keep historical context intact. Maintain [control checks](../../tools/review/check-product-docs.cjs) and [negative tests](../../tests/structure/check-structure.test.cjs). Run `node tools/review/check-structure.cjs` and `node --test tests/structure/check-structure.test.cjs`. Test permission and cross-device behavior separately.

Update architecture contracts and distinguish current behavior from proposals. Report severity, location, reproduction, impact, fixes, tests and remaining gaps. Follow [artifact rules](testing-artifacts.md). Keep credentials, session data and local indexes private. State commit and push status. Obtain authorization before publishing, using real models or rewriting commits.
