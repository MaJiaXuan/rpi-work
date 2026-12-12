part of 'work_node.dart';

List<String> _projectPath(String id, [String? action]) {
  if (!_validBranchSessionId(id) || id.contains('\\')) {
    throw const NodeException('Invalid project ID.');
  }
  return ['projects', id, ?action];
}

void _requireOk(Object? value) {
  if (_object(value)['ok'] != true) throw const FormatException();
}

Uri _webOrigin(String address, {bool requireHttps = false}) {
  final uri = Uri.parse(address);
  if (address != address.trim() ||
      (uri.scheme != 'https' && (requireHttps || uri.scheme != 'http'))) {
    throw const FormatException();
  }
  // Apply the pairing validator's host, authority and bare-origin checks to
  // HTTP LAN links too, retaining the Web listener's own scheme and port.
  _normalizeNodeOrigin(address.replaceFirst(RegExp(r'^http://'), 'https://'));
  return uri;
}

bool _inactive(SessionSummary session) =>
    const {'ready', 'idle', 'closed', 'offline'}.contains(session.status) &&
    (session.activity == null || session.activity == 'inactive') &&
    !session.pendingResume &&
    session.latestSettlement?['pendingResume'] != true;

extension _ManagementRequests on WorkNode {
  Future<void> _deleteCheckedSession(String id, String? projectId) async {
    if (!_validBranchSessionId(id) || id.contains('\\')) {
      throw const NodeException('Invalid session ID.');
    }
    final SessionSummary session;
    try {
      session = await getSession(id);
    } on NodeException catch (error) {
      if (error.status == 404) return;
      rethrow;
    }
    if (session.projectId != projectId || !_inactive(session)) {
      throw const NodeException(
        'Session changed, is active, or needs to resume.',
      );
    }
    try {
      await _request(
        'DELETE',
        _session(id),
        mutation: true,
        decode: _requireOk,
      );
    } on NodeException catch (error) {
      if (!error.outcomeUnknown && error.status != 404) rethrow;
      // The write may have committed. Only read the original record again.
      try {
        await getSession(id);
      } on NodeException catch (check) {
        if (check.status == 404) return;
        throw NodeException(
          check.message,
          status: check.status,
          outcomeUnknown: true,
        );
      }
      rethrow;
    }
  }

  Future<WorkProject> _renameCheckedProject(String id, String name) async {
    name = name.trim();
    if (name.isEmpty || _controlPattern.hasMatch(name)) {
      throw const NodeException(
        'Enter a nonempty project name without control characters.',
      );
    }
    return _request(
      'POST',
      _projectPath(id, 'rename'),
      mutation: true,
      body: {'name': name},
      decode: (value) {
        final project = WorkProject._fromJson(
          _object(_object(value)['project']),
        );
        if (project.id != id || project.name != name) {
          throw const FormatException();
        }
        return project;
      },
    );
  }

  Future<Uri?> _discoverSessionLink(String id) async {
    if (!_validBranchSessionId(id) || id.contains('\\')) {
      throw const NodeException('Invalid session ID.');
    }
    const capability = 'node.sharing.read';
    final catalog = await _request('GET', [
      'components',
    ], decode: (v) => _array(v, _object));
    for (final component in catalog) {
      final manifest = component['manifest'];
      final grants = component['grants'];
      final digest = component['sha256'];
      if (component['source'] != 'bundled' ||
          component['enabled'] != true ||
          grants is! List ||
          !grants.contains(capability) ||
          manifest is! Json ||
          manifest['id'] != 'rpi-http' ||
          digest is! String ||
          !_secretPattern.hasMatch(digest)) {
        continue;
      }
      final actions = manifest['actions'];
      final action = actions is Json ? actions['status'] : null;
      if (action is! Json ||
          action['capability'] != capability ||
          action['localOnly'] != false) {
        continue;
      }
      return _request(
        'POST',
        ['components', 'rpi-http', 'call'],
        body: {
          'action': 'status',
          'arguments': <String, Object?>{},
          'expectedSha256': digest,
        },
        decode: (value) {
          final status = _object(value);
          if (status['nodeId'] != nodeId) throw const FormatException();
          final web = status['web'];
          if (web is! Json ||
              web['enabled'] != true ||
              web['listening'] != true) {
            return null;
          }
          final public = status['webPublicUrl'];
          final configured = public == null
              ? ''
              : _string(_object(public)['configured']);
          // Attached Web may report its local listener separately from the
          // configured public origin. A pending restart keeps the old URL live.
          final useConfigured =
              configured.isNotEmpty &&
              _boolean(_object(public)['restartRequired']) == false;
          final address = useConfigured ? configured : _string(web['url']);
          if (address.isEmpty) return null;
          final origin = _webOrigin(address, requireHttps: useConfigured);
          return origin.replace(path: '/', queryParameters: {'session': id});
        },
      );
    }
    return null;
  }
}
