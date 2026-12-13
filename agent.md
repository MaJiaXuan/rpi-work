# Local WorkrPi development

**English** · [简体中文](agent.zh-CN.md)

From the root run `task desktop` to launch GPUI. `task`, `task dev` and `task dev:desktop` use the same entry point and load `.env.local`.

```bash
task desktop                     # Detect rpi and start locally
task desktop -- --sample         # Open the sample layout
task desktop -- --connect http://127.0.0.1:13031
```

Set `RPI_WORK_PASSWORD` in the environment or `.env.local` for authenticated nodes. For a [headless node](docs/guides/headless-node.md), supply the host password through the process environment and run `cargo run --locked -p work-cli --bin rpi-work -- serve`. Only one owner can use a data directory. `task node` starts the independent upstream `rpi-http` on port `13030` by default. [Desktop, Flutter and node checks](tests/README.md)
