# 测试入口

[English](README.md) · **简体中文**

Rust 节点、客户端、CLI 和组件的测试使用仓库根目录的 workspace。GPUI 桌面应用使用独立 workspace。

```bash
cargo build --locked -p work-client --bin acp-fixture
WORK_SESSION_ACCESS_ACP_FIXTURE="$PWD/target/debug/acp-fixture" cargo test --workspace --locked
cargo test --locked -p work-host --features test-fixtures --test setup_flow
cargo test --locked --manifest-path apps/work-desktop/Cargo.toml
node --test tests/structure/*.test.cjs
node tools/review/check-structure.cjs
node tools/review/check-node-boundaries.cjs
```

Flutter 测试在 `apps/work-mobile` 下运行 `flutter analyze` 和 `flutter test`。节点联调用例需要隔离 fixture 路径，参见[移动端说明](../apps/work-mobile/README.zh-CN.md)。

真实进程的冒烟测试默认跳过。请在隔离工作目录和 Agent 配置下运行，以免复用本机会话。RPC 与 ACP 使用各自能提供该协议的可执行程序。

| 用例 | 启动配置 |
| --- | --- |
| `local_workspace_smoke` 的本地会话重启 | `RPI_WORK_SMOKE_BIN` 指向安装的 rpi |
| `transport_fixtures` 的 `installed_rpi_runtime_passes_rpc_handshake` | `RPI_WORK_RPI_BIN` 指向安装的 rpi |
| `transport_fixtures` 的 `installed_acp_adapter_passes_handshake` | `RPI_WORK_ACP_SMOKE_BIN` 指向 ACP stdio adapter，可用 `RPI_WORK_ACP_SMOKE_ARGS` 配置 JSON 字符串数组 |

运行指定用例时给测试二进制传 `--ignored --exact`。部分 rpi 版本在初始化 RPC 时需要可解析的 provider 配置，即使测试没有发送模型提示。

### 桌面工具

在图形桌面中使用 Python 3.11 及以上版本和兼容的 `rpi` 可执行文件。命名容器测试需要 macOS 14 及以上版本、安装 WebView2 Runtime 的 Windows 或使用 X11 和 WebKitGTK 的 Linux。Windows 上请传入两个程序的 `.exe` 路径。

```sh
python3 tests/e2e/desktop-tools.py /path/to/work-desktop /path/to/rpi
```

测试会在临时项目、Agent 目录和设置下打开真实窗口。本机回环服务模拟模型调用内置扩展，检查会话、文件、设置、网页导航、表单、截图、容器分屏、资源预览和 MCP 配置。安装测试停在信任确认步骤。macOS 上还可运行 `python3 tests/e2e/desktop-tools.py --native-browser` 检查 WebKit 原生控件和重启后的账号隔离。

macOS 的 rpi-web 桌面联调使用真实桌面节点、rpi 扩展和 Chromium，模型输出由本机测试服务控制。先构建桌面和包含前端资源的兼容扩展，再运行以下命令。测试在临时目录安装扩展，验证安装门槛、密码、信任域名、进行中回复的刷新恢复，以及关闭 Web 后同一原生会话继续运行。

```sh
node tests/e2e/desktop-web-attachment.cjs \
  /path/to/work-desktop /path/to/rpi /path/to/librpi_web_extension.dylib \
  /path/to/rpi-extension/packages/rpi-web/frontend
```

EasyTier 设备隔离测试使用本机回环、独立临时目录和真实 WorkrPi 节点 fixture。请准备 EasyTier 2.6.4 的 `easytier-core`，以及由 `rpi-extension/.github/scripts/build-easytier-sdk.sh` 构建的带设备凭据接口的动态库。下面用 macOS 文件名举例。

```sh
cargo build --locked -p work-node-service --example desktop_fixture -p work-client --bin rpc-fixture
python3 tools/review/smoke-easytier.py /path/to/easytier-core target/debug/examples/desktop_fixture target/debug/rpc-fixture /path/to/libeasytier_ffi.dylib
python3 tools/review/smoke-easytier.py --p2p /path/to/easytier-core target/debug/examples/desktop_fixture target/debug/rpc-fixture /path/to/libeasytier_ffi.dylib

# 同时测试移动端网络库。先在 apps/work-mobile 执行 flutter pub get，并将 dart 加入 PATH。
cargo build --locked --manifest-path apps/work-mobile/vendor/Cargo.toml --no-default-features --features mobile --target-dir apps/work-mobile/build/rpi-node
# Linux 将 .dylib 换成 .so。加 --p2p 可复测直连对等节点。
python3 tools/review/smoke-easytier.py --network-sdk apps/work-mobile/build/rpi-node/debug/librpi_node.dylib /path/to/easytier-core target/debug/examples/desktop_fixture target/debug/rpc-fixture /path/to/libeasytier_ffi.dylib
```

两种模式都检查两台手机可以同时访问电脑，不能互连，也不接受主动入站。允许入站的对照设备用于确认网络可达，并单独验证节点拒绝其他端口。默认模式还测试凭据撤销、重启恢复、中继停止和原地址直连。`--p2p` 使用回环上的直连对等节点，不涉及公网打洞。

HTML 设计原型与浏览器验证使用 `npm ci --prefix tools` 和 `npm run install-browser --prefix tools`。已有 Chrome 时可设置 `CHROME_PATH`。节点与资源的独立集成回归仍位于 `tests/e2e/`。

Dioxus 和 React 的历史验证流程保留在 [v0.1.27 的测试说明](https://github.com/pi-rust/rpi-work/tree/8c57933a73c5313ddca618ff1a93eec6fc34d695/tests/README.md)。
