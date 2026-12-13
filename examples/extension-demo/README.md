# rpi-work-extension-demo

**English** · [简体中文](README.zh-CN.md)

The native library provides the in-process `work_demo_counter` (1–10 steps with partial progress) and read-only `work-demo-status`. The tool avoids project files and network access.

Run the standalone workspace with `rpi-plugin-sdk =0.8.3` from the repository root.

```shell
cargo test --manifest-path examples/extension-demo/Cargo.toml --locked
cargo clippy --manifest-path examples/extension-demo/Cargo.toml --locked --all-targets -- -D warnings
node tools/dev/extension-demo.mjs --verify
```

The runner creates an isolated project under `target/`, installs and loads with `rpi package link`, drives real tools with a fixed local model, closes the host and uninstalls. Global plugins, authentication and sessions remain untouched. Review native code before running. [Guide and historical browser demo](../../docs/guides/extension-demo.md)
