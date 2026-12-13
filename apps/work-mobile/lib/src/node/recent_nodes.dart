part of 'work_node.dart';

class RecentNode {
  const RecentNode._(
    this.origin,
    this.nodeId,
    this._pin,
    this._usesPairing, {
    this.hasSavedBinding = false,
    this.bindingProblem,
  });

  factory RecentNode._fromJson(Json json) {
    final id = _string(json['nodeId']);
    if (!_validRealtimeId(id)) throw const FormatException();
    final pin = _optionalString(json['pin']);
    if (pin != null && !_secretPattern.hasMatch(pin)) {
      throw const FormatException();
    }
    return RecentNode._(
      _normalizeNodeOrigin(_string(json['origin'])),
      id,
      pin,
      pin != null && json['passwordLogin'] != true,
    );
  }

  final Uri origin;
  final String nodeId;
  final String? _pin;
  final bool _usesPairing;

  /// Null when secure storage could not be read.
  final bool? hasSavedBinding;
  final String? bindingProblem;
  bool get usesPairing => _usesPairing;

  String get key => sha256.convert(utf8.encode('$origin\n$nodeId')).toString();

  Json toJson() => {
    'origin': '$origin',
    'nodeId': nodeId,
    'pin': ?_pin,
    if (_pin != null && !_usesPairing) 'passwordLogin': true,
  };
}

// A catalog can be handed to prefetch after a clear, even by another handle.
final _catalogGenerations = Expando<Object>();

class _NodeHistory {
  Object? generation = Object();
  final deleted = <String>{};

  Json filtered(Json data) => deleted.isEmpty || data['sessions'] is! List
      ? data
      : {
          ...data,
          'sessions': [
            for (final item in data['sessions'] as List)
              if (!deleted.contains(_object(item)['sessionId'])) item,
          ],
        };
}

class OfflineStorageInfo {
  const OfflineStorageInfo(this.node, this.catalogBytes, this.snapshots);
  final RecentNode node;
  final int? catalogBytes;
  final List<({String? title, int bytes})> snapshots;
  int get bytes =>
      snapshots.fold(catalogBytes ?? 0, (sum, item) => sum + item.bytes);
}

class RecentNodes {
  RecentNodes({
    Future<Directory> Function()? directory,
    FlutterSecureStorage? credentials,
  }) : _directory = directory ?? getApplicationSupportDirectory,
       _credentials = credentials ?? const FlutterSecureStorage();

  static const _maxRecent = 12;
  final Future<Directory> Function() _directory;
  final FlutterSecureStorage _credentials;
  Future<void> _updates = Future.value();
  Future<void> _cacheWrites = Future.value();

  final _histories = <String, _NodeHistory>{};

  void _attach(WorkNode node) {
    node._recent = this;
    node._history = _histories.putIfAbsent(
      node.recentNode.key,
      _NodeHistory.new,
    );
  }

  // Background saves are best effort. Explicit operations await the original
  // future so storage errors reach the caller without poisoning the queue.
  Future<T> _save<T>(Future<T> Function() write) {
    final pending = _cacheWrites.then((_) => write());
    _cacheWrites = pending.then<void>((_) {}, onError: (Object _) {});
    return pending;
  }

  Future<void> forget(RecentNode entry) {
    final pending = _updates.then((_) async {
      final nodes = await _load(strict: true);
      _histories.remove(entry.key)?.generation = null;
      await Future.wait([
        _credentials.delete(key: 'work-node-${entry.key}'),
        clearOfflineStorage(entry),
      ]);
      await _write('connections.json', {
        'nodes': [
          for (final item in nodes)
            if (item.key != entry.key) item.toJson(),
        ],
      }, strict: true);
    });
    _updates = pending.catchError((Object _) {});
    return pending;
  }

  Future<void> clearOfflineStorage(RecentNode entry) {
    _histories[entry.key]?.generation = Object();
    return _save(() async {
      final folder = Directory('${(await _folder()).path}/${entry.key}');
      if (await folder.exists()) await folder.delete(recursive: true);
    });
  }

  Future<OfflineStorageInfo> inspectOfflineStorage(RecentNode entry) =>
      _save(() async {
        final folder = Directory('${(await _folder()).path}/${entry.key}');
        final snapshots = <({String? title, int bytes})>[];
        int? catalogBytes;
        if (await folder.exists()) {
          final catalog = await _read('${entry.key}/catalog.json');
          final sessions = catalog?['sessions'];
          final titles = <String, String>{};
          if (sessions is List) {
            for (final item in sessions) {
              if (item case {'sessionId': String id}) {
                titles[_snapshotName(id)] = item['title'] is String
                    ? item['title'] as String
                    : id;
              }
            }
          }
          await for (final file in folder.list(followLinks: false)) {
            if (file is! File) continue;
            final name = file.uri.pathSegments.last;
            if (name == 'catalog.json') {
              catalogBytes = await file.length();
            } else if (name.endsWith('.snapshot.json')) {
              snapshots.add((title: titles[name], bytes: await file.length()));
            }
          }
          snapshots.sort((a, b) => b.bytes.compareTo(a.bytes));
        }
        return OfflineStorageInfo(entry, catalogBytes, snapshots);
      });

  Future<List<RecentNode>> load() async {
    await _updates;
    final entries = await _load();
    // Only the secure record can establish that this phone has a binding.
    return Future.wait(
      entries.map((entry) async {
        if (!entry._usesPairing) return entry;
        try {
          final (device, profile) = await _savedPairing(entry);
          if (device != null || profile != null) {
            return RecentNode._(
              entry.origin,
              entry.nodeId,
              entry._pin,
              true,
              hasSavedBinding: true,
              bindingProblem: device == null ? profile?.bindingProblem : null,
            );
          }
        } on Exception {
          // Keep offline history accessible if the keychain is locked.
          return RecentNode._(
            entry.origin,
            entry.nodeId,
            entry._pin,
            true,
            hasSavedBinding: null,
          );
        }
        return entry;
      }),
    );
  }

  (_DevicePairing?, EasyTierProfile?) _pairing(Json data, RecentNode entry) {
    if (!entry._usesPairing ||
        (data['pin'] != null && data['pin'] != entry._pin)) {
      return (null, null);
    }
    final device =
        data['device'] != null &&
            data['pin'] == entry._pin &&
            entry._pin != null
        ? _DevicePairing.restore(data['device'], entry.nodeId)
        : null;
    return (device, _decode(() => EasyTierProfile.parse(data['easyTier'])));
  }

  Future<(_DevicePairing?, EasyTierProfile?)> _savedPairing(
    RecentNode entry,
  ) async {
    final value = await _credentials.read(key: 'work-node-${entry.key}');
    if (value == null) return (null, null);
    try {
      final data = _object(jsonDecode(value));
      if (!_secretPattern.hasMatch(_string(data['token']))) return (null, null);
      return _pairing(data, entry);
    } on FormatException {
      return (null, null);
    }
  }

  // A late renewal or revocation cannot overwrite a newer pairing or undo forget.
  Future<void> _updateDevice(
    WorkNode node,
    _DevicePairing device, {
    bool revoked = false,
  }) {
    final key = 'work-node-${node.recentNode.key}';
    final pending = _updates.then((_) async {
      if (node._generation == null) return;
      final value = await _credentials.read(key: key);
      if (value == null) return;
      final data = _object(jsonDecode(value));
      if (data['pin'] != node._certificatePin ||
          _object(data['device'])['deviceId'] != device.id) {
        return;
      }
      if (revoked) {
        await _credentials.delete(key: key);
      } else if (!node._closed && identical(node._device, device)) {
        await _credentials.write(
          key: key,
          value: jsonEncode({
            ...data,
            'token': node._cookie!.value,
            'expiresAt': node._cookieExpiresAt?.millisecondsSinceEpoch,
            'easyTier': ?node._relay?.profile.toJson(),
          }),
        );
        if (identical(node._device, device)) node._bindingSaved = true;
      }
    });
    _updates = pending.catchError((Object _) {
      if (identical(node._device, device)) node._bindingSaved = false;
    });
    return _updates;
  }

  Future<List<RecentNode>> _load({bool strict = false}) async {
    final data = await _read('connections.json', strict: strict);
    final entries = data?['nodes'];
    if (entries is! List) {
      if (strict && data != null) throw const FormatException();
      return const [];
    }
    return [
      for (final entry in entries.take(_maxRecent))
        ?_decode(() => RecentNode._fromJson(_object(entry))),
    ];
  }

  Future<void> remember(WorkNode node) {
    if (node._recent == this && node._generation == null) return Future.value();
    _attach(node);
    final selected = node.recentNode;
    final token = node._cookie?.value;
    final expiry = node._cookieExpiresAt?.millisecondsSinceEpoch;
    final profile = node._relay?.profile;
    final pairing = node._device;
    final pending = _updates.then((_) async {
      if (node._generation == null) return;
      final previous = await _load(strict: true);
      var binding = profile;
      var device = pairing;
      if (token != null &&
          device == null &&
          selected._usesPairing &&
          previous.any(
            (e) =>
                e.key == selected.key &&
                e._usesPairing &&
                e._pin == selected._pin,
          )) {
        // After a cold start, an ordinary sign-in can precede opening history.
        final (savedDevice, savedProfile) = await _savedPairing(selected);
        device = savedDevice;
        binding ??= savedProfile;
        if ((device != null || (binding != null && node._relay == null)) &&
            !node._closed &&
            node._device == null &&
            node._certificatePin == selected._pin &&
            node._cookie?.value == token) {
          node._device = device;
          node._bridge = device?.bridge;
          node._setRelay(binding);
        }
      }
      final entries = [
        selected,
        ...previous.where((item) => item.key != selected.key),
      ];
      if (token != null) {
        await _credentials.write(
          key: 'work-node-${selected.key}',
          value: jsonEncode({
            'token': token,
            'expiresAt': expiry,
            'pin': ?selected._pin,
            'easyTier': ?binding?.toJson(),
            'device': ?device?.toJson(selected.nodeId),
          }),
        );
      }
      await _write('connections.json', {
        'nodes': entries.take(_maxRecent).map((item) => item.toJson()).toList(),
      }, strict: true);
      if ((device != null || binding != null) &&
          node._device == device &&
          node._relay?.profile == binding &&
          token != null) {
        node._bindingSaved = true;
      }
      for (final removed in entries.skip(_maxRecent)) {
        await _credentials
            .delete(key: 'work-node-${removed.key}')
            .catchError((Object _) {});
        _histories.remove(removed.key)?.generation = null;
        unawaited(clearOfflineStorage(removed));
      }
    });
    _updates = pending.catchError((Object _) {});
    return _updates;
  }

  // Serialize with forget and sign-in. A delayed check must not resurrect a
  // removed record or replace a newer session with an older cookie.
  Future<void> _saveRoutes(WorkNode node, EasyTierProfile binding) {
    final key = 'work-node-${node.recentNode.key}';
    final pending = _updates.then((_) async {
      if (node._generation == null || node._closed) return;
      final stored = await _credentials.read(key: key);
      if (stored == null ||
          node._generation == null ||
          node._closed ||
          !identical(node._relay?.profile, binding)) {
        return;
      }
      final data = _object(jsonDecode(stored));
      if (data['pin'] != node._certificatePin ||
          data['token'] != node._cookie?.value) {
        return;
      }
      final previous = EasyTierProfile.parse(data['easyTier']);
      if (previous.id != binding.id ||
          previous.credential != binding.credential ||
          previous.network != binding.network ||
          previous.bindingProblem != null) {
        return;
      }
      if (previous.port != binding.port ||
          previous.expiresAt != binding.expiresAt) {
        return;
      }
      await _credentials.write(
        key: key,
        value: jsonEncode({...data, 'easyTier': binding.toJson()}),
      );
      if (identical(node._relay?.profile, binding)) node._bindingSaved = true;
    });
    _updates = pending.catchError((Object _) {
      // Retry on the next authenticated check without losing the live session.
      if (identical(node._relay?.profile, binding)) node._bindingSaved = false;
    });
    return _updates;
  }

  WorkNode open(RecentNode entry) {
    final node = WorkNode._(
      entry.origin,
      entry.nodeId,
      certificatePin: entry._pin,
      usesPairing: entry._usesPairing,
    );
    _attach(node);
    node._restoreCredential = _restore(node);
    return node;
  }

  Future<void> _restore(WorkNode node) async {
    try {
      final value = await _credentials.read(
        key: 'work-node-${node.recentNode.key}',
      );
      if (value == null ||
          node._generation == null ||
          node._closed ||
          node._cookie != null) {
        return;
      }
      final data = _object(jsonDecode(value));
      if (data['pin'] != null && data['pin'] != node._certificatePin) return;
      final token = _string(data['token']);
      if (!_secretPattern.hasMatch(token)) return;
      final expiresAt = data['expiresAt'];
      final (device, profile) = _pairing(data, node.recentNode);
      if (device != null || profile != null) {
        node._device = device;
        node._bridge = device?.bridge;
        node._setRelay(profile);
        node._bindingSaved = true;
      }
      node._cookie = Cookie(node._cookieName, token);
      node._cookieExpiresAt = expiresAt is int
          ? DateTime.fromMillisecondsSinceEpoch(expiresAt)
          : null;
    } on Exception {
      // History remains readable when the operating system cannot restore a credential.
    }
  }

  Future<Directory> _folder() async =>
      Directory('${(await _directory()).path}/node-history-v1');

  Future<Directory> draftDirectory(RecentNode node) async =>
      Directory('${(await _folder()).path}/${node.key}/drafts-v1');

  Future<Json?> _read(String name, {bool strict = false}) async {
    try {
      final file = File('${(await _folder()).path}/$name');
      if (await file.length() > _maxRecordBytes) throw const FormatException();
      return _object(jsonDecode(await file.readAsString()));
    } on PathNotFoundException {
      return null;
    } on Exception {
      if (strict) rethrow;
      return null;
    }
  }

  static const _maxRecordBytes = 8 * 1024 * 1024;

  Future<void> _write(String name, Json data, {bool strict = false}) async {
    File? staging;
    try {
      final bytes = utf8.encode(jsonEncode(data));
      if (bytes.length > _maxRecordBytes) {
        if (strict) throw const FileSystemException('Record too large');
        return;
      }
      final output = File('${(await _folder()).path}/$name');
      await output.parent.create(recursive: true);
      staging = File('${output.path}.tmp');
      await staging.writeAsBytes(bytes, flush: true);
      await staging.rename(output.path);
    } on Exception {
      if (staging != null) {
        try {
          await staging.delete();
        } on FileSystemException {
          // A future update can replace an abandoned staging file.
        }
      }
      if (strict) rethrow;
    }
  }

  Future<void> _trimSnapshots(RecentNode node) async {
    try {
      final folder = Directory('${(await _folder()).path}/${node.key}');
      final records = <(File, FileStat)>[];
      await for (final file in folder.list()) {
        if (file is File && file.path.endsWith('.snapshot.json')) {
          records.add((file, await file.stat()));
        }
      }
      records.sort((a, b) => b.$2.modified.compareTo(a.$2.modified));
      var size = 0;
      for (final (file, stat) in records) {
        size += stat.size;
        if (size > 48 * 1024 * 1024) await file.delete();
      }
    } on FileSystemException {
      // Reading existing records works even if eviction fails.
    }
  }
}

T? _decode<T>(T Function() parse) {
  try {
    return parse();
  } on FormatException {
    return null;
  }
}

String _snapshotName(String id) =>
    '${sha256.convert(utf8.encode(id))}.snapshot.json';

// Legacy cache files have no local sync time. The server's updatedAt
// describes edits to a session, not the time this device read it.
DateTime? _cachedSyncTime(Json data) {
  final value = data['syncedAt'];
  if (value is! int || value <= 0 || value > 8640000000000000) return null;
  return DateTime.fromMillisecondsSinceEpoch(value);
}

extension WorkNodeHistoryCache on WorkNode {
  String _snapshotPath(String id) => '${recentNode.key}/${_snapshotName(id)}';

  Future<void> _removeCachedSession(String id) async {
    final store = _recent;
    if (store == null || _generation == null) return;
    final history = _history!..deleted.add(id);
    await store._save(() async {
      final file = File('${(await store._folder()).path}/${_snapshotPath(id)}');
      if (await file.exists()) await file.delete();
      final path = '${recentNode.key}/catalog.json';
      final data = await store._read(path, strict: true);
      if (data != null && data['sessions'] is List) {
        await store._write(path, history.filtered(data), strict: true);
      }
    });
  }

  Future<WorkspaceCatalog?> cachedCatalog() async {
    final generation = _generation;
    final data = await _recent?._read('${recentNode.key}/catalog.json');
    if (data == null || generation == null || generation != _generation) {
      return null;
    }
    final catalog = _decode(
      () => WorkspaceCatalog(
        syncedAt: _cachedSyncTime(data),
        projects: _array(
          data['projects'],
          (item) => WorkProject._fromJson(_object(item)),
        ),
        sessions: _array(
          _history!.filtered(data)['sessions'],
          (item) => SessionSummary._fromJson(_object(item)),
        ),
      ),
    );
    if (catalog != null) _catalogGenerations[catalog] = generation;
    return catalog;
  }

  Future<SessionSnapshot?> cachedSnapshot(String id) async {
    final generation = _generation;
    final data = await _recent?._read(_snapshotPath(id));
    if (generation == null ||
        generation != _generation ||
        _history!.deleted.contains(id)) {
      return null;
    }
    return _decodeCachedSnapshot(id, data);
  }

  SessionSnapshot? _decodeCachedSnapshot(String id, Json? data) {
    if (data == null) return null;
    final snapshot = _decode(
      () => SessionSnapshot._fromJson({
        ...data,
        'pendingDialogs': const [],
        'pendingDialog': null,
      }, syncedAt: _cachedSyncTime(data)),
    );
    return snapshot?.sessionId == id ? snapshot : null;
  }

  Future<void> cacheRecentSessions(WorkspaceCatalog catalog) async {
    if (_generation == null ||
        _closed ||
        (_catalogGenerations[catalog] ?? _generation) != _generation) {
      return;
    }
    // A slow snapshot can overlap several catalog refreshes. Keep the latest.
    _pendingPrefetch = (catalog, _generation!);
    if (_prefetching) return;
    _prefetching = true;
    try {
      while (!_closed) {
        final latest = _pendingPrefetch;
        if (latest == null) {
          await _recent?._cacheWrites;
          if (_pendingPrefetch == null) return;
          continue;
        }
        _pendingPrefetch = null;
        await _cacheRecentSessions(latest.$1, latest.$2);
      }
    } finally {
      _prefetching = false;
      _pendingPrefetch = null;
    }
  }

  Future<void> _cacheRecentSessions(
    WorkspaceCatalog catalog,
    Object generation,
  ) async {
    final sessions =
        catalog.sessions.where((session) => !session.archived).toList()
          ..sort((a, b) => b.updatedAt.compareTo(a.updatedAt));
    final revision = recovery.revision;
    // Limit background traffic on metered links. The active conversation saves its own snapshot.
    final count = recovery._path?.startsWith('mobile:') == true ? 2 : 12;
    for (final session in sessions.take(count)) {
      if (session.id == recovery._liveSession) continue;
      if (_closed ||
          !recovery.available ||
          recovery.revision != revision ||
          _pendingPrefetch != null ||
          generation != _generation) {
        return;
      }
      if (_history!.deleted.contains(session.id)) continue;
      if (session.status == 'offline' && session.lastSeq == 0) continue;
      final record = await _recent?._read(_snapshotPath(session.id));
      if (_closed ||
          !recovery.available ||
          recovery.revision != revision ||
          _pendingPrefetch != null ||
          generation != _generation) {
        return;
      }
      if (_history!.deleted.contains(session.id)) continue;
      final cached = _decodeCachedSnapshot(session.id, record);
      // Native event cursors restart with the host. Check the catalog time too.
      if (cached?.lastSeq == session.lastSeq &&
          record?['catalogUpdatedAt'] == session.updatedAt) {
        continue;
      }
      try {
        await _snapshot(
          session.id,
          limit: max(80, cached?.messages.length ?? 0).clamp(80, 2000),
          catalogUpdatedAt: session.updatedAt,
        );
      } on NodeException catch (error) {
        if (error.status != 404 && error.status != 501) return;
      }
    }
  }

  void _saveSnapshot(
    SessionSnapshot snapshot,
    Json data,
    int? catalogUpdatedAt,
  ) {
    final store = _recent;
    if (store == null) return;
    store._save(() async {
      final path = _snapshotPath(snapshot.sessionId);
      final previous = await store._read(path);
      final oldMessages = previous?['messages'];
      final count = snapshot.messages.length;
      final sameTail =
          oldMessages is List &&
          count > 0 &&
          oldMessages.length >= count &&
          jsonEncode(oldMessages.sublist(oldMessages.length - count)) ==
              jsonEncode(snapshot.messages);
      final record = {
        ...data,
        'syncedAt': snapshot.syncedAt?.millisecondsSinceEpoch,
      };
      if (sameTail && oldMessages.length > count) {
        record['messages'] = oldMessages;
        record['hasMore'] =
            previous?['hasMore'] ?? previous?['has_more'] ?? false;
      }
      final previousUpdate =
          (sameTail && previous?['lastSeq'] == snapshot.lastSeq)
          ? (previous?['catalogUpdatedAt'])
          : null;
      if (catalogUpdatedAt != null || previousUpdate is int) {
        record['catalogUpdatedAt'] = catalogUpdatedAt ?? previousUpdate;
      }
      if (previous != null && jsonEncode(previous) == jsonEncode(record)) {
        return;
      }
      await store._write(path, record);
      await store._trimSnapshots(recentNode);
    });
  }
}
