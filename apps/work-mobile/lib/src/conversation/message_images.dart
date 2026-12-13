import 'dart:typed_data';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import '../work_language.dart';
import '../work_theme.dart';

class MessageImage extends StatelessWidget {
  const MessageImage({
    super.key,
    required this.bytes,
    required this.index,
    required this.multiple,
  });

  final Uint8List bytes;
  final int index;
  final bool multiple;

  static Widget _image(
    Uint8List bytes, {
    bool fullscreen = false,
    bool multiple = false,
  }) {
    final side = fullscreen
        ? 2400
        : multiple
        ? 384
        : 840;
    return Image(
      image: ResizeImage(
        MemoryImage(bytes),
        width: side,
        height: side,
        policy: ResizeImagePolicy.fit,
      ),
      fit: multiple && !fullscreen ? BoxFit.cover : BoxFit.contain,
      errorBuilder: (context, _, _) => Center(
        widthFactor: 1,
        heightFactor: 1,
        child: Text(
          context.tr('[图片附件]', '[Image attachment]'),
          style: TextStyle(color: fullscreen ? Colors.white : null),
        ),
      ),
    );
  }

  static void showPreview(BuildContext context, Uint8List bytes) {
    showDialog<void>(
      context: context,
      builder: (context) => Dialog.fullscreen(
        backgroundColor: Colors.black,
        child: Stack(
          fit: StackFit.expand,
          children: [
            InteractiveViewer(
              maxScale: 6,
              child: _image(bytes, fullscreen: true),
            ),
            SafeArea(
              child: Align(
                alignment: AlignmentDirectional.topEnd,
                child: Padding(
                  padding: const EdgeInsets.all(8),
                  child: IconButton.filled(
                    style: IconButton.styleFrom(
                      backgroundColor: Colors.black54,
                      foregroundColor: Colors.white,
                    ),
                    tooltip: context.tr('关闭图片', 'Close image'),
                    onPressed: () => Navigator.pop(context),
                    icon: const Icon(LucideIcons300.x),
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: context.tr('查看图片 ${index + 1}', 'View image ${index + 1}'),
    child: GestureDetector(
      onTap: () => showPreview(context, bytes),
      child: ClipRRect(
        borderRadius: workControlRadius,
        child: ConstrainedBox(
          constraints: multiple
              ? const BoxConstraints.tightFor(width: 96, height: 96)
              : const BoxConstraints(
                  minWidth: 64,
                  minHeight: 64,
                  maxWidth: 280,
                  maxHeight: 240,
                ),
          child: _image(bytes, multiple: multiple),
        ),
      ),
    ),
  );
}
