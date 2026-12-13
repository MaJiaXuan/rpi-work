import 'dart:async';

import 'package:flutter/services.dart';

/// One native background window for the current conversation. The native
/// start call completes when the OS expires the window or the owner ends it.
class DeliveryWindow {
  DeliveryWindow(this.onExpired);

  static const _channel = MethodChannel('rpi_work/follow_up_delivery');
  static int _next = 0;
  final VoidCallback onExpired;
  int? _token;
  bool get held => _token != null;

  void start() {
    if (held) return;
    final token = _token = ++_next;
    unawaited(_wait(token));
  }

  Future<void> _wait(int token) async {
    try {
      await _channel.invokeMethod<void>('start', token);
    } on MissingPluginException {
      // An embedded host may not support background delivery.
    } on PlatformException {
      // A background start can be refused by the OS.
    }
    if (_token != token) return;
    _token = null;
    onExpired();
  }

  void end() {
    final token = _token;
    if (token == null) return;
    _token = null;
    _channel.invokeMethod<void>('end', token).ignore();
  }
}
