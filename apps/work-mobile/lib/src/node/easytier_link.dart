import 'package:rpi_node_network/rpi_node_network.dart';

/// A device credential returned after redeeming an owner-issued ticket.
final class EasyTierProfile implements MeshBinding {
  EasyTierProfile._(
    this._routes,
    this.network,
    this.credential,
    this.id,
    this.port,
    this.expiresAt,
    this._legacy,
    this._problem,
  );

  factory EasyTierProfile.parse(Object? value) {
    if (value is! Map<String, dynamic> ||
        value.keys.any(
          (key) => !const {
            'relay',
            'routes',
            'network',
            'credential',
            'id',
            'port',
            'expiresAt',
            'privatePeer',
            'officialRelay',
            'bindingProblem',
          }.contains(key),
        )) {
      throw const FormatException('Invalid EasyTier profile.');
    }
    final network = value['network'];
    final credential = value['credential'];
    final id = value['id'];
    final port = value['port'];
    final expiry = value['expiresAt'];
    final problem = value['bindingProblem'];
    final legacy = !value.containsKey('routes');
    if (!legacy && ['privatePeer', 'officialRelay'].any(value.containsKey)) {
      throw const FormatException('Conflicting EasyTier routes.');
    }
    final routes = _parseRoutes(
      legacy
          ? [
              {
                'url': value['relay'],
                'mode':
                    value.containsKey('privatePeer') ||
                        value.containsKey('officialRelay')
                    ? 'p2p'
                    : 'auto',
              },
              if (value.containsKey('privatePeer'))
                {'url': value['privatePeer'], 'mode': 'p2p'},
              if (value.containsKey('officialRelay'))
                {'url': value['officialRelay'], 'mode': 'relay'},
            ]
          : value['routes'],
    );
    if ((!legacy &&
            value.containsKey('relay') &&
            _parseRelay(value['relay']) != routes.first.url) ||
        (expiry != null &&
            (expiry is! int || expiry < 1 || expiry > 253402300799)) ||
        (problem != null && problem != 'expired' && problem != 'revoked')) {
      throw const FormatException('Invalid roaming metadata.');
    }
    if (network is! String ||
        !RegExp(r'^work-[0-9a-f]{32}$').hasMatch(network) ||
        credential is! String ||
        !RegExp(r'^[A-Za-z0-9+/]{43}=$').hasMatch(credential) ||
        id is! String ||
        !RegExp(r'^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$').hasMatch(id) ||
        port is! int ||
        port < 1 ||
        port > 65535) {
      throw const FormatException('Invalid EasyTier profile.');
    }
    return EasyTierProfile._(
      routes,
      network,
      credential,
      id,
      port,
      expiry as int?,
      legacy,
      problem as String?,
    );
  }

  static Uri? _parseRelay(Object? value) {
    if (value is! String || value.length > 512) return null;
    final scheme = value.split('://').first;
    if (!['tcp', 'udp', 'wss'].contains(scheme) ||
        !value.startsWith('$scheme://') ||
        value.contains(RegExp(r'[\s\\\x00-\x1f\x7f]'))) {
      return null;
    }
    final authority = value.substring(scheme.length + 3).split('/').first;
    final relay = Uri.tryParse(value);
    if (relay == null ||
        relay.host.isEmpty ||
        authority.contains('@') ||
        relay.hasQuery ||
        relay.hasFragment ||
        (scheme != 'wss' && relay.path.isNotEmpty)) {
      return null;
    }
    // Dart treats WSS port 0 as its default. Parse the same authority as HTTPS
    // to distinguish an explicit zero from the implicit port 443.
    final port = scheme == 'wss'
        ? Uri.tryParse('https://$authority')?.port
        : relay.port;
    return port != null && port > 0 && port <= 65535 ? relay : null;
  }

  final int? expiresAt;
  List<PeerRoute> _routes;
  bool _legacy;

  static List<PeerRoute> _parseRoutes(Object? value) {
    if (value is! List || value.isEmpty || value.length > 8) {
      throw const FormatException('Invalid EasyTier routes.');
    }
    final seen = <Uri>{};
    return value
        .map((entry) {
          if (entry is! Map || entry.length != 2) {
            throw const FormatException('Invalid EasyTier route.');
          }
          final url = _parseRelay(entry['url']);
          final mode = entry['mode'];
          if (url == null ||
              !seen.add(url) ||
              mode is! String ||
              !const {'auto', 'p2p', 'relay'}.contains(mode)) {
            throw const FormatException('Invalid EasyTier endpoint or mode.');
          }
          return (url: url, mode: mode);
        })
        .toList(growable: false);
  }

  bool sameRoutes(EasyTierProfile other) => _sameRoutes(other._routes);
  bool _sameRoutes(List<PeerRoute> next) =>
      next.length == _routes.length &&
      next.indexed.every((pair) => _routes[pair.$1] == pair.$2);

  // Accept only routing hints for this binding. Never replace the device
  // credential, network identity, TLS authority, port or expiry on refresh.
  bool refreshRoutes(Object? update) {
    if (bindingProblem != null || update is! Map || update['id'] != id) {
      return false;
    }
    try {
      final next = _parseRoutes(update['routes']);
      if (!_legacy && _sameRoutes(next)) return false;
      _routes = next;
      _legacy = false;
      return true;
    } on FormatException {
      return false;
    }
  }

  String? _problem;
  String? get bindingProblem =>
      _problem ??
      (expiresAt != null &&
              DateTime.now().millisecondsSinceEpoch ~/ 1000 >= expiresAt!
          ? 'expired'
          : null);
  void report(Object? status) {
    if (status == 'expired' || status == 'revoked') _problem = status as String;
  }

  @override
  final String network;
  @override
  final String credential;
  final String id;
  @override
  final int port;

  @override
  List<PeerRoute> get routes =>
      bindingProblem == null ? List.unmodifiable(_routes) : const [];

  Map<String, Object> toJson() => {
    'relay': _routes.first.url.toString(),
    'network': network,
    'credential': credential,
    'id': id,
    'port': port,
    'expiresAt': ?expiresAt,
    if (_legacy)
      for (final route in _routes.skip(1))
        (route.mode == 'p2p' ? 'privatePeer' : 'officialRelay'): route.url
            .toString()
    else
      'routes': [
        for (final r in _routes) {'url': r.url.toString(), 'mode': r.mode},
      ],
    'bindingProblem': ?_problem,
  };
}
