part of 'work_node.dart';

enum ResourceKind { package, skill, extension }

class NodeResource {
  NodeResource._(Json record)
    : reference = _string(record['reference']),
      name = _string(record['name']),
      scope = _string(record['scope']),
      kind = ResourceKind.values.firstWhere(
        (k) => k.name == record['kind'],
        orElse: () => throw const FormatException(),
      ),
      version = _optionalString(_object(record['facts'])['version']),
      available = _selectable(record),
      instructionOptions = _instructionOptions(record);
  final String reference, name, scope;
  final ResourceKind kind;
  final String? version;
  final bool available;
  final List<String> instructionOptions;

  static List<String> _instructionOptions(Json record) {
    if (record['kind'] != 'package' || !_selectable(record)) return const [];
    final facts = _object(record['facts']);
    final main = _object(_object(facts['selectable'])['main_package']);
    final declared = main['instructions'];
    final files = _object(facts['observed'])['files'];
    final candidates = <String>{
      if (declared is List) ...declared.whereType<String>(),
      if (files is List)
        for (final file in files.whereType<Json>())
          if (file['path'] case final String path
              when path.toLowerCase().endsWith('.md') ||
                  path.toLowerCase().endsWith('.txt'))
            path,
    };
    return List.unmodifiable(
      candidates.where(
        (path) =>
            utf8.encode(path).length <= 240 &&
            !RegExp(r'[\\:\x00-\x1f\x7f-\x9f]').hasMatch(path) &&
            path
                .split('/')
                .every(
                  (part) => part.isNotEmpty && part != '.' && part != '..',
                ),
      ),
    );
  }

  static bool _selectable(Json record) {
    final facts = _object(record['facts']);
    final observed = facts['observed'];
    final selectable = facts['selectable'];
    if (facts['installed'] != true ||
        facts['ownership'] != 'resource' ||
        observed is! Json ||
        facts['recordedDigest'] is! String ||
        observed['sha256'] != facts['recordedDigest'] ||
        selectable is! Json) {
      return false;
    }
    if (record['kind'] == 'package') return selectable['main_package'] is Json;
    final entries =
        selectable[record['kind'] == 'skill' ? 'skills' : 'extensions'];
    return entries is List && entries.isNotEmpty && entries.first is String;
  }
}

/// Retains the node's tool policy and instruction values across resource edits.
class NodeResourceSelection {
  const NodeResourceSelection._(
    this.mainPackage,
    this.packageInstructions,
    this.skills,
    this.extensions,
    this.tools,
    this.supplementaryInstructions,
  );
  static const empty = NodeResourceSelection._('', [], [], [], {
    'mode': 'default',
  }, '');
  final String mainPackage, supplementaryInstructions;
  final List<String> packageInstructions, skills, extensions;
  final Json tools;

  static NodeResourceSelection _parse(Json data, {required bool desired}) {
    String reference(Object? value) {
      if (!desired) return _string(value);
      final entry = _object(value);
      return _optionalString(entry['reference']) ??
          'unresolved:${_string(entry['identity'])}';
    }

    // Refuse unknown selection fields: reserializing them with a known schema
    // could otherwise silently discard a newer node's tool or resource policy.
    if (data.keys.any((key) => !empty._json.containsKey(key))) {
      throw const FormatException();
    }
    final policy = _object(data['tools']);
    final mode = _string(policy['mode']);
    if (!const {'only', 'none', 'default'}.contains(mode) ||
        policy.keys.any(
          (key) => key != 'mode' && !(mode == 'only' && key == 'names'),
        )) {
      throw const FormatException();
    }
    return NodeResourceSelection._(
      desired && data['mainPackage'] == null
          ? ''
          : reference(data['mainPackage']),
      _array(
        data['packageInstructions'] ?? (desired ? null : const []),
        _string,
      ),
      _array(data['skills'] ?? (desired ? null : const []), reference),
      _array(data['extensions'] ?? (desired ? null : const []), reference),
      Map.unmodifiable({
        'mode': mode,
        if (mode == 'only') 'names': _array(policy['names'], _string),
      }),
      _string(data['supplementaryInstructions'] ?? (desired ? null : '')),
    );
  }

  Json get _json => {
    'mainPackage': mainPackage,
    'packageInstructions': packageInstructions,
    'skills': skills,
    'extensions': extensions,
    'tools': tools,
    'supplementaryInstructions': supplementaryInstructions,
  };
  bool sameAs(NodeResourceSelection other) =>
      identical(this, other) ||
      (mainPackage == other.mainPackage &&
          supplementaryInstructions == other.supplementaryInstructions &&
          tools['mode'] == other.tools['mode'] &&
          listEquals(toolNames, other.toolNames) &&
          listEquals(packageInstructions, other.packageInstructions) &&
          listEquals(skills, other.skills) &&
          listEquals(extensions, other.extensions));
  List<String> selected(ResourceKind kind) => switch (kind) {
    ResourceKind.package => [if (mainPackage.isNotEmpty) mainPackage],
    ResourceKind.skill => skills,
    ResourceKind.extension => extensions,
  };
  List<String> get toolNames =>
      tools['mode'] == 'only' ? tools['names'] as List<String> : const [];
  bool get instructionsTooLong {
    const limit = 64 * 1024;
    // A UTF-16 code unit costs at most three UTF-8 bytes, including a lone
    // surrogate. Only ambiguous lengths need the exact encoded byte count.
    final length = supplementaryInstructions.length;
    if (length <= limit ~/ 3) return false;
    if (length > limit) return true;
    return utf8.encode(supplementaryInstructions).length > limit;
  }

  NodeResourceSelection edit({
    List<String>? packageInstructions,
    String? toolMode,
    List<String>? toolNames,
    String? supplementaryInstructions,
  }) => NodeResourceSelection._(
    mainPackage,
    packageInstructions == null
        ? this.packageInstructions
        : List.unmodifiable(packageInstructions),
    skills,
    extensions,
    toolMode == null && toolNames == null
        ? tools
        : Map.unmodifiable({
            'mode': toolMode ?? 'only',
            if ((toolMode ?? 'only') == 'only')
              'names': List<String>.unmodifiable(toolNames ?? this.toolNames),
          }),
    supplementaryInstructions ?? this.supplementaryInstructions,
  );

  NodeResourceSelection choose(
    ResourceKind kind,
    String ref,
    NodeResourceSelection saved,
  ) {
    List<String> toggle(List<String> refs) => List.unmodifiable(
      refs.contains(ref) ? refs.where((item) => item != ref) : [...refs, ref],
    );
    return NodeResourceSelection._(
      kind == ResourceKind.package ? ref : mainPackage,
      kind != ResourceKind.package || ref == mainPackage
          ? packageInstructions
          : ref == saved.mainPackage
          ? saved.packageInstructions
          : const [],
      kind == ResourceKind.skill ? toggle(skills) : skills,
      kind == ResourceKind.extension ? toggle(extensions) : extensions,
      tools,
      supplementaryInstructions,
    );
  }
}

class _ResourceState {
  _ResourceState(
    this.revision,
    this.saved,
    this.diagnostic, {
    this.readiness,
    this.operations = const [],
    this.registeredTools,
  });
  final int revision;
  final NodeResourceSelection? saved;
  final String? readiness, diagnostic;
  final List<Json> operations;
  final List<String>? registeredTools;
  String? get supersedes =>
      operations.isNotEmpty && operations.last['status'] == 'blocked'
      ? _string(operations.last['operationId'])
      : null;

  factory _ResourceState.parse(Json data, bool session) {
    final diagnostic = _optionalString(data['diagnostic']);
    if (!session) {
      if (!data.containsKey('selection')) throw const FormatException();
      final selection = data['selection'];
      return _ResourceState(
        _integer(data['revision']),
        selection == null
            ? NodeResourceSelection.empty
            : NodeResourceSelection._parse(_object(selection), desired: false),
        diagnostic,
      );
    }
    final readiness = _string(data['readiness']);
    if (!data.containsKey('configuration') ||
        !const {
          'legacy',
          'verified',
          'closed',
          'applying',
          'blocked',
          'unknown',
        }.contains(readiness)) {
      throw const FormatException();
    }
    final configuration = data['configuration'];
    final desired = configuration == null
        ? null
        : _object(_object(configuration)['desired']);
    final operations = _array(data['operations'], (value) {
      final op = _object(value);
      _string(op['operationId']);
      _integer(op['expectedRevision']);
      if (!const {
        'pending',
        'applied',
        'blocked',
        'superseded',
      }.contains(op['status'])) {
        throw const FormatException();
      }
      return op;
    });
    final actual = data['actual'];
    final tools = actual is Json ? actual['registeredTools'] : null;
    return _ResourceState(
      configuration == null ? 0 : _integer(_object(configuration)['revision']),
      desired == null
          ? NodeResourceSelection.empty
          : desired['supplementaryInstructions'] == null
          ? null
          : NodeResourceSelection._parse(desired, desired: true),
      diagnostic,
      readiness: readiness,
      operations: operations,
      registeredTools:
          tools is List &&
              tools.every((tool) => tool is String && tool.trim().isNotEmpty)
          ? List.unmodifiable(tools.cast<String>().toSet())
          : null,
    );
  }
}

class NodeResourceConfiguration {
  NodeResourceConfiguration._(
    this._node,
    this.projectId,
    this.sessionId,
    this.resources,
    this._state,
    this._session,
  );
  final WorkNode _node;
  final String projectId;
  final String? sessionId;
  final List<NodeResource> resources;
  final SessionSummary? _session;
  final _ResourceState _state;
  int get revision => _state.revision;
  NodeResourceSelection? get saved => _state.saved;
  String? get diagnostic => _state.diagnostic;
  List<String>? get registeredTools => _state.registeredTools;
  List<String> instructionOptions(String mainPackage) =>
      resources
          .where(
            (r) => r.kind == ResourceKind.package && r.reference == mainPackage,
          )
          .firstOrNull
          ?.instructionOptions ??
      const [];
  String? get readiness => _state.readiness;
  bool get applying => readiness == 'applying';
  bool get busySession => _session != null && !_inactive(_session);
  Json? get _pending => _node._resourceIntents[(projectId, sessionId)];
  NodeResourceSelection? get unconfirmed => _pending == null
      ? null
      : NodeResourceSelection._parse(
          _object(_pending!['target']),
          desired: false,
        );

  // Discovery supplies an immutable snapshot. Reuse its availability index
  // for form validation and saved references that are missing from the list.
  late final _available = {
    for (final r in resources)
      if (r.available) (r.kind, r.reference),
  };
  bool isAvailable(ResourceKind kind, String reference) =>
      _available.contains((kind, reference));

  bool canApply(NodeResourceSelection selection) {
    if (busySession || applying || saved == null || selection.sameAs(saved!)) {
      return false;
    }
    // A retry replays the exact stored intent, even if discovery has changed.
    if (_pending != null) return selection.sameAs(unconfirmed!);
    if (selection.instructionsTooLong) return false;
    if (selection.tools['mode'] == 'only') {
      final allowed = {...?registeredTools, ...saved!.toolNames};
      if (selection.toolNames.isEmpty ||
          !selection.toolNames.every(allowed.contains)) {
        return false;
      }
    } else if (!const {'none', 'default'}.contains(selection.tools['mode'])) {
      return false;
    }
    final allowedPaths = {
      ...instructionOptions(selection.mainPackage),
      if (selection.mainPackage == saved!.mainPackage)
        ...saved!.packageInstructions,
    };
    if (!selection.packageInstructions.every(allowedPaths.contains)) {
      return false;
    }
    if (sessionId == null && selection.sameAs(NodeResourceSelection.empty)) {
      return true;
    }
    if (selection.mainPackage.isEmpty) return false;
    return ResourceKind.values.every(
      (kind) => selection.selected(kind).every((ref) => isAvailable(kind, ref)),
    );
  }
}

extension WorkNodeResourceConfiguration on WorkNode {
  Future<NodeResourceConfiguration> resourceConfiguration(
    String projectId, {
    String? sessionId,
  }) async {
    final path = _projectPath(projectId, 'native-resources');
    final session = sessionId == null
        ? null
        : await _resourceSession(projectId, sessionId);
    final resources = await _request(
      'GET',
      path,
      decode: (v) =>
          _array(_object(v)['resources'], (v) => NodeResource._(_object(v))),
    );
    final state = await _readResourceState(projectId, sessionId);
    final key = (projectId, sessionId);
    final pending = _resourceIntents[key];
    if (pending != null &&
        !_resourceWrites.contains(key) &&
        (state.revision != pending['expectedRevision'] ||
            state.operations.any(
              (op) =>
                  op['operationId'] == pending['operationId'] &&
                  op['status'] != 'pending',
            ))) {
      _resourceIntents.remove(key);
    }
    return NodeResourceConfiguration._(
      this,
      projectId,
      sessionId,
      resources,
      state,
      session,
    );
  }

  Future<SessionSummary> _resourceSession(
    String projectId,
    String sessionId,
  ) async {
    if (!_validBranchSessionId(sessionId) || sessionId.contains('\\')) {
      throw const NodeException('Invalid session ID.');
    }
    final session = await getSession(sessionId);
    if (session.projectId != projectId || session.archived) {
      throw const NodeException(
        'Session no longer belongs to the active project.',
      );
    }
    return session;
  }

  List<String> _resourcePath(String projectId, String? sessionId) =>
      sessionId == null
      ? _projectPath(projectId, 'native-resource-config')
      : _session(sessionId, 'resources');
  Future<_ResourceState> _readResourceState(
    String projectId,
    String? sessionId,
  ) => _request(
    'GET',
    _resourcePath(projectId, sessionId),
    decode: (v) => _ResourceState.parse(_object(v), sessionId != null),
  );

  Future<void> applyResourceConfiguration(
    NodeResourceConfiguration baseline,
    NodeResourceSelection selection, {
    bool Function()? isCurrent,
  }) async {
    final project = baseline.projectId, session = baseline.sessionId;
    final key = (project, session);
    if (!identical(baseline._node, this) ||
        !baseline.canApply(selection) ||
        !_resourceWrites.add(key)) {
      throw const NodeException(
        'Reload the resource configuration before applying.',
      );
    }
    try {
      if (session != null &&
          !_inactive(await _resourceSession(project, session))) {
        throw const NodeException('Wait until the conversation is idle.');
      }
      if (isCurrent?.call() == false) {
        throw const NodeException('Resource changes cancelled.');
      }
      final path = _resourcePath(project, session);
      final random = Random.secure();
      final request =
          _resourceIntents[key] ??
          {
            'expectedRevision': baseline.revision,
            'operationId':
                'mobile-${base64Url.encode(List.generate(18, (_) => random.nextInt(256)))}',
            'target': selection._json,
            'supersedesOperationId': ?baseline._state.supersedes,
          };
      _resourceIntents[key] = request;
      var appliedReceipt = false;
      try {
        appliedReceipt = await _request(
          'POST',
          path,
          body: request,
          mutation: true,
          isCurrent: isCurrent,
          decode: (value) {
            final op = _object(value);
            if (op['operationId'] != request['operationId'] ||
                op['expectedRevision'] != baseline.revision ||
                !const {
                  'applied',
                  'pending',
                  'blocked',
                  'superseded',
                }.contains(op['status'])) {
              throw const FormatException();
            }
            return op['status'] == 'applied' &&
                op['resultRevision'] == baseline.revision + 1;
          },
        );
      } on NodeException catch (e) {
        if (!e.outcomeUnknown &&
            !e.authorizationLost &&
            !(e.status != null && e.status! >= 300 && e.status! < 400)) {
          _resourceIntents.remove(key);
          rethrow;
        }
        if (e.authorizationLost) rethrow;
      }
      final observed = await _readResourceState(project, session);
      final matching = observed.operations.where(
        (op) => op['operationId'] == request['operationId'],
      );
      if (observed.revision != baseline.revision ||
          matching.any((op) => op['status'] != 'pending')) {
        _resourceIntents.remove(key);
      }
      if (observed.revision != baseline.revision + 1 ||
          observed.saved?.sameAs(selection) != true ||
          (session == null
              ? !appliedReceipt
              : !matching.any(
                  (op) =>
                      op['status'] == 'applied' &&
                      op['expectedRevision'] == baseline.revision &&
                      op['resultRevision'] == observed.revision,
                ))) {
        throw const NodeException(
          'The node has not confirmed these resource changes. Reload to check the saved selection.',
          outcomeUnknown: true,
        );
      }
    } finally {
      _resourceWrites.remove(key);
    }
  }
}
