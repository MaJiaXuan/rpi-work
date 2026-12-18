import 'dart:convert';

import 'package:crypto/crypto.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';

final _relayKeyPattern = RegExp(r'^[0-9a-f]{64}$');
const _bridgePath = '/workrpi/v1/bridge';

String _relayToken(String key, String scope) =>
    sha256.convert(ascii.encode('workrpi-$scope-v1:$key')).toString();

/// Only the packaged WSS endpoint receives the packaged credential.
final class RelayAccess {
  const RelayAccess(this._password);
  static const packaged = RelayAccess(
    String.fromEnvironment('RPI_WORK_RELAY_PASSWORD'),
  );
  final String _password;

  String? _token(Uri url, String scope) {
    if (url.scheme != 'wss' ||
        url.host != 'rpi-net.bigfisharc.cn' ||
        (url.hasPort && url.port != 443) ||
        url.userInfo.isNotEmpty ||
        url.hasQuery ||
        url.hasFragment ||
        !_relayKeyPattern.hasMatch(_password)) {
      return null;
    }
    return _relayToken(_password, scope);
  }

  String? authorization(Uri url) {
    if (url.path != _bridgePath) return null;
    final value = _token(url, 'bridge');
    return value == null ? null : 'Bearer $value';
  }

  Uri dialPeer(Uri url) {
    if (url.path.isNotEmpty && url.path != '/') return url;
    final value = _token(url, 'data');
    return value == null ? url : url.replace(path: '/workrpi/v1/data/$value');
  }
}

final class SignalingServer {
  const SignalingServer._(this.endpoint, this.accessKey);

  final Uri endpoint;
  final String accessKey;

  static Uri? parseEndpoint(String input) {
    final text = input.trim();
    if (text.isEmpty ||
        text.length > 2048 ||
        RegExp(r'[\s\\\x00-\x1f\x7f]').hasMatch(text)) {
      return null;
    }
    final address = text.contains('://') ? text : 'wss://$text';
    final rawAuthority = address
        .substring(address.indexOf('://') + 3)
        .split('/')
        .first;
    final authority = RegExp(
      r'^(\[[0-9a-fA-F:.]+\]|[a-zA-Z0-9.-]+)(?::([0-9]+))?$',
    ).firstMatch(rawAuthority);
    final portText = authority?[2];
    final port = portText == null ? 443 : int.tryParse(portText);
    if (authority == null || port == null || port < 1 || port > 65535) {
      return null;
    }
    final uri = Uri.tryParse(address);
    if (uri == null || uri.scheme != 'wss' || uri.hasQuery || uri.hasFragment) {
      return null;
    }
    return uri.path.isEmpty || uri.path == '/'
        ? uri.replace(path: _bridgePath)
        : uri;
  }

  static bool isAccessKeyValid(String input) {
    final key = input.trim();
    return key.isEmpty || _relayKeyPattern.hasMatch(key);
  }

  factory SignalingServer.parse(String endpoint, String accessKey) {
    final uri = parseEndpoint(endpoint);
    if (uri == null || !isAccessKeyValid(accessKey)) {
      throw const FormatException('Invalid signaling server settings.');
    }
    return SignalingServer._(uri, accessKey.trim());
  }

  /// The configured key is sent only to the explicitly selected endpoint.
  String? authorization(Uri url) => url == endpoint && accessKey.isNotEmpty
      ? 'Bearer ${_relayToken(accessKey, 'bridge')}'
      : null;
}

final class SignalingServerStore {
  const SignalingServerStore();

  static const _storage = FlutterSecureStorage();
  static const _key = 'workrpi-signaling-server-v1';
  static const _timeout = Duration(seconds: 3);

  Future<SignalingServer?> load() async {
    final raw = await _storage.read(key: _key).timeout(_timeout);
    if (raw == null) return null;
    if (jsonDecode(raw) case {
      'endpoint': final String endpoint,
      'key': final String key,
    }) {
      return SignalingServer.parse(endpoint, key);
    }
    throw const FormatException('Invalid saved signaling server settings.');
  }

  Future<void> save(SignalingServer? server) => _storage
      .write(
        key: _key,
        value: server == null
            ? null
            : jsonEncode({
                'endpoint': server.endpoint.toString(),
                'key': server.accessKey,
              }),
      )
      .timeout(_timeout);
}
