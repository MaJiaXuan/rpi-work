# 桌面节点的 HTTP 入口与共享

[English](desktop-http.md) · **简体中文**

桌面端的本机调用与 HTTP/WebSocket 入口使用同一工作区。手机或其他桌面客户端访问这个节点时，读取同一份项目和会话数据。使用 `task node` 启动的独立上游节点拥有自己的工作区。

## 独立访问入口

| 入口 | 默认端口 | 使用方式 |
| --- | --- | --- |
| 远程协作 | `13031` | 桌面「设置 → 工作协同」控制远程协作；独立 CLI 可以连接此入口 |
| rpi-web | `13032` | 在「设置 → 工作协同 → 通过浏览器访问」安装兼容扩展后打开当前会话 |
| 授权 HTTPS | `13033` | 开启远程协作后，通过「扫码授权」为桌面或手机签发一次性票据 |

首次没有共享偏好时，远程协作和 Web 访问均默认关闭。对应偏好保存在数据目录中的 `sharing.json` 和 `web-sharing.json`。关掉一个入口只影响该入口的授权和连接，本机任务可以继续。绑定失败会在桌面协同状态中显示；无头节点如何报告启动结果，见 [无头节点指南](headless-node.zh-CN.md)。

`task`、`task dev`、`task dev:desktop` 和 `task desktop` 都启动 WorkrPi 窗口。桌面启动已安装的 rpi-web 扩展并打开当前会话。网页从桌面节点读取会话快照和实时事件，扩展使用自己的内置网页资源。关闭浏览器或停用 rpi-web 后，桌面会话继续运行。启动前请避免对同一数据目录同时运行一个桌面节点和另一个无头节点。

### 从浏览器接续桌面对话

在「设置 → 工作协同 → 通过浏览器访问」保存共享密码，开启「允许浏览器发送消息」，再开启 Web 访问。开关默认关闭。修改开关时，已运行的 Web 入口会重新启动。使用兼容的 rpi-web 扩展登录并选择已在桌面打开的对话。回复结束后，浏览器可发送最多 16 KiB 的文本，并通过同一事件流看到桌面回复。休眠会话请先在桌面打开。

## 配置

| 环境变量 | 用途 |
| --- | --- |
| `RPI_WORK_HTTP_BIND`、`RPI_WORK_HTTP_PORT` | 远程协作监听地址和端口，初始默认 `0.0.0.0:13031`；可通过协同配置调整 |
| `RPI_WORK_HTTP_PASSWORD` | 节点登录密码；未设置时兼容 `RPI_HTTP_PASSWORD`，无头启动需要非空显式值 |
| `RPI_WORK_HTTP_PUBLIC_URL`、`RPI_WORK_HTTP_ALLOWED_HOSTS` | 远程协作的公开 origin 与额外允许的 Host authority |
| `RPI_WORK_WEB_ALLOW_PROMPTS=1` | 尚未保存「允许浏览器发送消息」开关时使用的启动默认值，仍需保存共享密码 |
| `RPI_WORK_REMOTE_PROJECT_FILE_WRITES=1` | 节点启动时显式允许已认证的远程协作端修改项目文件，默认关闭 |
| `RPI_WORK_WEB_LISTEN_PORT` | rpi-web 监听端口 |
| `RPI_WORK_HTTP_ASSETS`、`RPI_WORK_HTTP_WEB_PORT`、`RPI_WORK_WEB_PUBLIC_URL` | 旧 Work 网页或代理部署的兼容配置 |
| `RPI_WORK_APP_TLS_PORT`、`RPI_WORK_APP_TLS_PUBLIC_URL` | App TLS 监听端口及手机可达的 HTTPS origin |
| `RPI_WORK_PROJECTS_ROOT` | 节点项目浏览及默认创建目录的绝对路径 |
| `RPI_WORK_MOBILE_PROJECT_CREATE_ROOT` | App HTTPS 入口允许已认证设备新建项目的现有绝对目录。设置后，手机选择器默认从这里开始，可在此目录及允许浏览的子目录下新建项目。留空时只允许在原默认目录直接新建。不会授予项目文件编辑权限。 |

直接运行二进制时通过进程环境提供变量。`task` 还会从本地 `.env.local` 载入环境。已保存的协同配置可覆盖环境提供的远程协作监听默认值。公开地址应与实际访问方式一致；Host、Origin 和密码检查继续有效。

在「设置 → 工作协同 → 通过浏览器访问」中编辑「Web 信任域名」和「共享密码」。域名仅用于浏览器访问，修改共享密码会同时影响桌面、手机和 Web 登录。已有 HTTPS 反向代理时，在信任域名里填写浏览器访问的主机名，可带端口并用逗号分隔。桌面打开网页时使用本机监听地址。配置共享密码后，rpi-web 才能按节点的监听设置开放给其他设备。

### 远程项目文件

在节点进程启动前设置 `RPI_WORK_REMOTE_PROJECT_FILE_WRITES=1`，并启用远程协作。连接后，桌面端可在「文件」面板保存已有 UTF-8 文本（最多 1 MiB）。节点支持项目文件操作时，也可新建文件和目录，并在同一项目内复制文件、重命名和删除。新建、复制和重命名遇到同名条目会返回冲突，保存、重命名和删除会检查已读取的文件版本。通过协作 HTTP 和扫码授权 HTTPS 连接均可使用。rpi-web 观察入口只读。桌面会根据节点报告的能力显示写操作。

### 登录和授权

Web 在自己的访问入口登录。共享密码保存后立即生效，已有登录和未使用的扫码授权会失效。桌面和移动端可通过授权 HTTPS 入口连接，连接设备需要能访问二维码中的地址和端口。[一次性扫码授权](node-connection.zh-CN.md#一次性扫码授权)

### 验证

使用 [Rust 工作区测试](../../tests/README.zh-CN.md) 中 `work-node-service` 的共享 owner、二维码和实时协议用例。历史桌面 Web 代理和后台托盘说明见 [旧客户端 HTTP 托管指南](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/desktop-http.md)。
