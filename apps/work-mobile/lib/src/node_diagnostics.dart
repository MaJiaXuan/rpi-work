// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'node/work_node.dart';
import 'work_controls.dart';
import 'work_language.dart';

Future<void> showNodeDiagnostics(BuildContext context, WorkNode node) =>
    showWorkPanel<void>(
      context,
      title: '连接诊断',
      englishTitle: 'Connection diagnostics',
      builder: (_) => _NodeDiagnostics(node),
    );

class _NodeDiagnostics extends StatefulWidget {
  const _NodeDiagnostics(this.node);
  final WorkNode node;

  @override
  State<_NodeDiagnostics> createState() => _NodeDiagnosticsState();
}

class _NodeDiagnosticsState extends State<_NodeDiagnostics> {
  bool _checking = false;
  int? _latencyMs;
  String? _appVersion;

  @override
  void initState() {
    super.initState();
    _loadVersion();
    _check();
  }

  Future<void> _loadVersion() async {
    // Only the installed app's native metadata identifies this build.
    try {
      final version = await const MethodChannel('rpi_work/app_info')
          .invokeMethod<String>('version');
      if (mounted && version is String && version.trim().isNotEmpty) {
        setState(() => _appVersion = version);
      }
    } on Exception {
      // Other hosts may not expose installed build information.
    }
  }

  Future<void> _check() async {
    if (_checking) return;
    setState(() {
      _checking = true;
      _latencyMs = null;
    });
    final timer = Stopwatch()..start();
    try {
      await widget.node.checkConnection();
      _latencyMs = timer.elapsedMilliseconds;
    } on Exception {
      // Never display raw network errors, which may contain credentials.
    } finally {
      if (mounted) setState(() => _checking = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final tr = context.tr;
    final node = widget.node;
    final link = node.recovery;
    final failure = switch (link.lastFailure) {
      LinkFailure.authorization => tr('登录已失效', 'Sign-in expired'),
      LinkFailure.certificate => tr(
        '节点证书验证失败',
        'Certificate verification failed',
      ),
      LinkFailure.timeout => tr('连接超时', 'Connection timed out'),
      LinkFailure.network => tr('网络中断或切换', 'Network interrupted or changed'),
      LinkFailure.protocol => tr('会话记录需要重新同步', 'Session resync required'),
      LinkFailure.stream => tr('实时连接中断', 'Live connection interrupted'),
      null => null,
    };
    String elapsed(int ms) => tr('$ms 毫秒', '$ms ms');
    final route = switch (node.lastConnectionRoute) {
      'direct' => tr('直连', 'Direct'),
      'easytier' => 'EasyTier',
      'bridge' => tr('加密桥接', 'Encrypted bridge'),
      final String name when name.startsWith('p2p-') =>
        'P2P · ${name.substring(4)}',
      final String name when name.startsWith('relay-') =>
        '${tr("中继", "Relay")} · ${name.substring(6)}',
      final String name when name.startsWith('auto-') =>
        '${tr("自动", "Auto")} · ${name.substring(5)}',
      _ => tr('未知', 'Unknown'),
    };
    Widget field(String label, String value) =>
        ListTile(title: Text(label), subtitle: SelectableText(value));
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        field(tr('地址', 'Address'), node.origin.origin),
        field(tr('节点 ID', 'Node ID'), node.nodeId),
        field(tr('最近连接路径', 'Last connection route'), route),
        if (link.lastDirectMs case final ms?)
          field(tr('最近直连握手', 'Last direct handshake'), elapsed(ms)),
        if (link.lastRoamingMs case final ms?)
          field(tr('最近漫游握手', 'Last roaming handshake'), elapsed(ms)),
        if (link.interruptions > 0) ...[
          field(
            tr('中断 / 重连尝试 / 恢复', 'Interruptions / attempts / recoveries'),
            '${link.interruptions} / ${link.attempts} / ${link.recoveries}',
          ),
          if (link.lastRecoveryMs case final ms?)
            field(tr('最近恢复用时', 'Last recovery time'), elapsed(ms)),
          if (failure != null)
            field(tr('最近连接问题', 'Last connection issue'), failure),
        ],
        if (_latencyMs case final ms?)
          field(
            tr('连接质量（本次检查）', 'Connection quality (this check)'),
            ms < 300
                ? tr('良好', 'Good')
                : ms < 1000
                ? tr('一般', 'Fair')
                : tr('较慢', 'Slow'),
          ),
        if (node.bindingId case final id?) ...[
          field(tr('外网发现 · 绑定 ID', 'Remote discovery · Binding ID'), id),
          if (node.fullBindingId case final full? when full != id)
            field(tr('完整绑定 ID', 'Full binding ID'), full),
          Text(
            node.bindingProblem == 'revoked'
                ? tr('外网访问已撤销。请重新扫码绑定。', 'Remote access revoked. Pair again.')
                : node.bindingProblem == 'expired'
                ? tr('设备凭据已过期。请重新扫码绑定。', 'Credential expired. Pair again.')
                : !node.bindingSaved
                ? tr(
                    '当前凭据尚未保存。请检查手机存储，核对电脑上的绑定 ID 后重新绑定。',
                    'Credential not saved. Check storage and verify the binding ID on the computer before pairing again.',
                  )
                : tr(
                    '已保存设备凭据。切换网络后，从「最近连接」打开这台电脑。',
                    'Credential saved. Open this computer from Recent connections after changing networks.',
                  ),
          ),
        ] else
          Text(
            tr(
              '本机未保存外网发现凭据。请在电脑的「工作协同 → 外网发现」中绑定设备。',
              'No remote credential saved. Bind this device under Collaboration → Remote Discovery on the computer.',
            ),
          ),
        if (_latencyMs != null && node.serviceVersion != null)
          field(tr('节点服务版本', 'Node service version'), node.serviceVersion!),
        if (_latencyMs != null && node.serviceProtocol != null)
          field(tr('节点协议', 'Node protocol'), node.serviceProtocol!),
        if (_appVersion case final version?)
          field(tr('应用版本', 'App version'), version),
        ListTile(
          title: Text(tr('连接检查', 'Connection check')),
          subtitle: Text(
            _checking
                ? tr('正在检查…', 'Checking…')
                : _latencyMs == null
                ? tr('连接检查失败', 'Connection check failed')
                : tr('连接成功 · $_latencyMs 毫秒', 'Connected · $_latencyMs ms'),
          ),
          trailing: IconButton(
            tooltip: tr('重新检查', 'Check again'),
            onPressed: _checking ? null : _check,
            icon: const Icon(Icons.refresh),
          ),
        ),
      ],
    );
  }
}
