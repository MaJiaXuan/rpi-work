part of 'work_node.dart';

final class _Bridge {
  const _Bridge(this.url, this.channel);
  final Uri url;
  final String channel;

  factory _Bridge.parse(Object? value) {
    final data = _object(value);
    final channel = _string(data['channel']);
    final text = _string(data['url']);
    final url = Uri.parse(text);
    final testLoopback =
        !Platform.isAndroid &&
        !Platform.isIOS &&
        Platform.environment.containsKey('FLUTTER_TEST') &&
        url.scheme == 'ws' &&
        (url.host == '127.0.0.1' || url.host == '::1');
    if (data.length != 2 ||
        !_secretPattern.hasMatch(channel) ||
        (url.scheme != 'wss' && !testLoopback) ||
        !url.hasAuthority ||
        url.host.isEmpty ||
        url.hasFragment ||
        url.authority.contains('@') ||
        text.contains(RegExp(r'[\s\\\x00-\x1f\x7f]')) ||
        url.toString() != text ||
        url.port > 65535) {
      throw const FormatException();
    }
    return _Bridge(url, channel);
  }

  Json toJson() => {'url': '$url', 'channel': channel};
}

/// Transport-scoped loopback listener. Each inner TLS socket gets a separate
/// outer WebSocket. The bridge never sees a node cookie or an unencrypted RPC.
final class _BridgeForward {
  _BridgeForward(this.config);
  final _Bridge config;
  final _connections = <_BridgeConnection>{};
  int _generation = 0;
  Future<int?>? _opening;
  ServerSocket? _listener;
  HttpClient? _fallback;
  bool _closed = false;

  late final route = ForwardRoute(
    'bridge',
    _open,
    identity: this,
    discard: _discard,
  );

  Future<int?> _open() => _opening ??= _bind(_generation);

  Future<int?> _bind(int generation) async {
    final server = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    if (_closed || generation != _generation) {
      await server.close();
      return null;
    }
    _listener = server;
    server.listen(
      (local) {
        if (_closed || _listener != server) {
          local.destroy();
          return;
        }
        final connection = _BridgeConnection(local);
        _connections.add(connection);
        unawaited(
          connection
              .run(config)
              .whenComplete(() => _connections.remove(connection)),
        );
      },
      onError: (Object _) {
        if (_listener == server) _discard();
      },
    );
    return server.port;
  }

  // Without the optional native scheduler pinnedNodeClient only dials its
  // origin. Dial the local route with the same pin, retaining the HTTP Host.
  Future<HttpClientRequest> openPinned(
    String method,
    Uri url,
    String pin,
    NodeDialGroup group,
    void Function(String) connected,
  ) async {
    final port = await route.open();
    if (port == null || _closed) throw const SocketException('Bridge closed.');
    final local = url.replace(
      host: InternetAddress.loopbackIPv4.address,
      port: port,
    );
    final client = _fallback ??=
        pinnedNodeClient(
            local,
            pin,
            group: group,
            directTimeout: _timeout,
            onConnected: (_) => connected(route.name),
          )
          ..findProxy = ((_) => 'DIRECT')
          ..connectionTimeout = _timeout;
    final request = await client.openUrl(method, local);
    request.headers.set(HttpHeaders.hostHeader, url.authority);
    return request;
  }

  void _discard() {
    _generation++;
    for (final connection in _connections.toList()) {
      if (!connection.ready) connection.close();
    }
    _opening = null;
    _listener?.close().ignore();
    _listener = null;
    _fallback?.close(force: true);
    _fallback = null;
  }

  void close() {
    _closed = true;
    _discard();
    for (final connection in _connections.toList()) {
      connection.close();
    }
  }
}

final class _BridgeConnection {
  _BridgeConnection(this.local);
  final Socket local;
  final _client = HttpClient()..findProxy = (_) => 'DIRECT';
  Socket? _raw;
  bool ready = false;
  bool _closed = false;

  Future<void> run(_Bridge config) async {
    final timer = Timer(_timeout, close);
    try {
      final custom = Platform.isAndroid || Platform.isIOS
          ? await const SignalingServerStore().load()
          : null;
      if (_closed) return;
      final endpoint = custom?.endpoint ?? config.url;
      final url = endpoint.replace(
        scheme: endpoint.scheme == 'wss' ? 'https' : 'http',
      );
      final request = await _client.getUrl(url);
      final key = _prepareUpgrade(request);
      final authorization = custom == null
          ? RelayAccess.packaged.authorization(endpoint)
          : custom.authorization(endpoint);
      if (authorization != null) {
        request.headers.set(HttpHeaders.authorizationHeader, authorization);
      }
      final response = await request.close();
      if (response.statusCode != HttpStatus.switchingProtocols) return;
      final raw = _raw = await response.detachSocket();
      if (_closed) {
        raw.destroy();
        return;
      }
      final web = _finishUpgrade(raw, response, key);
      web.done.ignore();
      web.add('join ${config.channel}');
      await for (final message in web) {
        if (!ready) {
          if (message != 'ready') break;
          timer.cancel();
          ready = true;
          unawaited(
            web
                .addStream(local)
                .then((_) => close(), onError: (Object _) => close()),
          );
        } else if (message is List<int>) {
          local.add(message);
          await local.flush();
        } else {
          break;
        }
      }
    } on Exception {
      // The inner dial handles connection failures. Never propagate bridge URLs.
    } on StateError {
      // A route can be cancelled while the upgrade is in flight.
    } finally {
      timer.cancel();
      close();
    }
  }

  void close() {
    if (_closed) return;
    _closed = true;
    local.destroy();
    _client.close(force: true);
    _raw?.destroy();
  }
}
