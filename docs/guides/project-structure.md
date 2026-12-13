# Project layout and dependencies

**English** · [简体中文](project-structure.zh-CN.md)

| Path | Responsibility |
| --- | --- |
| `apps/` | [Flutter mobile](../../apps/work-mobile/README.md), [GPUI desktop](../../apps/work-desktop/README.md) in its own workspace, and `work-cli` |
| `crates/foundation/` | `work-node-api` owns contracts, `work-plugin-api` validates archives and contributions, `work-core` reexports contracts and projects events |
| `crates/node/` | `work-node-runtime` owns LocalWorkspace, RPC/ACP, resources and source services |
| `crates/transport/` | `work-http-runtime` handles auth, Host/Origin, sharing and tickets. `work-node-service` adapts the existing owner to HTTP/WebSocket and hosts tests and examples |
| `crates/client/` | `work-client` wraps the same local owner or uses remote HTTP/WebSocket. `work-viewmodel` owns renderer-independent transcripts, tool summaries, themes and pagination |
| `crates/host/` | `work-node-host` manages locks, components, startup and shutdown. `work-host` exposes the application facade |
| `crates/components/` | `work-component-api` defines bundles, permissions and panel bridge. `work-http-component` implements remote access |
| `crates/update/` | `work-update` verifies and installs signed releases |
| `assets/vendor/` | QR and Mermaid libraries and licenses |
| `design/` and `examples/work-plugin/` | Frozen HTML, React migration records and importable plugin examples |
| `tests/` | Integration, design, fixtures and browser support |
| `tools/` and `scripts/ci/` | Development, packaging, themes, review, archives, signing and Rust checks |
| `docs/` | Current guides, architecture, design, reviews, archives and release notes |

Workspace members are private. Production services have no client dependency. Desktop attaches HTTP to its existing owner independently of standalone `rpi-http`. Keep machine sessions in ignored `.rpi/` and outputs in `artifacts/` or `target/`. [Overview](../architecture/overview.md) · [Transport](../architecture/transport.md) · [Components](../architecture/component-composition.md) · [Development standards](development-standards.md)

## Common commands

From the repository root run the appropriate checks.

```bash
task desktop
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
node tools/review/check-structure.cjs
node tools/review/check-node-boundaries.cjs
```

Install browser dependencies with `npm ci --prefix tools` and preview HTML prototypes with `node tools/review/ui-review-server.mjs`. [Archive](../archive/README.md) · [Artifact rules](testing-artifacts.md)
