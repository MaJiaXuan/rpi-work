part of 'workspace.dart';

const _sidebarIcons = <String, (IconData, String, String)>{
  'star': (LucideIcons300.star, '星标', 'Star'),
  'code': (LucideIcons300.code, '代码', 'Code'),
  'book': (LucideIcons300.bookOpen, '书本', 'Book'),
  'flag': (LucideIcons300.flag, '旗帜', 'Flag'),
  'message': (LucideIcons300.messageCircle, '对话', 'Conversation'),
  'folder': (LucideIcons300.folder, '文件夹', 'Folder'),
};

class _SidebarPreferences {
  _SidebarPreferences(WorkNode? node)
    : _key = node == null
          ? null
          : 'sidebar-v1-${sha256.convert(utf8.encode('${node.origin}\n${node.nodeId}'))}' {
    ready = _load();
  }

  final String? _key;
  static const _storage = FlutterSecureStorage();
  // A remounted workspace must also wait for earlier writes to finish.
  static final _writes = <String, Future<void>>{};
  static const _storageTimeout = Duration(seconds: 3);
  final _disposed = Completer<String?>();
  void dispose() => _disposed.complete(null);

  bool _canPersist = false;
  final values = <String, String>{};
  late final Future<void> ready;

  Future<void> _load() async {
    final key = _key;
    if (key == null) return;
    try {
      final data = await Future.any([
        () async {
          await _writes[key];
          return _storage.read(key: key);
        }(),
        _disposed.future,
      ]).timeout(_storageTimeout);
      if (_disposed.isCompleted) return;
      _canPersist = true;
      if (data == null) return;
      final decoded = jsonDecode(data);
      if (decoded is Map<String, dynamic>) {
        for (final entry in decoded.entries) {
          if (entry.value case final String value) values[entry.key] = value;
        }
      }
    } on Exception {
      // The workspace can still use device-local choices for this visit.
    }
  }

  Future<bool> save() {
    final key = _key;
    if (key == null || !_canPersist) return Future.value(false);
    final data = jsonEncode(values);
    final saved = (_writes[key] ?? Future<void>.value()).then((_) async {
      try {
        await _storage.write(key: key, value: data);
        return true;
      } on Exception {
        return false;
      }
    });
    final pending = _writes[key] = saved.then((_) {});
    unawaited(
      pending.whenComplete(() {
        if (identical(_writes[key], pending)) _writes.remove(key);
      }),
    );
    return saved.timeout(_storageTimeout, onTimeout: () => false);
  }

  bool has(String key) => values[key] == '1';
  IconData? icon(String key) => _sidebarIcons[values[key]]?.$1;

  List<SessionSummary> _source = const [];
  List<SessionSummary> _sorted = const [];
  SessionSummary? _current;

  // The sidebar is recreated on node changes. Compare with a snapshot so
  // a catalog refreshed in place cannot leave stale entries or ordering.
  List<SessionSummary> orderedSessions(
    WorkspaceCatalog? catalog,
    SessionSummary? current,
  ) {
    final source = catalog?.sessions ?? const <SessionSummary>[];
    if (identical(_current, current) && listEquals(_source, source)) {
      return _sorted;
    }
    _source = List.of(source, growable: false);
    _current = current;
    final sessions = List.of(source, growable: current != null);
    if (current != null && !source.any((s) => s.id == current.id)) {
      sessions.add(current);
    }
    return _sorted = sessions..sort(_compareSessions);
  }

  List<WorkProject> orderedProjects(WorkspaceCatalog? catalog, String order) {
    if (catalog == null) return const [];
    final positions = {for (final (i, p) in catalog.projects.indexed) p.id: i};
    final pinned = {
      for (final p in catalog.projects)
        if (has('pin:${p.id}')) p.id,
    };
    final names = {
      if (order == 'name')
        for (final p in catalog.projects) p: p.name.toLowerCase(),
    };
    final latest = <String, int>{};
    if (order == 'recent') {
      for (final session in catalog.sessions) {
        final id = session.projectId;
        if (id != null && session.updatedAt > (latest[id] ?? 0)) {
          latest[id] = session.updatedAt;
        }
      }
    }
    return [...catalog.projects]..sort((a, b) {
      final firstPinned = pinned.contains(a.id);
      if (firstPinned != pinned.contains(b.id)) return firstPinned ? -1 : 1;
      final relative = switch (order) {
        'name' => names[a]!.compareTo(names[b]!),
        'recent' => (latest[b.id] ?? 0).compareTo(latest[a.id] ?? 0),
        _ => 0,
      };
      return relative == 0
          ? positions[a.id]!.compareTo(positions[b.id]!)
          : relative;
    });
  }
}
