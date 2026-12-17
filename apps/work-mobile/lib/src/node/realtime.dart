part of 'work_node.dart';

const _realtimeVersion = 1;
const _realtimePath = '/api/v1/realtime';
const _realtimeProtocol = 'rpi-work.realtime.v1';
const _maxRealtimeBytes = 2 * 1024 * 1024;
const _maxRealtimeEvents = 256;
const _resyncRequired = TransportFailure(
  'Live events require a fresh session snapshot.',
  LinkFailure.protocol,
);
const _realtimeDisconnected = NodeException(
  'The live connection to the node ended.',
);

// Only an acknowledged subscription on the same authenticated transport can
// be resumed. A fresh protocol pong distinguishes it from a half-open socket.
class _LiveProbe {
  _LiveProbe(this.node, this.session, this.socket, this.heartbeat);
  final WorkNode node;
  final String session;
  final WebSocket socket;
  final P2pHeartbeat? heartbeat;
  Completer<bool>? _reply;
  int _serial = 0;
  String get _id => 'resume-$_serial';

  int _latencySerial = 0;
  ({Completer<Duration?> result, Stopwatch elapsed})? _latency;
  String get _latencyId => 'latency-$_latencySerial';

  Future<Duration?> measureLatency() async {
    if (parked || socket.readyState != WebSocket.open) return null;
    if (_latency case final pending?) return pending.result.future;
    final result = Completer<Duration?>();
    _latency = (result: result, elapsed: Stopwatch()..start());
    _latencySerial++;
    try {
      socket.add(
        jsonEncode({
          'type': 'ping',
          'version': _realtimeVersion,
          'requestId': _latencyId,
        }),
      );
      return await result.future.timeout(
        const Duration(seconds: 4),
        onTimeout: () => null,
      );
    } on StateError {
      return null;
    } on IOException {
      return null;
    } finally {
      if (identical(_latency?.result, result)) _finishLatency();
    }
  }

  bool acceptLatency(Object? id) {
    if (id is! String || !id.startsWith('latency-')) return false;
    final serial = int.tryParse(id.substring(8));
    if (serial == null ||
        serial < 1 ||
        serial > _latencySerial ||
        id != 'latency-$serial') {
      return false;
    }
    if (id == _latencyId) _finishLatency(_latency?.elapsed.elapsed);
    // A delayed measurement must not be treated as a broken event stream.
    return true;
  }

  void _finishLatency([Duration? elapsed]) {
    final pending = _latency;
    _latency = null;
    pending?.result.complete(elapsed);
  }

  // Pausing the socket subscription would also stop Dart replying to the
  // server's WebSocket pings. Hold only validated conversation events instead.
  List<WireEvent>? _buffer;
  int _bufferBytes = 0;
  bool _verified = false;
  bool get parked => _buffer != null;

  bool pause() {
    if (!node.usesAppTls ||
        node._closed ||
        !node._sockets.containsKey(socket) ||
        !node._confirmed ||
        node._writes != 0 ||
        node._reconnecting != null ||
        socket.readyState != WebSocket.open ||
        parked ||
        _reply != null) {
      return false;
    }
    _verified = false;
    _buffer = [];
    _bufferBytes = 0;
    _finishLatency();
    socket.pingInterval = null;
    heartbeat?.pause();
    return true;
  }

  void hold(List<WireEvent> events, int bytes) {
    _bufferBytes += bytes;
    if (_bufferBytes > 2 * _maxRealtimeBytes ||
        _buffer!.length + events.length > 1024) {
      // Let a fresh subscription replay from the last applied cursor.
      throw _resyncRequired;
    }
    _buffer!.addAll(events);
  }

  List<WireEvent>? drain() {
    if (!_verified || socket.readyState != WebSocket.open) return null;
    final events = _buffer;
    _buffer = null;
    return events;
  }

  Future<bool> check() async {
    if (socket.readyState != WebSocket.open) return false;
    final reply = _reply = Completer<bool>();
    _serial++;
    try {
      socket.add(
        jsonEncode({
          'type': 'ping',
          'version': _realtimeVersion,
          'requestId': _id,
        }),
      );
      return await reply.future.timeout(
        const Duration(seconds: 2),
        onTimeout: () => false,
      );
    } on StateError {
      return false;
    } on IOException {
      return false;
    } finally {
      _reply = null;
    }
  }

  bool accept(Object? id) {
    if (_reply == null || _reply!.isCompleted || id != _id) return false;
    _verified = true;
    final interval = node.recovery.heartbeat;
    if (heartbeat == null) {
      socket.pingInterval = interval;
    } else {
      heartbeat!.start(interval);
    }
    finish(true);
    return true;
  }

  void finish(bool ok) {
    final reply = _reply;
    if (reply != null && !reply.isCompleted) reply.complete(ok);
  }
}

enum _SubscriptionPhase { hello, confirmation, events }

Stream<WireEvent> _events(
  WorkNode node,
  String sessionId,
  int afterSeq,
  void Function()? onSubscribed,
) async* {
  if (!_validRealtimeId(sessionId) || afterSeq < 0) {
    throw const NodeException('Invalid live subscription.');
  }
  final revision = node.recovery.revision;
  final discovery = await node._request(
    'GET',
    ['transports'],
    timeout: const Duration(seconds: 6),
    decode: (value) {
      final json = _object(value);
      if (json['path'] != _realtimePath ||
          json['subprotocol'] != _realtimeProtocol) {
        throw const FormatException();
      }
      return _realtimeIdentity(node, json);
    },
  );
  if (revision != node.recovery.revision) throw _realtimeDisconnected;
  final (socket, responded) = await _upgradeRealtime(node);
  if (node._closed || revision != node.recovery.revision) {
    unawaited(_closeSocket(socket));
    throw _realtimeDisconnected;
  }
  final heartbeat = responded == null
      ? null
      : P2pHeartbeat((id) {
          if (socket.readyState == WebSocket.open) {
            socket.add(
              jsonEncode({
                'type': 'ping',
                'version': _realtimeVersion,
                'requestId': id,
              }),
            );
          }
        });
  final probe = _LiveProbe(node, sessionId, socket, heartbeat);
  final transport = node._transport;
  node._sockets[socket] = heartbeat;
  try {
    if (heartbeat == null) socket.pingInterval = node.recovery.heartbeat;
    const requestId = 'subscribe';
    const subscriptionId = 'session-events';
    var phase = _SubscriptionPhase.hello;
    var cursor = afterSeq;
    final messages = heartbeat == null
        ? socket
        : socket.timeout(
            p2pSilence,
            onTimeout: (sink) {
              // Client protocol heartbeats are off while parked. The server
              // still checks its own WebSocket control pings independently.
              if (probe.parked) return;
              sink.addError(
                const TransportFailure(
                  'The node did not respond in time.',
                  LinkFailure.timeout,
                ),
              );
              sink.close();
            },
          );
    yield* messages
        .timeout(
          const Duration(seconds: 6),
          onTimeout: (sink) {
            if (phase != _SubscriptionPhase.events) {
              sink.addError(
                const TransportFailure(
                  'The node did not confirm the live subscription in time.',
                  LinkFailure.timeout,
                ),
              );
              sink.close();
            }
          },
        )
        .transform(
          StreamTransformer<dynamic, WireEvent>.fromHandlers(
            handleData: (message, sink) {
              if (transport != node._transport ||
                  (revision != node.recovery.revision &&
                      node.recovery._liveProbe != probe)) {
                sink.addError(_realtimeDisconnected);
                sink.close();
                return;
              }
              try {
                if (message is! String) throw const FormatException();
                final bytes = utf8.encode(message).length;
                if (bytes > _maxRealtimeBytes) {
                  throw const FormatException();
                }
                final frame = _object(jsonDecode(message));
                if (_integer(frame['version']) != _realtimeVersion) {
                  throw const FormatException();
                }
                final type = frame['type'];
                if (type == 'error') {
                  final responseTo = frame['requestId'];
                  if (responseTo != null && responseTo != requestId) {
                    throw const FormatException();
                  }
                  final error = _object(frame['error']);
                  if (error['code'] != 'accessDenied') throw _resyncRequired;
                  throw NodeException(
                    'The node rejected the live subscription.',
                    status: 403,
                  );
                }
                if (phase == _SubscriptionPhase.hello) {
                  if (type != 'hello') throw const FormatException();
                  final hello = _object(frame['hello']);
                  if (_realtimeIdentity(node, hello) != discovery ||
                      !_validRealtimeId(_string(hello['connectionId']))) {
                    throw const FormatException();
                  }
                  socket.add(
                    jsonEncode({
                      'type': 'subscribe',
                      'version': _realtimeVersion,
                      'requestId': requestId,
                      'sessionId': sessionId,
                      'subscriptionId': subscriptionId,
                      'afterSeq': afterSeq,
                    }),
                  );
                  phase = _SubscriptionPhase.confirmation;
                  return;
                }
                if (phase == _SubscriptionPhase.events &&
                    type == 'pong' &&
                    probe.acceptLatency(frame['requestId'])) {
                  return;
                }
                if (phase == _SubscriptionPhase.events &&
                    type == 'pong' &&
                    (probe.accept(frame['requestId']) ||
                        heartbeat?.accept(frame['requestId']) == true)) {
                  responded?.call();
                  return;
                }
                if (frame['sessionId'] != sessionId ||
                    frame['subscriptionId'] != subscriptionId) {
                  throw const FormatException();
                }
                if (phase == _SubscriptionPhase.confirmation) {
                  if (type != 'subscribed' || frame['requestId'] != requestId) {
                    throw const FormatException();
                  }
                  phase = _SubscriptionPhase.events;
                  responded?.call();
                  heartbeat?.start(node.recovery.heartbeat);
                  node.recovery.ownerEpoch = discovery.ownerEpoch;
                  node.recovery._liveProbe = probe;
                  onSubscribed?.call();
                  return;
                }
                final batch = frame['events'];
                if (type != 'events' ||
                    batch is! List<Object?> ||
                    batch.isEmpty ||
                    batch.length > _maxRealtimeEvents) {
                  throw const FormatException();
                }
                final events = <WireEvent>[];
                for (final item in batch) {
                  final event = WireEvent._fromJson(_object(item));
                  if (!_validRealtimeId(event.type)) {
                    throw const FormatException();
                  }
                  if (event.type == 'resync_required') throw _resyncRequired;
                  final seq = event.seq;
                  if (seq != null) {
                    if (seq <= cursor) continue;
                    if (seq - cursor != 1) throw _resyncRequired;
                    cursor = seq;
                  }
                  events.add(event);
                }
                responded?.call();
                if (probe.parked) {
                  probe.hold(events, bytes);
                  return;
                }
                for (final event in events) {
                  sink.add(event);
                }
              } on FormatException {
                sink.addError(const NodeException(_invalidResponse));
                sink.close();
              } on NodeException catch (error) {
                sink.addError(error);
                sink.close();
              } on StateError {
                sink.addError(_realtimeDisconnected);
                sink.close();
              }
            },
            handleError: (error, _, sink) {
              sink.addError(
                error is NodeException ? error : _realtimeDisconnected,
              );
              sink.close();
            },
            handleDone: (sink) {
              if (!node._closed) {
                // Let recovery establish a fresh device session before resubscribing.
                if (node._device != null &&
                    socket.closeCode == 1008 &&
                    socket.closeReason == 'authorization ended') {
                  node._confirmed = false;
                  sink.addError(_realtimeDisconnected);
                  sink.close();
                  return;
                }
                final error = switch (socket.closeCode) {
                  1008 when socket.closeReason == 'authorization ended' =>
                    const NodeException(
                      'Node authorization has ended.',
                      status: 403,
                    ),
                  1013 => _resyncRequired,
                  _ => _realtimeDisconnected,
                };
                sink.addError(error);
              }
              sink.close();
            },
          ),
        );
  } finally {
    if (node.recovery._liveProbe == probe) node.recovery._liveProbe = null;
    probe.finish(false);
    probe._finishLatency();
    node._sockets.remove(socket)?.stop();
    await _closeSocket(socket);
  }
}

({String ownerEpoch, bool commandQueries}) _realtimeIdentity(
  WorkNode node,
  Json json,
) {
  if (_integer(json['version']) != _realtimeVersion ||
      json['nodeId'] != node.nodeId) {
    throw const FormatException();
  }
  final ownerEpoch = _string(json['ownerEpoch']);
  final capabilities = _object(json['capabilities']);
  if (!_validRealtimeId(ownerEpoch) ||
      capabilities['jsonText'] != true ||
      capabilities['binary'] != false ||
      _integer(capabilities['maxMessageBytes']) != _maxRealtimeBytes ||
      _integer(capabilities['maxEventsPerFrame']) != _maxRealtimeEvents) {
    throw const FormatException();
  }
  final commandQueries = capabilities.containsKey('commandQueries')
      ? _boolean(capabilities['commandQueries'])
      : false;
  return (ownerEpoch: ownerEpoch, commandQueries: commandQueries);
}

String _prepareUpgrade(HttpClientRequest request, {String? protocol}) {
  final random = Random.secure();
  final key = base64Encode(List.generate(16, (_) => random.nextInt(256)));
  request
    ..followRedirects = false
    ..headers.set(HttpHeaders.connectionHeader, 'Upgrade')
    ..headers.set(HttpHeaders.upgradeHeader, 'websocket')
    ..headers.set('Sec-WebSocket-Key', key)
    ..headers.set('Sec-WebSocket-Version', '13');
  if (protocol != null) request.headers.set('Sec-WebSocket-Protocol', protocol);
  return key;
}

WebSocket _finishUpgrade(
  Socket raw,
  HttpClientResponse response,
  String key, {
  String? protocol,
}) {
  final accept = base64Encode(
    sha1
        .convert(ascii.encode('${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11'))
        .bytes,
  );
  if (response.headers.value(HttpHeaders.upgradeHeader)?.toLowerCase() !=
          'websocket' ||
      !(response.headers[HttpHeaders.connectionHeader] ?? const <String>[])
          .expand((value) => value.split(','))
          .any((value) => value.trim().toLowerCase() == 'upgrade') ||
      response.headers.value('Sec-WebSocket-Accept') != accept ||
      response.headers.value('Sec-WebSocket-Protocol') != protocol ||
      response.headers['Sec-WebSocket-Extensions'] != null) {
    throw const FormatException();
  }
  return WebSocket.fromUpgradedSocket(
    raw,
    protocol: protocol,
    serverSide: false,
    compression: CompressionOptions.compressionOff,
    maxPayloadLength: _maxRealtimeBytes,
  );
}

Future<(WebSocket, void Function()?)> _upgradeRealtime(
  WorkNode node, {
  bool recoverCookie = true,
}) async {
  // WebSocket.connect follows HTTP redirects. Disable them before attaching the cookie.
  HttpClientRequest? pending;
  Socket? detached;
  try {
    const deadline = Duration(seconds: 6);
    final request = await node._openRequest(
      'GET',
      node._url(['realtime']),
      timeout: deadline,
    );
    pending = request;
    final cookie = node._sessionCookie();
    request.headers.set(HttpHeaders.cookieHeader, cookie);
    request.headers.set('x-rpi-web', '1');
    final key = _prepareUpgrade(request, protocol: _realtimeProtocol);
    final response = await request.close().timeout(deadline);
    if (response.statusCode != HttpStatus.switchingProtocols) {
      unawaited(response.drain<void>().catchError((Object _) {}));
      if (response.statusCode == 401 && node._device != null && recoverCookie) {
        await node._recoverCookie(cookie);
        return await _upgradeRealtime(node, recoverCookie: false);
      }
      throw _httpError(response.statusCode);
    }
    final responded = node.recovery.p2p.responder(response.connectionInfo);
    final raw = await response.detachSocket().timeout(deadline);
    detached = raw;
    final socket = _finishUpgrade(
      raw,
      response,
      key,
      protocol: _realtimeProtocol,
    );
    detached = null;
    return (socket, responded);
  } on NodeException {
    rethrow;
  } on TimeoutException {
    pending?.abort();
    throw const TransportFailure(
      'The node did not open the live connection in time.',
      LinkFailure.timeout,
    );
  } on FormatException {
    throw const NodeException(_invalidResponse);
  } on HandshakeException {
    throw const NodeCertificateException(
      'The node certificate could not be verified.',
    );
  } on IOException {
    throw const TransportFailure(
      'The live connection to the node failed.',
      LinkFailure.stream,
    );
  } finally {
    detached?.destroy();
  }
}

Future<void> _closeSocket(WebSocket socket) async {
  try {
    socket.pingInterval = null;
    await socket
        .close(WebSocketStatus.normalClosure)
        .timeout(const Duration(seconds: 2));
  } on Exception {
    // A failed connection can already be closing.
  }
}
