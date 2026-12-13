part of '../rpi_node.dart';

/// Includes a small allowance for aborting the final socket.
Duration? get pairedConnectionTimeout {
  final core = NodeNetwork.current;
  return core == null
      ? null
      : core.directTimeout + core.roamTimeout + const Duration(seconds: 1);
}

class ForwardRoute {
  const ForwardRoute(this.name, this.open, {this.discard, this.identity});
  final String name;
  // Never use a display label as the identity of a replaced endpoint.
  final Object? identity;
  Object get _key => identity ?? name;
  final Future<int?> Function() open;
  final void Function()? discard;
}

/// Cancels dial attempts that have not yet handed a socket to HttpClient.
final class NodeDialGroup {
  final _pending = <void Function()>{};
  bool _closed = false;

  void close() {
    _closed = true;
    for (final cancel in _pending.toList()) {
      cancel();
    }
    _pending.clear();
  }
}

/// Dials a paired node over LAN or an optional local TCP forward. The HTTP
/// authority, TLS identity and cookie origin are the same on either route.
HttpClient pinnedNodeClient(
  Uri origin,
  String pin, {
  Future<int?> Function()? relayPort,
  List<ForwardRoute> Function()? routes,
  void Function(String route)? onConnected,
  Duration? directTimeout,
  Duration? relayTimeout,
  Duration stagger = const Duration(milliseconds: 500),
  bool Function()? preferForward,
  NodeDialGroup? group,
  void Function(String route, Duration elapsed)? onTiming,
}) {
  // Share route selection across concurrent HTTP and WebSocket handshakes.
  Future<void> selecting = Future.value();
  Object? lastSuccess;
  final context = SecurityContext(withTrustedRoots: false);
  bool matchesPin(X509Certificate certificate) =>
      sha256.convert(certificate.der).toString() == pin;

  return HttpClient(context: context)
    ..connectionFactory = (uri, proxyHost, proxyPort) async {
      if (uri.origin != origin.origin ||
          proxyHost != null ||
          proxyPort != null) {
        throw const HandshakeException('Unexpected pairing endpoint.');
      }

      if (group?._closed == true) {
        throw const SocketException('Connection cancelled.');
      }
      var cancelled = false;
      var stopRelay = false;
      var stopDirect = false;
      void Function()? cancelAttempt;
      void Function()? cancelDirect;
      void checkCancelled({bool direct = false}) {
        if (cancelled || (direct ? stopDirect : stopRelay)) {
          throw const SocketException('Connection cancelled.');
        }
      }

      Future<SecureSocket> dial(
        Object host,
        int port,
        Duration? timeout,
        String route,
      ) async {
        final direct = route == 'direct';
        checkCancelled(direct: direct);
        // Closing a raw socket can leave the TLS future pending. Also wake the
        // caller directly so cancellation never has to wait for the deadline.
        final aborted = Completer<Never>();
        void Function()? close;
        var sawCertificate = false;
        void abort() {
          if (aborted.isCompleted) return;
          aborted.completeError(const SocketException('Connection cancelled.'));
          close?.call();
        }

        Future<SecureSocket> handshake() async {
          final task = await RawSocket.startConnect(host, port);
          close = task.cancel;
          if (aborted.isCompleted) task.cancel();
          final raw = await task.socket;
          close = () => raw.close();
          if (aborted.isCompleted) {
            raw.close();
            throw const SocketException('Connection cancelled.');
          }
          final RawSecureSocket tls;
          try {
            tls = await RawSecureSocket.secure(
              raw,
              host: uri.host,
              context: context,
              onBadCertificate: (certificate) {
                sawCertificate = true;
                return matchesPin(certificate);
              },
            );
          } on HandshakeException {
            // A direct connection or a forward may close before presenting a
            // certificate. Identity failures always terminate selection.
            if (sawCertificate) rethrow;
            throw const SocketException('Connection lost before certificate.');
          }
          close = () => tls.close();
          if (aborted.isCompleted) {
            tls.close();
            throw const SocketException('Connection cancelled.');
          }
          final leaf = tls.peerCertificate;
          if (leaf == null || !matchesPin(leaf)) {
            throw const HandshakeException('Unexpected pairing certificate.');
          }
          return _TlsSocket(tls);
        }

        if (direct) {
          cancelDirect = abort;
        } else {
          cancelAttempt = abort;
        }
        try {
          final pending = Future.any<SecureSocket>([
            handshake(),
            aborted.future,
          ]);
          final tls = timeout == null
              ? await pending
              : await pending.timeout(
                  timeout,
                  onTimeout: () {
                    abort();
                    throw TimeoutException(
                      'Node connection timed out.',
                      timeout,
                    );
                  },
                );
          checkCancelled(direct: direct);
          if (direct) {
            cancelDirect = tls.destroy;
          } else {
            cancelAttempt = tls.destroy;
          }
          return tls;
        } on Object {
          if (!aborted.isCompleted) close?.call();
          if (direct) {
            cancelDirect = null;
          } else {
            cancelAttempt = null;
          }
          rethrow;
        }
      }

      // Cancel the wait without changing the previous selector's ownership.
      // The selector's finally block discards its own forward exactly once.
      Future<T> waitForRoute<T>(Future<T> work, [Duration? timeout]) async {
        final stop = Completer<Never>();
        void cancel() {
          if (!stop.isCompleted) {
            stop.completeError(const SocketException('Connection cancelled.'));
          }
        }

        cancelAttempt = cancel;
        try {
          final pending = Future.any<T>([work, stop.future]);
          if (cancelled || stopRelay) cancel();
          return timeout == null
              ? await pending
              : await pending.timeout(timeout);
        } finally {
          cancelAttempt = null;
        }
      }

      final getRelay = relayPort;
      final core = routes == null && getRelay == null
          ? null
          : NodeNetwork.current;
      String relayName = 'easytier';
      Future<SecureSocket> forward() async {
        checkCancelled();
        final clock = Stopwatch()..start();
        final budget = relayTimeout ?? core!.roamTimeout;
        final previous = selecting;
        final gate = Completer<void>();
        // A waiter timing out must not let its successor bypass the old owner.
        selecting = previous.then((_) => gate.future);
        ForwardRoute? active;
        void discard() {
          final old = active;
          active = null;
          if (old == null) return;
          // A cancelled parallel dial may have borrowed the established forward.
          if (old._key == lastSuccess && (cancelled || stopRelay)) return;
          if (old._key == lastSuccess) lastSuccess = null;
          old.discard?.call();
        }

        try {
          await waitForRoute(previous, budget);
          checkCancelled();
          final candidates =
              routes?.call() ?? [ForwardRoute('easytier', getRelay!)];
          final best = candidates.indexWhere(
            (route) => route._key == lastSuccess,
          );
          Map<String, dynamic> schedule = {
            'routes': candidates.length,
            'preferred': best < 0 ? null : best,
            'budgetMs': budget.inMilliseconds,
          };
          var event = 'begin';
          int? port;
          while (true) {
            checkCancelled();
            final now = clock.elapsedMilliseconds;
            final response = core!._request({
              'op': 'next',
              'schedule': schedule,
              'elapsedMs': now,
              'event': event,
            });
            final step = jsonDecode(response) as Map<String, dynamic>;
            schedule = step['schedule'] as Map<String, dynamic>;
            final action = step['action'] as Map<String, dynamic>;
            if (action['kind'] == 'stop') break;
            final end =
                now +
                (action['timeoutMs'] as int) +
                (action['delayMs'] as int? ?? 0);
            Duration remaining() {
              final left = end - clock.elapsedMilliseconds;
              if (left <= 0) throw TimeoutException('Route deadline elapsed.');
              return Duration(milliseconds: left);
            }

            if (action['kind'] == 'open') {
              discard();
              active = candidates[action['index'] as int];
              try {
                final timeout = remaining();
                port = await waitForRoute(active!.open(), timeout);
                event = port != null && port > 0 && port <= 65535
                    ? 'opened'
                    : 'unavailable';
              } on TimeoutException {
                event = 'unavailable';
              } on SocketException {
                event = 'unavailable';
              }
              continue;
            }
            final delay = action['delayMs'] as int;
            if (delay > 0) {
              await waitForRoute(
                Future<void>.delayed(Duration(milliseconds: delay)),
              );
            }
            checkCancelled();
            try {
              final connected = await dial(
                InternetAddress.loopbackIPv4,
                port!,
                remaining(),
                active!.name,
              );
              checkCancelled();
              relayName = active!.name;
              lastSuccess = active!._key;
              // Keep the verified forward for HTTP and WebSocket.
              active = null;
              return connected;
            } on TimeoutException {
              event = 'timeout';
            } on SocketException {
              event = 'notReady';
            }
            // HandshakeException is terminal. No request has been sent yet.
          }
          throw const SocketException('All configured routes are unavailable.');
        } finally {
          try {
            discard();
          } finally {
            gate.complete();
          }
        }
      }

      // Race TLS handshakes only. HTTP requests and credentials go to the
      // single verified winner. A failed pin check terminates the entire race.
      final result = Completer<SecureSocket>();
      Timer? fallback;
      var directStarted = false;
      var relayStarted = false;
      var failed = 0;
      void stop({bool direct = true, bool relay = true}) {
        fallback?.cancel();
        if (direct) {
          stopDirect = true;
          cancelDirect?.call();
        }
        if (relay) {
          stopRelay = true;
          cancelAttempt?.call();
        }
      }

      void cancel() {
        cancelled = true;
        stop();
        if (!result.isCompleted) {
          result.completeError(const SocketException('Connection cancelled.'));
        }
      }

      Future<void> start(bool direct) async {
        if (result.isCompleted || (direct ? directStarted : relayStarted)) {
          return;
        }
        if (direct) {
          directStarted = true;
        } else {
          relayStarted = true;
        }
        final clock = Stopwatch()..start();
        try {
          final socket = direct
              ? await dial(
                  uri.host,
                  uri.port,
                  directTimeout ?? core?.directTimeout,
                  'direct',
                )
              : await forward();
          if (result.isCompleted) {
            socket.destroy();
            return;
          }
          final name = direct ? 'direct' : relayName;
          stop(direct: !direct, relay: direct);
          onTiming?.call(name, clock.elapsed);
          onConnected?.call(name);
          result.complete(socket);
        } on Object catch (error, trace) {
          if (result.isCompleted) return;
          failed++;
          final transport =
              error is SocketException || error is TimeoutException;
          if (transport && core != null && failed < 2) {
            fallback?.cancel();
            unawaited(start(!direct));
            return;
          }
          stop();
          result.completeError(
            error is TimeoutException
                ? const SocketException('Node connection timed out.')
                : error,
            trace,
          );
        }
      }

      group?._pending.add(cancel);
      final directFirst =
          core == null || !(preferForward?.call() ?? (lastSuccess != null));
      if (core != null) {
        fallback = Timer(stagger, () => unawaited(start(!directFirst)));
      }
      unawaited(start(directFirst));
      return ConnectionTask.fromSocket(
        result.future.whenComplete(() => group?._pending.remove(cancel)),
        cancel,
      );
    };
}
