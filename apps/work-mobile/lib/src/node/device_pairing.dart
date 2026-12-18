part of 'work_node.dart';

String _hex(List<int> bytes) =>
    bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();

final class _DevicePairing {
  _DevicePairing._(
    this.bridge,
    this.seed,
    this.publicKey,
    this.id, {
    this.delegated = false,
  });
  final _Bridge bridge;
  final String seed;
  final String publicKey;
  final String id;
  final bool delegated;
  static final _algorithm = Ed25519();

  _DevicePairing withInvitationBridge(_Bridge stable) =>
      _DevicePairing._(stable, seed, publicKey, id, delegated: true);

  static Future<_DevicePairing> create(_Bridge bridge) async {
    final pair = await _algorithm.newKeyPair();
    final key = await pair.extractPublicKey();
    return _DevicePairing._(
      bridge,
      _hex(await pair.extractPrivateKeyBytes()),
      _hex(key.bytes),
      sha256.convert(key.bytes).toString(),
    );
  }

  factory _DevicePairing.restore(Object? value, String nodeId) {
    final data = _object(value);
    final seed = _string(data['seed']);
    final id = _string(data['deviceId']);
    final key = _string(data['deviceKey']);
    if (data['nodeId'] != nodeId ||
        !_secretPattern.hasMatch(seed) ||
        !_secretPattern.hasMatch(key) ||
        !_secretPattern.hasMatch(id)) {
      throw const FormatException();
    }
    return _DevicePairing._(
      _Bridge.parse(data['bridge']),
      seed,
      key,
      id,
      delegated: data['delegated'] == true,
    );
  }

  Json toJson(String nodeId) => {
    'nodeId': nodeId,
    'seed': seed,
    'deviceId': id,
    'deviceKey': publicKey,
    'bridge': bridge.toJson(),
    if (delegated) 'delegated': true,
  };

  Future<String> sign(String nodeId, String challenge, bool easyTier) async {
    final pair = await _algorithm.newKeyPairFromSeed([
      for (var i = 0; i < seed.length; i += 2)
        int.parse(seed.substring(i, i + 2), radix: 16),
    ]);
    final key = await pair.extractPublicKey();
    if (_hex(key.bytes) != publicKey ||
        sha256.convert(key.bytes).toString() != id) {
      throw const NodeException('Pair this device again.', status: 401);
    }
    final bytes = utf8.encode(
      'workrpi-device-v1\n$nodeId\n$id\n$challenge\n${easyTier ? 1 : 0}',
    );
    return _hex((await _algorithm.sign(bytes, keyPair: pair)).bytes);
  }
}

extension _DeviceRenewal on WorkNode {
  bool get _requestProfile {
    if (!Platform.isAndroid) return false;
    final profile = _relay?.profile;
    if (profile == null || profile.bindingProblem == 'expired') return true;
    final expiry = profile.expiresAt;
    return profile.bindingProblem == null &&
        expiry != null &&
        expiry <=
            DateTime.now()
                    .add(const Duration(days: 1))
                    .millisecondsSinceEpoch ~/
                1000;
  }

  Future<void> _renewDevice(_DevicePairing device, int transport) async {
    final easyTier = !device.delegated && _requestProfile;
    try {
      final challenge = await _request(
        'POST',
        ['auth', 'device', 'challenge'],
        authenticated: false,
        mutation: true,
        body: {'deviceId': device.id},
        decode: (value) {
          final challenge = _string(_object(value)['challenge']);
          if (!_secretPattern.hasMatch(challenge)) {
            throw const FormatException();
          }
          return challenge;
        },
      );
      final signature = await device.sign(nodeId, challenge, easyTier);
      _requireTransport(transport);
      final profile = await _authorize(
        ['auth', 'device', 'renew'],
        {
          'deviceId': device.id,
          'challenge': challenge,
          'signature': signature,
          'easyTier': easyTier,
        },
        device: device,
      );
      _requireTransport(transport);
      if (profile != null) {
        _relay?.close();
        _relay = EasyTierLink(profile);
      }
      await _recent?._updateDevice(this, device);
      _requireTransport(transport);
    } on NodeException catch (error) {
      // A paused host returns 403. Keep the binding for when sharing resumes.
      if (error.status == 401 &&
          transport == _transport &&
          identical(device, _device)) {
        markAuthorizationLost();
        _cookie = null;
        _device = null;
        _bridge = null;
        _setRelay(null);
        await _recent?._updateDevice(this, device, revoked: true);
      }
      rethrow;
    }
  }

  Future<void> _recoverCookie(String cookie) async {
    if (_device == null) throw _httpError(401);
    if (cookie == '${_cookie?.name}=${_cookie?.value}') _confirmed = false;
    await _ensureConnection();
  }
}
