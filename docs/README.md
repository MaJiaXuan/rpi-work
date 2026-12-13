# WorkrPi documentation

**English** · [简体中文](README.zh-CN.md)

## Get started

- [Desktop user guide](guides/desktop-user-guide.md) · [Desktop build and settings](../apps/work-desktop/README.md) · [Offline help](../apps/work-desktop/agent-extension/src/desktop-docs.md)
- [Flutter mobile setup and builds](../apps/work-mobile/README.md)
- [Providers, subscriptions and defaults](guides/provider-management.md) · [ACP agents and session bindings](guides/acp-backends.md)
- [Live chat](guides/live-chat.md) · [Projects, sessions and messages](guides/codex-interactions.md)
- [App updates and signing](guides/automatic-updates.md) · [Theme design](guides/theme-design.md)

## Connect and share

- [Desktop connections and mobile QR pairing](guides/node-connection.md)
- [Collaboration networking and acceptance checks](guides/collaboration-network.md) · [Review and gaps](reviews/collaboration-gaps.md)
- [Desktop HTTP, sharing and Web login](guides/desktop-http.md)
- [Headless node and CLI](guides/headless-node.md)

## Resources and plugins

- [Install and select resources](guides/curated-packages.md) · [Online catalog](guides/portal-resources.md)
- [Desktop plugin specification](guides/work-plugin-spec.md) · [Token usage example](../examples/work-plugin-token-usage/README.md)
- [Native resource authoring](guides/native-resource-authoring.md) · [Rust development package](guides/rust-development-package.md)
- [Native extension and live UI demo](guides/extension-demo.md)

## Develop and verify

- [Project structure](guides/project-structure.md) · [Development standards and review](guides/development-standards.md)
- [CI builds and platform packages](guides/ci-builds.md) · [Release history](release-notes.md)
- [Visual checks](guides/ui-style-review.md) · [Tests and artifacts](guides/testing-artifacts.md) · [Test commands](../tests/README.md)

## Architecture and background

These references retain their original languages.

- [Product scope](design/product-design.md) · [Overview and dependencies](architecture/overview.md) · [Transport boundaries](architecture/transport.md)
- [Realtime events, receipts and recovery](architecture/realtime.md) · [Session interactions](architecture/session-interactions.md) · [Node and session ownership](design/node-session-ownership.md)
- [Resource and source services](architecture/resources.md) · [Component composition and grants](architecture/component-composition.md) · [Extension contracts](architecture/extensions.md)
- [Architecture review, 2026-11-07](reviews/architecture-review-2026-11-07.md)
- [Matrix-Agent proposals](design/头脑风暴文档.md) · [Resource management groundwork](design/resource-management-foundation.md) · [Historical session resource proposal](design/session-resource-contract.md)
- [Resource validation and gaps](reviews/rpi-session-resource-validation.md) · [Open source and extensibility review](reviews/open-source-extensibility-review.md)

## Historical design and verification

Use the [archive](archive/README.md) for superseded mobile pairing, resource proposals, early product discussions, migration records, visual reviews and prototype checks. Current instructions live in `guides/`. Architecture describes implementation boundaries, design records proposals and reviews capture individual investigations. Unchecked items are unverified. Historical results apply only to the corresponding builds.

Logs, hashes and screenshots in `target/` and `artifacts/` may be local or CI outputs. `archive/local/` holds untracked local task records outside the current specification.
