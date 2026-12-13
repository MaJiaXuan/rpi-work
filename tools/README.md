# Local development and review tools

**English** · [简体中文](README.zh-CN.md)

Install browser-only dependencies with `npm ci --prefix tools`. The Rust client runs independently of Node.js.

| Tool | Purpose |
| --- | --- |
| `dev/sync-theme-tokens.cjs` | Generate and check prototype theme tokens |
| `review/ui-review-server.mjs` | Read-only prototype, module and gallery preview |
| `review/check-structure.cjs` | Check imports, documentation, asset boundaries and prototype baselines |
| `review/check-product-docs.cjs` | Check controls, menus, limits and bundled help |
| `review/audit-ui-pages.cjs` | Capture supported screens and layout reports per device |
| `review/audit-ui-responsive-geometry.cjs` | Compare main view geometry |
| `review/build-style-gallery.cjs` | Build a gallery from current builds and reports |
| `review/archive/` | Historical diagnostics and acceptance runs tied to their original environments |

Platform packaging and signing live under `scripts/ci/`. [Project structure](../docs/guides/project-structure.md)
