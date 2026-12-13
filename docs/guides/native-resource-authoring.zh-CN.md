# 原生资源与持久化开发

[English](native-resource-authoring.md) · **简体中文**

Work 的 Agent 是选择了原生 Package、技能、扩展和工具的普通 RPI 会话。执行配置由节点管理。设计预览不参与执行。

## 归属和依赖

`work-core::api::NodeApi` 通过 `work-node-runtime::workspace::LocalWorkspace` 调用已核验的 `rpi-extcore` 和原生 Service。本机与认证 HTTP 共用同一个 owner。NodeApi 保持对象安全，不要求 Send。节点授权项目、源码根目录和不透明引用，并保存开发记录与来源。原生层管理安装、宿主、精确配置、版本比较交换、操作恢复、历史、准入和运行结算。

Cargo.toml 和 Cargo.lock 固定 `rpi-extcore` 版本。Work 读取 `--resource-capabilities`，优先按范围调用 `rpi package`、`rpi skill`、`rpi extension`，合并三类目录。本地安装、更新和重装使用 `--path`。恢复用 `rpi package recover --scope project|global`。仅支持旧 `resource` 命令的宿主沿用旧方式。`--package-only` 控制启动发现，不能与 `--resource-config` 同用。

在宿主 CLI 运行发布包的安装和更新。指定路径可选用本地快照。

```sh
rpi package install demo
rpi package install demo --path ../bundle --scope project
rpi package update demo --scope global
rpi package remove demo --scope global
```

## 桌面操作和节点 API

- 打开「设置 → 集成 → 资源目录」，从「发现资源」浏览[在线发行版](portal-resources.zh-CN.md)，在「已安装」核对范围与版本，在「下载任务」查看进度。[精选目录](curated-packages.zh-CN.md)保留旧版 Web 流程。
- 在「设置 → 集成 → 资源配置」修改项目默认值或已有会话。也可从「当前会话能力 → 管理能力」操作，详见[桌面指南](desktop-user-guide.zh-CN.md)。
- 节点支持 Package、技能与扩展的源码草稿、版本和摘要检查、验证、不可变测试会话、结算证据和本地发布。具体菜单以桌面支持情况为准。
- 开发会话使用内置开发包，原生写入和编辑工具直接操作所示草稿。

普通会话在首次模型请求前安装并选择内置基础包。开发会话选开发包。资源来自 `crates/node/work-node-runtime/assets/packages/{base,developer}`，根目录 `assets/packages` 也有相同的六个文件。节点核对不可变内容与来源，使用原生管理器并遵守占用租约，不会静默覆盖用户安装。旧会话保留旧配置。旧宿主应在执行前拒绝不支持的精确创建。ACP 自定义与无法安全隔离的开发请求返回 Unsupported。

目录、编辑器选择、历史配置、实际加载、模型可见工具和可执行性需分别核对。比对原生绑定与实际宿主代次。`operationId:null` 与可选字段省略等价，旧代次观测无效。保存配置不能单独证明可执行。

补充说明最多 64 KiB，按内容标识保存为节点只读 UTF-8 文件。安装引用不能选择任意指令或 DLL 路径。主包指令须来自已安装包的规范文件。技能通过 `selectable.skills` 映射到 SKILL.md。未注明包范围时默认为项目。

## 应用和释放

精确会话只用类型化原生 apply，不开放旧 `set_active_tools`。请求带稳定操作 ID、预期版本和不可变目标。Work 保留原始授权请求和解析结果，重启后即使原始安装源已移除，也能按原 ID 重试。相同 ID 换目标会冲突。

运行、待答、排队或未结算时禁止应用或释放。全局释放空闲宿主会逐个检查已有 Service（含控制服务），分别报告已释放和受阻项。保留会话 ID、历史和配置，不操作外部进程、PID 或锁文件。部分成功后先回读再明确重试。正常释放与重开保留最新模型、供应商及思考等级，异常退出受核心实现限制。

已关闭或受阻会话可分页读取原生历史和受阻操作 ID。在线重新观测后可按原 ID 重试或修正安全受阻的配置。恢复由核心处理。刷新目录期间禁止改动，恢复或应用核验成功后才开放输入。

## 持久化源码与证据

项目源码和元数据位于 `<project>/.rpi/work-authoring`。UTF-8 源码最多 64 个文件、合计 1 MiB、单文件 256 KiB，限制目录层级和条目数。拒绝隐藏路径、越界、链接、junction、reparse 祖先和特殊文件。版本化元数据上限 8 MiB，满后拒绝新增并保留历史。

阻塞工作线程在实际结束前持有 owner、串行准入、生命周期租约和核心项目锁，调用方断开也会完成记录。原生副作用仍经已有 Service。安装或创建前先释放源码锁，避免递归获取。发布先读取目录，再锁住源码核验和复制快照。无法保证文件隔离时拒绝已有 ACP owner 的操作。

保存时读取实际文件，核对版本与摘要，保留新旧内容，先写日志再替换源码，最后原子替换元数据。外部或模型编辑使旧验证失效，历史测试和发布仍不可变。冲突或失败保留编辑区，手动刷新。切换目标后重新绑定项目、会话与代次，忽略迟到结果。

静态校验不会执行编译器、脚本或 DLL。Package 和技能模板采用原生布局。扩展文本仍需独立构建并核对 ABI。另行授权的兼容产物可由原生管理器安装。

测试固定已保存的版本和摘要，将不可变 SOURCE 安装到真实精确会话，记录回读后另行执行明确提示。副作用前记录意图，各阶段保存安装与会话回执。只有 `RunTracker` 确认归属的 `Completed` 结算且绑定与代次未变才算通过。保存原生绑定和结算证据后释放 `PromptRun` 准入，再重新获取项目锁。重启后缺少证据须重新运行。

独立技能安装传入快照目录。目录名必须与 SKILL.md 的 frontmatter 名称一致。同名不同版本不能在同范围共存。更换前释放空闲宿主并通过管理器移除或重装，保留旧快照。工具禁用时模型可能看不到技能描述，验证技能输入需显式只读策略，另测禁用工具的 Package。

发布前核对当前版本、摘要、不可变内容、成功执行证据和安装身份。生成新的节点本地产物并登记，不上传、不覆盖旧版本，也不修改运行中的会话。在其他会话中须明确安装和选择。禁用工具时模型工具列表为空。

## 故障恢复

- 旧 localStorage 读取失败时保留原文并报错。显式导入仅将旧设计作为新草稿的参考，保留原始字节。节点元数据损坏或不兼容时停止写入。
- 保存结果未知时保留 `pending.json`、`recovery/old`、候选源码与元数据。保留编辑区文字，等待项目空闲后备份整个目录并人工核对。不要因超时删除日志或重放保存。
- 测试中断后检查 `test-journal/<id>/{intent,install-receipt,session,completed}.json`。只有意图而无会话回执时结果未知。先查核心目录，避免重复创建。
- 不可变发布使用同目录同步暂存与禁止覆盖的硬链接。文件系统不支持时失败。Windows 替换元数据遇到系统错误 5、32、33 时最多尝试十次，合计等待 5.11 秒。每次核对旧目标和候选字节，变化或耗尽后保留现场。诊断记录操作、类型及系统码，排除源码和凭据。
- 项目锁只协调受管工作。祖先检查和最终摘要可减少竞态，不能防御不合作的外部写入或超出同步与重命名保证的硬件故障。

## 复现与证据

```text
cargo build --locked -p work-client --bins
cargo test --locked -p work-core -p work-node-runtime -p work-client -p work-node-service
```

Cargo 目标与构建目录不同时，将 `WORK_SESSION_ACCESS_ACP_FIXTURE` 指向构建出的 `debug/acp-fixture.exe`。这些隔离测试无需凭据。

按需运行真实原生验收，先设置 `RPI_RESOURCE_NATIVE_BIN`、`WORK_CDE_HOST`、`WORK_CDE_BUILD` 的绝对路径。

```text
cargo build --locked -p work-node-service --example resource_workflow
# Explicit absolute RPI_RESOURCE_NATIVE_BIN, WORK_CDE_HOST, WORK_CDE_BUILD required
python tests/e2e/native-resource-workflow.py
```

宿主核对原生二进制 SHA-256，换用其他已审查文件时设置 `RPI_RESOURCE_NATIVE_SHA256`。隔离 agent、会话、项目和供应商目录，使用临时回环 HTTP 和无凭据模型 fixture 记录真实请求。检查首轮加载、开发写入、过期版本拒绝、占用释放、真实测试和发布、禁用工具复用、同项目独立会话、幂等应用、重启后的同 ID 历史和草稿。

另运行 [GPUI 检查](../../tests/README.zh-CN.md)和 [Flutter 检查](../../apps/work-mobile/README.zh-CN.md#本地构建)，记录实际二进制、fixture 和平台。
