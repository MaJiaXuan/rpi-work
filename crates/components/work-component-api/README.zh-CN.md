# work-component-api

[English](README.md) · **简体中文**

此 crate 定义版本化 UI 包和节点持有的能力注册表，复用现有会话 owner 和 rpi 原生扩展 ABI。

包包含清单、完整 HTML 文档及内容摘要。设置面板按需加载。内置和下载的面板共用契约。`Host` 核验后原子发布，不覆盖已有身份。申请权限与实际授权分别记录，清单不能放宽本机限制。

客户端使用无同源权限的 `sandbox="allow-scripts"`。共享桥应用 CSP，核对来源并建立 MessageChannel，限制请求、转发声明动作、提供主题值，在 frame 移除时关闭通道。宿主回调须独立验证参数与授权。SHA-256 仅用于完整性。安装第三方包前核对身份和权限，下载时禁止携带节点 Cookie 或凭据。

节点安装器接受 `settings` 的独立 HTML。Bundle 可选原生运行时描述，含各平台 HTTPS 地址、大小和摘要。桌面 `inspector.tabs` 使用独立校验器，禁止 runtime。无动作时 GPUI 原生排版。macOS 上带动作的面板在针对归档摘要授权后使用隔离 WebView。详见[组件组合](../../../docs/architecture/component-composition.md)。

运行 `cargo test -p work-component-api` 检查持久化、校验与授权。
