# 企业网络中的资源目录 TLS 配置

[在线资源目录](portal-resources.zh-CN.md)由执行节点发起 HTTPS 请求。使用远程节点时，请在远程节点上配置证书。桌面内置节点通常继承启动 WorkrPi 时的环境。

节点保留内置 WebPKI 公共根，并通过 `rustls-native-certs` 加载系统信任的根证书。如果组织已部署企业根 CA，先重启节点并刷新目录。系统证书库为空、不可读或含有无法解析的单个证书时，内置根仍然可用。设置了 `SSL_CERT_FILE` 或 `SSL_CERT_DIR` 时，底层库会从这些位置加载证书，替代平台默认来源。

## 显式追加企业根 CA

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
- `RPI_CA_BUNDLE_FILE` 开头的错误表示显式文件配置失败。检查绝对路径、读取权限、大小和 PEM 内容。空文件或无效证书会阻止客户端创建。要恢复默认信任来源，请移除该变量并重启节点。

错误提示不会回显请求地址、代理凭据、证书内容或文件路径。
