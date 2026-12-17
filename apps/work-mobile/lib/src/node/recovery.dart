part of 'work_node.dart';

/// One retry clock per node, shared by the catalog and the active conversation.
/// A path hint never grants access or proves that a node is reachable.
enum LinkEvent { offline, lost, retry, blocked, verified }

/// Milestones from the node identity and login checks, before loading a session.
enum NodeVerificationStep {
  connecting,
  checkingIdentity,
  checkingLogin,
  renewingLogin,
}

enum LinkFailure {
  network,
  timeout,
  stream,
  protocol,
  authorization,
  certificate,
}

class TransportFailure extends NodeException {
  const TransportFailure(super.message, this.reason, {super.outcomeUnknown});
  final LinkFailure reason;
}

final _links = Expando<NodeRecovery>();

extension WorkNodeRecovery on WorkNode {
  NodeRecovery get recovery => _links[this] ??= NodeRecovery();
}

class NodeRecovery {
  static final Stream<dynamic> _paths = const EventChannel('rpi_work/network')
      .receiveBroadcastStream();
  final _verificationListeners = <void Function(NodeVerificationStep)>{};

  void listenVerification(void Function(NodeVerificationStep) listener) =>
      _verificationListeners.add(listener);

  void removeVerification(void Function(NodeVerificationStep) listener) =>
      _verificationListeners.remove(listener);

  void _verificationStep(NodeVerificationStep step) {
    for (final listener in _verificationListeners.toList()) {
      if (_verificationListeners.contains(listener)) listener(step);
    }
  }

  final _listeners = <void Function(LinkEvent)>{};
  StreamSubscription<dynamic>? _monitor;
  final p2p = P2pPath();
  void Function({required bool resetRelay})? _reset;
  void Function(Duration)? _ping;
  void Function()? _preferDirect;
  String? _path;
  bool _offlineProbe = false;
  String? route;
  String? ownerEpoch;
  bool _suspended = false;
  static const _standbyLimit = Duration(minutes: 5);
  _LiveProbe? _liveProbe;
  Timer? _standbyTimer;
  Stopwatch? _standby;

  /// Round-trip time over the authenticated conversation subscription.
  Future<Duration?> conversationLatency(String id) async {
    final probe = _liveProbe;
    if (!available || blocked != null || probe == null || probe.session != id) {
      return null;
    }
    final measuredRevision = revision;
    final elapsed = await probe.measureLatency();
    return measuredRevision == revision && identical(probe, _liveProbe)
        ? elapsed
        : null;
  }

  bool get livePaused => _standby != null && _liveProbe != null;

  Future<bool>? probeLive(String session) {
    final probe = _liveProbe;
    if (!available ||
        blocked != null ||
        probe == null ||
        probe.session != session ||
        _standby == null) {
      return null;
    }
    _standby = null;
    return probe.check();
  }

  List<WireEvent>? takeStandbyEvents(String session) {
    final probe = _liveProbe;
    if (!available ||
        blocked != null ||
        probe == null ||
        probe.session != session ||
        _standby != null) {
      return null;
    }
    return probe.drain();
  }

  void _discardStandby() {
    _standbyTimer?.cancel();
    _standbyTimer = null;
    _standby = null;
    _liveProbe?.finish(false);
    _liveProbe = null;
  }

  bool _closed = false;
  bool _running = false;
  bool _viewing = false;
  String? _liveSession;
  Timer? _retry;
  Timer? _idle;
  Timer? _switchBack;
  int _failures = 0;
  final _random = Random();
  Stopwatch? _interruption;
  int attempts = 0;
  int recoveries = 0;
  int interruptions = 0;
  int? lastRecoveryMs;
  int? lastDirectMs;
  int? lastRoamingMs;
  LinkFailure? lastFailure;
  LinkFailure? blocked;
  int revision = 0;
  bool get offline => _path == 'offline' && !_offlineProbe;
  bool get available => !_closed && !_suspended && !offline;
  bool get waiting => _retry != null;
  bool get recovering => _interruption != null;
  bool get wifi =>
      _path?.startsWith('wifi:') == true ||
      _path?.startsWith('ethernet:') == true;
  Duration get heartbeat => Duration(
    seconds: _running
        ? 5
        : _viewing
        ? 10
        : 20,
  );

  bool tolerateReadFailure(NodeException error) =>
      available &&
      blocked == null &&
      !recovering &&
      p2p.responsive &&
      error is TransportFailure &&
      !error.outcomeUnknown &&
      (error.reason == LinkFailure.network ||
          error.reason == LinkFailure.timeout);

  void listen(void Function(LinkEvent) listener) {
    _listeners.add(listener);
    if (_listeners.length == 1 &&
        !_closed &&
        (Platform.isAndroid || Platform.isIOS)) {
      _monitor = _paths.listen((value) {
        if (value is String) networkChanged(value);
      }, onError: (_) => networkChanged('unknown'));
    }
  }

  void remove(void Function(LinkEvent) listener) {
    _listeners.remove(listener);
    if (_listeners.isEmpty) {
      _offlineProbe = false;
      _cancelTimers();
      _monitor?.cancel().ignore();
      _monitor = null;
    }
  }

  void _emit(LinkEvent event) {
    for (final listener in _listeners.toList()) {
      if (_listeners.contains(listener)) listener(event);
    }
  }

  void _cancelTimers() {
    _retry?.cancel();
    _retry = null;
    _idle?.cancel();
    _switchBack?.cancel();
    _switchBack = null;
  }

  void _invalidate({bool preserveP2p = false}) {
    _discardStandby();
    revision++;
    _cancelTimers();
    final retain = preserveP2p && p2p.responsive;
    if (!retain) p2p.clear();
    _reset?.call(resetRelay: !retain);
  }

  void networkChanged(String value) {
    if (_closed) return;
    const validated = 'validated:';
    if (value.startsWith(validated)) {
      // The same network becoming usable is only a wake hint. It must not
      // interrupt a healthy LAN socket or mark a node as authenticated.
      if (!waiting || value.substring(validated.length) != _path) return;
      _failures = 0;
      _wake();
      return;
    }
    if (value == _path && !_offlineProbe) return;
    _offlineProbe = false;
    final previous = _path;
    _path = value;
    if (_suspended) {
      if (_standby != null) _invalidate();
      return;
    }
    if (previous == null && !offline && !recovering) return;
    if (value == 'unknown' && previous != 'offline') return;
    if (blocked == null) _interrupt(LinkFailure.network);
    _invalidate();
    _failures = 0;
    if (offline) {
      _interruption?.stop();
      _emit(LinkEvent.offline);
    } else if (blocked == null) {
      _interruption?.start();
      _wake();
    }
  }

  void suspend() {
    if (_suspended || _closed) return;
    final probe = _liveProbe;
    final retain =
        available &&
        !recovering &&
        !waiting &&
        blocked == null &&
        probe != null &&
        probe.session == _liveSession &&
        probe.pause();
    _suspended = true;
    _offlineProbe = false;
    _interruption?.stop();
    if (!retain) {
      _invalidate();
      return;
    }
    // Invalidate old reads and stop client timers. The live socket can still
    // answer server pings while the OS allows the process to run.
    revision++;
    _cancelTimers();
    _standby = Stopwatch()..start();
    _standbyTimer = Timer(_standbyLimit, _invalidate);
  }

  void resume() {
    if (!_suspended) return;
    _standbyTimer?.cancel();
    _standbyTimer = null;
    // Mobile OSes may freeze timers until after the resumed callback.
    if (_standby != null && _standby!.elapsed >= _standbyLimit) {
      _invalidate();
    } else if (_liveProbe == null) {
      // A closed event socket alone doesn't revoke the pinned HTTP session.
      // The next subscription still requires authenticated access and discovery.
      _standby = null;
    }
    _suspended = false;
    _failures = 0;
    if (!offline) _interruption?.start();
  }

  void _interrupt(LinkFailure reason) {
    lastFailure = reason;
    if (_interruption != null) return;
    interruptions++;
    _interruption = Stopwatch()..start();
  }

  void fail(Object? error) {
    if (!available) return;
    final reason = switch (error) {
      NodeCertificateException() => LinkFailure.certificate,
      NodeException(authorizationLost: true) => LinkFailure.authorization,
      TransportFailure(:final reason) => reason,
      _ => LinkFailure.stream,
    };
    if (_offlineProbe) {
      _offlineProbe = false;
      if (reason == LinkFailure.network ||
          reason == LinkFailure.timeout ||
          reason == LinkFailure.stream) {
        _invalidate();
        _interruption?.stop();
        _emit(LinkEvent.offline);
        return;
      }
      // An HTTP or certificate response supersedes the stale offline hint.
      _path = null;
    }
    if (reason == LinkFailure.authorization ||
        reason == LinkFailure.certificate) {
      if (blocked == reason) return;
      blocked = reason;
      _interrupt(reason);
      _interruption?.stop();
      _invalidate();
      _emit(LinkEvent.blocked);
      return;
    }
    if (waiting || blocked != null) return;
    _interrupt(reason);
    _invalidate(
      preserveP2p:
          reason == LinkFailure.network ||
          reason == LinkFailure.timeout ||
          reason == LinkFailure.stream,
    );
    const delays = [500, 1000, 2000, 4000, 8000, 15000];
    final delay = delays[min(_failures++, delays.length - 1)];
    // A live session must not wait a minute when the same route recovers.
    final base = _liveSession != null ? min(delay, 8000) : delay;
    _retry = Timer(
      Duration(milliseconds: base - _random.nextInt(base ~/ 5)),
      _wake,
    );
    _emit(LinkEvent.lost);
  }

  void _wake() {
    _retry?.cancel();
    _retry = null;
    if (!available || blocked != null) return;
    _interruption?.start();
    attempts++;
    _emit(LinkEvent.retry);
  }

  /// Returns true when the shared retry event already started the refresh.
  bool manual() {
    if (_closed || _suspended || blocked == LinkFailure.authorization) {
      return false;
    }
    _failures = 0;
    if (!offline && !waiting && blocked == null) return false;
    // A platform callback can be missed. Allow one explicit attempt, without
    // polling the server while the device remains offline.
    if (offline) _offlineProbe = true;
    if (blocked == LinkFailure.certificate) blocked = null;
    _wake();
    return true;
  }

  void _authorized() {
    if (blocked == null) return;
    blocked = null;
    _interruption?.start();
    _failures = 0;
    _retry?.cancel();
    _retry = null;
  }

  void verified({bool live = false}) {
    if (!available || blocked != null || waiting) return;
    if (_offlineProbe) {
      _path = null;
      _offlineProbe = false;
    }
    if (_liveSession != null && !live) return;
    _failures = 0;
    final elapsed = _interruption;
    if (elapsed != null) {
      lastRecoveryMs = elapsed.elapsedMilliseconds;
      recoveries++;
      _interruption = null;
      _emit(LinkEvent.verified);
    }
    if (wifi && route != null && route != 'direct' && _switchBack == null) {
      // One direct probe after Wi-Fi settles, never a repeating LAN scan.
      _switchBack = Timer(const Duration(seconds: 10), () {
        if (available && wifi && !recovering && route != 'direct') {
          _preferDirect?.call();
        }
      });
    }
  }

  void liveActivity(
    String session, {
    required bool running,
    bool viewing = true,
  }) {
    if (!viewing && session != _liveSession) return;
    _liveSession = viewing ? session : null;
    _running = viewing && running;
    _viewing = viewing;
    _idle?.cancel();
    if (!available) return;
    _ping?.call(heartbeat);
    if (viewing && !running) {
      _idle = Timer(const Duration(seconds: 45), () {
        _viewing = false;
        _ping?.call(heartbeat);
      });
    }
  }

  void _close() {
    _closed = true;
    _discardStandby();
    p2p.clear();
    _cancelTimers();
    _monitor?.cancel().ignore();
    _listeners.clear();
    _verificationListeners.clear();
  }
}
