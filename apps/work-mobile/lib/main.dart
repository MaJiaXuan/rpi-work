import 'dart:async';
import 'dart:io';

// The Markdown renderer reads the framework Material theme.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:app_links/app_links.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_localizations/flutter_localizations.dart';
import 'package:flutter/services.dart';

import 'src/android_updates.dart';
import 'src/connect.dart';
import 'src/conversation/draft_store.dart';
import 'src/node/nearby_nodes.dart';
import 'src/node/work_node.dart';
import 'src/node_login.dart';
import 'src/work_controls.dart';
import 'src/work_language.dart';
import 'src/work_notice.dart';
import 'src/work_preferences.dart';
import 'src/work_theme.dart';
import 'src/workspace.dart';

void main() => runApp(const WorkMobileApp());

class WorkMobileApp extends StatefulWidget {
  const WorkMobileApp({
    super.key,
    this.home = const WorkHome(),
    this.preferenceStore = const WorkPreferenceStore(),
  });

  final Widget home;
  final WorkPreferenceStore preferenceStore;

  @override
  State<WorkMobileApp> createState() => _WorkMobileAppState();
}

class _WorkMobileAppState extends State<WorkMobileApp> {
  WorkLanguage _language = WorkLanguage.chinese;
  WorkPreferences _preferences = const WorkPreferences();
  late final Future<void> _preferencesReady;
  bool _preferencesLoaded = false;
  Future<void> _preferenceWrites = Future.value();
  bool _saving = false;
  bool _selectedLanguage = false;

  @override
  void initState() {
    super.initState();
    unawaited(_loadLanguage());
    _preferencesReady = _loadPreferences();
  }

  Future<void> _loadPreferences() async {
    final saved = await widget.preferenceStore.load();
    if (mounted) {
      setState(() {
        _preferences = saved;
        _preferencesLoaded = true;
      });
    }
  }

  Future<bool> _updatePreferences(WorkPreferenceChange change) async {
    await _preferencesReady;
    if (!mounted) return false;
    final next = change(_preferences);
    setState(() => _preferences = next);
    final store = widget.preferenceStore;
    final write = _preferenceWrites.then((_) => store.save(next));
    _preferenceWrites = write.catchError((Object _) {});
    try {
      await write;
      return true;
    } on Exception {
      return false;
    }
  }

  Future<void> _loadLanguage() async {
    final saved = await WorkLanguage.load();
    if (mounted && !_selectedLanguage && saved != null && saved != _language) {
      setState(() => _language = saved);
    }
  }

  Future<bool> _selectLanguage(WorkLanguage language) async {
    if (_saving) return false;
    _selectedLanguage = true;
    if (language == _language) return true;
    _saving = true;
    try {
      await language.save();
    } on MissingPluginException {
      // Allow switching in standalone Flutter hosts without native storage.
    } on PlatformException {
      return false;
    } finally {
      _saving = false;
    }
    if (!mounted) return false;
    setState(() => _language = language);
    return true;
  }

  @override
  Widget build(BuildContext context) => WorkLanguageScope(
    language: _language,
    select: _selectLanguage,
    child: WorkPreferencesScope(
      ready: _preferencesLoaded,
      preferences: _preferences,
      update: _updatePreferences,
      child: MaterialApp(
        title: 'WorkrPi',
        debugShowCheckedModeBanner: false,
        locale: _language.locale,
        supportedLocales: WorkLanguage.values.map(
          (language) => language.locale,
        ),
        // Match the Material widgets used by the application.
        // ignore: deprecated_member_use
        localizationsDelegates: GlobalMaterialLocalizations.delegates,
        theme: workTheme(
          Brightness.light,
          themeScheme: _preferences.themeScheme,
          accentColor: _preferences.accentColor,
        ),
        darkTheme: workTheme(
          Brightness.dark,
          themeScheme: _preferences.themeScheme,
          accentColor: _preferences.accentColor,
        ),
        themeMode: _preferences.themeMode,
        home: widget.home,
      ),
    ),
  );
}

class WorkHome extends StatefulWidget {
  const WorkHome({
    super.key,
    this.recentNodes,
    this.invitationLinks,
    this.discover = discoverNearbyNodes,
  });

  final RecentNodes? recentNodes;
  final Stream<String>? invitationLinks;
  final Future<List<NearbyNode>> Function() discover;

  @override
  State<WorkHome> createState() => _WorkHomeState();
}

class _WorkHomeState extends State<WorkHome> {
  WorkNode? _node;
  late final _recent = widget.recentNodes ?? RecentNodes();
  var _welcomeDraft = TextEditingController();
  final _draftStores = <String, DraftStore>{};
  List<RecentNode> _connections = const [];
  Future<List<NearbyNode>>? _startupDiscovery;
  late final DateTime _startupScanTime;
  bool _showingConnections = false;
  int _switchGeneration = 0;
  int _recentRevision = 0;
  bool _forgetting = false;
  int _authorizationRevision = 0;
  AndroidUpdates? _updates;
  StreamSubscription<String>? _invitationLinks;
  String? _openLink;
  String? _pendingLink;

  @override
  void initState() {
    super.initState();
    final links =
        widget.invitationLinks ??
        (Platform.isAndroid || Platform.isIOS
            ? AppLinks().stringLinkStream
            : null);
    _invitationLinks = links?.listen(
      _receiveInvitation,
      onError: (Object _) {},
    );
    unawaited(_loadRecent(openLatest: true));
    _startupScanTime = DateTime.now();
    final scan = _startupDiscovery = Future.sync(widget.discover);
    scan.ignore();
    if (Platform.isAndroid) {
      _updates = AndroidUpdates(onAutomaticallyPrepared: _notifyUpdate)
        ..start();
    }
  }

  void _receiveInvitation(String link) {
    if (!link.startsWith(PairingCode.invitationPrefix) || link == _openLink) {
      return;
    }
    _pendingLink = link;
    WidgetsBinding.instance.addPostFrameCallback(
      (_) => unawaited(_showInvitation()),
    );
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  Future<void> _showInvitation() async {
    final link = _pendingLink;
    if (!mounted || link == null || _openLink != null) return;
    _pendingLink = null;
    _openLink = link;
    _switchGeneration++;
    try {
      await Navigator.of(context).push<void>(
        MaterialPageRoute(
          builder: (screenContext) => ConnectScreen(
            initialLink: link,
            connect: _connect,
            onConnected: () => Navigator.of(screenContext).pop(),
          ),
        ),
      );
    } finally {
      _openLink = null;
      if (_pendingLink case final pending?) _receiveInvitation(pending);
    }
  }

  Future<void> _loadRecent({bool openLatest = false}) async {
    final revision = _recentRevision;
    final connections = await _recent.load();
    if (!mounted || revision != _recentRevision) return;
    setState(() {
      _connections = connections;
      if (openLatest && _node == null && connections.isNotEmpty) {
        _node = _recent.open(connections.first);
      }
    });
  }

  Future<List<NearbyNode>> _discover() {
    final startup = _startupDiscovery;
    _startupDiscovery = null;
    if (startup != null &&
        DateTime.now().difference(_startupScanTime) <
            const Duration(seconds: 15)) {
      return startup;
    }
    return widget.discover();
  }

  void _remember(WorkNode node, {PairingCode? pairing, String? issuedId}) {
    final revision = _authorizationRevision;
    unawaited(
      _recent.remember(node).catchError((Object _) {}).then((_) {
        if (mounted &&
            identical(_node, node) &&
            revision == _authorizationRevision &&
            pairing?.bindsDevice == true) {
          _showPairingResult(
            issuedId,
            node.bindingSaved,
            invitation: pairing!.isInvitation,
          );
        }
        return _loadRecent();
      }),
    );
  }

  bool _canOpen(RecentNode entry) =>
      mounted &&
      !_forgetting &&
      _connections.any((saved) => saved.key == entry.key);

  Future<void> _forgetRecent(RecentNode entry) async {
    if (!_canOpen(entry)) return;
    _forgetting = true;
    _switchGeneration++;
    try {
      await _recent.forget(entry);
      if (!mounted) return;
      // Ignore loads started before deletion, including startup restoration.
      _recentRevision++;
      setState(() {
        _connections = _connections
            .where((item) => item.key != entry.key)
            .toList();
        if (_node?.recentNode.key == entry.key) {
          _node!.close();
          _node = null;
        }
      });
    } finally {
      _forgetting = false;
    }
  }

  Future<void> _openRecent(RecentNode entry, bool Function() isCurrent) async {
    if (!_canOpen(entry) || !isCurrent()) return;
    final revision = _recentRevision;
    final previous = _node;
    final existing = previous?.recentNode.key == entry.key ? previous : null;
    final node = existing ?? _recent.open(entry);
    try {
      await node.checkConnection();
      if (!_canOpen(entry) || revision != _recentRevision || !isCurrent()) {
        return;
      }
      _remember(node);
      if (existing != null) {
        setState(() => _authorizationRevision++);
      } else {
        _switchNode(node);
      }
    } finally {
      if (existing == null && !identical(_node, node)) node.close();
    }
  }

  Future<void> _openWorkspaceRecent(RecentNode entry) async {
    if (_showingConnections || !_canOpen(entry)) return;
    final generation = ++_switchGeneration;
    bool current() => mounted && generation == _switchGeneration;
    try {
      await _openRecent(entry, current);
    } catch (_) {
      if (current()) rethrow;
    }
  }

  void _notifyUpdate() {
    if (!mounted) return;
    showWorkNotice(
      context,
      context.tr('应用更新已下载并校验。', 'The update is ready to install.'),
      action: (label: context.tr('查看', 'View'), onPressed: _showUpdates),
    );
  }

  void _showUpdates() => unawaited(_updates?.showPanel(context));

  Future<void> _connect(PairingCode code, bool Function() isCurrent) async {
    final node = await WorkNode.connect(code, isCurrent: isCurrent);
    _acceptNode(node, isCurrent, pairing: code);
  }

  void _showPairingResult(String? id, bool saved, {required bool invitation}) {
    if (invitation) {
      showWorkNotice(
        context,
        saved
            ? context.tr(
                '已接受邀请。可从「最近连接」重新打开工作空间。',
                'Invitation accepted. Open the workspace again from Recent connections.',
              )
            : context.tr(
                '已登录，但未能保存设备凭据。请向分享者确认设备状态。',
                'Signed in, but could not save the device credential. Ask the sender to check your device status.',
              ),
      );
      return;
    }
    final message = id == null
        ? context.tr(
            '已登录，但未收到外网发现凭据。请在电脑上重新签发绑定授权码。',
            'Signed in without a remote credential. Issue a new pairing code on the computer.',
          )
        : !saved
        ? context.tr(
            '已登录，绑定 $id 未能保存。请在电脑撤销该 ID，检查手机存储后重新绑定。',
            'Signed in, but binding $id could not be saved. Revoke this ID on the computer, check phone storage and pair again.',
          )
        : context.tr(
            '已绑定 · $id。切换网络后，从「最近连接」打开这台电脑。',
            'Paired · $id. Open this computer in Recent connections after switching networks.',
          );
    showWorkNotice(context, message);
  }

  Future<void> _login(
    String address,
    String username,
    String password,
    String? verificationCode,
    bool Function() isCurrent, {
    String? expectedNodeId,
    String? certificatePin,
  }) async {
    final node = await WorkNode.login(
      address,
      username,
      password,
      verificationCode: verificationCode,
      isCurrent: isCurrent,
      expectedNodeId: expectedNodeId,
      certificatePin: certificatePin,
      recent: _connections,
    );
    _acceptNode(node, isCurrent);
  }

  void _acceptNode(
    WorkNode node,
    bool Function() isCurrent, {
    PairingCode? pairing,
  }) {
    if (!mounted || !isCurrent()) {
      unawaited(node.logout().catchError((Object _) {}));
      return;
    }
    final previous = _node;
    if (previous != null &&
        previous.recentNode.key == node.recentNode.key &&
        previous.usesPairing == node.usesPairing &&
        previous.usesAppTls == node.usesAppTls) {
      _acceptRenewal(previous, node, isCurrent, pairing: pairing);
      return;
    }
    _switchNode(node);
    _remember(node, pairing: pairing, issuedId: node.bindingId);
  }

  void _switchNode(WorkNode node) {
    _switchGeneration++;
    if (_node != null) {
      final previous = _welcomeDraft;
      _welcomeDraft = TextEditingController();
      WidgetsBinding.instance.addPostFrameCallback((_) => previous.dispose());
    }
    _node?.close();
    setState(() => _node = node);
  }

  Future<void> _showConnections(
    ValueListenable<WorkNodeConnectionStatus> status, {
    bool forInput = false,
  }) async {
    if (!mounted || _showingConnections || _forgetting) return;
    _switchGeneration++;
    _showingConnections = true;
    final activeKey = _node?.recentNode.key;
    try {
      await _loadRecent();
      if (!mounted) return;
      await Navigator.of(context).push<void>(
        MaterialPageRoute(
          builder: (connectionContext) => ConnectScreen(
            connect: _connect,
            login: _login,
            recent: _connections,
            openRecent: _openRecent,
            forgetRecent: (entry) async {
              if (connectionContext.mounted &&
                  ModalRoute.of(connectionContext)?.isCurrent == true) {
                await _forgetRecent(entry);
              }
            },
            activeConnection: _node,
            activeNode: activeKey == null
                ? null
                : (key: activeKey, status: status),
            discover: _discover,
            showUpdates: _updates == null ? null : _showUpdates,
            notice: forInput
                ? connectionContext.tr(
                    '连接节点后即可开始对话。',
                    'Connect to a node to start a conversation.',
                  )
                : null,
            onConnected: () => Navigator.of(connectionContext).pop(),
          ),
        ),
      );
    } finally {
      _showingConnections = false;
    }
  }

  void _acceptRenewal(
    WorkNode node,
    WorkNode authorized,
    bool Function() isCurrent, {
    PairingCode? pairing,
  }) {
    if (!mounted || !identical(_node, node) || !isCurrent()) {
      unawaited(authorized.logout().catchError((Object _) {}));
      return;
    }
    node.renewFrom(authorized);
    final issuedId = authorized.bindingId;
    authorized.close();
    setState(() => _authorizationRevision++);
    _remember(node, pairing: pairing, issuedId: issuedId);
  }

  Future<void> _reauthorize(WorkNode node) {
    if (!mounted || _forgetting || !identical(_node, node)) {
      return Future.value();
    }
    _switchGeneration++;
    if (node.usesPairing) {
      return Navigator.of(context).push<void>(
        MaterialPageRoute(
          builder: (screenContext) => ConnectScreen(
            expectedNodeId: node.nodeId,
            pairingLabel: node.origin.authority,
            connect: (code, isCurrent) async {
              if (code.origin != node.origin) {
                throw const NodeException('此二维码使用不同的节点地址。请返回连接列表后重新配对。');
              }
              final authorized = await WorkNode.connect(
                code,
                isCurrent: isCurrent,
              );
              _acceptRenewal(node, authorized, isCurrent, pairing: code);
              if (screenContext.mounted && isCurrent()) {
                Navigator.of(screenContext).pop();
              }
            },
          ),
        ),
      );
    }
    return showWorkPanel<void>(
      context,
      title: '重新登录节点',
      englishTitle: 'Sign in to the node again',
      avoidKeyboard: true,
      builder: (_) => NodeLoginForm(
        address: node.origin,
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
                  mounted && identical(_node, node) && isCurrent();
              final authorized = await node.signInAgain(
                username,
                secret,
                verificationCode: verificationCode,
                isCurrent: current,
                certificatePin: certificatePin,
              );
              _acceptNode(authorized, current);
            },
      ),
    );
  }

  @override
  void dispose() {
    unawaited(_invitationLinks?.cancel());
    _pendingLink = null;
    _welcomeDraft.dispose();
    _updates?.dispose();
    _node?.close();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final node = _node;
    final recent = node?.keepsHistory == true ? node!.recentNode : null;
    final revision = _recentRevision;
    bool current() =>
        mounted && revision == _recentRevision && identical(node, _node);
    return WorkspaceScreen(
      key: ObjectKey(node),
      draftStore: recent == null
          ? null
          : _draftStores.putIfAbsent(
              recent.key,
              () => DraftStore(() => _recent.draftDirectory(recent)),
            ),
      node: node,
      welcomeDraft: _welcomeDraft,
      recentStore: _recent,
      recentEntries: _connections,
      openRecentNode: (entry) async {
        if (current()) {
          await _openWorkspaceRecent(entry);
        }
      },
      showUpdates: _updates == null ? null : _showUpdates,
      disconnect: (status) {
        if (current()) unawaited(_showConnections(status));
      },
      connectForInput: (status) {
        if (current()) unawaited(_showConnections(status, forInput: true));
      },
      authorizationLost: () {
        if (current()) node?.markAuthorizationLost();
      },
      authorizationRevision: _authorizationRevision,
      reauthorize: node == null ? null : () => unawaited(_reauthorize(node)),
    );
  }
}
