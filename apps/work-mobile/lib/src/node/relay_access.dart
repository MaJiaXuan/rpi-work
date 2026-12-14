import 'dart:convert';

import 'package:crypto/crypto.dart';

/// Only the managed WSS endpoints receive credentials, never a custom QR URL.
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
        !RegExp(r'^[0-9a-f]{64}$').hasMatch(_password)) {
      return null;
    }
    return sha256
        .convert(ascii.encode('workrpi-$scope-v1:$_password'))
        .toString();
  }

  String? authorization(Uri url) {
    if (url.path != '/workrpi/v1/bridge') return null;
    final value = _token(url, 'bridge');
    return value == null ? null : 'Bearer $value';
  }

  Uri dialPeer(Uri url) {
    if (url.path.isNotEmpty && url.path != '/') return url;
    final value = _token(url, 'data');
    return value == null ? url : url.replace(path: '/workrpi/v1/data/$value');
  }
}
