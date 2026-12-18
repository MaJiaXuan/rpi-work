import 'dart:ui' show PointerDeviceKind;

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import 'work_context_menu.dart';
import 'work_controls.dart';
import 'work_language.dart';
import 'work_notice.dart';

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
  showWorkNotice(context, feedback, replace: true);
}

final _webAuthority = RegExp(r'^https?://([^/?#]+)', caseSensitive: false);
final _invalidLinkCharacters = RegExp(r'[\\\s\x00-\x1f\x7f-\x9f]');

Future<void> openWorkWebLink(BuildContext context, String? href) async {
  if (href == null || _invalidLinkCharacters.hasMatch(href)) return;
  final authority = _webAuthority.firstMatch(href)?.group(1);
  if (authority == null || authority.contains('@')) return;
  final uri = Uri.tryParse(href);
  if (uri == null || uri.host.isEmpty || uri.userInfo.isNotEmpty) return;
  try {
    if (await launchUrl(uri, mode: LaunchMode.externalApplication)) return;
  } on Exception {
    // Report the same failure when no browser can open the link.
  }
  if (context.mounted) {
    showWorkNotice(context, context.tr('无法打开链接。', 'Could not open the link.'));
  }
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
