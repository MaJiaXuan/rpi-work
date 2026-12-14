import 'package:rpi_node/rpi_node.dart';

import 'relay_access.dart';

/// Work's persisted wire format, including pre-directory pairing responses.
final class EasyTierProfile extends DeviceBinding {
  EasyTierProfile._(
    List<PeerRoute> routes,
    String network,
    String credential,
    String id,
    int port,
    int? expiresAt,
    this._legacy,
    String? problem,
  ) : super(
        routes: routes,
        network: network,
        credential: credential,
        id: id,
        port: port,
        expiresAt: expiresAt,
        problem: problem,
        routeLimit: 8,
      );
  bool _legacy;

  // Only decorate live dials. Stored routes and directory updates stay public.
  static PeerRoute _dial(PeerRoute route) =>
      (url: RelayAccess.packaged.dialPeer(route.url), mode: route.mode);

  @override
  List<PeerRoute> get routes => super.routes.map(_dial).toList(growable: false);

  @override
  List<PeerRoute> discover() =>
      super.discover().map(_dial).toList(growable: false);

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
    final routes = DeviceBinding.parseRoutes(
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
      limit: 8,
    );
    if ((!legacy &&
            value.containsKey('relay') &&
            DeviceBinding.parseContact(value['relay']) != routes.first.url) ||
        (expiry != null &&
            (expiry is! int || expiry < 1 || expiry > 253402300799)) ||
        (problem != null && problem is! String)) {
      throw const FormatException('Invalid roaming metadata.');
    }
    if (network is! String ||
        !RegExp(r'^work-[0-9a-f]{32}$').hasMatch(network) ||
        credential is! String ||
        id is! String ||
        !RegExp(r'^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$').hasMatch(id) ||
        port is! int) {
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

  @override
  bool refreshRoutes(Object? update, {bool migrate = false}) {
    if (!super.refreshRoutes(update, migrate: migrate || _legacy)) return false;
    _legacy = false;
    return true;
  }

  Map<String, Object> toJson() => {
    'relay': storedRoutes.first.url.toString(),
    'network': network,
    'credential': credential,
    'id': id,
    'port': port,
    'expiresAt': ?expiresAt,
    if (_legacy)
      for (final route in storedRoutes.skip(1))
        (route.mode == 'p2p' ? 'privatePeer' : 'officialRelay'): route.url
            .toString()
    else
      'routes': routeData,
    'bindingProblem': ?reportedProblem,
  };
}
