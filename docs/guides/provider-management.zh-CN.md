# 节点 Provider 管理

[English](provider-management.md) · **简体中文**

打开「设置 → 模型」，先核对当前节点。每个节点独立保存供应商、凭据和全局默认模型。添加供应商无需先创建项目或会话。

## 查找模型和切换默认值

- 按供应商、模型 ID 或显示名称搜索。点供应商卡片右侧的模型数量展开列表，每家供应商独立翻页，每页最多 5 个模型。可按「最近使用」或「收藏」筛选。遇到同名模型，请同时核对供应商和模型 ID。
- 要给新会话设默认值，在「全局默认模型」旁点「更改」，选择供应商、模型和支持的思考等级，点「保存更改」。已有会话优先使用各自保存的选择。
- 要切换当前会话，在输入栏选择模型，拖动滑杆或点选下方的档位名称来调整思考等级。会话空闲且支持切换时，也可在供应商卡片点「切换」。会话内切换会同步更新节点对应的全局默认值。运行中暂存的修改要等空闲后再核对。
- 欢迎页的预选只跟随该节点和项目的新对话草稿。浏览或取消不会创建会话或修改默认值。发送首条消息时才创建会话，依次应用并核对模型和思考等级。核对失败会保留草稿。[两端的发送与恢复](codex-interactions.zh-CN.md)

## 添加供应商和登录

从「设置 → 模型 → 添加供应商」进入。可搜索名称，也可按「订阅」「模型厂商」「聚合与中转」「本地服务」浏览。目录合并当前节点的 `rpi-provider` `/providers` 清单与模型目录。扩展从 0.1.15 开始提供 `/providers`，其中包含尚未登录的选项。

### 普通模式

- **API Key**　选择预置供应商，核对供应商 ID，填入密钥。按页面提示点「保存并选择模型」或「保存 API Key」。给内置供应商保存独立凭据时，节点写入 `auth.json`，无需另建模型定义。
- **订阅**　选择 ChatGPT / Codex 或 Google Antigravity，点「登录订阅」。若提示缺少扩展，点「安装 rpi-provider」。节点验证预编译发布包后安装到全局目录。旧名 `rpi-providers` 也会被识别。
- 点「打开授权页面」，完成浏览器授权，把回调地址或授权码粘贴回工作台。若 localhost 页面无法加载，复制地址栏中的完整回调地址。点「完成登录」后核对凭据状态。再次登录会替换该订阅原有凭据。

本地或远程节点都由节点上的 rpi 完成 OAuth 交换。ChatGPT / Codex 和 Antigravity 分别使用 `auth.json` 中的 `openai-codex` 和 `antigravity` 记录。`openai` 的 API Key 独立保存。Antigravity 需要由扩展构建或节点环境提供 `RPI_ANTIGRAVITY_OAUTH_CLIENT_ID` 和 `RPI_ANTIGRAVITY_OAUTH_CLIENT_SECRET`。

### 高级模式

1. 点「添加自定义供应商」，填写唯一 ID、显示名称、HTTP(S) Base URL 和所需的 API Key。按接口选择 `anthropic-messages`、`openai-completions` 或 `openai-responses`。节点列出 Ollama、llama.cpp 或 LM Studio 时，也可从「本地服务」选择。无需鉴权的服务可留空密钥。连接远程节点配置本地服务时，请先保存服务地址，再从「管理」获取模型，让远程节点访问该地址。
2. 点「获取模型列表」，按 ID 搜索，切换「未添加」或「已选」核对结果。可跨页勾选，也可给已有模型选择「更新参数」。点「加入草稿」返回表单。列表中找不到时用「手动添加」。每家供应商最多配置 128 个自定义模型。
3. 检查模型 ID、名称、推理能力、思考等级、文本或图片输入、上下文窗口和最大输出。思考等级按服务商声明的顺序显示，未返回的能力字段保留已有值。编辑单个模型时可切换推理能力和节点支持的图像输入。多个模型可用「批量修改」统一修改推理能力、上下文窗口和最大输出。
4. 在单个模型编辑页，需要验证调用时点「检测连接并测试模型」。这会发送一次短生成请求，可能产生费用。沿用已保存的授权时由节点访问服务，新填密钥时由桌面发起请求。修改地址或协议后，请先保存配置，再使用节点授权测试。
5. 点「完成模型编辑」或「完成批量修改」，此时更改仍在草稿里。回到供应商表单点「保存更改」或「仅保存」。有明确目标且会话支持切换时，可点「保存并切换到当前会话」。桌面回读确认后才请求切换，同时更新节点全局默认模型。若原会话已切走，请回到目标会话核对选择。

## 保存后仍看不到模型

1. **确认写入。** 等待节点回读并核对版本和目标字段。结果待核对时先刷新目录，避免重复写入。凭据状态仅表明记录的类型和来源，无法回读原始密钥或证明远端认证成功。
2. **让宿主读取配置。** 点「重载空闲宿主」，空闲宿主下次使用时重新读取配置。活动任务会继续运行，可等结束后再操作。修改或移除供应商不会自动替换已有会话的模型。
3. **确认实际可用性。** 在会话模型菜单核对节点运行时报告的供应商和模型。配置目录仅列出保存记录，环境变量、命令行参数和运行时内置项也可能影响结果。远程节点还需能从自己的网络访问服务地址。

## 删除与清理

- 从供应商卡片「管理」更新或删除凭据。替换授权文件中的 API Key 可能覆盖原订阅登录。请先核对目标和当前会话。
- 「删除服务商配置中的凭据」只清除 `models.json` 中的 `apiKey`，保留模型、连接设置和自定义 headers。「删除授权文件中的凭据」只删除 `auth.json` 对应记录。核对来源后点「确认删除凭据」。如需撤销远程 OAuth 授权，还要到供应商处操作。
- 单个模型在「确认移除模型」后仍可「撤销移除」，保存表单才写入节点。「确认移除服务商」会删除整份自定义定义及其中的配置凭据，保留独立授权记录。内置供应商和环境变量仍可能提供可用配置。

## 节点文件及兼容性

适配现有原生 `models.json` 与 `auth.json`，不另建 Provider 注册中心。目录在 owner 创建时捕获：有效的绝对 `RPI_CODING_AGENT_DIR`，否则原生 home 下 `.rpi/agent`。无效配置不会偷偷回退写入另一个目录。节点数据目录不自动等于原生 agent root。

定义和独立凭据是两个操作、两个文件：每次只原子替换一个文件，**不是跨文件事务**。定义更新保留未知字段、JSON 对象顺序及相同模型 ID 的高级配置。保存会重新排版并去除 JSON 注释，不保证原始文本格式不变。

已有供应商和模型 ID 不直接改名。移除模型并保存会删除该模型及高级字段；更换为新 ID 不继承旧 ID 的高级字段。未映射的协议、缺少必要元数据、类型不兼容的已知字段等显示诊断并禁止表单覆盖；需在节点端编辑，或明确删除后重新创建。重复 JSON key 会使读取/写入失败关闭，不采用 last-key-wins。

编辑器只支持上述协议和可映射的字段。保存配置不会升级或替换已安装的原生运行时。

## 并发、故障与安全

- opaque revision 覆盖两个文件的原始字节，并绑定 owner 随机盐。外部写入或 owner 重启后，旧 revision 不能覆盖新状态。
- 同 owner gate、生命周期 lease、跨 owner 配置锁和落盘前复查共同保护应用写入；不宣称能与忽略锁的外部程序构成强事务。
- 使用私有暂存文件、同步后替换；Unix 新文件为 `0600`。Windows 依赖目录继承的 ACL；不会修改系统安全策略。原生凭据仍按其原有明文格式保存，应保护 agent root。
- 拒绝链接/reparse/special 文件、超限文件、非法路径和非法定义。Base URL 不允许内嵌凭据、query、fragment 或空白；保存过程不访问该 URL。
- 新密钥按原生语法转义为**字面量**，不执行 `!command`、不展开 `$ENV`；此管理 API 不调用凭据解析器。
- 请求、目录和错误反馈不回显已有密钥/header。页面不把密钥写入 localStorage；提交、取消、切换连接/目标或卸载时清空输入。
- 超时不代表节点写入已取消。结果不确定时锁住后续写入，须刷新目录并核对，不自动重试。非秘密定义草稿可显式恢复；密钥草稿不恢复。
- 继续使用现有节点密码、精确 Host/Origin、写入标记、sharing/admission 边界。远程传递凭据应使用可信 HTTPS 或安全隧道，不把节点管理员访问交给不信任用户。

## 接口及实现

- `GET /api/v1/providers` 返回脱敏目录与 opaque revision。读取目录或接收写入回执时可加 `?modelCapabilities=1` 获取完整模型元数据。
- `POST /api/v1/providers/probe?modelCapabilities=1` 使用 `models` 操作获取模型及声明的能力。旧节点会返回模型 ID 列表。
- `GET /api/v1/providers/available`：当前节点支持的供应商 ID。
- `POST /api/v1/providers`：严格 typed mutation，要求 `expectedRevision`。
- `POST /api/v1/providers/release-idle-hosts`：空对象请求，释放既有空闲资源。
- `POST /api/v1/providers/install-extension`：收到明确授权后，在节点全局目录安装官网发布的 `rpi-provider`。
- `POST /api/v1/providers/subscription/{start,exchange,cancel}`：启动节点原生 OAuth、提交回调和取消尚未完成的授权。
- 节点契约见 [work-node-api 的 providers 模块](../../crates/foundation/work-node-api/src/api/providers.rs)。
- 唯一 owner：`crates/node/work-node-runtime/src/workspace/providers.rs`。
- typed 门面：`crates/client/work-client/src/providers.rs`。
- 桌面设置入口见 [provider_settings.rs](../../apps/work-desktop/src/provider_settings.rs)。

验证入口包括[供应商文件与配置测试](../../crates/node/work-node-runtime/src/workspace/providers/tests.rs)、[服务接口测试](../../crates/transport/work-node-service/tests/provider_management.rs)和[桌面工作区测试](../../tests/README.zh-CN.md)。测试通过后，实际账号的授权、模型可用性和服务费用仍需在目标节点核对。
