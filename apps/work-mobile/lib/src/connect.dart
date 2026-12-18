import 'dart:async';

// Keep the framework Material theme shared with the Markdown renderer.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:image_picker/image_picker.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:mobile_scanner/mobile_scanner.dart';

import 'node/nearby_nodes.dart';
import 'node/work_node.dart';
import 'node_diagnostics.dart';
import 'node_login.dart';
import 'work_controls.dart';
import 'work_content_actions.dart';
import 'work_language.dart';
import 'work_notice.dart';
import 'work_theme.dart';
import 'work_settings.dart';

const _expiredMessage = _ConnectError(
  '授权码已过期，请在电脑上生成新二维码。',
  'The authorization code has expired. Generate a new QR code on your computer.',
);

const _expiredInvitation = _ConnectError(
  '邀请已过期，请向分享者索取新邀请。',
  'The invitation has expired. Ask the sender for a new invitation.',
);

class _ConnectError {
  const _ConnectError(this.chinese, this.english, {this.detail});

  final String chinese;
  final String english;
  final NodeException? detail;

  String label(BuildContext context) {
    final message = context.tr(chinese, english);
    final error = detail;
    return error == null
        ? message
        : '$message${workNodeErrorLabel(context, error)}';
  }
}

class ConnectScreen extends StatefulWidget {
  const ConnectScreen({
    super.key,
    required this.connect,
    this.login,
    this.notice,
    this.showUpdates,
    this.pickImage,
    this.recent = const [],
    this.openRecent,
    this.forgetRecent,
    this.activeConnection,
    this.activeNode,
    this.discover,
    this.expectedNodeId,
    this.pairingLabel,
    this.initialLink,
    this.onConnected,
  });

  final Future<void> Function(PairingCode, bool Function()) connect;
  final NodeLogin? login;
  final String? notice;
  final VoidCallback? showUpdates;
  final Future<XFile?> Function()? pickImage;
  final List<RecentNode> recent;
  final Future<void> Function(RecentNode)? forgetRecent;
  final WorkNode? activeConnection;
  final Future<void> Function(RecentNode, bool Function())? openRecent;
  final ({String key, ValueListenable<WorkNodeConnectionStatus> status})?
  activeNode;
  final Future<List<NearbyNode>> Function()? discover;
  final String? expectedNodeId;
  final String? pairingLabel;
  final String? initialLink;
  final VoidCallback? onConnected;

  @override
  State<ConnectScreen> createState() => _ConnectScreenState();
}

class _ConnectScreenState extends State<ConnectScreen>
    with WidgetsBindingObserver {
  final _imageScanner = MobileScannerController();
  final _picker = ImagePicker();
  PairingCode? _code;
  Timer? _expiry;
  _ConnectError? _error;
  bool _picking = false;
  bool _connecting = false;
  String? _connectingRecent;
  bool _forgetting = false;
  final _forgotten = <String>{};
  bool get _busy =>
      _forgetting || _picking || _connecting || _connectingRecent != null;
  ({String key, _ConnectError error})? _recentFailure;
  int _attempt = 0;
  List<NearbyNode> _nearby = const [];
  bool _discovering = false;
  bool _discoveryFailed = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    if (widget.initialLink case final link?) _acceptText(link);
    unawaited(_discover());
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _expiry?.cancel();
    unawaited(_imageScanner.dispose());
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) {
      unawaited(_discover());
      return;
    }
    if (state == AppLifecycleState.inactive) return;
    _reset();
  }

  Future<void> _discover() async {
    final discover = widget.discover;
    if (discover == null || _discovering) return;
    setState(() {
      _discovering = true;
      _discoveryFailed = false;
    });
    try {
      final nodes = await discover();
      if (mounted) setState(() => _nearby = nodes);
    } on Exception {
      if (mounted) setState(() => _discoveryFailed = true);
    } finally {
      if (mounted) setState(() => _discovering = false);
    }
  }

  void _reset() {
    _expiry?.cancel();
    _attempt++;
    setState(() {
      _code = null;
      _error = null;
      _recentFailure = null;
    });
  }

  Future<void> _openScanner() async {
    _reset();
    final capture = await Navigator.of(context).push(
      MaterialPageRoute<BarcodeCapture>(
        fullscreenDialog: true,
        builder: (_) => const _PairingScanner(),
      ),
    );
    if (mounted &&
        capture != null &&
        WidgetsBinding.instance.lifecycleState == AppLifecycleState.resumed) {
      _accept(capture);
    }
  }

  void _accept(BarcodeCapture capture) {
    final hits = capture.barcodes
        .map((entry) => entry.rawValue)
        .nonNulls
        .toSet();
    _reset();
    if (hits.length != 1) {
      setState(
        () => _error = const _ConnectError(
          '请选择只包含一个授权二维码的图片，或重新扫码。',
          'Choose an image with exactly one authorization QR code, or scan again.',
        ),
      );
      return;
    }
    _acceptText(hits.single);
  }

  Future<void> _pasteLink() async {
    var link = '';
    final result = await showDialog<String>(
      context: context,
      builder: (context) => WorkDialog(
        title: context.tr('粘贴邀请链接', 'Paste invitation link'),
        content: TextField(
          autofocus: true,
          keyboardType: TextInputType.url,
          autocorrect: false,
          enableSuggestions: false,
          maxLength: 8192,
          decoration: const InputDecoration(
            hintText: PairingCode.invitationPrefix,
          ),
          onChanged: (value) => link = value,
          onSubmitted: (value) => Navigator.pop(context, value),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(context.tr('取消', 'Cancel')),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, link),
            child: Text(context.tr('核对邀请', 'Review invitation')),
          ),
        ],
      ),
    );
    if (mounted && result != null) _acceptText(result);
  }

  void _acceptText(String text) {
    _reset();
    final isInvitation = text.trimLeft().startsWith(
      PairingCode.invitationPrefix,
    );
    final expiredMessage = isInvitation ? _expiredInvitation : _expiredMessage;
    try {
      final code = PairingCode.parse(text);
      if (widget.expectedNodeId case final expected?
          when code.nodeId != expected) {
        setState(
          () => _error = isInvitation
              ? const _ConnectError(
                  '此邀请属于其他节点。',
                  'This invitation belongs to another node.',
                )
              : const _ConnectError(
                  '此二维码属于其他节点，请扫描所选节点的授权码。',
                  'This QR code belongs to another node. Scan the selected node’s authorization code.',
                ),
        );
        return;
      }
      setState(() => _code = code);
      if (code.expiresAt case final expiry?) {
        _expiry = Timer(expiry.difference(DateTime.now()), () {
          if (!mounted || _code != code || _connecting) return;
          setState(() {
            _code = null;
            _error = expiredMessage;
          });
        });
      }
    } on ExpiredPairingCode {
      setState(() => _error = expiredMessage);
    } on FormatException {
      setState(
        () => _error = isInvitation
            ? const _ConnectError(
                '请使用有效的 WorkrPi 邀请链接。',
                'Use a valid WorkrPi invitation link.',
              )
            : const _ConnectError(
                '请使用电脑生成的有效 WorkrPi 授权二维码。',
                'Use a valid WorkrPi authorization QR code generated on your computer.',
              ),
      );
    }
  }

  Future<void> _pick() async {
    _reset();
    setState(() => _picking = true);
    try {
      final pickImage = widget.pickImage;
      final file = pickImage == null
          ? await _picker.pickImage(source: ImageSource.gallery)
          : await pickImage();
      if (file == null || !mounted) return;
      final attempt = _attempt;
      if (await file.length() > 20 * 1024 * 1024) {
        if (mounted && attempt == _attempt) {
          setState(
            () => _error = const _ConnectError(
              '图片不能超过 20 MB。',
              'The image must be 20 MB or smaller.',
            ),
          );
        }
        return;
      }
      if (!mounted || attempt != _attempt) return;
      final capture = await _imageScanner.analyzeImage(
        file.path,
        formats: [BarcodeFormat.qrCode],
      );
      if (!mounted || attempt != _attempt) return;
      if (capture == null) {
        setState(
          () => _error = const _ConnectError(
            '图片中没有可识别的二维码。',
            'No readable QR code was found in the image.',
          ),
        );
      } else {
        _accept(capture);
      }
    } catch (_) {
      if (mounted) {
        setState(
          () => _error = const _ConnectError(
            '无法读取相册中的二维码。',
            'Could not read a QR code from the photo library.',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _picking = false);
    }
  }

  Future<void> _manualLogin(NodeLogin login, {NearbyNode? nearby}) async {
    _reset();
    final attempt = _attempt;
    final target = nearby?.deviceName ?? nearby?.origin.authority;
    var connected = false;
    final scan = await showWorkPanel<bool>(
      context,
      title: target == null ? '密码登录' : '登录 $target',
      englishTitle: target == null
          ? 'Sign in with password'
          : 'Sign in to $target',
      avoidKeyboard: true,
      builder: (panelContext) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          NodeLoginForm(
            initialAddress: nearby?.origin.replace(
              scheme: 'https',
              port: 13033,
            ),
            expectedNodeId: nearby?.nodeId,
            login:
                (
                  address,
                  username,
                  secret,
                  verificationCode,
                  isCurrent, {
                  expectedNodeId,
                  certificatePin,
                }) async {
                  bool current() =>
                      mounted && attempt == _attempt && isCurrent();
                  await login(
                    address,
                    username,
                    secret,
                    verificationCode,
                    current,
                    expectedNodeId: expectedNodeId,
                    certificatePin: certificatePin,
                  );
                  connected = current();
                },
          ),
          if (nearby != null) ...[
            const SizedBox(height: 8),
            TextButton.icon(
              onPressed: () => Navigator.of(panelContext).pop(true),
              icon: const Icon(LucideIcons300.scanLine),
              label: Text(context.tr('改用扫码授权', 'Use QR authorization')),
            ),
          ],
        ],
      ),
    );
    if (!mounted || attempt != _attempt) return;
    if (connected) {
      widget.onConnected?.call();
    } else if (scan == true && nearby != null) {
      await _openNearbyQr(nearby);
    }
  }

  Future<void> _authorize() async {
    final code = _code;
    if (code == null) return;
    _expiry?.cancel();
    setState(() {
      _connecting = true;
      _error = null;
    });
    final attempt = _attempt;
    final route = ModalRoute.of(context);
    bool isCurrent() =>
        mounted && attempt == _attempt && route?.isCurrent == true;
    try {
      await widget.connect(code, isCurrent);
      if (isCurrent()) widget.onConnected?.call();
    } on NodeException catch (error) {
      if (isCurrent()) {
        setState(
          () => _error = error.outcomeUnknown && code.isInvitation
              ? const _ConnectError(
                  '邀请的授权结果未知，请向分享者确认设备是否已授权。',
                  'Could not confirm authorization. Ask the sender to check whether your device was granted access.',
                )
              : error.outcomeUnknown
              ? const _ConnectError(
                  '授权结果未知，请在电脑上生成新二维码后重试。',
                  'Authorization could not be confirmed. Generate a new QR code on your computer and try again.',
                )
              : code.isInvitation && error.status == 401
              ? const _ConnectError(
                  '此邀请已被领取、过期或撤销。请向分享者索取新邀请。',
                  'This invitation was claimed, expired, or revoked. Ask the sender for a new invitation.',
                )
              : _ConnectError('连接失败。', 'Connection failed. ', detail: error),
        );
      }
    } finally {
      if (mounted) {
        setState(() {
          _connecting = false;
          _code = null;
        });
      }
    }
  }

  Future<void> _openNearby(NearbyNode node) {
    if (widget.login case final login?) {
      return _manualLogin(login, nearby: node);
    }
    return _openNearbyQr(node);
  }

  Future<void> _openNearbyQr(NearbyNode node) =>
      _openNodeQr(node.nodeId, node.origin);

  Future<void> _openNodeQr(String id, Uri origin, {bool repair = false}) async {
    _reset();
    final connected = await Navigator.of(context).push<bool>(
      MaterialPageRoute(
        builder: (nearbyContext) => ConnectScreen(
          expectedNodeId: id,
          pairingLabel: origin.authority,
          pickImage: widget.pickImage,
          connect: (code, isCurrent) {
            if (repair && code.origin != origin) {
              throw const NodeException('节点地址已变更，请从连接首页重新扫码。');
            }
            return widget.connect(code, isCurrent);
          },
          onConnected: () => Navigator.of(nearbyContext).pop(true),
        ),
      ),
    );
    if (mounted && connected == true) widget.onConnected?.call();
  }

  Future<void> _forgetRecent(RecentNode node) async {
    final forget = widget.forgetRecent;
    if (forget == null || _busy || _forgotten.contains(node.key)) return;
    final tr = context.tr;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialog) => WorkDialog(
        title: tr('忘记节点？', 'Forget node?'),
        content: Text(
          '${node.origin.origin}\n${node.nodeId}\n\n${tr('将从本机删除连接记录、登录凭据和离线缓存，并断开与此节点的连接。要撤销此设备的授权，请另行在节点端操作。', 'This disconnects the node and removes its connection record, credentials and offline cache from this device. Revoke device access separately on the node.')}',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(dialog),
            child: Text(tr('取消', 'Cancel')),
          ),
          TextButton(
            onPressed: () => Navigator.pop(dialog, true),
            child: Text(
              tr('忘记', 'Forget'),
              style: TextStyle(color: Theme.of(dialog).colorScheme.error),
            ),
          ),
        ],
      ),
    );
    if (!mounted ||
        confirmed != true ||
        _busy ||
        ModalRoute.of(context)?.isCurrent != true) {
      return;
    }
    _reset();
    setState(() => _forgetting = true);
    try {
      await forget(node);
      if (mounted) _forgotten.add(node.key);
    } on Exception {
      if (mounted) {
        showWorkNotice(
          context,
          tr('未能删除全部本地数据，请重试。', 'Could not remove all local data. Try again.'),
        );
      }
    } finally {
      if (mounted) setState(() => _forgetting = false);
    }
  }

  Future<void> _connectRecent(RecentNode node) async {
    final open = widget.openRecent;
    if (open == null || _busy || _forgotten.contains(node.key)) {
      return;
    }
    _reset();
    final key = node.key;
    final attempt = _attempt;
    final route = ModalRoute.of(context);
    bool isCurrent() =>
        mounted && attempt == _attempt && route?.isCurrent == true;
    setState(() => _connectingRecent = key);
    try {
      await open(node, isCurrent);
      if (isCurrent()) widget.onConnected?.call();
    } on NodeException catch (error) {
      if (isCurrent()) {
        setState(
          () => _recentFailure = (
            key: key,
            error: error.status == 401 && node.hasSavedBinding == null
                ? const _ConnectError(
                    '无法读取本机凭据。请解锁手机后重试。',
                    'Cannot read credentials. Unlock the phone and retry.',
                  )
                : error.status == 401 && node.usesPairing
                ? const _ConnectError(
                    '登录已失效。请重新扫码登录，同一证书下的设备绑定会保留。',
                    'Sign-in expired. Scan again to sign in. Binding is kept for the same certificate.',
                  )
                : _ConnectError('连接失败。', 'Connection failed. ', detail: error),
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _connectingRecent = null);
    }
  }

  Widget _nodeRow({
    required String id,
    required Uri origin,
    required String label,
    required Widget indicator,
    required VoidCallback? connect,
    RecentNode? entry,
    String? description,
  }) {
    final recent = entry != null;
    final active = widget.activeConnection;
    final address = origin.origin;
    final menu = WorkContentActions(context.tr('节点操作', 'Node actions'), [
      WorkMenuItem(
        label: recent
            ? context.tr('重新连接', 'Reconnect')
            : context.tr('连接', 'Connect'),
        icon: workNodeIcon,
        enabled: connect != null,
        value: () => connect?.call(),
      ),
      if (entry != null && entry.usesPairing)
        WorkMenuItem(
          label: context.tr('重新扫码', 'Scan again'),
          icon: LucideIcons300.qrCode,
          enabled: !_busy,
          value: () => _openNodeQr(id, origin, repair: true),
        ),
      workCopyItem(
        context,
        context.tr('复制节点地址', 'Copy node address'),
        address,
        feedback: context.tr('已复制节点地址。', 'Node address copied.'),
      ),
      if (entry != null && active != null && active.recentNode.key == entry.key)
        WorkMenuItem(
          label: context.tr('连接诊断', 'Connection diagnostics'),
          icon: LucideIcons300.activity,
          enabled: !_busy,
          value: () => showNodeDiagnostics(context, active),
        ),
      WorkMenuItem(
        label: context.tr('节点信息', 'Node info'),
        icon: LucideIcons300.info,
        value: () => showWorkPanel<void>(
          context,
          title: '节点信息',
          englishTitle: 'Node info',
          builder: (context) => Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              ListTile(
                title: Text(context.tr('地址', 'Address')),
                subtitle: SelectableText(address),
              ),
              ListTile(
                title: Text(context.tr('节点 ID', 'Node ID')),
                subtitle: SelectableText(id),
              ),
            ],
          ),
        ),
      ),
      if (entry != null && widget.forgetRecent != null)
        WorkMenuItem(
          label: context.tr('忘记节点', 'Forget node'),
          icon: Icons.delete_outline,
          destructive: true,
          enabled: !_busy,
          value: () => _forgetRecent(entry),
        ),
    ]);
    return menu.region(
      context,
      Row(
        children: [
          Expanded(
            child: WorkPanelAction(
              icon: recent ? workNodeIcon : LucideIcons300.monitor,
              label: label,
              description: description,
              indicators: [indicator],
              onPressed: connect,
            ),
          ),
          menu.button(),
        ],
      ),
    );
  }

  Widget _connectionLists(bool busy) {
    final openRecent = widget.openRecent;
    final recent = widget.recent.where(
      (entry) => !_forgotten.contains(entry.key),
    );
    final known = recent.map((node) => (node.origin.host, node.nodeId)).toSet();
    final nearby = _nearby.where(
      (node) => !known.contains((node.origin.host, node.nodeId)),
    );
    Widget indicator(RecentNode node) {
      if (_connectingRecent == node.key) {
        return const WorkNodeConnectionIndicator(
          WorkNodeConnectionStatus.connecting,
        );
      }
      final active = widget.activeNode;
      if (active != null &&
          active.key == node.key &&
          _recentFailure?.key != node.key) {
        return ValueListenableBuilder(
          valueListenable: active.status,
          builder: (_, status, _) => WorkNodeConnectionIndicator(status),
        );
      }
      return const WorkNodeConnectionIndicator(
        WorkNodeConnectionStatus.disconnected,
      );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (openRecent != null) ...[
          _sectionTitle(context.tr('最近连接', 'Recent connections')),
          if (recent.isEmpty)
            _sectionNote(context.tr('暂无最近连接', 'No recent connections'))
          else if (defaultTargetPlatform == TargetPlatform.android)
            _sectionNote(
              context.tr(
                '已绑定的设备切换网络后，从这里打开原电脑。',
                'After changing networks, open your paired computer here.',
              ),
            ),
          for (final node in recent) ...[
            _nodeRow(
              id: node.nodeId,
              origin: node.origin,
              label: node.origin.authority,
              entry: node,
              description: _connectingRecent == node.key
                  ? context.tr('正在连接电脑…', 'Connecting to computer…')
                  : switch (node.bindingProblem) {
                      'revoked' => context.tr(
                        '已撤销外网访问 · 重新扫码绑定',
                        'Remote access revoked · Pair again',
                      ),
                      'expired' => context.tr(
                        '绑定已过期 · 重新扫码绑定',
                        'Binding expired · Pair again',
                      ),
                      _ => switch (node.hasSavedBinding) {
                        true => context.tr(
                          '外网发现 · 已保存绑定凭据',
                          'Remote discovery · Credential saved',
                        ),
                        false => context.tr('仅直连', 'Direct only'),
                        null => context.tr('凭据暂不可读', 'Credentials unavailable'),
                      },
                    },
              indicator: indicator(node),
              connect: busy ? null : () => _connectRecent(node),
            ),
            if (_recentFailure case final failure?
                when failure.key == node.key) ...[
              Padding(
                padding: const EdgeInsets.symmetric(
                  horizontal: 10,
                  vertical: 4,
                ),
                child: Semantics(
                  liveRegion: true,
                  child: Text(
                    failure.error.label(context),
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
              ),
              if (node.hasSavedBinding == true &&
                  node.bindingProblem == null &&
                  failure.error.detail?.status == null &&
                  failure.error.detail != null)
                _sectionNote(
                  context.tr(
                    '请检查网络和电脑是否在线。若绑定已过期或被撤销，请重新扫描电脑上的配对码。',
                    'Check the network and computer. For an expired or revoked binding, scan a new pairing code on the computer.',
                  ),
                ),
              Wrap(
                children: [
                  TextButton(
                    onPressed: busy ? null : () => _connectRecent(node),
                    child: Text(context.tr('重试', 'Retry')),
                  ),
                  if (node.usesPairing)
                    TextButton(
                      onPressed: busy
                          ? null
                          : () => _openNodeQr(
                              node.nodeId,
                              node.origin,
                              repair: true,
                            ),
                      child: Text(context.tr('重新扫码', 'Scan again')),
                    ),
                ],
              ),
            ],
          ],
          const SizedBox(height: 12),
        ],
        if (widget.discover != null) ...[
          Row(
            children: [
              Expanded(
                child: _sectionTitle(context.tr('附近节点', 'Nearby nodes')),
              ),
              IconButton(
                tooltip: context.tr('重新发现附近节点', 'Refresh nearby nodes'),
                icon: const Icon(LucideIcons300.radar, size: 19),
                onPressed: _discovering || busy ? null : _discover,
              ),
            ],
          ),
          if (_discovering)
            _sectionNote(context.tr('正在发现附近节点…', 'Discovering nearby nodes…'))
          else if (nearby.isEmpty)
            _sectionNote(
              _discoveryFailed
                  ? context.tr('暂时无法发现附近节点', 'Nearby discovery is unavailable')
                  : context.tr('未发现可连接的附近节点', 'No nearby nodes found'),
            ),
          for (final node in nearby)
            _nodeRow(
              id: node.nodeId,
              origin: node.origin,
              label: node.deviceName ?? node.origin.authority,
              description: node.deviceName == null
                  ? null
                  : node.origin.authority,
              indicator: const WorkNodeConnectionIndicator(
                WorkNodeConnectionStatus.disconnected,
              ),
              connect: busy ? null : () => _openNearby(node),
            ),
          const SizedBox(height: 16),
        ],
      ],
    );
  }

  Widget _sectionTitle(String label) => Semantics(
    header: true,
    child: Text(label, style: Theme.of(context).textTheme.titleSmall),
  );

  Widget _sectionNote(String label) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 8),
    child: Text(label, style: Theme.of(context).textTheme.bodySmall),
  );

  Widget _connectionPanel({
    required PairingCode? code,
    required String? error,
    required bool busy,
  }) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return DecoratedBox(
      decoration: BoxDecoration(
        border: Border.all(color: colors.outlineVariant),
        borderRadius: workPanelRadius,
      ),
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Icon(LucideIcons300.monitor, color: colors.onSurfaceVariant),
                const SizedBox(width: 10),
                Expanded(
                  child: Semantics(
                    header: true,
                    child: Text(
                      widget.pairingLabel ??
                          context.tr('连接到电脑', 'Connect to your computer'),
                      style: theme.textTheme.titleMedium,
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 10),
            if (code == null)
              Text(
                context.tr(
                  '扫描电脑或分享者提供的二维码，也可以粘贴邀请链接。',
                  'Scan a QR code from the computer or sender, or paste an invitation link.',
                ),
                style: theme.textTheme.bodyMedium?.copyWith(
                  color: colors.onSurfaceVariant,
                ),
              ),
            if (code != null) ...[
              const SizedBox(height: 14),
              Semantics(
                header: true,
                child: Text(
                  code.isInvitation
                      ? context.tr('确认工作空间邀请', 'Review workspace invitation')
                      : code.bindsDevice
                      ? context.tr('绑定设备并登录', 'Bind device and sign in')
                      : context.tr('确认一次性授权', 'Confirm one-time authorization'),
                  style: theme.textTheme.titleSmall,
                ),
              ),
              const SizedBox(height: 6),
              DecoratedBox(
                decoration: BoxDecoration(
                  border: Border.all(color: colors.outline),
                  borderRadius: workControlRadius,
                ),
                child: Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 10,
                  ),
                  child: SelectableText(
                    '${code.origin}',
                    semanticsLabel: context.tr(
                      '节点地址 ${code.origin}',
                      'Node address ${code.origin}',
                    ),
                    contextMenuBuilder: workEditableMenu,
                  ),
                ),
              ),
              const SizedBox(height: 6),
              Text(
                code.isInvitation
                    ? context.tr(
                        '请核对电脑地址。接受邀请后，此设备可访问工作空间，并在授权有效期内自动登录。',
                        'Check the computer address. After you accept, this device can access the workspace and sign in automatically while access remains valid.',
                      )
                    : code.longTerm
                    ? context.tr(
                        '请核对电脑地址。确认后，本机会安全保存设备密钥，允许跨网连接并自动续登，直到你在电脑上撤销配对。',
                        'Check the computer address. This phone will securely save a device key for remote access and automatic sign-in until you revoke pairing on the computer.',
                      )
                    : code.bindsDevice
                    ? context.tr(
                        '请核对电脑地址。确认后，本机将申请 30 天外网发现凭据。换网后从「最近连接」打开这台电脑。',
                        'Verify the address. This phone will request a 30-day remote credential. Use Recent connections after switching networks.',
                      )
                    : code.offersRemoteDiscovery
                    ? context.tr(
                        '仅 Android 支持外网绑定。此设备只会登录，请先核对地址。',
                        'Remote pairing requires Android. Verify the address before signing in without pairing.',
                      )
                    : context.tr(
                        '请核对电脑地址。此码仅用于登录，不会绑定外网发现。',
                        'Verify the computer address. This code only signs you in without remote pairing.',
                      ),
                style: theme.textTheme.bodySmall?.copyWith(
                  color: colors.onSurfaceVariant,
                ),
              ),
            ],
            if (error != null) ...[
              const SizedBox(height: 10),
              Semantics(
                liveRegion: true,
                child: Text(error, style: TextStyle(color: colors.error)),
              ),
            ],
            const SizedBox(height: 16),
            Wrap(
              alignment: WrapAlignment.end,
              spacing: 8,
              runSpacing: 8,
              children: [
                if (code != null)
                  OutlinedButton(
                    onPressed: busy ? null : _reset,
                    child: Text(context.tr('取消', 'Cancel')),
                  )
                else ...[
                  OutlinedButton.icon(
                    onPressed: busy ? null : _pasteLink,
                    icon: const Icon(LucideIcons300.link),
                    label: Text(context.tr('粘贴邀请链接', 'Paste invitation link')),
                  ),
                  OutlinedButton.icon(
                    onPressed: busy ? null : _pick,
                    icon: const Icon(LucideIcons300.image),
                    label: Text(
                      _picking
                          ? context.tr('正在读取…', 'Reading…')
                          : context.tr('从相册选取', 'Choose photo'),
                    ),
                  ),
                ],
                FilledButton.icon(
                  onPressed: busy
                      ? null
                      : code != null
                      ? _authorize
                      : _openScanner,
                  icon: _connecting
                      ? const WorkNodeConnectionIndicator(
                          WorkNodeConnectionStatus.connecting,
                        )
                      : Icon(
                          code != null
                              ? LucideIcons300.link
                              : LucideIcons300.scanLine,
                        ),
                  label: Text(
                    _connecting
                        ? context.tr('正在授权…', 'Authorizing…')
                        : code != null
                        ? code.isInvitation
                              ? context.tr('接受邀请', 'Accept invitation')
                              : code.bindsDevice
                              ? context.tr('确认绑定并登录', 'Bind and sign in')
                              : context.tr('授权并打开', 'Authorize and open')
                        : context.tr('打开相机', 'Open camera'),
                  ),
                ),
              ],
            ),
            if (widget.login case final login? when code == null) ...[
              const SizedBox(height: 12),
              const Divider(),
              TextButton.icon(
                onPressed: busy ? null : () => _manualLogin(login),
                icon: const Icon(LucideIcons300.logIn),
                label: Text(context.tr('密码登录', 'Sign in with password')),
              ),
            ],
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final code = _code;
    final error = _error?.label(context);
    final busy = _busy;
    final split =
        code == null &&
        (widget.openRecent != null || widget.discover != null) &&
        workUsesWideLayout(context);
    final panel = _connectionPanel(code: code, error: error, busy: busy);
    return Scaffold(
      appBar: AppBar(title: const WorkWordmark()),
      bottomNavigationBar: widget.pairingLabel == null
          ? SafeArea(
              top: false,
              child: WorkSettingsFooter(
                onPressed: () =>
                    showWorkSettings(context, showUpdates: widget.showUpdates),
              ),
            )
          : null,
      body: SafeArea(
        top: false,
        child: Align(
          alignment: Alignment.topCenter,
          child: SingleChildScrollView(
            padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 20),
            child: ConstrainedBox(
              constraints: BoxConstraints(maxWidth: split ? 864 : 420),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (widget.notice case final notice? when code == null) ...[
                    Text(notice, style: Theme.of(context).textTheme.bodyMedium),
                    const SizedBox(height: 16),
                  ],
                  if (split)
                    Row(
                      spacing: 24,
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Expanded(child: _connectionLists(busy)),
                        Expanded(child: panel),
                      ],
                    )
                  else ...[
                    if (code == null) _connectionLists(busy),
                    panel,
                  ],
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _PairingScanner extends StatefulWidget {
  const _PairingScanner();

  @override
  State<_PairingScanner> createState() => _PairingScannerState();
}

class _PairingScannerState extends State<_PairingScanner>
    with WidgetsBindingObserver {
  final _camera = MobileScannerController(formats: [BarcodeFormat.qrCode]);

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    unawaited(_camera.dispose());
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    // The permission dialog can change lifecycle state while startup is pending.
    final camera = _camera.value;
    if (!camera.hasCameraPermission || camera.isStarting) return;
    if (state == AppLifecycleState.resumed) {
      if (ModalRoute.of(context)?.isCurrent == true) unawaited(_camera.start());
    } else {
      unawaited(_camera.stop());
    }
  }

  void _detected(BarcodeCapture capture) {
    if (ModalRoute.of(context)?.isCurrent != true ||
        WidgetsBinding.instance.lifecycleState != AppLifecycleState.resumed ||
        capture.barcodes.isEmpty) {
      return;
    }
    Navigator.pop(context, capture);
  }

  @override
  Widget build(BuildContext context) => AnnotatedRegion<SystemUiOverlayStyle>(
    value: SystemUiOverlayStyle.light,
    child: Scaffold(
      backgroundColor: Colors.black,
      body: Stack(
        fit: StackFit.expand,
        children: [
          MobileScanner(
            controller: _camera,
            onDetect: _detected,
            fit: BoxFit.cover,
            overlayBuilder: (_, constraints) => Center(
              child: Container(
                width: constraints.biggest.shortestSide * 0.64,
                height: constraints.biggest.shortestSide * 0.64,
                decoration: BoxDecoration(
                  border: Border.all(color: Colors.white, width: 2),
                  borderRadius: workPanelRadius,
                ),
              ),
            ),
            errorBuilder: (context, _) => Center(
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 24),
                child: Text(
                  context.tr(
                    '无法使用相机。请检查系统权限，或返回连接页从相册选取二维码。',
                    'Camera unavailable. Check system permissions or go back and choose a QR code from your photo library.',
                  ),
                  textAlign: TextAlign.center,
                  style: const TextStyle(color: Colors.white),
                ),
              ),
            ),
          ),
          SafeArea(
            minimum: const EdgeInsets.all(12),
            child: Align(
              alignment: AlignmentDirectional.topStart,
              child: IconButton.filled(
                tooltip: context.tr('关闭相机', 'Close camera'),
                onPressed: () => Navigator.pop(context),
                style: IconButton.styleFrom(
                  backgroundColor: const Color(0xB3000000),
                  foregroundColor: Colors.white,
                  minimumSize: const Size.square(48),
                ),
                icon: const Icon(LucideIcons300.x),
              ),
            ),
          ),
        ],
      ),
    ),
  );
}
