import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:math';

import 'package:ffi/ffi.dart';

import 'pinned_transport.dart';

typedef _Route = ({Uri url, String mode});

/// A device credential returned after redeeming an owner-issued ticket.
final class EasyTierProfile {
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
  List<_Route> _routes;
  bool _legacy;

  static List<_Route> _parseRoutes(Object? value) {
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
  bool _sameRoutes(List<_Route> next) =>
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

  final String network;
  final String credential;
  final String id;
  final int port;

  // The same policy applies to every P2P and relay stage. EasyTier tracks
  // replies to permitted outbound connections, so no inbound rule is needed.
  // Chain 1 = inbound, 2 = outbound, 3 = subnet forwarding. Action 2 = drop.
  static const _desktop = '10.201.17.2';

  String localForward(int localPort) =>
      '''
[[port_forward]]
bind_addr = "127.0.0.1:$localPort"
dst_addr = "$_desktop:$port"
proto = "tcp"

[[acl.acl_v1.chains]]
name = "no_inbound"
chain_type = 1
enabled = true
default_action = 2

[[acl.acl_v1.chains]]
name = "no_subnets"
chain_type = 3
enabled = true
default_action = 2

[[acl.acl_v1.chains]]
name = "desktop_only"
chain_type = 2
enabled = true
default_action = 2

[[acl.acl_v1.chains.rules]]
name = "allow_desktop_tls"
priority = 1000
protocol = 1
destination_ips = ["$_desktop/32"]
ports = ["$port"]
action = 1
enabled = true
''';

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

final class EasyTierLink {
  EasyTierLink(this.profile);
  final EasyTierProfile profile;
  _Forward? _active;
  bool _closed = false;

  ForwardRoute _route(int index, _Route route) {
    return ForwardRoute(
      '${route.mode}-${index + 1}',
      () async {
        if (_closed ||
            profile.bindingProblem != null ||
            !profile._routes.contains(route)) {
          return null;
        }
        if (_active?.route != route) {
          _active?.close();
          _active = _Forward(profile, route);
        }
        return _active!.localPort();
      },
      discard: () {
        if (_active?.route == route) {
          _active?.close();
          _active = null;
        }
      },
    );
  }

  List<ForwardRoute> routes() {
    if (profile.bindingProblem != null) return const [];
    return [
      for (final (index, route) in profile._routes.indexed)
        _route(index, route),
    ];
  }

  void close() {
    _closed = true;
    _active?.close();
  }
}

/// Owns one userspace EasyTier forward. Only the App's loopback port is bound.
final class _Forward {
  _Forward(this.profile, this.route);
  final EasyTierProfile profile;
  final _Route route;
  Future<int>? _starting;
  String? _instance;
  bool _closed = false;

  static final _instances = <String>{};
  static _EasyTierLibrary? _library;

  Future<int?> localPort() async {
    if (_closed || !Platform.isAndroid) return null;
    final starting = _starting ??= _start();
    try {
      return await starting;
    } on Exception {
      if (identical(_starting, starting)) _starting = null;
      rethrow;
    }
  }

  Future<int> _start() async {
    final _EasyTierLibrary library;
    try {
      library = _library ??= _EasyTierLibrary();
    } on ArgumentError {
      throw const SocketException('EasyTier is unavailable in this build.');
    }
    final reservation = await ServerSocket.bind(
      InternetAddress.loopbackIPv4,
      0,
    );
    final local = reservation.port;
    await reservation.close();
    if (_closed) throw const SocketException('EasyTier connection closed.');
    final random = Random.secure();
    final name = 'work-app-${random.nextInt(1 << 32).toRadixString(16)}';
    final config =
        '''
instance_name = "$name"
dhcp = true
listeners = []

[network_identity]
network_name = "${profile.network}"

[secure_mode]
enabled = true
local_private_key = "${profile.credential}"

[flags]
no_tun = true
bind_device = false
enable_ipv6 = false
disable_kcp_input = true
disable_quic_input = true
p2p_only = ${route.mode == 'p2p'}
disable_p2p = ${route.mode == 'relay'}
disable_relay_data = true

[[peer]]
uri = ${jsonEncode(route.url.toString())}

${profile.localForward(local)}''';
    final encoded = config.toNativeUtf8();
    try {
      if (library.run(encoded) != 0) {
        throw const SocketException('Could not start the EasyTier connection.');
      }
    } finally {
      malloc.free(encoded);
    }
    _instances.add(name);
    _instance = name;
    return local;
  }

  void close() {
    _closed = true;
    final name = _instance;
    if (name == null || !_instances.contains(name)) return;
    final remaining = _instances.where((instance) => instance != name).toList();
    final names = remaining.isEmpty
        ? nullptr.cast<Pointer<Utf8>>()
        : calloc<Pointer<Utf8>>(remaining.length);
    try {
      for (var index = 0; index < remaining.length; index++) {
        names[index] = remaining[index].toNativeUtf8();
      }
      if (_library!.retain(names, remaining.length) == 0) {
        _instances.remove(name);
        _instance = null;
      }
    } finally {
      for (var index = 0; index < remaining.length; index++) {
        malloc.free(names[index]);
      }
      if (remaining.isNotEmpty) calloc.free(names);
    }
  }
}

final class _EasyTierLibrary {
  _EasyTierLibrary() {
    final library = DynamicLibrary.open('libeasytier_ffi.so');
    run = library
        .lookupFunction<
          Int32 Function(Pointer<Utf8>),
          int Function(Pointer<Utf8>)
        >('run_network_instance');
    retain = library
        .lookupFunction<
          Int32 Function(Pointer<Pointer<Utf8>>, Size),
          int Function(Pointer<Pointer<Utf8>>, int)
        >('retain_network_instance');
  }

  late final int Function(Pointer<Utf8>) run;
  late final int Function(Pointer<Pointer<Utf8>>, int) retain;
}
