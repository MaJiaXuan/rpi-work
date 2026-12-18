import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:cryptography/cryptography.dart' show Ed25519;
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:path_provider/path_provider.dart';
import 'package:rpi_node/rpi_node.dart';

import 'easytier_link.dart';
import 'p2p.dart';
import 'relay_access.dart';

part 'bridge.dart';
part 'client_profile.dart';
part 'client_help.dart';
part 'device_pairing.dart';
part 'history_reads.dart';
part 'invitations.dart';
part 'node_models.dart';
part 'node_management.dart';
part 'resource_selection.dart';
part 'pairing_code.dart';
part 'project_reads.dart';
part 'queue_commands.dart';
part 'recent_nodes.dart';
part 'realtime.dart';
part 'recovery.dart';
part 'runtime_commands.dart';
part 'session_branches.dart';
part 'session_goal.dart';

const _timeout = Duration(seconds: 20);
const _invalidResponse = 'The node returned an invalid response.';

class WorkNode {
  static const sharedUsername = 'work';

  WorkNode._(
    this.origin,
    this.nodeId, {
    String? certificatePin,
    this.usesPairing = false,
    this._bridge,
    EasyTierProfile? easyTier,
  }) : _certificatePin = certificatePin,
       _cookieName = _nodeCookieName(nodeId, paired: certificatePin != null) {
    _relay = easyTier == null ? null : EasyTierLink(easyTier);
    recovery
      .._reset = _resetTransport
      .._ping = _updateHeartbeat
      .._preferDirect = () => unawaited(_tryDirect());
    _http = _createClient();
  }

  final Uri origin;
  final String nodeId;
  late HttpClient _http;
  _DevicePairing? _device;
  _Bridge? _bridge;
  _BridgeForward? _forward;
  bool _dartFallback = false;
  EasyTierLink<EasyTierProfile>? _relay;
  String? _certificatePin;
  final String _cookieName;
  final bool usesPairing;
  bool get usesAppTls => _certificatePin != null;
  Cookie? _cookie;
  DateTime? _cookieExpiresAt;
  final _sockets = <WebSocket, P2pHeartbeat?>{};
  NodeDialGroup _dials = NodeDialGroup();
  int _transport = 0;
  bool _preferForward = false;
  WorkNode? _directProbe;
  int _writes = 0;

  void _updateHeartbeat(Duration interval) {
    for (final entry in _sockets.entries) {
      final socket = entry.key;
      if (socket.readyState != WebSocket.open) continue;
      if (entry.value case final heartbeat?) {
        heartbeat.updateInterval(interval);
      } else if (socket.pingInterval != interval) {
        socket.pingInterval = interval;
      }
    }
  }

  void _closeSockets() {
    for (final entry in _sockets.entries) {
      entry.value?.stop();
      unawaited(_closeSocket(entry.key));
    }
    _sockets.clear();
  }

  void _resetTransport({bool resetRelay = true}) {
    if (_closed) return;
    _transport++;
    _reconnecting = null;
    _confirmed = false;
    _pendingPrefetch = null;
    _directProbe?.close();
    _directProbe = null;
    _dials.close();
    _dials = NodeDialGroup();
    _closeSockets();
    _http.close(force: true);
    _forward?.close();
    final relay = _relay;
    if (relay != null && resetRelay) {
      relay.close();
      _relay = EasyTierLink(relay.profile);
    }
    _http = _createClient();
  }

  // Probe a stable Wi-Fi path without sending credentials or interrupting a
  // live mutation. Only switch after checking both the pin and the node ID.
  Future<void> _tryDirect() async {
    final transport = _transport;
    if (!hasRemoteCredential || !usesAppTls || _writes > 0 || _closed) return;
    final probe = _directProbe = WorkNode._(
      origin,
      '',
      certificatePin: _certificatePin,
    );
    try {
      final identity = await probe._readPublicIdentity();
      if (transport != _transport ||
          identity.nodeId != nodeId ||
          _closed ||
          !recovery.available ||
          !recovery.wifi ||
          _writes > 0 ||
          _lastConnectionRoute == 'direct') {
        return;
      }
      _preferForward = false;
      recovery._invalidate();
      recovery._wake();
    } on NodeException {
      // The existing verified roaming connection stays in use.
    } finally {
      if (identical(_directProbe, probe)) _directProbe = null;
      probe.close();
    }
  }

  bool _closed = false;
  String? _deviceName;
  String? get deviceName => _deviceName;
  String? _serviceVersion;
  String? _serviceProtocol;
  String? get serviceVersion => _serviceVersion;
  String? get serviceProtocol => _serviceProtocol;
  String? _lastConnectionRoute;
  String? get lastConnectionRoute => _lastConnectionRoute;
  bool get hasRemoteCredential => _device != null || _relay != null;
  bool _bindingSaved = false;
  bool get bindingSaved => hasRemoteCredential && _bindingSaved;
  String? get bindingProblem =>
      _device == null ? _relay?.profile.bindingProblem : null;
  String? get fullBindingId => _device?.id ?? _relay?.profile.id;
  String? get bindingId => fullBindingId?.substring(0, 8);

  HttpClient _createClient() {
    final pin = _certificatePin;
    final forward = _forward = _bridge == null
        ? null
        : _BridgeForward(_bridge!);
    _dartFallback = forward != null && NodeNetwork.current == null;
    final transport = _transport;
    return (pin == null
          ? HttpClient()
          : pinnedNodeClient(
              origin,
              pin,
              routes: forward != null || (Platform.isAndroid && _relay != null)
                  ? () => [
                      if (Platform.isAndroid && _relay != null)
                        ...recovery.p2p.routes(_relay!.routes()),
                      ?forward?.route,
                    ]
                  : null,
              directTimeout: _dartFallback ? const Duration(seconds: 2) : null,
              group: _dials,
              preferForward: () => _preferForward,
              onTiming: (route, elapsed) {
                if (_closed || transport != _transport) return;
                final ms = elapsed.inMilliseconds;
                if (route == 'direct') {
                  recovery.lastDirectMs = ms;
                } else {
                  recovery.lastRoamingMs = ms;
                }
              },
              onConnected: (route) {
                if (_closed || transport != _transport) return;
                _connected(route);
              },
            ))
      ..connectionTimeout = _nodeOpenTimeout(_timeout)
      ..findProxy = ((_) => 'DIRECT');
  }

  Duration _nodeOpenTimeout(Duration direct) =>
      _forward != null || (Platform.isAndroid && _relay != null)
      ? pairedConnectionTimeout ?? _timeout
      : direct;

  void _connected(String route) {
    recovery.route = _lastConnectionRoute = route;
    _preferForward = route != 'direct';
  }

  RecentNodes? _recent;
  _NodeHistory? _history;
  Object? get _generation => _history?.generation;
  Future<void>? _restoreCredential;
  Future<void>? _reconnecting;
  bool _prefetching = false;
  (WorkspaceCatalog, Object)? _pendingPrefetch;
  final _snapshotReads = <String, Object>{};
  final _resourceWrites = <(String, String?)>{};
  final _resourceIntents = <(String, String?), Json>{};

  bool get keepsHistory => _recent != null;
  bool needsAuthorization = false;

  void markAuthorizationLost() {
    needsAuthorization = true;
    _confirmed = false;
  }

  RecentNode get recentNode => RecentNode._(
    origin,
    nodeId,
    _certificatePin,
    usesPairing,
    hasSavedBinding: bindingSaved,
    bindingProblem: bindingProblem,
  );

  Future<WorkNode> signInAgain(
    String username,
    String secret, {
    String? verificationCode,
    String? certificatePin,
    bool Function()? isCurrent,
  }) => login(
    '$origin',
    username,
    secret,
    expectedNodeId: nodeId,
    verificationCode: verificationCode,
    certificatePin: certificatePin ?? _certificatePin,
    isCurrent: isCurrent,
  );

  void renewFrom(WorkNode authorized) {
    if (_closed ||
        origin != authorized.origin ||
        nodeId != authorized.nodeId ||
        usesAppTls != authorized.usesAppTls ||
        usesPairing != authorized.usesPairing) {
      throw const NodeException('The address belongs to a different node.');
    }
    // A sign-in only QR renews the login, not the device credential.
    final preserve =
        usesPairing &&
        _certificatePin == authorized._certificatePin &&
        authorized._device == null;
    final device = authorized._device ?? (preserve ? _device : null);
    final easyTier =
        authorized._relay?.profile ?? (preserve ? _relay?.profile : null);
    if (device != _device ||
        _certificatePin != authorized._certificatePin ||
        !_sameRelay(_relay?.profile, easyTier)) {
      _closeSockets();
      _certificatePin = authorized._certificatePin;
      _device = device;
      _bridge = device?.bridge;
      _setRelay(easyTier);
    }
    _deviceName = authorized.deviceName;
    recovery.route = _lastConnectionRoute = authorized.lastConnectionRoute;
    _cookie = authorized._cookie;
    _cookieExpiresAt = authorized._cookieExpiresAt;
    _confirmed = true;
    needsAuthorization = false;
    recovery._authorized();
  }

  void _setRelay(EasyTierProfile? profile) {
    recovery.p2p.clear();
    _bindingSaved = false;
    _relay?.close();
    _relay = profile == null ? null : EasyTierLink(profile);
    _resetTransport(resetRelay: false);
  }

  /// Checks the saved credential and current node identity over the network.
  Future<void> checkConnection() => _ensureConnection(refresh: true);

  Future<void> _ensureConnection({bool refresh = false}) async {
    await _restoreCredential;
    if (_device == null) {
      _sessionCookie();
    } else if (_cookie == null ||
        (_cookieExpiresAt?.isAfter(DateTime.now()) == false)) {
      _confirmed = false;
    }
    if (_confirmed && !refresh && _reconnecting == null) return;
    final pending = _reconnecting ??= _verifyConnection();
    try {
      await pending;
    } finally {
      if (identical(_reconnecting, pending)) _reconnecting = null;
    }
  }

  Future<void> _verifyConnection() async {
    final transport = _transport;
    final revision = recovery.revision;
    void report(NodeVerificationStep step) {
      _requireTransport(transport, revision: revision);
      recovery._verificationStep(step);
    }

    Future<void> renew(_DevicePairing device) {
      report(NodeVerificationStep.renewingLogin);
      return _renewDevice(device, transport);
    }

    report(NodeVerificationStep.connecting);
    final actual = await _readPublicIdentity(
      onConnectionOpened: () => report(NodeVerificationStep.checkingIdentity),
    );
    _requireTransport(transport, revision: revision);
    if (actual.nodeId != nodeId) {
      throw const NodeException(
        'The address belongs to a different node.',
        status: 401,
      );
    }
    final device = _device;
    if (device != null && !_confirmed) return renew(device);
    report(NodeVerificationStep.checkingLogin);
    try {
      await _request(
        'GET',
        ['auth'],
        verifyConnection: false,
        timeout: const Duration(seconds: 6),
        decode: _requireAuth,
      );
    } on NodeException catch (error) {
      if (device == null || error.status != 401) rethrow;
      _requireTransport(transport);
      _confirmed = false;
      return renew(device);
    }
    _requireTransport(transport, revision: revision);
  }

  static Future<({String nodeId, String? deviceName})> probeNearby(
    Uri locator,
  ) async {
    final origin = _normalizeNodeOrigin('${locator.replace(scheme: 'https')}')
        .replace(scheme: 'http', port: locator.port);
    return _probe(origin);
  }

  static Future<({String nodeId, String? deviceName})> _probe(
    Uri origin, {
    String? certificatePin,
  }) async {
    final node = WorkNode._(origin, '', certificatePin: certificatePin);
    String? offered;
    try {
      if (origin.scheme == 'https' && certificatePin == null) {
        // Observe only the unauthenticated probe. The failing handshake must
        // never carry a request, even if the user later confirms this pin.
        node._http.badCertificateCallback = (certificate, host, port) {
          if (host == origin.host && port == origin.port) {
            offered = sha256.convert(certificate.der).toString();
          }
          return false;
        };
      }
      return await node._readPublicIdentity();
    } on NodeCertificateException catch (error) {
      if (offered == null) rethrow;
      throw NodeCertificateException(
        error.message,
        offeredFingerprint: offered,
      );
    } finally {
      node.close();
    }
  }

  Future<({String nodeId, String? deviceName})> _readPublicIdentity({
    void Function()? onConnectionOpened,
  }) async {
    final health = await _request(
      'GET',
      ['health'],
      authenticated: false,
      onConnectionOpened: onConnectionOpened,
      timeout: const Duration(seconds: 4),
      decode: _object,
    );
    final id = health['nodeId'];
    if (health['sharingEnabled'] != true ||
        id is! String ||
        !_validRealtimeId(id)) {
      throw const NodeException('请使用已开启「工作协同」的 WorkrPi 节点地址。');
    }
    if (id == nodeId) {
      String? fact(Object? value) =>
          value is String && RegExp(r'^[a-zA-Z0-9_.+-]{1,64}$').hasMatch(value)
          ? value
          : null;
      _serviceVersion = fact(health['version']);
      _serviceProtocol = fact(health['protocol']);
    }
    final deviceName = _readDeviceName(health);
    if (id == nodeId) _deviceName = deviceName;
    return (nodeId: id, deviceName: deviceName);
  }

  static String? _readDeviceName(Json health) {
    final label = health['deviceName'];
    String? deviceName;
    if (label is String &&
        !label.runes.any(
          (rune) => rune < 0x20 || (rune >= 0x7f && rune <= 0x9f),
        )) {
      final name = label.trim();
      if (name.isNotEmpty && name.runes.length <= 64) deviceName = name;
    }
    return deviceName;
  }

  static Future<WorkNode> connect(
    PairingCode code, {
    bool Function()? isCurrent,
  }) async {
    final node = WorkNode._(
      code.origin,
      code.nodeId,
      certificatePin: code._certSha256,
      bridge: code._bridge,
      usesPairing: true,
    );
    try {
      void checkCode() {
        if (isCurrent?.call() == false) {
          throw const NodeException('授权已取消，请重新扫码。');
        }
        if (code.expiresAt?.isAfter(DateTime.now()) == false) {
          throw const NodeException(
            'Pairing code has expired. Scan a new code.',
          );
        }
      }

      checkCode();
      final health = await node._request(
        'GET',
        ['health'],
        authenticated: false,
        decode: _object,
      );
      if (health['sharingEnabled'] != true || health['nodeId'] != code.nodeId) {
        throw const NodeException(
          'The pairing code does not match a node with sharing enabled.',
        );
      }
      node._deviceName = _readDeviceName(health);
      final device = code._bridge == null
          ? null
          : await _DevicePairing.create(code._bridge!);
      checkCode();
      final relay = await node._authorize(
        ['auth', if (code.isInvitation) 'invitations' else 'qr', 'redeem'],
        {
          'ticket': code._ticket,
          if (device != null) ...{
            'deviceKey': device.publicKey,
            'easyTier': !code.isInvitation && Platform.isAndroid,
          } else if (code.bindsDevice)
            'easyTier': true,
        },
        device: device,
        redeemInvitation: code.isInvitation,
        isCurrent: isCurrent,
      );
      if (!code.isInvitation) node._device = device;
      if (code.bindsDevice && relay != null) {
        node._setRelay(relay);
        node._confirmed = true;
      }
      return node;
    } finally {
      if (node._cookie == null || !node._confirmed) node.close();
    }
  }

  /// Only manual login accepts a bare address. Pairing codes and saved
  /// origins must continue to carry an explicit HTTPS endpoint.
  static Uri loginOrigin(String input) {
    final text = input.trim();
    if (text.contains('://')) return _normalizeNodeOrigin(text);
    final host = text.endsWith('/') ? text.substring(0, text.length - 1) : text;
    final ip = InternetAddress.tryParse(host);
    if (ip?.type == InternetAddressType.IPv6) {
      return _normalizeNodeOrigin('https://[$host]:13033');
    }
    final origin = _normalizeNodeOrigin('https://$text');
    if (ip != null || host.endsWith(']')) return origin.replace(port: 13033);
    return origin;
  }

  static Future<WorkNode> login(
    String address,
    String username,
    String password, {
    bool Function()? isCurrent,
    String? expectedNodeId,
    String? verificationCode,
    String? certificatePin,
    Iterable<RecentNode> recent = const [],
  }) async {
    if (username.trim() != sharedUsername) {
      throw const NodeException('共享登录的用户名为 work。');
    }
    if (password.isEmpty) throw const NodeException('请输入共享密码。');
    final Uri origin;
    try {
      origin = loginOrigin(address);
    } on FormatException {
      throw const NodeException('请输入完整的 HTTPS 节点地址。');
    }
    // Only reuse an unambiguous trust decision for the exact HTTPS origin.
    // A nearby advertisement may identify a node, but cannot supply its pin.
    final known = recent
        .where((entry) => entry.origin == origin && entry._pin != null)
        .toList();
    if (known.length == 1) {
      final saved = known.single;
      if (expectedNodeId != null && expectedNodeId != saved.nodeId) {
        throw const NodeException('The address belongs to a different node.');
      }
      if (certificatePin != null && certificatePin != saved._pin) {
        throw const NodeCertificateException(
          'The node certificate could not be verified.',
        );
      }
      expectedNodeId = saved.nodeId;
      certificatePin = saved._pin;
    }
    if (certificatePin != null && !_secretPattern.hasMatch(certificatePin)) {
      throw const NodeCertificateException(
        'The node certificate could not be verified.',
      );
    }
    final identity = await _probe(origin, certificatePin: certificatePin);
    final nodeId = identity.nodeId;
    if (expectedNodeId != null && nodeId != expectedNodeId) {
      throw const NodeException('The address belongs to a different node.');
    }
    if (isCurrent?.call() == false) {
      throw const NodeException('登录已取消。');
    }
    final node = WorkNode._(origin, nodeId, certificatePin: certificatePin)
      .._deviceName = identity.deviceName;
    try {
      await node._authorize(
        ['auth'],
        {
          'username': sharedUsername,
          'password': password,
          'verificationCode': ?verificationCode,
        },
      );
      return node;
    } on NodeException catch (error) {
      if (error.status == 401) {
        throw const NodeException('登录未获授权，请检查电脑上的共享密码。', status: 401);
      }
      if (error.status == 428) {
        throw const NodeException(
          'Enter a fresh code from your authenticator.',
          status: 428,
        );
      }
      if (error.status == 429) {
        throw const NodeException('登录尝试过多，请稍后重试。', status: 429);
      }
      rethrow;
    } finally {
      if (!node._confirmed) node.close();
    }
  }

  static Future<String> _deviceModel() async {
    try {
      final value = await const MethodChannel('rpi_work/app_info')
          .invokeMethod<String>('model');
      final model = value?.replaceAll(RegExp(r'[^ -~]'), '').trim();
      if (model != null && model.isNotEmpty && model.length <= 96) return model;
    } on Exception {
      // Older APKs have no model method.
    }
    return 'Android';
  }

  Future<EasyTierProfile?> _authorize(
    List<String> path,
    Json body, {
    _DevicePairing? device,
    bool redeemInvitation = false,
    bool Function()? isCurrent,
  }) async {
    final transport = _transport;
    final deviceModel =
        body['easyTier'] == true || (redeemInvitation && Platform.isAndroid)
        ? await _deviceModel()
        : body['deviceKey'] != null && Platform.isIOS
        ? 'iOS'
        : null;
    _requireTransport(transport);
    final (relay, stableBridge) = await _request(
      'POST',
      deviceModel: deviceModel,
      path,
      authenticated: false,
      mutation: true,
      body: body,
      captureCookie: true,
      isCurrent: isCurrent,
      decode: (value) {
        final response = _object(value);
        if (response['authenticated'] != true ||
            (device != null && response['deviceId'] != device.id)) {
          throw const FormatException();
        }
        final bridge = redeemInvitation
            ? _Bridge.parse(response['bridge'])
            : null;
        if (bridge != null && bridge.channel == device?.bridge.channel) {
          throw const FormatException();
        }
        final profile = body['easyTier'] == true && response['easyTier'] != null
            ? EasyTierProfile.parse(response['easyTier'])
            : null;
        return (profile, bridge);
      },
    );
    _requireTransport(transport);
    if (stableBridge != null) {
      _bridge = stableBridge;
      _device = device!.withInvitationBridge(stableBridge);
      _resetTransport();
    }
    await _request(
      'GET',
      ['auth'],
      verifyConnection: false,
      decode: _requireAuth,
      isCurrent: isCurrent,
      enrolling: relay,
    );
    return relay;
  }

  static void _requireAuth(Object? value) {
    if (_object(value)['authenticated'] != true) {
      throw const NodeException(
        'The node did not confirm authorization.',
        status: 401,
      );
    }
  }

  bool _confirmed = false;

  Future<WorkspaceCatalog> catalog({void Function()? onProjectsLoaded}) async {
    final generation = _generation;
    final deletedCount = _history?.deleted.length;
    final revision = recovery.revision;
    final projectData = await _request(
      'GET',
      ['projects'],
      timeout: const Duration(seconds: 8),
      decode: _object,
    );
    if (revision != recovery.revision) {
      throw const TransportFailure('The network changed.', LinkFailure.network);
    }
    onProjectsLoaded?.call();
    final sessionData = await _request(
      'GET',
      ['sessions'],
      timeout: const Duration(seconds: 8),
      decode: _object,
    );
    final syncedAt = DateTime.now();
    final data = {
      'syncedAt': syncedAt.millisecondsSinceEpoch,
      'projects': projectData['projects'],
      'sessions': sessionData['sessions'],
    };
    final catalog = _decode(
      () => WorkspaceCatalog(
        syncedAt: syncedAt,
        projects: _array(
          data['projects'],
          (item) => WorkProject._fromJson(_object(item)),
        ),
        sessions: _array(
          data['sessions'],
          (item) => SessionSummary._fromJson(_object(item)),
        ),
      ),
    );
    if (catalog == null) throw const NodeException(_invalidResponse);
    final history = _history;
    if (generation != null) _catalogGenerations[catalog] = generation;
    if (history != null &&
        generation != null &&
        generation == _generation &&
        deletedCount == history.deleted.length) {
      final store = _recent!;
      final path = '${recentNode.key}/catalog.json';
      store._save(() => store._write(path, history.filtered(data)));
    }
    return catalog;
  }

  Future<ProjectFolders> projectFolders(String path) => _request(
    'GET',
    ['project-folders'],
    query: {'path': path, 'picker': '1'},
    decode: (value) {
      final listing = _object(value);
      String requiredText(Object? value) {
        final text = _string(value);
        if (text.isEmpty || text.contains('\x00')) {
          throw const FormatException();
        }
        return text;
      }

      return (
        path: requiredText(listing['path']),
        canCreate: listing['canCreate'] is bool
            ? listing['canCreate'] as bool
            : null,
        folders: _array(listing['folders'], (value) {
          final folder = _object(value);
          return (
            name: requiredText(folder['name']),
            path: requiredText(folder['path']),
          );
        }),
      );
    },
  );

  Future<WorkProject> createProject(String name) => _submitProject(name);

  Future<WorkProject> createProjectIn(
    String name,
    String parent, {
    required bool Function() isCurrent,
  }) => _request(
    'POST',
    ['project-folders', 'create'],
    mutation: true,
    body: {'name': name, 'parent': parent},
    isCurrent: isCurrent,
    decode: (value) =>
        WorkProject._fromJson(_object(_object(value)['project'])),
  );

  Future<WorkProject> registerProject(
    String name,
    String path, {
    required bool Function() isCurrent,
  }) {
    if (path.trim().isEmpty) throw const NodeException('Missing project path.');
    return _submitProject(name, path: path, isCurrent: isCurrent);
  }

  Future<WorkProject> _submitProject(
    String name, {
    String? path,
    bool Function()? isCurrent,
  }) => _request(
    'POST',
    ['projects'],
    mutation: true,
    body: {'name': name, 'path': ?path},
    isCurrent: isCurrent,
    decode: (value) =>
        WorkProject._fromJson(_object(_object(value)['project'])),
  );

  Future<Set<String>> sessionManagementCapabilities() => _request(
    'GET',
    ['capabilities'],
    decode: (value) => Set.unmodifiable(
      _array(_object(value)['supportedActions'] ?? const [], _string),
    ),
  );

  Future<void> deleteSession(String id, {required String? projectId}) async {
    await _deleteCheckedSession(id, projectId);
    try {
      await _removeCachedSession(id);
    } on Exception {
      throw const NodeException(
        'Session deleted. Could not clear its offline cache.',
      );
    }
  }

  Future<Uri?> sessionWebLink(String id) async {
    try {
      return await _discoverSessionLink(id);
    } on NodeException catch (error) {
      // Older nodes either lack component routes or reject expectedSha256.
      // A rejected pinned call cannot authorize a link.
      if (const {400, 404, 405, 501}.contains(error.status)) return null;
      rethrow;
    }
  }

  Future<WorkProject> renameProject(String id, String name) =>
      _renameCheckedProject(id, name);

  Future<void> removeProject(String id) =>
      _request('DELETE', _projectPath(id), mutation: true, decode: _requireOk);

  Future<SessionSummary> getSession(String id) => _sessionSummary('GET', id);

  Future<SessionSummary> openSession(String id) =>
      _sessionSummary('POST', id, 'open');

  Future<SessionSummary> _sessionSummary(
    String method,
    String id, [
    String? action,
  ]) => _request(
    method,
    _session(id, action),
    mutation: action != null,
    decode: (value) {
      final session = SessionSummary._fromJson(_object(value));
      if (session.id != id) throw const FormatException();
      return session;
    },
  );

  Future<List<AgentBackend>> agentBackends() async {
    try {
      return await _request(
        'GET',
        ['agent-backends'],
        decode: (value) => _array(_object(value)['backends'], (entry) {
          final data = _object(entry);
          final id = _string(data['id']);
          return AgentBackend(
            id,
            _runtimeText(data['name']) ?? id,
            data['available'] == true,
          );
        }),
      );
    } on NodeException catch (error) {
      if (error.status == 404) return const [AgentBackend.rpi];
      rethrow;
    }
  }

  Future<String> sessionBackend(String id) => _request(
    'GET',
    _session(id, 'agent-binding'),
    decode: (value) => _string(_object(value)['backend']),
  );

  Future<String> createSession(String projectId) =>
      _createSession(projectId, 'rpi');

  // A legacy host may silently ignore backend. Never transfer a draft to
  // an unverified session or retry the creation when readback fails.
  Future<String> createAgentSession(String projectId, String backend) async {
    if (backend == 'rpi') return createSession(projectId);
    final id = await _createSession(projectId, backend);
    try {
      if (await sessionBackend(id) == backend) return id;
    } on NodeException catch (error) {
      if (error.authorizationLost) rethrow;
    }
    throw const NodeException(
      '未能核对新会话的智能体，草稿已保留。请刷新会话列表。',
      outcomeUnknown: true,
    );
  }

  Future<String> _createSession(String projectId, String backend) => _request(
    'POST',
    ['sessions'],
    mutation: true,
    body: {'projectId': projectId, if (backend != 'rpi') 'backend': backend},
    decode: (value) {
      final id = _string(_object(value)['sessionId']);
      if (!_validRealtimeId(id)) throw const FormatException();
      return id;
    },
  );

  Future<void> renameSession(String id, String title) {
    final name = title.trim();
    if (name.isEmpty ||
        name.runes.length > 120 ||
        _controlPattern.hasMatch(name)) {
      throw const NodeException('请输入 1 至 120 个字符的会话名称，且不要包含控制字符。');
    }
    return _request(
      'POST',
      _session(id, 'rename'),
      mutation: true,
      body: {'title': name},
      decode: (value) {
        _checkSessionMutation(value, id);
        if (_object(value)['title'] != name) throw const FormatException();
      },
    );
  }

  Future<void> setSessionPreferences(
    String id, {
    bool? pinned,
    bool? archived,
  }) => _request(
    'POST',
    _session(id, 'metadata'),
    mutation: true,
    body: {'archived': archived, 'pinned': pinned},
    decode: (value) => _checkSessionMutation(value, id),
  );

  final _clientProfiles = <String, _AppClientProfile>{};
  final _appToolSubscriptions = <String, Object>{};
  final _pausedAppTools = <String>{};

  Future<SessionAccess> access(String id) => _request(
    'GET',
    _session(id, 'access'),
    timeout: const Duration(seconds: 8),
    decode: (value) {
      final json = _object(value);
      final access = SessionAccess._fromJson(json);
      if (json['promptContent'] case {'clientProfileVersion': 1}
          when usesAppTls) {
        final profile = _clientProfiles.putIfAbsent(
          id,
          () => _AppClientProfile(this, id),
        );
        if (_appToolSubscriptions.containsKey(id) &&
            !_pausedAppTools.contains(id)) {
          profile.resume();
        }
      } else {
        _clientProfiles.remove(id)?.close();
      }
      return access;
    },
  );

  Future<bool> hasGoalCommand(String id) => _request(
    'GET',
    _session(id, 'slash-commands'),
    decode: (value) => _array(
      _object(value)['commands'],
      _object,
    ).any((item) => item['kind'] == 'extension' && item['name'] == 'goal'),
  );

  Future<SessionGoal?> sessionGoal(String id) =>
      _runtimeCommand(id, 'get_session_branch', const {
        'customTypes': ['goal-state'],
        'order': 'newestFirst',
        'limit': 1,
      }, decode: (data) => SessionGoal._read(id, data));

  Future<SessionGoal?> changeGoal(
    String id,
    SessionGoal expected,
    GoalAction action, {
    required bool Function() isCurrent,
    String? title,
    String? notes,
  }) async {
    const failure = NodeException('Could not confirm the goal change.');
    final args = action == GoalAction.start
        ? expected.replacement(title ?? '', notes ?? '')
        : action.name;
    if (args == null ||
        (action != GoalAction.start &&
            action != GoalAction.clear &&
            action != expected.toggle) ||
        !expected.matches(await sessionGoal(id)) ||
        !isCurrent()) {
      throw failure;
    }
    await _runtimeCommand<void>(
      id,
      'execute_command',
      {'command': 'goal', 'args': args},
      mutation: true,
      isCurrent: isCurrent,
      decode: (data) {
        final text = _string(data['text']).trim();
        if (text.isEmpty || text.startsWith('⚠')) throw failure;
      },
    );
    final after = await sessionGoal(id);
    final verified = switch (action) {
      GoalAction.clear => after == null,
      GoalAction.pause =>
        after?.id == expected.id && after?.status == GoalStatus.paused,
      GoalAction.resume =>
        after?.active == true && after?.title == expected.title,
      GoalAction.start =>
        after != null &&
            after.id != expected.id &&
            after.title == title?.trim() &&
            after.notes == notes?.trim() &&
            after.tokenBudget == expected.tokenBudget,
    };
    if (!verified) throw failure;
    return after;
  }

  Future<RuntimeConfiguration> runtimeConfiguration(String id) => _request(
    'GET',
    _session(id, 'configuration'),
    decode: (value) {
      final data = _object(value);
      final seen = <String>{};
      final options = _array(
        data['configOptions'],
        _runtimeOption,
      ).whereType<RuntimeOption>().where((option) => seen.add(option.id));
      return RuntimeConfiguration._(
        _string(data['protocol']),
        Set.unmodifiable(_array(data['supportedCommands'], _string)),
        List.unmodifiable(options),
      );
    },
  );

  /// Read without opening a session, including on a new node.
  Future<RuntimeCatalog> runtimeCatalog() => _request(
    'GET',
    ['providers'],
    query: const {'modelCapabilities': '1'},
    decode: (value) => RuntimeCatalog._fromJson(_object(value)),
  );

  /// Read only the latest reply, with the same four-page bound as work-client.
  Future<Duration?> runTiming(String id, String entry) async {
    if (entry.isEmpty || utf8.encode(entry).length > 256) return null;
    String? cursor;
    int? scanned;
    for (var page = 0; page < 4; page++) {
      final result = await _request(
        'POST',
        [..._session(id, 'run-timings'), 'query'],
        body: {
          'entryIds': [entry],
          'cursor': ?cursor,
        },
        decode: (value) {
          final data = _object(value);
          final bytes = _integer(data['scannedBytes']);
          if (bytes > _integer(data['totalBytes'])) {
            throw const FormatException();
          }
          final timings = _array(data['timings'], (item) {
            final record = _object(item);
            final ms = _integer(record['elapsedMs']);
            if (record['finalEntryId'] != entry ||
                ms > 0x7fffffffffffffff ~/ 1000) {
              throw const FormatException();
            }
            return Duration(milliseconds: ms);
          });
          if (timings.length > 1) throw const FormatException();
          final next = _boolean(data['complete']) || timings.isNotEmpty
              ? null
              : _string(data['cursor']);
          if (next != null && utf8.encode(next).length > 128) {
            throw const FormatException();
          }
          return (timings.firstOrNull, next, bytes);
        },
      );
      if (result.$1 != null || result.$2 == null || scanned == result.$3) {
        return result.$1;
      }
      cursor = result.$2;
      scanned = result.$3;
    }
    return null;
  }

  /// Call after session access has advertised `get_state`.
  Future<RuntimeSummary> runtimeSummary(String id) =>
      _runtimeCommand(id, 'get_state', const {}, decode: RuntimeSummary._);

  Future<List<RuntimeModel>> runtimeModels(String id) => _runtimeCommand(
    id,
    'get_available_models',
    const {},
    decode: (data) {
      final seen = <(String, String)>{};
      final models = _array(data['models'], (item) {
        final model = _object(item);
        final id = _runtimeText(model['id']);
        final provider = _runtimeText(model['provider']);
        if (id == null || provider == null || !seen.add((provider, id))) {
          return null;
        }
        final window = model['contextWindow'] ?? model['context_window'];
        return RuntimeModel._(
          id,
          provider,
          _runtimeText(model['name']) ?? id,
          window is int && window > 0 ? window : null,
        );
      });
      return List.unmodifiable(models.whereType<RuntimeModel>());
    },
  );

  Future<List<String>> runtimeThinkingLevels(String id) => _runtimeCommand(
    id,
    'get_available_thinking_levels',
    const {},
    decode: (data) => _runtimeNames(data['levels']),
  );

  Future<void> setRuntimeModel(
    String id,
    RuntimeModel model, {
    bool rememberDefault = false,
  }) => _runtimeCommand(
    id,
    'set_model',
    {
      'modelId': model.id,
      'provider': model.provider,
      if (rememberDefault) 'rememberDefault': true,
    },
    mutation: true,
    decode: (_) {},
  );

  Future<void> setRuntimeThinking(
    String id,
    String level, {
    bool rememberDefault = false,
  }) => _runtimeCommand(
    id,
    'set_thinking_level',
    {'level': level, if (rememberDefault) 'rememberDefault': true},
    mutation: true,
    decode: (_) {},
  );

  Future<SessionSnapshot> snapshot(String id, {int? limit}) =>
      _snapshot(id, limit: limit);

  Future<SessionSnapshot> _snapshot(
    String id, {
    int? limit,
    int? catalogUpdatedAt,
  }) async {
    final generation = _generation;
    final read = Object();
    _snapshotReads[id] = read;
    try {
      return await _request(
        'GET',
        _session(id, 'snapshot'),
        query: limit == null ? null : {'limit': '$limit'},
        decode: (value) {
          final data = _object(value);
          final snapshot = SessionSnapshot._fromJson(
            data,
            syncedAt: DateTime.now(),
          );
          if (snapshot.sessionId != id) throw const FormatException();
          if (!_closed &&
              generation != null &&
              generation == _generation &&
              !_history!.deleted.contains(id) &&
              identical(_snapshotReads[id], read)) {
            _saveSnapshot(snapshot, data, catalogUpdatedAt);
          }
          return snapshot;
        },
      );
    } finally {
      if (identical(_snapshotReads[id], read)) _snapshotReads.remove(id);
    }
  }

  Stream<WireEvent> events(
    String id, {
    required int afterSeq,
    void Function()? onSubscribed,
  }) async* {
    final listener = Object();
    try {
      yield* _events(this, id, afterSeq, () {
        _appToolSubscriptions[id] = listener;
        if (!_pausedAppTools.contains(id)) _clientProfiles[id]?.resume();
        onSubscribed?.call();
      });
    } finally {
      if (identical(_appToolSubscriptions[id], listener)) {
        _appToolSubscriptions.remove(id);
        _pausedAppTools.remove(id);
        _clientProfiles[id]?.pause();
      }
    }
  }

  void setAppToolPresence(String session, bool active) {
    final profile = _clientProfiles[session];
    if (active) {
      _pausedAppTools.remove(session);
      profile?.resume();
    } else {
      _pausedAppTools.add(session);
      profile?.pause();
    }
  }

  Future<void> prompt(String id, String text) =>
      _command(id, 'prompt', {'message': text});

  Future<void> promptWithImages(String id, String text, List<Json> images) =>
      _command(id, 'prompt', {
        'contentBlocks': [
          if (text.trim().isNotEmpty) {'type': 'text', 'text': text},
          ...images,
        ],
      });

  Future<List<QueuedMessage>> getQueue(String id) => _queueCommand(
    id,
    'get_queue',
    const {'includeCompleted': false},
    mutation: false,
    decode: (data) {
      final items = _array(data['items'], (value) {
        final item = _object(value);
        final entryId = _string(item['entryId']);
        if (entryId.trim().isEmpty) throw const FormatException();
        return QueuedMessage._(
          entryId,
          _string(item['queue']),
          _string(item['text']),
          _optionalString(item['status']),
          item['message'],
        );
      });
      if (_integer(data['count']) != items.length ||
          items.map((item) => item.entryId).toSet().length != items.length) {
        throw const FormatException();
      }
      return items;
    },
  );

  Future<QueueCancellation> cancelQueued(String id, String entryId) =>
      _queueCommand(
        id,
        'cancel_queued',
        {'entryId': entryId},
        mutation: true,
        decode: (data) {
          if (data['entryId'] != entryId) throw const FormatException();
          return switch (data['outcome']) {
            'cancelled' || 'canceled' => QueueCancellation.cancelled,
            'alreadycleared' => QueueCancellation.alreadyCleared,
            'alreadyconsumed' => QueueCancellation.alreadyConsumed,
            _ => throw const FormatException(),
          };
        },
      );

  Future<bool> enqueueMessage(
    String id,
    String text, {
    String deliverAs = 'followUp',
  }) => _queueCommand(
    id,
    'queue_message',
    {'message': text, 'deliverAs': deliverAs},
    mutation: true,
    decode: (data) {
      final accepted = _boolean(data['accepted']);
      if (accepted &&
          deliverAs == 'steer' &&
          (data['queue'] != 'steer' ||
              _string(data['entryId']).trim().isEmpty)) {
        throw const FormatException();
      }
      return accepted;
    },
  );

  Future<void> abort(String id) => _command(id, 'abort', const {});

  Future<void> _command(String id, String command, Json data) async => _request(
    'POST',
    _session(id, 'commands'),
    mutation: true,
    body: {
      'type': command,
      ...data,
      if (command == 'prompt') ...?await _clientProfiles[id]?.forSubmission(),
    },
    decode: (value) {
      final reply = _object(value);
      if (reply['type'] != 'response' || reply['command'] != command) {
        throw const FormatException();
      }
      final success = _boolean(reply['success']);
      final data = reply['data'];
      final accepted = data is Json ? data['accepted'] : null;
      if (!success || accepted == false) {
        throw const NodeException('节点拒绝了会话操作。');
      }
      // RPI acknowledges immediately. An ACP prompt replies at the end of the turn.
      final acpCompleted = data is Json && data['stopReason'] is String;
      if (command == 'prompt' && accepted != true && !acpCompleted) {
        throw const FormatException();
      }
    },
  );

  Future<void> respondToDialog(
    String id,
    String requestId, {
    Object? value,
    bool cancelled = false,
  }) => _request(
    'POST',
    _session(id, 'dialogs'),
    mutation: true,
    body: {
      'requestId': requestId,
      if (cancelled) 'cancelled': true else 'answer': value,
    },
    decode: (value) {
      final receipt = _object(value);
      if (!_boolean(receipt['accepted'] ?? receipt['ok'])) {
        throw const NodeException('The node rejected the dialog response.');
      }
    },
  );

  Future<void> logout() async {
    if (_closed) return;
    try {
      await _request(
        'DELETE',
        ['auth'],
        mutation: true,
        decode: (value) {
          if (_object(value)['authenticated'] != false) {
            throw const FormatException();
          }
        },
      );
    } finally {
      close();
    }
  }

  void close() {
    if (_closed) return;
    _closed = true;
    for (final profile in _clientProfiles.values) {
      profile.close();
    }
    _clientProfiles.clear();
    _transport++;
    recovery._close();
    _directProbe?.close();
    _directProbe = null;
    _dials.close();
    _pendingPrefetch = null;
    _cookie = null;
    _cookieExpiresAt = null;
    _closeSockets();
    _http.close(force: true);
    _forward?.close();
    _device = null;
    _relay?.close();
  }

  String _sessionCookie() {
    final cookie = _cookie;
    final expires = _cookieExpiresAt;
    if (_closed ||
        cookie == null ||
        (expires != null && !expires.isAfter(DateTime.now()))) {
      if (keepsHistory && !_closed) markAuthorizationLost();
      throw const NodeException('Node authorization has ended.', status: 401);
    }
    return '${cookie.name}=${cookie.value}';
  }

  Uri _url(List<String> path, [Map<String, String>? query]) => origin.replace(
    pathSegments: ['api', 'v1', ...path],
    queryParameters: query,
  );

  Future<Uint8List> synthesizeReply(String text, String voice) async {
    const limit = 2 * 1024 * 1024;
    if (keepsHistory || _device != null) await _ensureConnection();
    final cookie = _sessionCookie();
    HttpClientRequest? pending;
    try {
      final request = await _openRequest('POST', _url(['tts'], null));
      pending = request;
      request
        ..followRedirects = false
        ..headers.set('x-rpi-web', '1')
        ..headers.set(HttpHeaders.acceptHeader, 'audio/mpeg')
        ..headers.contentType = ContentType.json;
      request.headers.set(HttpHeaders.cookieHeader, cookie);
      request.add(utf8.encode(jsonEncode({'text': text, 'voice': voice})));
      final response = await request.close().timeout(_timeout);
      final status = response.statusCode;
      if (status != HttpStatus.ok) {
        unawaited(response.drain<void>().catchError((Object _) {}));
        if (status == 401 && _device != null) {
          await _recoverCookie(cookie);
          throw const NodeException(
            'Sign-in renewed. Submit the request again.',
          );
        }
        throw _httpError(status);
      }
      if (response.headers.contentType?.mimeType != 'audio/mpeg' ||
          response.contentLength > limit) {
        await response.listen(null).cancel();
        throw const NodeException('节点返回的朗读音频无效。');
      }
      final bytes = BytesBuilder(copy: false);
      await for (final chunk in response.timeout(_timeout)) {
        if (bytes.length + chunk.length > limit) {
          throw const NodeException('节点返回的朗读音频过大。');
        }
        bytes.add(chunk);
      }
      if (bytes.isEmpty) throw const NodeException('节点返回的朗读音频为空。');
      return bytes.takeBytes();
    } on TimeoutException {
      pending?.abort();
      throw const NodeException('请求节点朗读超时。');
    } on IOException {
      throw const NodeException('无法连接节点朗读服务。');
    }
  }

  void _requireTransport(int transport, {bool unknown = false, int? revision}) {
    if (_closed ||
        !recovery.available ||
        transport != _transport ||
        (revision != null && revision != recovery.revision)) {
      throw TransportFailure(
        'The network changed.',
        LinkFailure.network,
        outcomeUnknown: unknown,
      );
    }
  }

  Future<HttpClientRequest> _openRequest(
    String method,
    Uri url, {
    Duration timeout = _timeout,
  }) async {
    final transport = _transport;
    _requireTransport(transport);
    final forward = _dartFallback ? _forward : null;
    HttpClientRequest request;
    if (forward == null) {
      request = await _http
          .openUrl(method, url)
          .timeout(_nodeOpenTimeout(timeout));
    } else {
      // Only fail over before a request has been handed to the caller.
      // A certificate mismatch is terminal on both paths.
      Future<HttpClientRequest> openBridge() {
        _requireTransport(transport);
        return forward.openPinned(method, url, _certificatePin!, _dials, (
          route,
        ) {
          if (transport == _transport) _connected(route);
        });
      }

      if (_preferForward) {
        try {
          request = await openBridge();
        } on SocketException {
          _requireTransport(transport);
          request = await _http.openUrl(method, url);
        }
      } else {
        try {
          request = await _http.openUrl(method, url);
        } on SocketException {
          request = await openBridge();
        }
      }
    }
    if (transport != _transport || _closed || !recovery.available) {
      request.abort();
      _requireTransport(transport);
    }
    if (!usesAppTls) recovery.route = _lastConnectionRoute = 'direct';
    return request;
  }

  Future<T> _request<T>(
    String method,
    List<String> path, {
    Json? body,
    Map<String, String>? query,
    bool authenticated = true,
    bool mutation = false,
    bool captureCookie = false,
    String? deviceModel,
    EasyTierProfile? enrolling,
    bool verifyConnection = true,
    bool recoverCookie = true,
    bool markForbiddenAsAuthorizationLost = true,
    bool Function()? isCurrent,
    void Function()? onConnectionOpened,
    Duration timeout = _timeout,
    required T Function(Object?) decode,
  }) async {
    final revision = recovery.revision;
    if ((keepsHistory || _device != null) &&
        authenticated &&
        verifyConnection) {
      await _ensureConnection();
    }
    if (revision != recovery.revision) {
      throw const TransportFailure('The network changed.', LinkFailure.network);
    }
    final transport = _transport;
    _requireTransport(transport);
    final cookie = authenticated ? _sessionCookie() : null;
    final String? encoded;
    try {
      encoded = body == null ? null : jsonEncode(body);
    } on JsonUnsupportedObjectError {
      throw const NodeException('The request contains an unsupported value.');
    }
    var sent = false;
    if (mutation) _writes++;
    HttpClientRequest? pending;
    try {
      final request = await _openRequest(
        method,
        _url(path, query),
        timeout: timeout,
      );
      pending = request;
      if (transport != _transport ||
          revision != recovery.revision ||
          isCurrent?.call() == false) {
        request.abort();
        throw const NodeException('Request cancelled.');
      }
      onConnectionOpened?.call();
      request
        ..followRedirects = false
        ..headers.set('x-rpi-web', '1')
        ..headers.set(HttpHeaders.acceptHeader, 'application/json');
      if (cookie != null) request.headers.set(HttpHeaders.cookieHeader, cookie);
      if (deviceModel != null) {
        request.headers.set('x-work-device-model', deviceModel);
      }
      final binding = enrolling ?? _relay?.profile;
      if (authenticated &&
          method == 'GET' &&
          path.length == 1 &&
          path.single == 'auth' &&
          binding != null &&
          usesPairing &&
          usesAppTls) {
        request.headers.set('x-work-binding-id', binding.id);
      }
      if (encoded != null) {
        request.headers.contentType = ContentType.json;
        request.write(encoded);
      }
      sent = true;
      final response = await request.close().timeout(timeout);
      if (revision != recovery.revision) await response.listen(null).cancel();
      _requireTransport(transport, unknown: mutation, revision: revision);
      final responded = recovery.p2p.responder(response.connectionInfo);
      final status = response.statusCode;
      final folderListing =
          method == 'GET' &&
          path.length == 1 &&
          path.first == 'project-folders';
      if (status == 403 && folderListing) {
        await _checkProjectForbidden(response);
      }
      if (status < 200 || status >= 300) {
        unawaited(response.drain<void>().catchError((Object _) {}));
        if (status == 401 &&
            _device != null &&
            cookie != null &&
            verifyConnection &&
            recoverCookie) {
          await _recoverCookie(cookie);
          if (mutation || method != 'GET') {
            throw const NodeException(
              'Sign-in renewed. Submit the request again.',
            );
          }
          return await _request(
            method,
            path,
            query: query,
            timeout: timeout,
            decode: decode,
            isCurrent: isCurrent,
            recoverCookie: false,
            markForbiddenAsAuthorizationLost: markForbiddenAsAuthorizationLost,
          );
        }
        if (keepsHistory &&
            (_device == null || verifyConnection) &&
            (status == 401 ||
                (status == 403 && markForbiddenAsAuthorizationLost))) {
          markAuthorizationLost();
        }
        throw _httpError(status, mutation: mutation);
      }
      final data = jsonDecode(
        folderListing
            ? utf8.decode(await _readProjectBody(response, 4 * 1024 * 1024))
            : await utf8.decoder.bind(response).join().timeout(timeout),
      );
      _requireTransport(transport, unknown: mutation, revision: revision);
      final result = decode(data);
      responded?.call();
      if (captureCookie) _captureCookie(response);
      if (method == 'GET' && path.length == 1 && path.single == 'auth') {
        if (data is Json &&
            data['authenticated'] == true &&
            binding != null &&
            usesPairing &&
            usesAppTls &&
            !_closed &&
            cookie == _sessionCookie() &&
            (enrolling != null || identical(_relay?.profile, binding))) {
          binding.report(data['bindingStatus']);
          if (binding.bindingProblem != null &&
              identical(_relay?.profile, binding)) {
            _relay?.close();
          }
          final changed = binding.refreshRoutes(data['bindingRoutes']);
          if (enrolling == null && (changed || !_bindingSaved)) {
            await _recent?._saveRoutes(this, binding);
          }
        }
        _requireTransport(transport);
        _confirmed = true;
        needsAuthorization = false;
      }
      return result;
    } on FormatException {
      throw NodeException(_invalidResponse, outcomeUnknown: mutation && sent);
    } on TimeoutException {
      if (keepsHistory && transport == _transport) _confirmed = false;
      pending?.abort();
      throw TransportFailure(
        'The node did not respond in time.',
        LinkFailure.timeout,
        outcomeUnknown: mutation && sent,
      );
    } on HandshakeException {
      throw NodeCertificateException(
        usesPairing
            ? 'The node certificate could not be verified. Scan a new code on the computer.'
            : 'The node certificate could not be verified.',
        outcomeUnknown: mutation && sent,
      );
    } on IOException {
      if (keepsHistory && transport == _transport) _confirmed = false;
      throw TransportFailure(
        'The connection to the node failed.',
        LinkFailure.network,
        outcomeUnknown: mutation && sent,
      );
    } finally {
      if (mutation) _writes--;
    }
  }

  void _captureCookie(HttpClientResponse response) {
    for (final cookie in response.cookies) {
      if (cookie.name == _cookieName &&
          (cookie.domain == null || cookie.domain == origin.host) &&
          cookie.path == '/' &&
          (!usesAppTls || cookie.secure) &&
          (cookie.maxAge == null || cookie.maxAge! > 0) &&
          _secretPattern.hasMatch(cookie.value)) {
        final age = cookie.maxAge;
        _cookieExpiresAt = age == null
            ? cookie.expires
            : DateTime.now().add(Duration(seconds: age));
        _cookie = cookie;
        return;
      }
    }
    throw const FormatException();
  }
}

String _nodeCookieName(String nodeId, {required bool paired}) {
  // A Cookie's scope does not include its port. Mirror the server's App namespace.
  final scope = paired ? 'mobile-tls:$nodeId' : nodeId;
  final hash = sha256.convert(utf8.encode(scope)).toString().substring(0, 16);
  return 'rpi_work_desktop_$hash';
}

bool _sameRelay(EasyTierProfile? left, EasyTierProfile? right) =>
    (left == null || right == null || left.sameRoutes(right)) &&
    left?.network == right?.network &&
    left?.id == right?.id &&
    left?.credential == right?.credential &&
    left?.expiresAt == right?.expiresAt &&
    left?.port == right?.port;

List<String> _session(String id, [String? action]) {
  if (!_validRealtimeId(id) || id == '.' || id == '..') {
    throw const NodeException('Invalid session ID.');
  }
  return ['sessions', id, ?action];
}

void _checkSessionMutation(Object? value, String id) {
  if (_object(value)['sessionId'] != id) throw const FormatException();
}

NodeException _httpError(int status, {bool mutation = false}) {
  final message = switch (status) {
    401 || 403 => 'Node authorization was denied or has ended.',
    >= 300 && < 400 => 'The node returned a redirect.',
    429 => 'The node received too many requests.',
    _ => 'The node request failed (HTTP $status).',
  };
  return NodeException(
    message,
    status: status,
    outcomeUnknown:
        mutation && (status == 408 || (status >= 500 && status != 501)),
  );
}
