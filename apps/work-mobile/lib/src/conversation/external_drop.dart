import 'dart:async';

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'draft_attachment.dart';

/// Place inside the session-keyed conversation so a session change retires
/// the native drag token even while a file provider is still reading.
class ExternalAttachmentDrop extends StatefulWidget {
  const ExternalAttachmentDrop({
    super.key,
    required this.child,
    required this.onDrop,
    required this.enabled,
  });

  final Widget child;
  final Future<void> Function(Future<List<DraftAttachment>> Function()) onDrop;
  final bool enabled;

  @override
  State<ExternalAttachmentDrop> createState() => _ExternalAttachmentDropState();
}

class _ExternalAttachmentDropState extends State<ExternalAttachmentDrop> {
  static const _channel = MethodChannel('rpi_work/external_drop');
  static int _generation = 0;
  int? _token;
  bool _loading = false;

  @override
  void initState() {
    super.initState();
    if (widget.enabled) _register();
  }

  @override
  void didUpdateWidget(ExternalAttachmentDrop oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.enabled == oldWidget.enabled) return;
    if (widget.enabled) {
      _register();
    } else {
      _unregister();
    }
  }

  void _register() {
    _token = ++_generation;
    _channel.setMethodCallHandler(_handle);
    unawaited(_setTarget(_token));
  }

  void _unregister() {
    if (_token != _generation) return;
    _token = null;
    _channel.setMethodCallHandler(null);
    unawaited(_setTarget(null));
  }

  static Future<void> _setTarget(int? token) async {
    try {
      await _channel.invokeMethod<void>('target', token);
    } on MissingPluginException {
      // No native drop support on this host.
    } on PlatformException {
      // File selection and clipboard remain available.
    }
  }

  Future<void> _handle(MethodCall call) async {
    final args = call.arguments;
    if (call.method != 'drop' ||
        args is! Map ||
        !mounted ||
        _loading ||
        !widget.enabled ||
        args['token'] != _token ||
        _token != _generation) {
      return;
    }
    final hit = HitTestResult();
    WidgetsBinding.instance.hitTestInView(
      hit,
      Offset(args['x'] as double, args['y'] as double),
      View.of(context).viewId,
    );
    final target = context.findRenderObject();
    if (!hit.path.any((entry) => entry.target == target)) return;
    _loading = true;
    try {
      await widget.onDrop(() async {
        final items = args['items'] as List?;
        if (items == null || items.isEmpty || items.length > 8) {
          throw const DraftAttachmentException(
            '无法读取拖入的附件，请选择最多 8 个支持的文件。',
            'Could not read the drop. Choose up to 8 supported files.',
          );
        }
        final files = [
          for (final item in items.cast<Map>())
            await DraftAttachment.fromBytes(
              item['name'] as String,
              item['bytes'] as Uint8List,
            ),
        ];
        DraftAttachment.validateCount(files);
        return files;
      });
    } finally {
      _loading = false;
    }
  }

  @override
  void dispose() {
    _unregister();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) =>
      Listener(behavior: HitTestBehavior.opaque, child: widget.child);
}
