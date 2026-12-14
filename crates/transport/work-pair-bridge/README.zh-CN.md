# WorkrPi 配对桥

[English](README.md) · **简体中文**

代理进程配对节点和移动端主动建立的 WebSocket。公网代理终止外层 WSS，节点 App TLS 终止内层 TLS。证书固定和应用认证都在内层进行。代理可见路由标识、流量大小和时间，无需应用凭据或 App TLS 私钥。

## 官方入口的打包与换密

官方入口在 Caddy 升级 WebSocket 前验证接入凭据。配对桥的所有连接都要发送授权头。EasyTier 仅接受 URL，因此使用单独派生的路径令牌，代理在转发前移除该路径。保持配对桥仅监听回环、EasyTier 上游仅对可信代理开放，关闭请求跟踪并保护代理配置、日志和控制目录。直接对外开放后端会绕过此检查。官方 EasyTier 节点设置 `disable_relay_data = true`，只协助打洞。打洞失败时由独立配对桥转发加密连接。

1. 随机生成 32 字节，编码为 64 个小写十六进制字符。将无换行的值写入 GitHub Actions Secret `RPI_WORK_RELAY_PASSWORD`，对应字符串的 SHA-256 小写十六进制摘要写入 Actions Variable `RPI_WORK_RELAY_SHA256`。保留独立受限备份。不要复用节点密码、设备私钥或发布签名密钥。
2. 部署时以同名环境变量提供这两个值。在仓库根目录运行 `python3 scripts/ci/relay-access.py --caddy-dir "$PRIVATE_DIR" --upstream "$EASYTIER_UPSTREAM"`，上游格式为主机名或 IPv4 加端口。把两个私有片段放进官方域名的 Caddy 路由，移除旧的无鉴权入口，验证配置后重载。验证空密码和错误密码均失败，正确凭据能建立两种连接。
3. 标签与手动打包会校验摘要，再检查桌面、CLI 和 APK 的产物。Rust 编译时读取环境变量。Flutter 通过临时的 `--dart-define-from-file` 读取。普通 PR 构建不使用正式密钥。更换密钥后旧客户端无法通过官方入口连接，需同步更新电脑和手机。自建域名不会收到官方凭据。

安装包中的共享密钥可以被提取，只能减少未经授权的资源占用。继续使用 TLS 指纹、设备签名、登录验证与限流。

## 部署

从根目录运行 `cargo build --release -p work-pair-bridge`，以非特权服务运行 `target/release/work-pair-bridge`。明文 HTTP Upgrade 监听仅向反向代理开放。

- `RPI_WORK_BRIDGE_BIND` 默认为 `127.0.0.1:13034`，使用明确的套接字地址。
- `RPI_WORK_BRIDGE_PATH` 默认为 `/workrpi/v1/bridge`，必须精确匹配并包含起始斜杠。

使用 WebPKI 信任的证书，将同一入口所有连接路由到同一进程。票据和登记仅保存在内存中。重启后节点自动登记，客户端需重新建立数据流。在 Nginx 的 http 块中配置如下示例。

```nginx
limit_req_zone $binary_remote_addr zone=bridge_rate:10m rate=20r/s;
limit_conn_zone $binary_remote_addr zone=bridge_conns:10m;

server {
    listen 443 ssl;
    server_name bridge.example.org;
    ssl_certificate /etc/nginx/certs/bridge.fullchain.pem;
    ssl_certificate_key /etc/nginx/certs/bridge.key;
    access_log off;

    location = /workrpi/v1/bridge {
        limit_req zone=bridge_rate burst=40 nodelay;
        limit_conn bridge_conns 64;
        proxy_pass http://127.0.0.1:13034;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_set_header Host $host;
        proxy_buffering off;
        proxy_read_timeout 90s;
        proxy_send_timeout 90s;
    }
    location / { return 404; }
}
```

代理、桥和两端保持路径一致。URL 不含查询、用户信息或片段。关闭请求及帧跟踪，包括 Tungstenite 详细日志。在可见源 IP 的代理上限流，考虑共享 NAT。桥忽略转发的 IP 头。

## 连接器与协议

用精确入口和固定的本机 App TLS 地址调用 `work_pair_bridge::Connector::start(url, channel, target)`。通配地址映射到回环地址，本地 TCP 源绑定目标 IP。保留句柄至监听结束。启动先检查配置并启动独立线程。异步注册采用带抖动的指数退避，最长 30 秒。释放句柄会停止线程和连接。仅限本机测试的回环 IP 可用 `ws://`。

每节点用 32 字节安全随机数生成 64 位小写十六进制通道标识。持有者能加入路由，离线时可尝试注册。泄露后应更换。不要将通道、票据或应用凭据写入 URL 或日志。

1. 节点在控制连接发送 `listen <channel>`，桥回复 `listening`，拒绝重复注册。
2. 手机为每条 TCP 流新建 WebSocket，首个文本消息发送 `join <channel>` 并等待 `ready`。不可用或过载时连接关闭。
3. 桥向节点发送 `open <ticket>`。节点新开出站连接并连接固定 App TLS 监听，成功发送 `attach <ticket>`，失败发送 `reject <ticket>`。随机票据一次有效，10 秒过期。
4. 桥发送 `ready` 后客户端立即建立固定证书的 TLS。仅用每条最多 256 KiB 的二进制消息，按方向拼接为字节流，无需对齐 TLS 记录。独立数据流支持并发 HTTP 和 WebSocket。

每秒最多 128 个新连接，最多 512 个处理器、128 个通道和 64 个待加入请求。配对处理器持有两个套接字。每通道最多 16 条待处理或活动流，每秒 32 次加入。两端支持 ping/pong。桥每 20 秒 ping。60 秒无入站帧、握手或写入阻塞 10 秒、登记结束时关闭。

运行 `cargo test -p work-pair-bridge` 验证本机回环测试。
