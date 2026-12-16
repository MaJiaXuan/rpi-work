import 'dart:async';
import 'dart:io';

import 'package:rpi_node/rpi_node.dart';

const p2pSilence = Duration(seconds: 30);

/// EasyTier shares one forward between all HTTP requests and subscriptions.
/// Opening a different EasyTier route also destroys the previous forward.
class P2pPath {
  Object? _identity;
  int? _port;
  Timer? _recent;
  bool get responsive => _recent != null;

  void clear() {
    _recent?.cancel();
    _recent = null;
    _identity = null;
    _port = null;
  }

  List<ForwardRoute> routes(List<ForwardRoute> candidates) {
    if (!candidates.any((r) => r.identity == _identity)) clear();
    return [
      for (final route in candidates)
        if (!responsive || route.identity == _identity) _protect(route),
    ];
  }

  ForwardRoute _protect(ForwardRoute route) {
    if (!route.name.startsWith('p2p-') || route.identity == null) return route;
    return ForwardRoute(
      route.name,
      () async {
        final port = await route.open();
        if (port != null) {
          _identity = route.identity;
          _port = port;
        }
        return port;
      },
      identity: route.identity,
      discard: () {
        if (_identity == route.identity) {
          if (responsive) return;
          clear();
        }
        route.discard?.call();
      },
    );
  }

  // A pooled request may use a different route from the most recent dial.
  // Count only validated replies on the actual loopback forward.
  void Function()? responder(HttpConnectionInfo? info) {
    if (_port == null ||
        info == null ||
        info.remotePort != _port ||
        !info.remoteAddress.isLoopback) {
      return null;
    }
    final identity = _identity;
    final port = _port;
    return () {
      if (identity != _identity || port != _port) return;
      _recent?.cancel();
      _recent = Timer(p2pSilence, () => _recent = null);
    };
  }
}

/// Dart's WebSocket.pingInterval closes on a single missed pong. Use protocol
/// pings so the send cadence can change independently of the read deadline.
class P2pHeartbeat {
  P2pHeartbeat(this._send);
  final void Function(String) _send;
  Timer? _timer;
  Duration? _interval;
  int _sequence = 0;
  final _pending = <String>{};

  void updateInterval(Duration interval) {
    if (_timer?.isActive == true) start(interval);
  }

  void start(Duration interval) {
    // Even an idle reader gets a second chance before the 30 s deadline.
    if (interval > const Duration(seconds: 10)) {
      interval = const Duration(seconds: 10);
    }
    if (_interval == interval) return;
    _interval = interval;
    _timer?.cancel();
    _timer = Timer.periodic(interval, (_) {
      final id = 'ping-${++_sequence}';
      // At most six probes per silence window, even if events keep arriving.
      if (_pending.length == 6) _pending.remove(_pending.first);
      _pending.add(id);
      _send(id);
    });
  }

  bool accept(Object? id) => _pending.remove(id);

  // An outstanding pong can already be buffered when the app goes away.
  void pause() {
    _timer?.cancel();
    _interval = null;
  }

  void stop() {
    pause();
    _pending.clear();
  }
}
