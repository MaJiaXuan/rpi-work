import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:math';

import 'package:ffi/ffi.dart';

import 'pinned_transport.dart';

/// A device credential returned after redeeming an owner-issued ticket.
final class EasyTierProfile {
  EasyTierProfile._(
    this.relay,
    this.network,
    this.credential,
    this.id,
    this.port,
    this.expiresAt,
    this.privatePeer,
    this.officialRelay,
    this._problem,
  );

  factory EasyTierProfile.parse(Object? value) {
    if (value is! Map<String, dynamic> ||
        value.keys.any(
          (key) => !const {
            'relay',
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
    final address = value['relay'];
    final network = value['network'];
    final credential = value['credential'];
    final id = value['id'];
    final port = value['port'];
    final relay = _parseRelay(address);
    final expiry = value['expiresAt'];
    final problem = value['bindingProblem'];
    final privatePeer = _parseRelay(value['privatePeer']);
    final officialRelay = _parseRelay(value['officialRelay']);
    if ((value.containsKey('privatePeer') &&
            (privatePeer == null || privatePeer == relay)) ||
        (value.containsKey('officialRelay') &&
            (officialRelay == null ||
                officialRelay == relay ||
                officialRelay == privatePeer)) ||
        (expiry != null &&
            (expiry is! int || expiry < 1 || expiry > 253402300799)) ||
        (problem != null && problem != 'expired' && problem != 'revoked')) {
      throw const FormatException('Invalid roaming metadata.');
    }
    if (relay == null ||
        network is! String ||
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
      relay,
      network,
      credential,
      id,
      port,
      expiry as int?,
      privatePeer,
      officialRelay,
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
  final Uri? privatePeer;
  final Uri? officialRelay;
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

  final Uri relay;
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
    'relay': relay.toString(),
    'network': network,
    'credential': credential,
    'id': id,
    'port': port,
    'expiresAt': ?expiresAt,
    'privatePeer': ?privatePeer?.toString(),
    'officialRelay': ?officialRelay?.toString(),
    'bindingProblem': ?_problem,
  };
}

final class EasyTierLink {
  EasyTierLink(this.profile);
  final EasyTierProfile profile;
  _Forward? _active;
  bool _closed = false;

  ForwardRoute _route(String name, Uri peer) {
    return ForwardRoute(
      name,
      () async {
        if (_closed || profile.bindingProblem != null) return null;
        if (_active?.peer != peer) {
          _active?.close();
          _active = _Forward(profile, peer, name);
        }
        return _active!.localPort();
      },
      discard: () {
        if (_active?.peer == peer) {
          _active?.close();
          _active = null;
        }
      },
    );
  }

  List<ForwardRoute> routes() {
    if (profile.bindingProblem != null) return const [];
    final staged =
        profile.privatePeer != null ||
        profile.officialRelay != null ||
        profile.relay.host == 'rpi-net.bigfisharc.cn';
    return [
      _route(staged ? 'rpi-net' : 'easytier', profile.relay),
      if (profile.privatePeer case final uri?) _route('private-p2p', uri),
      if (profile.officialRelay case final uri?) _route('official-relay', uri),
    ];
  }

  void close() {
    _closed = true;
    _active?.close();
  }
}

/// Owns one userspace EasyTier forward. Only the App's loopback port is bound.
final class _Forward {
  _Forward(this.profile, this.peer, this.stage);
  final EasyTierProfile profile;
  final Uri peer;
  final String stage;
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
p2p_only = ${stage == 'rpi-net' || stage == 'private-p2p'}
disable_p2p = ${stage == 'official-relay'}
disable_relay_data = true

[[peer]]
uri = ${jsonEncode(peer.toString())}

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
