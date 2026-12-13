# Tests and generated artifacts

**English** · [简体中文](testing-artifacts.zh-CN.md)

[Workspace and GPUI tests](../../tests/README.md) · [Flutter and isolated node tests](../../apps/work-mobile/README.md#real-node-protocol-tests) · [CI builds](ci-builds.md)

Run from the repository root.

```sh
node --test tests/structure/*.test.cjs
node tools/review/check-structure.cjs
node tools/review/check-node-boundaries.cjs
```

Use each [end-to-end script](../../tests/e2e/) with its own arguments and fixtures for real nodes, native resources, panels, brand assets and headless service checks. Unit tests and isolated fixtures need no model credentials.

## Browser and design prototypes

Run `npm ci --prefix tools` and `npm run install-browser --prefix tools` for Chromium or set `CHROME_PATH`. [Preview instructions](project-structure.md) · [Archived results](../archive/README.md)

## Artifacts

Sources, fixtures and prototypes live in `apps/`, `crates/`, `tests/` and `design/`. Local screenshots and reports go in `artifacts/`. Builds, logs and temporary validation data go in `target/`. Clean clones include tracked sources only. Share evidence through CI artifacts. Historical results apply to their original code and environment.
