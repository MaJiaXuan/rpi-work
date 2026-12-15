# ACP 执行后端与会话绑定

[English](acp-backends.md) · **简体中文**

在 WorkrPi 桌面端打开「设置 → 智能体 → 默认智能体」，可以选择所连节点公布的 RPI、Claude、Codex、OpenCode 或 Pi。初始值是 RPI，选择后保存在本机桌面设置中。执行后端决定由哪个 Agent 运行对话。ACP 会话的模型和推理选项来自该 Agent 公布的 `configOptions`。

## 会话切换规则

- 保存偏好后，点击项目旁的 `+` 或从项目欢迎页发送首条消息，即可用所选后端新建对话。Agent 在该项目目录启动，项目也可以指向独立的 Git worktree。
- 既有会话继续使用其持久保存的绑定。工作台会话 ID 与 Agent 返回的会话 ID 分开保存。若切换节点后所选后端不可用，可以回到设置改选 RPI 或当前节点的其他可用后端。
- ACP 进程由工作空间持有。切走页面不会取消正在执行的提示；停止需要显式操作。删除会话会清理本地绑定及其托管进程，不等同于删除 Agent 自己保存的原生历史。
- ACP 在**节点宿主**运行，不在 Web 或 Android 客户端设备上启动。桌面本机通过进程内 facade 使用同一 owner；`work-node-service` 已提供后端发现、会话绑定、能力、配置、创建与交互答复入口，远程访问取决于目标节点实际公布的能力，不能把所有 HTTP 节点都视为支持 ACP。缺少接口或能力时明确失败，不退回客户端直启 Agent。

桌面端会区分「已安装」「未登录」「可用」。已安装表示找到了启动程序。测试连接会在临时目录创建空白 ACP 会话，成功后显示「可用」。测试不会发送提示词，无法验证模型额度或实际推理服务。若 Agent 要求认证，点输入框中的「登录或配置模型」，完成登录后再测试连接。工作台会保留草稿，需手动重新发送。

点输入框底部的智能体图标或模型名，在同一面板搜索智能体、供应商和当前可用的模型。左侧图标用于浏览，右侧勾选项为当前模型，底部滑杆显示可用的思考等级。桌面端可点齿轮打开对应的智能体设置。欢迎页默认使用 RPI，桌面端会沿用明确保存的默认智能体。已有对话显示节点返回的绑定。

在桌面端或手机端选中其他智能体，确认新建对话后才会连接。此操作仅影响新对话，保留原会话和默认智能体，也不会自动发送草稿。需要连接的智能体在创建后才会返回模型和思考等级。ACP 选项仅在当前会话中提交，工作台不会把它们写成 RPI 默认值。

恢复依赖 Agent 真正支持 load/resume；能力缺失或恢复失败会明确报错，不另造新会话冒充原上下文。ACP 会话暂不支持工作台 Fork/Clone，也不承诺与 RPI 相同的资源安装、队列、压缩、原生 BTW 工具限制或多模态能力。

## 安装与启动配置

连接本机工作台后，点击不可用 Agent 行末的「一键安装」。WorkrPi 使用 Node.js 22.19 或更新版本自带的 npm，将 Agent 安装到桌面配置目录的 `agents/` 下。ACP 初始化通过后会自动重新检测，手动设置的路径和环境变量仍然优先。展开本机 Agent 行，可点「登录」「模型配置」打开相应终端程序，或点「测试连接」。其他 Agent 的命令行入口需要在系统终端可用。 [下载 Node.js](https://nodejs.org/en/download)

### Pi 登录和模型来源

- Pi 默认使用独立配置。点「登录」后在终端输入 /login，点「模型配置」后可输入 /model 选择模型。
- 通过 WorkrPi 安装 Pi 后，可以在「Pi 模型来源」中选择本机已保存的自定义供应商，点「允许复用」。支持具有 API Key、标准 API 和模型列表的供应商。OAuth、额外认证请求头以及手动指定的 Pi 启动程序不支持复用。
- 复用仅对新启动的本机受管 Pi 进程生效。它会获得所选供应商的 API Key，子进程也可能继承此环境变量。独立的 WorkrPi 配置目录只保存模型定义和环境变量引用。点「Pi 独立配置」可停止向新进程提供密钥。已运行的会话不会被自动重启。
- 测试连接会启动本机 CLI。请只选择你信任的程序。

### 手动安装

连接远程节点时，展开 Agent 行查看「安装指引」，在远端执行安装和登录。手动安装也可用于本机。

| 后端 | 安装 | WorkrPi 查找的入口 |
| --- | --- | --- |
| Claude | `npm install -g @agentclientprotocol/claude-agent-acp` | `claude-agent-acp` |
| Codex | `npm install -g @agentclientprotocol/codex-acp` | `codex-acp` |
| OpenCode | [官方安装说明](https://opencode.ai/docs/#install) | `opencode`，WorkrPi 自动传入 `acp` |
| Pi | `npm install -g @earendil-works/pi-coding-agent pi-acp` | `pi-acp`，还需要在节点 PATH 中找到 `pi` |

也可以使用 pnpm 全局安装，例如 `pnpm add -g @agentclientprotocol/claude-agent-acp`。自动检测先沿用受管安装和节点 PATH，再查找 `PNPM_HOME/bin` 和 `PNPM_HOME`。未设置绝对路径 `PNPM_HOME` 时，macOS 使用 `~/Library/pnpm`，Linux 使用 `$XDG_DATA_HOME/pnpm`（默认 `~/.local/share/pnpm`），Windows 使用 `%LOCALAPPDATA%\pnpm`。自定义全局目录可用 `pnpm bin -g` 核对。若此前选择了失效的 CLI 路径，先点「恢复自动检测」，再点「重新检测 Agent」和「测试连接」。

Windows 上可识别指向已知 Claude、Codex 或 Pi 入口的标准 pnpm 包装器。节点用 `node.exe` 直接启动对应的 JavaScript 文件。若入口布局不同，请按下方说明显式配置。

手动安装完成后点击「重新检测 Agent」。macOS 和 Linux 上，可用 `command -v` 查询表中启动程序的绝对路径。如果终端能找到程序而本机节点找不到，点击该行的文件夹按钮并选择启动程序。通过 `/usr/bin/env node` 启动的入口也需要节点进程能找到 `node`。更改 PATH 后，从更新后的环境重启 WorkrPi 或节点服务。若 macOS 的 PATH 只在终端里生效，可以在该终端运行 `/Applications/WorkrPi.app/Contents/MacOS/WorkrPi`，应用装在其他位置时使用实际路径。Windows 的 npm 适配器按下方的 PowerShell 方式配置。

各 Agent 沿用节点宿主上的 CLI 登录与模型供应商配置。发现启动程序后，新建对话即可验证连接。此前本机验证使用过以下版本。

| 后端 | 启动入口 | 本机测试版本 |
| --- | --- | --- |
| Claude | `@agentclientprotocol/claude-agent-acp` | adapter 0.99.1 / Claude Code 2.1.282 |
| Codex | `@agentclientprotocol/codex-acp` | adapter 2.5.0 / Codex CLI 0.154.0 |
| OpenCode | 原生 `opencode acp` | OpenCode 1.4.3 |
| Pi | `pi-acp`，依赖 Pi Coding Agent | adapter 0.0.35 / Pi 1.8.0，已验证握手 |

节点默认在 PATH 上查找 `claude-agent-acp`、`codex-acp`、`opencode` 和 `pi-acp`。OpenCode 的默认参数为 `["acp"]`。Pi 还需要在节点 PATH 上安装 `pi`，并登录 Pi 的模型供应商。可在启动桌面应用或无头节点前配置以下变量。

| 后端 | 程序变量 | 参数变量（JSON 字符串数组） |
| --- | --- | --- |
| Claude | `RPI_WORK_CLAUDE_ACP_BIN` | `RPI_WORK_CLAUDE_ACP_ARGS` |
| Codex | `RPI_WORK_CODEX_ACP_BIN` | `RPI_WORK_CODEX_ACP_ARGS` |
| OpenCode | `RPI_WORK_OPENCODE_ACP_BIN` | `RPI_WORK_OPENCODE_ACP_ARGS` |
| Pi | `RPI_WORK_PI_ACP_BIN` | `RPI_WORK_PI_ACP_ARGS` |

程序须为绝对路径，或可在节点宿主的绝对 PATH 目录中解析的单个名称。

### Windows

OpenCode 可按官方说明安装后选择原生 `opencode.exe`。WorkrPi 在 Windows 上直接启动 `.exe`。使用 npm 安装 Claude、Codex 或 Pi 后，在 PowerShell 里为已安装的后端设置 `node.exe` 和实际入口文件。

```powershell
$node = (Get-Command node.exe -ErrorAction Stop).Source
$packages = npm root -g

$env:RPI_WORK_CLAUDE_ACP_BIN = $node
$env:RPI_WORK_CLAUDE_ACP_ARGS = ConvertTo-Json -InputObject @((Join-Path $packages '@agentclientprotocol/claude-agent-acp/dist/index.js')) -Compress

$env:RPI_WORK_CODEX_ACP_BIN = $node
$env:RPI_WORK_CODEX_ACP_ARGS = ConvertTo-Json -InputObject @((Join-Path $packages '@agentclientprotocol/codex-acp/dist/index.js')) -Compress

$env:RPI_WORK_PI_ACP_BIN = $node
$env:RPI_WORK_PI_ACP_ARGS = ConvertTo-Json -InputObject @((Join-Path $packages 'pi-acp/dist/index.js')) -Compress
$env:Path = "$(npm prefix -g);$env:Path"
```

从同一 PowerShell 启动 WorkrPi 或节点，让进程继承这些设置。本机设置已选过启动程序时，先恢复该行的自动检测，让程序变量生效。若由系统服务启动节点，则在服务的运行环境中设置变量后重启服务。

## 持久化、权限与运行状态

- 节点 sidecar：`<data>/rpc/agent-sessions.json`，schemaVersion 1，保存绑定、摘要和真实消息事件；不创建假 RPI 占位会话，不保存启动命令或访问凭据。**消息正文仍是本地明文历史**，应按聊天记录保护数据目录。
- 文本增量在内存中完整回放，部分输出最多每 250ms 做一次快照；权限、工具及回合结束立即落盘。异常断电可能丢失尚未检查点化的最后一小段文本，不承诺每个 token 的断电持久性。
- 重启后将已检查点化的中断输出保留为历史，标记失败/中断，而非成功或仍在后台运行；重复启动不会重复追加同一条结束消息。
- load/resume 的历史通知在协议响应的明确顺序边界前不重复入库；恢复期间的权限请求取消，不自动批准，也不因等待恢复响应而互相阻塞。响应之后的真实通知正常保留。
- 权限卡按工作台会话和进程代际命名空间隔离，原始 JSON-RPC 数字与字符串 ID 严格区分。旧会话、旧进程、重复或跨会话答复被拒绝；仍向原 Agent 发送其原始 option ID。
- 取消使用 ACP notification。提示有独立的 10 分钟截止，不与普通控制请求的 30 秒截止混用；超时或消费失败清理进程并报告终止，不把请求接受当成完成。
- ACP Agent 是具有当前用户权限的本机 CLI，**不是安全沙箱**。权限交互能力取决于 Agent；切换 configOptions 中的模式可能改变其权限策略，应阅读 Agent 自己的说明。工作台不会自动选中免权限模式，也不会为连接测试批准工具。

## 真实连接结果与验收范围

此前本机验证向每种后端各发过一次极短、禁止工具的 `ACP_OK` 提示；以下是那次运行的记录，不是当前环境的重新验收结果：

| 后端 | initialize / session-new | 真实提示结果 |
| --- | --- | --- |
| Claude | 成功，返回真实配置 | 成功，`end_turn`，回复 `ACP_OK` |
| Codex | 成功，返回真实配置 | 60 秒 smoke 截止内未完成，**尚未调通完整回复** |
| OpenCode | 成功，返回真实配置 | 60 秒 smoke 截止内未完成，**尚未调通完整回复** |

Codex 本机登录检查成功；OpenCode 未发现已保存的 provider 凭据，但握手和默认模型目录可以返回。两次超时的具体原因尚未确定，不能仅凭握手判断模型可用，也不能将无保存凭据认定为超时的唯一原因。原始本机证据见 `artifacts/acp-live-handshake.json`、`artifacts/acp-live-prompt.json`；这些是本地验收产物，不是内置演示响应。

按 [测试入口](../../tests/README.zh-CN.md) 构建 `acp-fixture`，再运行 Rust 节点、客户端及 HTTP 服务测试。用桌面端测试验证桌面状态与输入。真实后端握手工具为 [smoke-acp-agents.mjs](../../tools/review/smoke-acp-agents.mjs)，发送模型提示需显式指定 `--prompt`。

此前浏览器证据：`artifacts/agent-backends-validation.json`、`artifacts/agent-backends-320.png`、`artifacts/agent-backends-390.png`，以及 `artifacts/agent-backends-resource-tab-desktop.png`、`artifacts/agent-backends-resource-tab-390.png`、`artifacts/agent-backends-resource-tab-320.png`。这些本机产物只说明各次测试的范围，不构成当前功能或远程能力的完整清单。当前会话能力和配置边界以 `SessionAccess` / `SessionConfiguration` 及节点的真实响应为准；HTTP 隔离测试见 `crates/transport/work-node-service/tests/session_access_acp.rs`、`session_configuration.rs` 和 `session_services.rs`。fixture 通过不等于真实桌面 WebView、Android 或模型端到端验收。

完整回归入口与此前消息/主题行为见 [项目、会话与消息交互](codex-interactions.zh-CN.md)、[功能面审阅](../archive/codex-visual-review.md)。源码、隔离验证与发布状态分别判断；已安装应用不会自动获得本地源码改动。
