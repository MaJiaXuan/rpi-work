# Native extension and live UI demo

**English** · [简体中文](extension-demo.zh-CN.md)

Use the standalone [Cargo example](../../examples/extension-demo/README.md) and [runner](../../tools/dev/extension-demo.mjs) to check a native library with a real rpi host and deterministic loopback model. The Dioxus browser steps are historical.

## Requirements and execution

Install rpi, Rust/Cargo with a native library toolchain and Node.js. Set `RPI_WORK_SMOKE_BIN` to the executable if absent from PATH. Initial builds may download locked crates.

```powershell
rpi --version
```

From the root run the verification command.

```powershell
node tools/dev/extension-demo.mjs --verify
```

The runner links the project package in isolated `target/extension-demo-*/project/.rpi` and `agent` directories, loads it, runs two turns, checks the internal count, closes the host, unlinks and verifies absence on a fresh host. Expect PASS and `artifacts/extension-demo-validation.json`. Global extensions, credentials and sessions stay untouched.

## Scope and limits

The earlier Windows x64 run used rpi 0.11.0 and rpi-plugin-sdk 0.8.3 (ABI 4). It checked the registered DLL digest, `work-demo-status`, real execute/poll/destroy, `work_demo_counter` from 0 to 8 and three `tool_execution_update` events per turn before `tool_execution_end` and settlement. Other platforms, remote nodes and external models need separate verification.

The fixed provider requests four steps (allowed integers 1–10). The tool accepts injected `__rpi` context and changes only process memory. Native libraries run with user privileges. The historical adapter validates tool name, call ID, marker and bounds before sending data over a token-protected loopback WebSocket to validated Dioxus widgets. Hiding UI leaves work running. Concurrent runs fail. Keep tokens private. The adapter accepts no arbitrary scripts or markup. `--offline` controls rpi startup checks only.

Current component checks use `work-component-api` and GPUI. This demo does not establish generic plugin installation, contribution discovery or slot lifecycle support. [Historical browser checks](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/extension-demo.md) · [Development standards](development-standards.md) · [Architecture](../architecture/extensions.md)
