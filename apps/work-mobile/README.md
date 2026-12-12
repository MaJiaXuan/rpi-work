# WorkrPi 移动端

Flutter 客户端面向 Android 和 iOS。手机可以通过最近连接、局域网发现、共享密码和一次性二维码打开 WorkrPi 节点。项目、会话和任务继续由该节点管理。

## 连接和会话

1. 在目标电脑打开 WorkrPi，进入「设置 → 工作协同」，开启「允许 WorkrPi 连接」，再依次选择「扫码授权」和「签发授权」。二维码中的节点地址须能从手机访问。
2. 在手机打开相机，或从系统相册选取二维码。核对界面显示的节点地址，再点「授权连接」。
3. 按项目筛选会话或搜索标题，也可以新建项目和会话。会话菜单提供重命名、置顶、归档和恢复。
4. 会话支持查看历史、发送消息与剪贴板附件、接收流式 Markdown 回复以及查看工具结果。停止和回答节点交互请求取决于当前会话发布的能力。

草稿保存在手机的应用数据目录。每个已记住的节点按项目和会话分别保存正文、图片和文本附件，每个项目的新对话草稿单独保存。切到后台时会立即尝试写入。重开后可从会话列表的「有草稿」标记找到未发完的内容。草稿不会自动重发。发送或入队获确认后清除本次提交的内容，保留随后输入的文字。若上次发送结果未知，请核对会话记录与消息队列后再决定是否重发。若附件未能恢复，请在发送前重新添加。

点输入栏的回形针打开「附件」面板，在这里查看或移除草稿附件。点「选择文件」打开系统文件选择器。长按输入框选择「粘贴」也可添加剪贴板中的图片或文件。粘贴纯文本会在输入框中插入文字。附件加入当前会话草稿，可逐个移除，随消息一起发送。支持 PNG/JPEG（最多 4 张，单张 1 MiB、合计 2 MiB，宽高不超过 2000 像素）和 UTF-8 文本文件（消息和文本附件合计 32 KiB）。图片发送需要会话支持有序内容块。

历史消息和实时消息沿用桌面端的附件显示规则。文本附件和项目文件引用保留在消息正文中，用户发送的图片显示为 `[图片附件]`，Markdown 图片显示「图片（未加载）：」和替代文字。点击回复中的 HTTP(S) 链接可在系统浏览器打开。

启动后直接进入工作区，并读取上次使用的节点上已缓存的项目和会话。欢迎页集中显示快捷提示和输入卡片，手机端从左上角打开侧栏查看项目和最近会话，宽屏端可同时查看。尝试输入或发送时，客户端会在需要时引导连接节点。App 在后台自动查找局域网内开启发现功能的节点。选择附近节点后，App 打开密码登录表单，也可在表单中选择「改用扫码授权」。最近连接保存在手机上，节点授权由系统安全存储保存。离线时可以从最近连接打开已缓存的会话列表和消息。节点恢复后，客户端会重新同步。离线点击发送会提示连接节点，草稿保留在当前会话，恢复后需要手动发送。会话离开前台时暂停订阅，恢复时重新读取快照并追赶事件。

移动端使用 HTTPS，桌面节点的 App TLS 入口默认端口为 `13033`。密码登录使用用户名 `work` 和共享密码。若系统无法验证桌面证书，App 会要求输入桌面「工作协同 → 允许 WorkrPi 连接 → 高级设置」中的 App 登录证书指纹，通过核验后才发送密码。若桌面启用了两步验证，密码验证通过后再输入验证器显示的 6 位动态码。扫码连接使用二维码中的证书指纹校验节点。提示词、历史、项目文件、图片、音频和实时事件均经同一套 TLS 信任策略传输。移动端覆盖项目与对话主流程。支持在线更新的 Android ARM64 安装可在「应用更新」中检查、下载并安装正式发布包。移动端使用独立应用标识 `com.pirust.rpiwork.mobile`，可与旧 Android 客户端并存。

## 本地构建

使用 Flutter 3.50.1 和 Dart 3.14。Android 构建使用 JDK 21、Android SDK 36 和 NDK 28.2.13676358。iOS 需安装完整 Xcode 和 iOS SDK，真机运行需要在 Xcode 配置签名。

```sh
cd apps/work-mobile
flutter pub get
flutter analyze
flutter test
flutter run -d DEVICE_ID
```

Android 调试 APK 可用 `flutter build apk --debug` 构建。用于分发的 Android 和 iOS 构建需要单独配置发布签名。

## iOS 签名安装包

GitHub Actions 的 **WorkrPi iOS signed IPA** 由操作者手动触发。GitHub 托管的 macOS runner 使用完整 Xcode（16 或更新版本）构建 Release 归档，为 Bundle ID `com.pirust.rpiwork.mobile` 导出 Ad Hoc 安装包。版本和构建号取自 `pubspec.yaml`。工作流校验归档和 IPA 中的签名、应用标识、签名权限及内嵌描述文件，只上传 `WorkrPi.ipa` 到本次运行的 Actions 制品，保留 14 天。

### 配置签名并运行

1. 在 Apple Developer 账户中使用显式 App ID `com.pirust.rpiwork.mobile`，注册验收设备的 UDID，并创建 iOS Ad Hoc 描述文件。选择有效的 **Apple Distribution** 证书及验收设备。将该证书连同私钥导出为带口令的 `.p12`，并下载对应的 `.mobileprovision` 文件。
2. 在 GitHub 仓库的 **Settings → Environments** 创建 `ios-signing`，将其部署分支或标签限制为可信构建来源。配置下表中的环境变量和机密。用 `base64 -i <文件路径> | tr -d '\r\n'` 对两个二进制文件分别编码。将结果直接存入对应的机密，避免写入仓库或构建日志。
3. 在 **Actions → WorkrPi iOS signed IPA → Run workflow** 选择受信任的 ref 并运行。成功后从本次运行的 **Artifacts → workrpi-ios-ipa** 下载并解压，取得 `WorkrPi.ipa`。

| GitHub 环境配置 | 类型 | 值 |
| --- | --- | --- |
| `IOS_TEAM_ID` | Variable | Apple Developer Team ID，10 位字符 |
| `IOS_CERTIFICATE_P12_BASE64` | Secret | Apple Distribution 证书及私钥的 `.p12` 文件，单行 Base64 |
| `IOS_CERTIFICATE_PASSWORD` | Secret | 导出 `.p12` 时设置的口令 |
| `IOS_PROVISIONING_PROFILE_BASE64` | Secret | 同一团队、App ID 和证书对应的 Ad Hoc `.mobileprovision` 文件，单行 Base64 |

签名材料仅在临时 runner 的签名步骤中使用。证书导入临时钥匙串，结束时清理钥匙串和描述文件。描述文件或证书更新后，须同步更新对应的 GitHub 环境机密。

### 真机验收

1. 将描述文件中已登记的 iPhone 或 iPad（iOS/iPadOS 15.0 或更新版本）连接到装有完整 Xcode 的 Mac，按设备提示信任电脑。在 Xcode 的 **Window → Devices and Simulators** 选择该设备，在 **Installed Apps** 下点击 `+` 并选择 `WorkrPi.ipa`。
2. 在设备上打开 WorkrPi，确认成功安装且能进入工作区。在与桌面节点同一局域网的设备上允许本地网络访问，检查附近节点发现，随后允许相机访问并扫描桌面签发的一次性二维码完成授权。
3. 打开已授权节点的项目与会话，发送一条消息并收到流式回复。将 App 切到后台再回到前台，确认可继续读取会话并收取回复。在该次运行对应的验收记录中写明 Actions 运行链接、设备型号、系统版本和结果。

## 真实节点协议验证

从仓库根目录编译独立 fixture，再运行移动端测试。测试在临时目录启动 Rust 节点和协议 Agent，验证二维码授权、项目和会话读取、发送提示、实时回复、结算和断线后的事件补发。

```sh
cargo build --locked -p work-node-service --example desktop_fixture -p work-client --bin rpc-fixture
export WORK_MOBILE_NODE_FIXTURE="$PWD/target/debug/examples/desktop_fixture"
export WORK_MOBILE_RPC_FIXTURE="$PWD/target/debug/rpc-fixture"
cd apps/work-mobile
flutter test
```
