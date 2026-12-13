# 精选 Package 展示、下载与节点获取

[English](curated-packages.md) · **简体中文**

## 当前桌面操作

1. 在「设置 → 集成 → 资源目录 → 发现资源」搜索 Packages、技能或扩展。官网发行版的来源和校验方式见[在线资源目录](portal-resources.zh-CN.md)。
2. 点「安装」，选好节点与「节点全局」或「所选项目」范围。核对来源和版本后点「信任并安装」。切换节点、项目、范围或版本后须重新核对。
3. 在「下载任务」查看进度，回到「已安装」核对目标和版本。若断线或回执丢失，请先刷新安装记录，避免重复安装。
4. 在「设置 → 集成 → 资源配置」打开「项目默认配置」，为该项目的新会话选主包、技能和扩展。已有会话请展开项目，进入对应的「会话配置」并保存，再从「当前会话能力」核对已加载项。

## 旧版精选目录说明

下文记录早期内嵌目录、浏览器下载和节点获取接口的范围，供维护旧数据和复验使用。旧 Web 的资源中心、公共库与开始工作面板已不适用于当前桌面。旧操作说明见[历史版本](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/curated-packages.md)。

### 首版目录与边界

| 资源 | 版本 | 内容来源 |
| --- | --- | --- |
| `rpi-work-base` | `1.0.0` | `assets/packages/base`，与普通新会话的内置基础包相同 |
| `rpi-work-developer` | `1.0.0` | `assets/packages/developer`，与开发会话的内置包相同 |
| `work-basics` | `1.0.0` | 基础包中的同一 `SKILL.md`，独立 Skill 安装形式 |

- 目录随应用编译发布，无线上 registry、后台刷新、任意 URL、Git clone、压缩包解压或构建脚本执行。
- 只接受代码内受控的固定身份 / 版本 / 摘要引用；不提供用户自定义下载地址或通用导入 API。
- 首版只分发 Markdown 文本。没有 DLL、动态库、脚本、原生扩展平台/ABI 兼容承诺或自动升级。
- `PackageBundle` JSON 是包含元数据、排序源码和摘要的**传输信封**，不是上游 rpi 可执行安装清单。当前原生安装使用信封对应的 canonical 源码目录，不能将下载的 JSON 文件路径直接填作安装来源。
- 导出文件可用于保存、审阅和比对，但本批未提供通用跨节点导入或将任意本地发布物上传到目录的能力。不要把旧的 `rpi-work-design-package` 导入入口当作它的安装器。
- 本机下载能力取决于浏览器 / WebView 宿主，JS 下载请求成功不证明文件已经落盘。当前行为验收覆盖 Chromium，不替代 Windows WebView2 和 Android 下载验收。

### 状态与身份

**已获取 ≠ 已安装 ≠ 会话已选择 ≠ 实际加载 ≠ 对模型有效。**

精选目录中的 `acquired` 仅表示：本次观察时，这个执行节点的受控来源目录具有完整且精确匹配的文件树。它不是客户端缓存的安装布尔值。缓存属于节点，同一节点的其他授权项目也可能显示已获取；项目安装范围和会话配置仍相互独立。

基础与开发包复用已有 `<node-data>/shipped/1.0.0/<name>` 来源身份，不另复制一套会话资源或创建第二个 owner。独立 Skill 也位于节点自有 shipped 根中。普通会话先前准备过相同字节时，可以直接观察为已获取，但仍需以原生目录判断安装。

分发 SHA-256 是 `serde_json` 紧凑序列化 `(manifest, sources)` 的摘要；源码映射按路径排序，元数据也参与摘要。它与原生安装器自己的文件树 `recordedDigest` 不是同一种摘要，不能直接互比。校验和用于内容身份，不等于来源签名、代码沙箱或权限授予。

同名同版本出现不同或额外字节会拒绝获取和安装，保留原内容，目录给出诊断；不会自动覆盖、删除或降级到新来源。缺少但仍匹配的部分文件可由显式获取补全。发布新内容时应更新版本，不将同版本不同字节视为自动更新。

### 安全与生命周期

- typed `NodeApi`：`package_catalog`、`package_bundle`、`package_acquire`、`package_install`。本机门面和 HTTP 访问同一节点 owner，旧实现默认 Unsupported。
- HTTP 适配仍受原认证、精确 Host / Origin、写请求标记、共享和 admission 边界保护：
  - `GET /api/v1/projects/{id}/packages`
  - `POST /api/v1/projects/{id}/packages/bundle`，正文为 `PackageRef`
  - `POST /api/v1/projects/{id}/packages/acquire`，正文为 `PackageRef`
  - `POST /api/v1/projects/{id}/packages/install`，正文为 `PackageInstall`
- 请求版本 / 摘要必须精确匹配当前内嵌目录。未知字段、来源 URL 或猜测的新版本不会进入节点路径解析。
- 源码上限 64 文件、总计 1 MiB、单文件 256 KiB、路径 240 字节和 12 层；拒绝路径穿越、隐藏路径、Windows 设备 / ADS / 尾点别名、大小写冲突、文件 / 目录冲突、额外文件、链接 / junction / reparse 和特殊文件。Unix 字面反斜杠不能冒充目录分隔符。
- 文件 IO 在保留的 blocking worker 中执行，持有 owner、串行获取门和生命周期读租约直到实际退出。客户端取消不丢弃这些边界，节点协作退出等待 worker；不声称能对任意设备 IO 卡顿、强杀或断电提供相同保证。
- 安装再次核对已获取内容和明确授权，再委托已有 `native_manage`。原生管理器仍负责事务、在用租约和回执；分发层不新增安装引擎或会话配置事实。
- 这些目录检查不是 OS 沙箱，不能保护针对恶意、不合作外部文件写入者的完整 TOCTOU 原子性；沿用原生资源指南的 filesystem 限制。

### 验证与复现

```sh
cargo test --locked -p work-node-runtime --lib workspace::packages
cargo test --locked -p work-node-service --test package_distribution
cargo test --locked --manifest-path apps/work-desktop/Cargo.toml
```

可使用 [Unix 包分发验证](../../tests/support/unix-package-distribution.py) 和 [原生资源验证](native-resource-authoring.zh-CN.md#复现与证据) 补充隔离安装与原生执行证据。旧浏览器方案的命令和报告见 [历史版本](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/curated-packages.md)。
