import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:path_provider/path_provider.dart';
import 'package:rpi_node/rpi_node.dart';

import 'easytier_link.dart';

part 'history_reads.dart';
part 'node_models.dart';
part 'node_management.dart';
part 'resource_selection.dart';
part 'pairing_code.dart';
part 'project_reads.dart';
part 'queue_commands.dart';
part 'recent_nodes.dart';
part 'realtime.dart';
part 'runtime_commands.dart';
part 'session_branches.dart';

const _timeout = Duration(seconds: 20);
const _invalidResponse = 'The node returned an invalid response.';

class WorkNode {
  static const sharedUsername = 'work';

  WorkNode._(
    this.origin,
    this.nodeId, {
    String? certificatePin,
    this.usesPairing = false,
    EasyTierProfile? easyTier,
  }) : _certificatePin = certificatePin,
       _cookieName = _nodeCookieName(nodeId, paired: certificatePin != null) {
    _relay = easyTier == null ? null : EasyTierLink(easyTier);
    _http = _createClient();
  }

  final Uri origin;
  final String nodeId;
  late HttpClient _http;
  EasyTierLink<EasyTierProfile>? _relay;
  String? _certificatePin;
  final String _cookieName;
  final bool usesPairing;
  bool get usesAppTls => _certificatePin != null;
  Cookie? _cookie;
  DateTime? _cookieExpiresAt;
  final _sockets = <WebSocket>{};
  bool _closed = false;
  String? _deviceName;
  String? get deviceName => _deviceName;
  String? _serviceVersion;
  String? _serviceProtocol;
  String? get serviceVersion => _serviceVersion;
  String? get serviceProtocol => _serviceProtocol;
  String? _lastConnectionRoute;
  String? get lastConnectionRoute => _lastConnectionRoute;
  bool get hasRemoteCredential => _relay != null;
  bool _bindingSaved = false;
  bool get bindingSaved => hasRemoteCredential && _bindingSaved;
  String? get bindingProblem => _relay?.profile.bindingProblem;
  String? get fullBindingId => _relay?.profile.id;
  String? get bindingId => _relay?.profile.id.substring(0, 8);

  HttpClient _createClient() {
    final pin = _certificatePin;
    return (pin == null
          ? HttpClient()
          : pinnedNodeClient(
              origin,
              pin,
              routes: Platform.isAndroid ? _relay?.routes : null,
              onConnected: (route) => _lastConnectionRoute = route,
            ))
      ..connectionTimeout = _nodeOpenTimeout(_relay, _timeout)
      ..findProxy = ((_) => 'DIRECT');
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
    final easyTier =
        authorized._relay?.profile ??
        (usesPairing && _certificatePin == authorized._certificatePin
            ? _relay?.profile
            : null);
    if (_certificatePin != authorized._certificatePin ||
        !_sameRelay(_relay?.profile, easyTier)) {
      for (final socket in _sockets) {
        unawaited(_closeSocket(socket));
      }
      _sockets.clear();
      _certificatePin = authorized._certificatePin;
      _setRelay(easyTier);
    }
    _deviceName = authorized.deviceName;
    _lastConnectionRoute = authorized.lastConnectionRoute;
    _cookie = authorized._cookie;
    _cookieExpiresAt = authorized._cookieExpiresAt;
    _confirmed = true;
    needsAuthorization = false;
  }

  void _setRelay(EasyTierProfile? profile) {
    _bindingSaved = false;
    _http.close(force: true);
    _relay?.close();
    _relay = profile == null ? null : EasyTierLink(profile);
    _http = _createClient();
  }

  /// Checks the saved credential and current node identity over the network.
  Future<void> checkConnection() => _ensureConnection(refresh: true);

  Future<void> _ensureConnection({bool refresh = false}) async {
    await _restoreCredential;
    _sessionCookie();
    if (_confirmed && !refresh) return;
    final pending = _reconnecting ??= _verifyConnection();
    try {
      await pending;
    } finally {
      if (identical(_reconnecting, pending)) _reconnecting = null;
    }
  }

  Future<void> _verifyConnection() async {
    final actual = await _readPublicIdentity();
    if (actual.nodeId != nodeId) {
      throw const NodeException(
        'The address belongs to a different node.',
        status: 401,
      );
    }
    await _request(
      'GET',
      ['auth'],
      verifyConnection: false,
      decode: _requireAuth,
    );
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
    try {
      return await node._readPublicIdentity();
    } finally {
      node.close();
    }
  }

  Future<({String nodeId, String? deviceName})> _readPublicIdentity() async {
    final health = await _request(
      'GET',
      ['health'],
      authenticated: false,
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
      usesPairing: true,
    );
    try {
      void checkCode() {
        if (isCurrent?.call() == false) {
          throw const NodeException('授权已取消，请重新扫码。');
        }
        if (!code.expiresAt.isAfter(DateTime.now())) {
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
      checkCode();
      final relay = await node._authorize(
        ['auth', 'qr', 'redeem'],
        {'ticket': code._ticket, if (code.bindsDevice) 'easyTier': true},
      );
      if (code.bindsDevice && relay != null) {
        node._setRelay(relay);
      }
      return node;
    } finally {
      if (node._cookie == null || !node._confirmed) node.close();
    }
  }

  static Future<WorkNode> login(
    String address,
    String username,
    String password, {
    bool Function()? isCurrent,
    String? expectedNodeId,
    String? verificationCode,
    String? certificatePin,
  }) async {
    if (username.trim() != sharedUsername) {
      throw const NodeException('共享登录的用户名为 work。');
    }
    if (password.isEmpty) throw const NodeException('请输入共享密码。');
    final Uri origin;
    try {
      origin = _normalizeNodeOrigin(address);
    } on FormatException {
      throw const NodeException('请输入完整的 HTTPS 节点地址。');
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

  Future<EasyTierProfile?> _authorize(List<String> path, Json body) async {
    final deviceModel = body['easyTier'] == true ? await _deviceModel() : null;
    final relay = await _request(
      'POST',
      deviceModel: deviceModel,
      path,
      authenticated: false,
      mutation: true,
      body: body,
      captureCookie: true,
      decode: (value) {
        final response = _object(value);
        if (response['authenticated'] != true) throw const FormatException();
        return body['easyTier'] == true && response['easyTier'] != null
            ? EasyTierProfile.parse(response['easyTier'])
            : null;
      },
    );
    await _request(
      'GET',
      ['auth'],
      verifyConnection: false,
      decode: _requireAuth,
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

  Future<WorkspaceCatalog> catalog() async {
    final generation = _generation;
    final deletedCount = _history?.deleted.length;
    final projectData = await _request('GET', ['projects'], decode: _object);
    final sessionData = await _request('GET', ['sessions'], decode: _object);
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

  Future<WorkProject> createProject(String name) => _request(
    'POST',
    ['projects'],
    mutation: true,
    body: {'name': name},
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

  Future<SessionAccess> access(String id) => _request(
    'GET',
    _session(id, 'access'),
    decode: (value) => SessionAccess._fromJson(_object(value)),
  );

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
  }) => _events(this, id, afterSeq, onSubscribed);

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
    decode: (data) => _boolean(data['accepted']),
  );

  Future<void> abort(String id) => _command(id, 'abort', const {});

  Future<void> _command(String id, String command, Json data) => _request(
    'POST',
    _session(id, 'commands'),
    mutation: true,
    body: {'type': command, ...data},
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
    _pendingPrefetch = null;
    _cookie = null;
    _cookieExpiresAt = null;
    for (final socket in _sockets) {
      unawaited(_closeSocket(socket));
    }
    _sockets.clear();
    _http.close(force: true);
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
    if (keepsHistory) await _ensureConnection();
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

  Future<HttpClientRequest> _openRequest(
    String method,
    Uri url, {
    Duration timeout = _timeout,
  }) async {
    final request = await _http
        .openUrl(method, url)
        .timeout(_nodeOpenTimeout(_relay, timeout));
    if (!usesAppTls) _lastConnectionRoute = 'direct';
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
    bool Function()? isCurrent,
    Duration timeout = _timeout,
    required T Function(Object?) decode,
  }) async {
    if (keepsHistory && authenticated && verifyConnection) {
      await _ensureConnection();
    }
    final cookie = authenticated ? _sessionCookie() : null;
    final String? encoded;
    try {
      encoded = body == null ? null : jsonEncode(body);
    } on JsonUnsupportedObjectError {
      throw const NodeException('The request contains an unsupported value.');
    }
    var sent = false;
    HttpClientRequest? pending;
    try {
      final request = await _openRequest(
        method,
        _url(path, query),
        timeout: timeout,
      );
      pending = request;
      if (isCurrent?.call() == false) {
        request.abort();
        throw const NodeException('Request cancelled.');
      }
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
      final status = response.statusCode;
      if (status < 200 || status >= 300) {
        unawaited(response.drain<void>().catchError((Object _) {}));
        if (keepsHistory && (status == 401 || status == 403)) {
          markAuthorizationLost();
        }
        throw _httpError(status, mutation: mutation);
      }
      final data = jsonDecode(
        await utf8.decoder.bind(response).join().timeout(timeout),
      );
      final result = decode(data);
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
        _confirmed = true;
        needsAuthorization = false;
      }
      return result;
    } on FormatException {
      throw NodeException(_invalidResponse, outcomeUnknown: mutation && sent);
    } on TimeoutException {
      if (keepsHistory) _confirmed = false;
      pending?.abort();
      throw NodeException(
        'The node did not respond in time.',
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
      if (keepsHistory) _confirmed = false;
      throw NodeException(
        'The connection to the node failed.',
        outcomeUnknown: mutation && sent,
      );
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

// Discovery probes stay short. A saved Android relay needs the full dial budget,
// even when the first request on the recovered connection is a health check.
Duration _nodeOpenTimeout(
  EasyTierLink<EasyTierProfile>? relay,
  Duration direct,
) => Platform.isAndroid && relay != null
    ? pairedConnectionTimeout ?? direct
    : direct;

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
