// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'work_controls.dart';

class WorkMenuItem<T> {
  const WorkMenuItem({
    required this.value,
    required this.label,
    required this.icon,
    this.enabled = true,
    this.destructive = false,
  });

  final T value;
  final String label;
  final IconData icon;
  final bool enabled;
  final bool destructive;
}

Future<T?> showWorkContextMenu<T>(
  BuildContext context, {
  required String title,
  required List<WorkMenuItem<T>> items,
  Offset? position,
}) {
  if (position == null) {
    return showWorkPanel<T>(
      context,
      title: title,
      builder: (panel) => Column(
        children: [
          for (final item in items)
            WorkPanelAction(
              icon: item.icon,
              label: item.label,
              destructive: item.destructive,
              onPressed: item.enabled
                  ? () => Navigator.pop(panel, item.value)
                  : null,
            ),
        ],
      ),
    );
  }
  final overlay =
      Navigator.of(context).overlay!.context.findRenderObject()! as RenderBox;
  final anchor = overlay.globalToLocal(position);
  return showMenu<T>(
    context: context,
    semanticLabel: title,
    position: RelativeRect.fromRect(
      anchor & Size.zero,
      Offset.zero & overlay.size,
    ),
    items: [
      for (final item in items)
        PopupMenuItem<T>(
          value: item.value,
          enabled: item.enabled,
          child: Row(
            children: [
              Icon(
                item.icon,
                size: 18,
                color: item.destructive && item.enabled
                    ? Theme.of(context).colorScheme.error
                    : null,
              ),
              const SizedBox(width: 12),
              Flexible(child: Text(item.label)),
            ],
          ),
        ),
    ],
  );
}
