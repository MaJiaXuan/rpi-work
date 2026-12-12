import 'dart:async';
import 'dart:io';

import 'package:crypto/crypto.dart';

const _directConnectTimeout = Duration(seconds: 2);
const _relayConnectTimeout = Duration(seconds: 30);
const _relayAttemptTimeout = Duration(seconds: 5);
// Leave time for the transport to return its own timeout and close the socket.
final pairedConnectionTimeout =
    _directConnectTimeout + _relayConnectTimeout + const Duration(seconds: 1);

/// Dials a paired node over LAN or an optional local TCP forward. The HTTP
/// authority, TLS identity and cookie origin are the same on either route.
HttpClient pinnedNodeClient(
  Uri origin,
  String pin, {
  Future<int?> Function()? relayPort,
  void Function(String route)? onConnected,
  Duration directTimeout = _directConnectTimeout,
  Duration relayTimeout = _relayConnectTimeout,
}) {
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

      var cancelled = false;
      void Function()? cancelAttempt;
      void checkCancelled() {
        if (cancelled) throw const SocketException('Connection cancelled.');
      }

      Future<SecureSocket> dial(
        Object host,
        int port,
        Duration? timeout,
        String route,
      ) async {
        checkCancelled();
        Socket? socket;
        var expired = false;
        Future<SecureSocket> handshake() async {
          final task = await Socket.startConnect(host, port);
          if (cancelled || expired) {
            task.cancel();
            // Observe the cancelled socket future so it cannot report an
            // unhandled error after the connection deadline.
            try {
              (await task.socket).destroy();
            } on IOException {
              // The connect has already been cancelled.
            }
            throw const SocketException('Connection cancelled.');
          }
          cancelAttempt = task.cancel;
          final raw = socket = await task.socket;
          if (expired || cancelled) {
            raw.destroy();
            throw const SocketException('Connection cancelled.');
          }
          cancelAttempt = raw.destroy;
          final tls = await SecureSocket.secure(
            raw,
            host: uri.host,
            context: context,
            onBadCertificate: matchesPin,
          );
          if (expired || cancelled) {
            tls.destroy();
            throw const SocketException('Connection cancelled.');
          }
          cancelAttempt = tls.destroy;
          final leaf = tls.peerCertificate;
          if (leaf == null || !matchesPin(leaf)) {
            tls.destroy();
            throw const HandshakeException('Unexpected pairing certificate.');
          }
          onConnected?.call(route);
          return tls;
        }

        try {
          final pending = handshake();
          if (timeout == null) return await pending;
          return await pending.timeout(
            timeout,
            onTimeout: () {
              expired = true;
              cancelAttempt?.call();
              throw TimeoutException('Node connection timed out.', timeout);
            },
          );
        } on Object {
          socket?.destroy();
          rethrow;
        }
      }

      Future<SecureSocket> connect() async {
        final getRelay = relayPort;
        if (getRelay == null) return dial(uri.host, uri.port, null, 'direct');
        try {
          return await dial(uri.host, uri.port, directTimeout, 'direct');
        } on SocketException {
          checkCancelled();
        } on TimeoutException {
          checkCancelled();
        }
        final deadline = Stopwatch()..start();
        final port = await getRelay().timeout(relayTimeout);
        checkCancelled();
        if (port == null || port < 1 || port > 65535) {
          throw const SocketException('The node relay is unavailable.');
        }
        while (true) {
          final remaining = relayTimeout - deadline.elapsed;
          if (remaining <= Duration.zero) {
            throw TimeoutException('Node relay timed out.', relayTimeout);
          }
          try {
            final attempt = remaining < _relayAttemptTimeout
                ? remaining
                : _relayAttemptTimeout;
            return await dial(
              InternetAddress.loopbackIPv4,
              port,
              attempt,
              'easytier',
            );
          } on TimeoutException {
            // The local forward can accept TCP before it can carry TLS.
            checkCancelled();
          } on SocketException {
            checkCancelled();
            await Future<void>.delayed(const Duration(milliseconds: 200));
          }
        }
      }

      return ConnectionTask.fromSocket(connect(), () {
        cancelled = true;
        cancelAttempt?.call();
      });
    };
}
