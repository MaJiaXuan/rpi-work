# 网页摘读

这个可选插件演示如何在本机 WorkrPi 的侧栏读取网页。面板只申请网页信息和可见内容读取权限，不申请点击、填写、文件或截图权限。网页文本通过 `textContent` 显示。

## 安装和使用

在本目录执行以下命令，使用包含 `browser.toolbar` 和 `browser.menu` 的桌面构建。

```sh
COPYFILE_DISABLE=1 tar --format=ustar -cf ../browser-reader.tar plugin.json panels/component.json panels/reader.html
```

在「设置 → 集成 → 资源目录 → 已安装 → 插件」导入 TAR，核对两项授权。在本机会话的右栏打开一个 HTTP(S) 网页并选中它。点击工具栏的「摘读当前网页」图标或在「⋯」中选择同名项。网页保留在上方，面板显示在下方。点击「网页信息」核对目标，然后选择「读取文字」。可填入 `main`、`#result` 等唯一 CSS 选择器。

直接打开插件页签不会绑定一个网站。切换会话、跨源导航、接管再恢复或更新插件后，请从目标网页重新打开。关闭面板可返回网页。更多细节见[浏览器插件接口](../../docs/guides/browser-automation.zh-CN.md)。
