# WorkrPi 下载证书与 HTTPS 拦截防护

[English](portal-tls.md) · **简体中文**

[在线资源目录](portal-resources.zh-CN.md)由执行节点发起 HTTPS 请求。使用远程节点时，请在远程节点上配置证书。桌面内置节点通常继承启动 WorkrPi 时的环境。

## 严格安全模式

在桌面端打开「设置 → 工作协同 → 登录与安全」，开启「严格安全模式」，点击「选择 PEM 文件」选取自己的 CA 公共证书。开关和证书路径自动保存在本机，新发起的本机下载会使用新设置。没有可用 CA 时，下载会被拒绝。

### 从环境变量强制开启

若要拒绝由系统信任的代理或网关重新签发的证书，请同时设置以下两个变量。将示例路径换成自己的 CA 公共证书文件，文件中只放授权签发服务端证书的 CA。**不要放入私钥，也不要直接使用系统导出的完整根证书列表。** 确保只有可信管理员能更改该文件和进程的启动环境。

macOS 或 Linux 下可这样启动节点。

```sh
export RPI_WORK_TLS_TRUST=exclusive
export RPI_CA_BUNDLE_FILE=/etc/workrpi/my-root-ca.pem
rpi-work serve
```

Windows PowerShell 下可这样启动节点。

```powershell
$env:RPI_WORK_TLS_TRUST = 'exclusive'
$env:RPI_CA_BUNDLE_FILE = 'C:\ProgramData\WorkrPi\my-root-ca.pem'
rpi-work serve
```

使用桌面内置节点时，完全退出 WorkrPi，设置变量后从同一终端启动桌面程序。在「设置 → 工作协同 → 登录与安全」中会看到开关已锁定。启动环境强制开启时使用环境变量指定的证书。远程节点需要在节点上单独配置。

- 严格模式从空信任库开始，只加载指定 PEM 文件。系统根、内置公共根、`SSL_CERT_FILE` 和 `SSL_CERT_DIR` 均不参与验证。仍会核对主机名、有效期和证书链。指定 CA 签发的有效证书都可能通过校验，部署时请避免该 CA 同时为拦截网关签发证书。
- 模式值无效、CA 文件缺失、无法读取或无效时会阻止下载。外部下载只允许 HTTPS，校验失败后不会切换到其他信任库、备用下载源或 GitHub 加速器。没有由指定 CA 签发证书的公共站点也会被拒绝。使用自建源时，需为目录、索引、更新清单及文件下载地址分别部署受信证书。
- 适用范围包括 WorkrPi 的资源目录、桌面插件目录与下载、应用和 rpi 宿主更新。在线 Package 和 Skill 由节点下载并校验后，经本机回环地址交给安装器。需要外部安装器自行联网的原生扩展及托管 npm 安装会被阻止。已安装资源仍可使用。
- 此设置不控制模型服务、浏览器、远程节点会话连接、独立运行的 CLI 或插件自身发起的请求。它无法检测本机监控进程。证书校验失败可能来自中间人攻击、组织网关、证书过期或配置错误。遇到提示时，先通过独立可信渠道核对证书和服务地址。

## 兼容系统信任库

关闭「严格安全模式」且未设置 `RPI_WORK_TLS_TRUST` 时，节点保留内置 WebPKI 公共根，并通过 `rustls-native-certs` 加载系统信任的根证书。如果组织已部署企业根 CA，先重启节点并刷新目录。系统证书库为空、不可读或含有无法解析的单个证书时，内置根仍然可用。设置了 `SSL_CERT_FILE` 或 `SSL_CERT_DIR` 时，底层库会从这些位置加载证书，替代平台默认来源。

### 在兼容模式下追加企业根 CA

无法修改系统信任库时，可从组织管理员获取经核验的 PEM 根证书文件。文件可以包含多个 `CERTIFICATE` 块，最大 4 MiB。请使用受保护的绝对路径，确保只有可信管理员能改写文件，且节点运行账户可读。不要放入私钥。

在启动节点的同一终端设置环境变量。例如，macOS 或 Linux 下可以运行以下命令。

```sh
RPI_CA_BUNDLE_FILE=/etc/workrpi/company-roots.pem rpi-work serve
```

Windows PowerShell 下可以运行以下命令。

```powershell
$env:RPI_CA_BUNDLE_FILE = 'C:\ProgramData\WorkrPi\company-roots.pem'
rpi-work serve
```

此变量为使用共享下载配置的客户端追加信任，包括资源目录、插件目录和部分更新下载。新增根可为这些客户端访问的任何主机签发证书。节点仍会校验证书链、有效期和主机名。代理地址只决定连接方式。独立的 `rpi` 安装进程有自己的 TLS 配置，不能假定它支持此变量。

## 排查

- `portal TLS certificate verification failed` 表示证书验证失败。核对企业根、网关返回的中间证书、主机名和系统时间。
- `portal TLS handshake failed` 表示其他 TLS 握手错误。请检查网关和服务端的 TLS 配置。
- `RPI_CA_BUNDLE_FILE` 开头的错误表示显式文件配置失败。检查绝对路径、读取权限、大小和 PEM 内容。空文件或无效证书会阻止客户端创建。要恢复默认信任来源，请关闭「严格安全模式」。如果还配置了 `RPI_WORK_TLS_TRUST` 或 `RPI_CA_BUNDLE_FILE`，请移除对应变量并重启进程。

错误提示不会回显请求地址、代理凭据、证书内容或文件路径。
