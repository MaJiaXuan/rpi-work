part of 'transcript.dart';

class _MessageImage extends StatelessWidget {
  const _MessageImage({
    required this.bytes,
    required this.index,
    required this.multiple,
  });

  final Uint8List bytes;
  final int index;
  final bool multiple;

  Widget _image({bool fullscreen = false}) {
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

  void _open(BuildContext context) {
    showDialog<void>(
      context: context,
      builder: (context) => Dialog.fullscreen(
        backgroundColor: Colors.black,
        child: Stack(
          fit: StackFit.expand,
          children: [
            InteractiveViewer(maxScale: 6, child: _image(fullscreen: true)),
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
      onTap: () => _open(context),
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
          child: _image(),
        ),
      ),
    ),
  );
}
