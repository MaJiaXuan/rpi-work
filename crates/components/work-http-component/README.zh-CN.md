# work-http-component

[English](README.md) · **简体中文**

远程访问面板复用节点 owner，提供布局、状态和参数验证。应用绑定 `RemoteAccessOwner` 并挂载通用组件。`register()` 提供与下载包一致的 UI Bundle。状态排除密码、授权票据和模型凭据。认证远程客户端可读取状态，只有本机 owner 可更改策略或授权。

导出 UI 包可运行以下命令。

```sh
cargo run -p work-http-component --bin export-component > component.json
```

这是 Work 私有组件，复用公开 API 对应的进程内 owner，不启动 rpi HTTP 插件。面板可修改监听 IP、端口、公开地址和新密码。保存后在下次启动时生效。节点只存密码验证值。表单通过组件桥工作，不开放文档直接联网或表单导航。

通用格式可描述原生产物，当前组件页只安装 UI 并记录明确授权，不下载或运行原生节点宿主。
