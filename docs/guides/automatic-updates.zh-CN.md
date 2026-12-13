# 应用更新

[English](automatic-updates.md) · **简体中文**

[最新正式版](https://github.com/pi-rust/rpi-work/releases/latest)同时提供 WorkrPi 桌面安装包和 Android APK。桌面和 Android 使用同一套正式发布源与默认下载镜像。

## 桌面端

桌面客户端从配置的更新源读取 `workrpi-update.json` 和 `workrpi-update.json.sig`，用内置公钥验证 Ed25519 签名，再按系统和架构下载 `WorkrPi-<平台>-<架构>` 桌面包并校验 SHA-256。手动安装使用同一份桌面包。原地更新沿用当前安装的应用包或可执行文件名称。新版客户端也能读取历史发布的签名清单。

切换清单名后，macOS、Windows 和 Linux 上的 `v0.1.56` 及更早版本都需要手动更新一次。退出旧程序，下载对应的桌面包，解压并打开。新版会继续读取已有设置和会话，并支持后续自动更新。 [下载桌面包](https://github.com/pi-rust/rpi-work/releases/latest)

## Flutter Android

从配对页或「工作台设置 → 应用更新」检查最新版本。客户端验证 APK 的 SHA-256、包名、版本和签名，最后由 Android 系统确认安装。正式 APK 使用仓库固定的签名证书；安装过临时签名版的设备需要先卸载临时版。

## 更新源配置

桌面「设置 → 下载网络 → 下载与资源地址」可分别设置应用更新元数据和发布目录、APK 下载链接、rpi 宿主元数据和发布目录、资源目录、三类资源目录覆盖、资源发布源、扩展镜像、桌面插件索引及发布 API、Agent 安装 npm 源。留空使用默认值。Android 在「应用更新 → 更新地址」保存本机的版本元数据、发布目录、CDN 根地址和 GitHub 加速地址。桌面帮助、项目和下载页链接也在同一组设置中。

默认先请求 `assets.bigfisharc.cn` 上的 WorkrPi 更新元数据、签名清单与归档，失败后用 GitHub。文件下载可经 `gh-proxy.org` 加速后再访问 GitHub；加速地址可改成 `gh-proxy.com` 或自定义 HTTPS 地址。桌面上的「直连」跳过 GitHub 加速。托管 rpi 的版本元数据也会先尝试 CDN，国内目录缺少 `latest.json` 时由 GitHub 提供版本和摘要。Agent 下载先试配置的 npm 源，再试 `registry.npmmirror.com` 和 `registry.npmjs.org`。

资源目录默认由 `rpi.bigfisharc.cn` 提供，归档优先尝试国内镜像。桌面插件会用发布 API 补齐国内索引缺少的插件。桌面代理支持 HTTP、HTTPS、SOCKS5 和 SOCKS5H。对于远程节点，资源目录和原生资源安装读取目标节点的设置，桌面应用和 Android 的软件更新使用各自的设置。

桌面把逐项覆盖保存在 `settings.json` 的 `updateNetwork.urls` 下，以 `config/downloads.json` 中的 URL 键为字段名。显式保存的地址优先于进程环境和构建变量。本机 `rpi-work` CLI 的插件命令也读取桌面设置，命令行 `--source` 和插件已保存的自定义来源仍优先。无头部署可通过环境变量指定源。

```env
RPI_WORK_UPDATE_METADATA_URL=https://assets.bigfisharc.cn/rpi-work/releases/latest.json
RPI_WORK_UPDATE_RELEASES_URL=https://assets.bigfisharc.cn/rpi-work/releases
```

CDN 版本文件位于 `download/v<版本>/<文件>`，APK 下载二维码使用发布目录下的 `latest/download/`，官方 CDN 同时维护新旧两种 APK 文件名的下载别名。 [CDN 发布流程](ci-builds.zh-CN.md#rustfs-cdn-镜像)

发布、签名和 CI 步骤见 [构建与发布指南](ci-builds.zh-CN.md)。
