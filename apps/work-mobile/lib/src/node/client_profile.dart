part of 'work_node.dart';

const _appSystemPrompt =
    'This turn was started in WorkrPi App. Use app-docs for the mobile '
    'interface and app-tools for the current App context. Use the existing '
    'workspace tools for project work. Give verified project files as '
    'project-relative Markdown links with optional #L line anchors. The user '
    'opens links by tapping them.';

class _AppClientProfile {
  _AppClientProfile(this.node, this.session);
  final WorkNode node;
  final String session;
  final credentials = <String, Object?>{
    'clientProfile': _randomHex(16),
    'clientProfileToken': _randomHex(32),
  };
  Timer? _timer;
  Future<bool>? _registering;
  bool _closed = false;
  bool _polling = false;
  int _generation = 0;
  int? _registeredTransport;

  static String _randomHex(int bytes) {
    final random = Random.secure();
    return List.generate(
      bytes,
      (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
    ).join();
  }

  Future<Json> _rpc(String command, [Json fields = const {}]) => node._request(
    'POST',
    _session(session, 'commands'),
    timeout: const Duration(seconds: 5),
    body: {'type': command, ...credentials, ...fields},
    decode: (value) {
      final reply = _object(value);
      if (reply['command'] != command || reply['success'] != true) {
        throw const NodeException('App tool connection unavailable.');
      }
      return _object(reply['data']);
    },
  );

  Future<bool> _register() {
    final transport = node._transport;
    if (_registeredTransport == transport) return Future.value(true);
    return _registering ??=
        _rpc('register_client_profile', {
              'appendSystemPrompt': _appSystemPrompt,
              'tools': [
                {
                  'name': 'app-docs',
                  'description': 'Read the WorkrPi App guide in English or Simplified Chinese.',
                  'inputSchema': {
                    'type': 'object',
                    'properties': {
                      'language': {
                        'type': 'string',
                        'enum': ['en', 'zh-CN'],
                      },
                    },
                    'additionalProperties': false,
                  },
                },
                {
                  'name': 'app-tools',
                  'description': 'Read the current WorkrPi App session and supported UI features.',
                  'inputSchema': {
                    'type': 'object',
                    'properties': {
                      'action': {
                        'type': 'string',
                        'enum': ['context'],
                      },
                    },
                    'required': ['action'],
                    'additionalProperties': false,
                  },
                },
              ],
            })
            .then((reply) async {
              if (reply['registered'] != true || node._transport != transport) {
                return false;
              }
              if (_timer != null) await _rpc('poll_client_tool');
              _registeredTransport = transport;
              return true;
            })
            .whenComplete(() => _registering = null);
  }

  Future<Json?> forSubmission() async {
    final generation = _generation;
    try {
      if (!_closed && await _register() && generation == _generation) {
        return credentials;
      }
    } on NodeException catch (error) {
      if (error.authorizationLost) rethrow;
    }
    return null;
  }

  void resume() {
    if (_closed || _timer != null) return;
    _timer = Timer.periodic(
      const Duration(seconds: 2),
      (_) => unawaited(_poll()),
    );
    unawaited(_poll());
  }

  void pause() {
    _generation++;
    _timer?.cancel();
    _timer = null;
  }

  void close() {
    _closed = true;
    pause();
  }

  Future<void> _poll() async {
    if (_polling || _closed || _timer == null || !node.recovery.available) {
      return;
    }
    _polling = true;
    final generation = _generation;
    try {
      final response = await _rpc('poll_client_tool');
      if (_generation != generation) return;
      if (response['registered'] == false) {
        _registeredTransport = null;
        await _register();
        return;
      }
      if (response['request'] case final Json request) {
        final id = _string(request['requestId']);
        final args = _object(request['arguments']);
        String text;
        var isError = false;
        switch (request['toolName']) {
          case 'app-docs':
            text = args['language'] == 'zh-CN' ? _appDocsZh : _appDocsEn;
          case 'app-tools' when args['action'] == 'context':
            final current = await node.getSession(session);
            text = jsonEncode({
              'sessionId': current.id,
              'projectId': current.projectId,
              'features': [
                'markdownPreview',
                'sourceLineLinks',
                'sameFolderFileNavigation',
                'sessionLinks',
              ],
            });
          default:
            text = 'This App action is unavailable.';
            isError = true;
        }
        if (_generation != generation) return;
        await _rpc('complete_client_tool', {
          'requestId': id,
          'result': {
            'content': [
              {'type': 'text', 'text': text},
            ],
            if (isError) 'isError': true,
          },
        });
      }
    } on NodeException {
      // The native request has a bounded lifetime. Reconnect can restore polling.
    } finally {
      _polling = false;
    }
  }
}
