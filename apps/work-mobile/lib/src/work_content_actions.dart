import 'dart:ui' show PointerDeviceKind;

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'work_context_menu.dart';
import 'work_controls.dart';
import 'work_language.dart';

export 'work_context_menu.dart' show WorkMenuItem;

class WorkContentActions {
  const WorkContentActions(this.title, this.items);

  final String title;
  final List<WorkMenuItem<VoidCallback>> items;

  Future<void> show(BuildContext context, [Offset? position]) async {
    final action = await showWorkContextMenu<VoidCallback>(
      context,
      title: title,
      items: items,
      position: position,
    );
    if (context.mounted) action?.call();
  }

  Widget region(BuildContext context, Widget child) => items.isEmpty
      ? child
      : GestureDetector(
          behavior: HitTestBehavior.opaque,
          onLongPressStart: (event) => show(context, event.globalPosition),
          onSecondaryTapUp: (event) => show(context, event.globalPosition),
          child: child,
        );

  Widget button() => Builder(
    builder: (context) => IconButton(
      icon: const Icon(Icons.more_horiz, size: 18),
      tooltip: title,
      onPressed: () {
        final box = context.findRenderObject() as RenderBox?;
        final position = box?.localToGlobal(Offset(0, box.size.height));
        show(context, position);
      },
    ),
  );

  Widget selectionMenu(
    BuildContext context,
    TextSelectionToolbarAnchors anchors,
    List<ContextMenuButtonItem> buttons,
    VoidCallback hide,
  ) => workSelectionMenu(context, anchors, [
    ...buttons,
    for (final item in items)
      ContextMenuButtonItem(
        label: item.label,
        onPressed: item.enabled
            ? () {
                hide();
                item.value();
              }
            : null,
      ),
  ]);
}

WorkMenuItem<VoidCallback> workCopyItem(
  BuildContext context,
  String label,
  String text, {
  String? feedback,
  bool enabled = true,
}) => WorkMenuItem(
  label: label,
  value: () => copyWorkContent(context, text, feedback: feedback),
  icon: Icons.copy_outlined,
  enabled: enabled,
);

Future<void> copyWorkContent(
  BuildContext context,
  String text, {
  String? feedback,
}) async {
  try {
    await Clipboard.setData(ClipboardData(text: text));
  } on PlatformException {
    if (!context.mounted) return;
    feedback = context.tr('复制失败，请重试。', 'Could not copy. Try again.');
  }
  if (!context.mounted || feedback == null) return;
  final messenger = ScaffoldMessenger.maybeOf(context);
  messenger?.hideCurrentSnackBar();
  messenger?.showSnackBar(SnackBar(content: Text(feedback)));
}

/// Keeps the action's space stable without leaving a hidden tap or focus target.
class WorkHoverAction extends StatefulWidget {
  const WorkHoverAction({
    super.key,
    required this.item,
    required this.builder,
    this.placeholder,
  });

  final WorkMenuItem<VoidCallback> item;
  final Widget Function(Widget action) builder;
  final Widget? placeholder;

  @override
  State<WorkHoverAction> createState() => _WorkHoverActionState();
}

class _WorkHoverActionState extends State<WorkHoverAction> {
  // Hover updates only the slot, keeping selectable Markdown intact.
  final _hovered = ValueNotifier(false);

  @override
  void dispose() {
    _hovered.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final item = widget.item;
    return MouseRegion(
      onEnter: (event) {
        if (event.kind == PointerDeviceKind.mouse) {
          _hovered.value = true;
        }
      },
      onExit: (event) {
        if (event.kind == PointerDeviceKind.mouse) {
          _hovered.value = false;
        }
      },
      child: widget.builder(
        SizedBox.square(
          dimension: 32,
          child: ValueListenableBuilder<bool>(
            valueListenable: _hovered,
            builder: (_, hovered, _) => hovered && item.enabled
                ? IconButton(
                    tooltip: item.label,
                    padding: EdgeInsets.zero,
                    icon: Icon(item.icon, size: 16),
                    onPressed: item.value,
                  )
                : Center(child: widget.placeholder),
          ),
        ),
      ),
    );
  }
}
