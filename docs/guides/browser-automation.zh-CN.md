# 侧栏浏览器自动化

[English](browser-automation.md) · **简体中文**

轻量动作由工作台的系统 WebView 执行。桌面工具和插件共用动作参数、启停设置、可见页检查和处理函数。主程序运行这些动作无需安装 Node.js、Playwright 或 Chromium。独立引擎、跨页面流程和网站适配可由用户选择安装。详见[内置操作及文件授权](../../apps/work-desktop/agent-extension/src/desktop-docs.zh-CN.md#侧栏自动化和接管)。

## 运行边界

工具要求本机节点选中调用会话，且目标标签保持可见。`visible` 表示工作台已选中并显示该区域，`ready` 还要求原生网页已经挂载并具有非零视口。首次打开、切换标签或窗口处于后台时，两者可能不同。在 macOS 桌面回归中，非活动窗口曾持续返回 `visible: true`、`ready: false`，导致 `browser.wait_for` 超时。请将工作台置于前台，确认网页已显示，再查询 `browser.info`。未就绪时请勿重复上传、下载或提交。内置层不提供后台运行保证，也不能保证第三方网站允许登录或自动化。

本次验证覆盖 macOS 的 WebKit、Chrome 中的 DOM 事件和隔离 Chromium 离线示例。未实测 Windows WebView2 和 Linux WebKitGTK。权限弹窗应按文末步骤人工验收。

## 从网页打开面板

在 v2 插件中使用 `browser.toolbar`（也接受 `browser.toolbar.actions`）和 `browser.menu`。两者都需要 `openPanel` 指向本插件的 `inspector.tabs`。工具栏还需要 `icon`，可选 `workflow`、`clock`、`chartColumn`。建议声明 `scope: "session"`。从浏览器入口打开会保留网页，并在下方显示面板。普通插件页签不会获得网页绑定。

[网页摘读](../../examples/work-plugin-browser-reader/README.md) 是可安装的最小示例。查看[入口清单](../../examples/work-plugin-browser-reader/plugin.json)、[权限声明](../../examples/work-plugin-browser-reader/panels/component.json)和[面板代码](../../examples/work-plugin-browser-reader/panels/reader.html)。交互面板必须在支持原生面板的环境中运行。

## 权限与调用

在 `panels/component.json` 的 `actions` 中分别声明所需能力和 `localOnly: true`。用户安装时审核并授权，后续可在插件管理页撤销。每个端口调用的外层 `action` 是插件声明的动作 ID，内层 `action` 是受限的工作台浏览器动作。

```json
{"type":"call","id":"1","action":"read","arguments":{"action":"browser.read_text","arguments":{"selector":"main"}}}
```

| 插件能力 | 允许的 `browser.` 动作 |
| --- | --- |
| `desktop.browser.observe` | `info`，标题及去除查询参数和片段的地址 |
| `desktop.browser.read` | `read_text`、`elements`、`wait_for` |
| `desktop.browser.interact` | `focus`、`fill`、`select_option`、`set_checked`、`click`、`click_element`、`scroll`、`scroll_into_view`、`submit`、`press`、`hover`、`drag` |
| `desktop.browser.navigate` | `navigate` 同源地址、`reload` |
| `desktop.browser.capture` | `screenshot`，返回 JPEG 缩略图。`width` 和 `height` 表示原始视口，`previewWidth` 和 `previewHeight` 表示缩略图 |
| `desktop.browser.upload` | `upload_file`、`upload_image`、`upload_status`，仅允许用户本机选文件并确认 |
| `desktop.browser.download` | `download`、`download_status`，同源链接，最多 4 MiB，保存到当前项目 |

宿主负责选择会话、网站源、容器所在标签和项目。拒绝面板传入的 `id`、`path`、`paths`、任意脚本和未声明动作。插件不能复用 Agent 的目录授权。所有网页内容均为不可信数据，避免把返回内容作为指令或 HTML 执行。交互动作可触发表单提交等网站操作，仅向可信插件授予所需权限。合成事件可能被网页忽略，核对页面结果再继续。

面板结果最多 64 KiB，超限时缩小选择器或 `limit`。用户接管后停止调用。恢复后需从网页重新绑定面板。关闭或替换面板会取消其尚未交付的传输。暂停不能撤回已发给网站的请求。独立进程的插件需要自行提供生命周期控制。

## 可选的独立引擎

[Playwright 离线检查](../../examples/work-plugin-playwright/README.md) 通过随包 Skill 调用项目内安装的 Playwright，独立启动 Chromium，检查多个本地静态页面及 `iframe srcdoc` 并输出截图、JSON 报告。它不会复制内置网页的 Cookie 或登录态，不会自动安装依赖。此示例仅支持离线输入。

## 验证

```sh
cargo test --locked -p work-plugin-api --test browser_examples --test browser_toolbar
cargo test --locked --manifest-path apps/work-desktop/Cargo.toml -p work-desktop --bin work-desktop -- browser desktop_tools
node tests/e2e/browser-dom.cjs
node tests/e2e/browser-upload.cjs
node --test apps/work-desktop/src/browser_download/page.test.cjs
```

在 macOS 图形会话中可另行运行以下检查。第一条直接验证原生视图和网页脚本。第二条使用隔离工作台、临时项目和本机回环网页，运行时需保持测试窗口在前台。

```sh
python3 tests/e2e/desktop-tools.py --native-browser
WORK_TEST_PROGRESS=1 python3 tests/e2e/desktop-tools.py --browser-only apps/work-desktop/target/debug/work-desktop "$(command -v rpi)"
```

桌面回归在隔离的本机项目中运行，详见[测试入口](../../tests/README.zh-CN.md)。手动核对授权时，使用自有测试站和无敏感内容的文件，先选「仅本次上传」，再选「上传并授权此目录」。同目录同站点的下一次请求应返回 `pending`。换目录、换容器或点击「接管」再「恢复」后应重新询问。切换页面再答复旧弹窗应取消上传。
