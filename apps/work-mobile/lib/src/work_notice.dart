import 'dart:async';
import 'dart:collection';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'work_language.dart';
import 'work_theme.dart';

/// Show one notice at a time above the current route without moving the editor.
void showWorkNotice(
  BuildContext context,
  String message, {
  Duration? duration,
  ({String label, VoidCallback onPressed})? action,
  bool replace = false,
}) {
  final overlay = Overlay.maybeOf(context, rootOverlay: true);
  if (overlay == null) return;
  final queue = _queues[overlay] ??= Queue<OverlayEntry>();
  late final OverlayEntry entry;
  void dismiss() {
    if (queue.firstOrNull != entry) return;
    queue.removeFirst();
    entry.remove();
    entry.dispose();
    if (queue.isNotEmpty) overlay.insert(queue.first);
  }

  entry = OverlayEntry(
    maintainState: true,
    builder: (_) => WorkNotice._(
      message: message,
      // Keep actions available until acknowledged unless a timeout was requested.
      duration:
          duration ?? (action == null ? const Duration(seconds: 4) : null),
      dismiss: dismiss,
      action: action == null
          ? null
          : (
              label: action.label,
              onPressed: () {
                dismiss();
                if (context.mounted) action.onPressed();
              },
            ),
    ),
  );
  if (replace && queue.isNotEmpty) {
    final current = queue.removeFirst();
    current.remove();
    current.dispose();
    queue.addFirst(entry);
  } else {
    queue.addLast(entry);
  }
  if (queue.first == entry) overlay.insert(entry);
}

final _queues = Expando<Queue<OverlayEntry>>();

class WorkNotice extends StatefulWidget {
  const WorkNotice._({
    required this.message,
    required this.duration,
    required this.dismiss,
    required this.action,
  });

  final String message;
  final Duration? duration;
  final VoidCallback dismiss;
  final ({String label, VoidCallback onPressed})? action;

  @override
  State<WorkNotice> createState() => _WorkNoticeState();
}

class _WorkNoticeState extends State<WorkNotice> {
  Timer? _timer;

  @override
  void initState() {
    super.initState();
    if (widget.duration case final duration?) {
      _timer = Timer(duration, widget.dismiss);
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final style = theme.snackBarTheme;
    final media = MediaQuery.of(context);
    final available =
        media.size.height - media.viewInsets.bottom - media.padding.vertical;
    final panel = Material(
      color: style.backgroundColor ?? theme.colorScheme.surfaceContainerHigh,
      shape:
          style.shape ??
          const RoundedRectangleBorder(borderRadius: workControlRadius),
      elevation: 3,
      clipBehavior: Clip.antiAlias,
      child: Row(
        children: [
          Expanded(
            child: SingleChildScrollView(
              primary: false,
              padding: const EdgeInsetsDirectional.fromSTEB(14, 10, 4, 10),
              child: Text(
                widget.message,
                style: style.contentTextStyle ?? theme.textTheme.bodyMedium,
              ),
            ),
          ),
          if (widget.action case final action?)
            ConstrainedBox(
              constraints: BoxConstraints(maxWidth: media.size.width * .36),
              child: TextButton(
                onPressed: action.onPressed,
                child: Text(action.label, textAlign: TextAlign.center),
              ),
            ),
          IconButton(
            tooltip: context.tr('关闭通知', 'Dismiss notification'),
            onPressed: widget.dismiss,
            icon: const Icon(Icons.close, size: 18),
          ),
        ],
      ),
    );
    return Positioned(
      top: 0,
      left: 0,
      right: 0,
      child: SafeArea(
        bottom: false,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 6, 12, 0),
          child: Center(
            child: ConstrainedBox(
              constraints: BoxConstraints(
                maxWidth: 560,
                maxHeight: (available / 3).clamp(44, 160),
              ),
              child: TextFieldTapRegion(
                child: Semantics(
                  liveRegion: true,
                  onDismiss: widget.dismiss,
                  child: panel,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
