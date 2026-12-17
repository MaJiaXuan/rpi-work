import 'dart:async';
import 'dart:math' show cos, pi;

// Keep Material for focus, ink, and route behavior.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import 'node/work_node.dart';
import 'work_language.dart';
import 'work_theme.dart';
import 'work_preferences.dart';

const workWideLayoutWidth = 720.0;

bool workUsesWideLayout(BuildContext context) =>
    MediaQuery.sizeOf(context).width -
        MediaQuery.paddingOf(context).horizontal >=
    workWideLayoutWidth;

class WorkSplitView extends StatefulWidget {
  const WorkSplitView({
    super.key,
    this.sidebar,
    this.projectPane,
    required this.child,
  });
  final Widget? sidebar;
  final Widget? projectPane;
  final Widget child;
  @override
  State<WorkSplitView> createState() => _WorkSplitViewState();
}

class _WorkSplitViewState extends State<WorkSplitView> {
  double? _left;
  double _right = 340;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, constraints) {
      final scope = WorkPreferencesScope.maybeOf(context);
      final width = constraints.maxWidth;
      final files = widget.projectPane;
      final maxLeft = (width - (files == null ? 404 : 712)).clamp(240.0, 360.0);
      final left = widget.sidebar == null
          ? 0.0
          : (_left ?? scope?.preferences.sidebarWidth ?? 280).clamp(
              240.0,
              maxLeft,
            );
      final maxRight = (width - left - 420).clamp(292.0, 640.0);
      final right = _right.clamp(292.0, maxRight);
      Widget handle(bool start) => MouseRegion(
        cursor: SystemMouseCursors.resizeColumn,
        child: GestureDetector(
          key: ValueKey(start ? 'sidebar-resize' : 'files-resize'),
          behavior: HitTestBehavior.opaque,
          onHorizontalDragUpdate: (event) => setState(() {
            final delta = event.delta.dx;
            if (start) {
              _left = ((_left ?? left) + delta).clamp(240.0, maxLeft);
            } else {
              _right = (_right.clamp(292.0, maxRight) - delta).clamp(
                292.0,
                maxRight,
              );
            }
          }),
          onHorizontalDragEnd: (_) async {
            final update = scope?.update;
            if (!start || update == null || _left == null) return;
            final value = _left!.roundToDouble();
            await update((p) => p.copyWith(sidebarWidth: value));
            if (mounted && _left?.roundToDouble() == value) {
              setState(() => _left = null);
            }
          },
          child: const VerticalDivider(width: 10),
        ),
      );
      return Row(
        children: [
          if (widget.sidebar case final sidebar?) ...[
            SizedBox(width: left, child: sidebar),
            handle(true),
          ],
          Expanded(key: const ValueKey('work-main-pane'), child: widget.child),
          if (files != null) ...[
            handle(false),
            SizedBox(width: right, child: files),
          ],
        ],
      );
    },
  );
}

enum WorkNodeConnectionStatus { connected, disconnected, connecting }

class WorkNodeConnectionIndicator extends StatelessWidget {
  const WorkNodeConnectionIndicator(this.status, {super.key, this.route});

  final WorkNodeConnectionStatus status;
  final String? route;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final (label, child) = switch (status) {
      WorkNodeConnectionStatus.connected => (
        switch (route) {
          'direct' => context.tr('节点已连接 · 直连', 'Node connected · Direct'),
          null => context.tr('节点已连接', 'Node connected'),
          _ => context.tr('节点已连接 · 漫游连接', 'Node connected · Roaming'),
        },
        const WorkConnectedDot(),
      ),
      WorkNodeConnectionStatus.disconnected => (
        context.tr('节点未连接', 'Node disconnected'),
        Icon(LucideIcons300.x, size: 16, color: theme.colorScheme.error),
      ),
      WorkNodeConnectionStatus.connecting => (
        context.tr('正在连接节点', 'Connecting to node'),
        const WorkReconnectIndicator(),
      ),
    };
    return Tooltip(
      message: label,
      child: SizedBox.square(dimension: 20, child: Center(child: child)),
    );
  }
}

class WorkConnectedDot extends StatelessWidget {
  const WorkConnectedDot({super.key});

  @override
  Widget build(BuildContext context) => Icon(
    Icons.circle,
    size: 9,
    color: Theme.of(context).brightness == Brightness.dark
        ? const Color(0xff6be59e)
        : const Color(0xff086939),
  );
}

/// A collapsed section points right and an expanded section points down.
class WorkDisclosureChevron extends StatelessWidget {
  const WorkDisclosureChevron({super.key, this.expanded});

  /// Omit when the arrow is the trailing widget of an ExpansionTile.
  final bool? expanded;

  @override
  Widget build(BuildContext context) {
    Widget arrow(bool open) => Icon(
      open ? LucideIcons300.chevronDown : LucideIcons300.chevronRight,
      size: 15,
      color: Theme.of(context).colorScheme.onSurfaceVariant,
    );
    if (expanded case final open?) return arrow(open);
    final controller = ExpansibleController.of(context);
    return ListenableBuilder(
      listenable: controller,
      builder: (_, _) => arrow(controller.isExpanded),
    );
  }
}

class WorkRunningDot extends StatefulWidget {
  const WorkRunningDot({super.key});

  @override
  State<WorkRunningDot> createState() => _WorkRunningDotState();
}

class _WorkRunningDotState extends State<WorkRunningDot> {
  Timer? _pulse;
  bool _bright = true;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (MediaQuery.disableAnimationsOf(context) ||
        !TickerMode.valuesOf(context).enabled) {
      _pulse?.cancel();
      _pulse = null;
      _bright = true;
    } else {
      _pulse ??= Timer.periodic(const Duration(milliseconds: 850), (_) {
        setState(() => _bright = !_bright);
      });
    }
  }

  @override
  void dispose() {
    _pulse?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final dark = Theme.of(context).brightness == Brightness.dark;
    final (bright, dim) = dark
        ? (const Color(0xff6be59e), const Color(0xff40a56b))
        : (const Color(0xff086939), const Color(0xff24834e));
    return Center(
      child: AnimatedContainer(
        duration: _pulse == null
            ? Duration.zero
            : const Duration(milliseconds: 650),
        curve: Curves.easeInOut,
        width: 9,
        height: 9,
        decoration: BoxDecoration(
          shape: BoxShape.circle,
          color: _bright ? bright : dim,
        ),
      ),
    );
  }
}

String _lastSync(BuildContext context, DateTime date) {
  final local = date.toLocal();
  final formats = MaterialLocalizations.of(context);
  final time = formats.formatTimeOfDay(
    TimeOfDay.fromDateTime(local),
    alwaysUse24HourFormat: true,
  );
  final stamp = DateUtils.isSameDay(local, DateTime.now())
      ? time
      : '${formats.formatCompactDate(local)} $time';
  return context.tr('上次同步 $stamp', 'Last synced $stamp');
}

class WorkReconnectIndicator extends StatelessWidget {
  const WorkReconnectIndicator({
    super.key,
    this.connected = false,
    this.latency,
  });

  final bool connected;
  final Duration? latency;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final dark = theme.brightness == Brightness.dark;
    final ms = latency?.inMilliseconds;
    final color = !connected
        ? (dark ? const Color(0xff78bcff) : const Color(0xff1769b0))
        : switch (ms) {
            final int value when value >= 400 => theme.colorScheme.error,
            final int value when value >= 150 =>
              dark ? const Color(0xffffd166) : const Color(0xff896000),
            _ => dark ? const Color(0xff6be59e) : const Color(0xff086939),
          };
    Widget bars(double? phase) => Row(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.end,
      spacing: 2.5,
      children: [
        for (var i = 0; i < 3; i++)
          Container(
            width: 3,
            height: 5.0 + 4 * i,
            decoration: BoxDecoration(
              color: color.withValues(
                alpha: phase == null
                    ? 1
                    : .7 + .3 * cos(2 * pi * (phase - i / 3)),
              ),
              borderRadius: BorderRadius.circular(1.5),
            ),
          ),
      ],
    );
    if (connected || MediaQuery.disableAnimationsOf(context)) return bars(null);
    return RepeatingAnimationBuilder<double>(
      animatable: Tween(begin: 0.0, end: 1.0),
      duration: const Duration(milliseconds: 1200),
      builder: (_, phase, _) => bars(phase),
    );
  }
}

enum WorkConnectionIssue {
  signIn,
  certificate,
  offline,
  retrying,
  disconnected;

  static WorkConnectionIssue? of(NodeRecovery recovery, {bool signIn = false}) {
    if (signIn || recovery.blocked == LinkFailure.authorization) {
      return WorkConnectionIssue.signIn;
    }
    if (recovery.blocked == LinkFailure.certificate) return certificate;
    if (recovery.offline) return offline;
    if (recovery.waiting) return retrying;
    return null;
  }

  String label(BuildContext context) => switch (this) {
    signIn => context.tr('登录已失效', 'Sign-in expired'),
    certificate => context.tr('节点证书验证失败', 'Certificate verification failed'),
    offline => context.tr(
      '当前离线，网络恢复后自动连接',
      'Offline. Reconnects automatically.',
    ),
    retrying => context.tr('连接中断，稍后自动重连', 'Disconnected. Retrying soon…'),
    disconnected => context.tr('连接已断开', 'Connection lost'),
  };
}

class WorkOfflineNotice extends StatelessWidget {
  const WorkOfflineNotice({
    super.key,
    this.syncedAt,
    this.reconnecting = false,
    this.blocked = false,
    this.compact = false,
    this.restored = false,
    this.showIndicator = true,
    required this.label,
    required this.actionLabel,
    required this.onPressed,
  });

  final DateTime? syncedAt;
  final bool reconnecting;
  final bool blocked;
  final bool compact;
  final bool restored;
  final bool showIndicator;
  final String label;
  final String? actionLabel;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return ColoredBox(
      color: blocked
          ? Color.alphaBlend(
              colors.error.withValues(alpha: 0.12),
              colors.surface,
            )
          : colors.surfaceContainerLow,
      child: Padding(
        padding: const EdgeInsetsDirectional.only(start: 12, end: 6),
        child: Row(
          spacing: 8,
          children: [
            if (showIndicator)
              SizedBox.square(
                dimension: 20,
                child: Center(
                  child: reconnecting
                      ? const WorkReconnectIndicator()
                      : restored
                      ? const WorkConnectedDot()
                      : Icon(
                          LucideIcons300.unplug,
                          size: 16,
                          color: blocked
                              ? colors.error
                              : colors.onSurfaceVariant,
                        ),
                ),
              ),
            Expanded(
              child: Semantics(
                liveRegion: true,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      label,
                      maxLines: compact ? 2 : null,
                      overflow: compact ? TextOverflow.ellipsis : null,
                      style: compact
                          ? theme.textTheme.labelSmall
                          : theme.textTheme.bodySmall,
                    ),
                    if (syncedAt case final DateTime date when !compact)
                      Text(
                        _lastSync(context, date),
                        style: theme.textTheme.labelSmall?.copyWith(
                          color: colors.onSurfaceVariant,
                        ),
                      ),
                  ],
                ),
              ),
            ),
            if (actionLabel case final action?)
              if (compact)
                IconButton(
                  tooltip: action,
                  constraints: const BoxConstraints.tightFor(
                    width: 44,
                    height: 36,
                  ),
                  padding: EdgeInsets.zero,
                  onPressed: onPressed,
                  icon: Icon(
                    blocked
                        ? LucideIcons300.circleAlert
                        : LucideIcons300.refreshCw,
                    size: 16,
                  ),
                )
              else
                TextButton(onPressed: onPressed, child: Text(action))
            else
              SizedBox(height: compact ? 28 : 48),
          ],
        ),
      ),
    );
  }
}

// Keep the input anchored when the first reply introduces the usage row.
double workComposerFooterHeight(BuildContext context) {
  final label = Theme.of(context).textTheme.labelSmall!;
  final fontSize = MediaQuery.textScalerOf(context).scale(label.fontSize!);
  final lineHeight = (fontSize * (label.height ?? 1)).ceilToDouble();
  return (lineHeight + 8).clamp(32.0, double.infinity);
}

InputDecoration workComposerDecoration(BuildContext context, String hint) {
  final theme = Theme.of(context);
  return InputDecoration(
    isCollapsed: true,
    constraints: const BoxConstraints(minHeight: 48),
    contentPadding: const EdgeInsetsDirectional.only(end: 6),
    border: InputBorder.none,
    enabledBorder: InputBorder.none,
    focusedBorder: InputBorder.none,
    hintText: hint,
    hintStyle: theme.textTheme.bodyLarge?.copyWith(
      color: theme.colorScheme.onSurfaceVariant,
    ),
    filled: false,
  );
}

/// The welcome draft and an open conversation share the same editor geometry.
class WorkComposerLayout extends StatelessWidget {
  const WorkComposerLayout({
    super.key,
    required this.focused,
    required this.availableHeight,
    required this.inline,
    required this.attach,
    required this.editor,
    required this.actions,
    this.attachments = const [],
    this.delivery,
    this.runtime,
  });

  final bool focused;
  final double availableHeight;
  final bool inline;
  final Widget attach;
  final Widget editor;
  final List<Widget> actions;
  final List<Widget> attachments;
  final WorkDraftStatus? delivery;
  final Widget? runtime;

  @override
  Widget build(BuildContext context) {
    final compact = availableHeight < 300;
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 0),
      child: WorkComposerFrame(
        focused: focused,
        child: Padding(
          padding: EdgeInsets.fromLTRB(12, compact ? 3 : 6, 6, 3),
          child: Flex(
            direction: inline ? Axis.horizontal : Axis.vertical,
            crossAxisAlignment: inline
                ? CrossAxisAlignment.center
                : CrossAxisAlignment.stretch,
            mainAxisSize: MainAxisSize.min,
            children: [
              if (inline) attach,
              if (!inline && attachments.isNotEmpty)
                SizedBox(
                  height: 48,
                  child: ListView(
                    primary: false,
                    scrollDirection: Axis.horizontal,
                    children: attachments,
                  ),
                ),
              Flexible(
                flex: inline ? 1 : 0,
                child: ConstrainedBox(
                  constraints: BoxConstraints(
                    maxHeight: compact
                        ? (availableHeight * 0.65 - 22).clamp(48.0, 112.0)
                        : double.infinity,
                  ),
                  child: editor,
                ),
              ),
              Row(
                mainAxisAlignment: MainAxisAlignment.end,
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (!inline) ...[
                    attach,
                    Expanded(child: runtime ?? const SizedBox.shrink()),
                    if (delivery != null)
                      Expanded(
                        flex: 2,
                        child: Align(
                          alignment: AlignmentDirectional.centerEnd,
                          heightFactor: 1,
                          child: delivery,
                        ),
                      ),
                  ] else
                    ?delivery,
                  ...actions,
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class WorkComposerFrame extends StatelessWidget {
  const WorkComposerFrame({
    super.key,
    required this.focused,
    required this.child,
  });

  final bool focused;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: colors.surface,
        borderRadius: workComposerRadius,
        border: Border.all(
          color: focused ? colors.onSurfaceVariant : colors.outline,
        ),
      ),
      child: child,
    );
  }
}

enum DraftDelivery {
  waiting,
  sending,
  waitingToCheck,
  checking,
  offlineDraft,
  failed,
  unconfirmed,
}

/// Keep delivery feedback beside the editable draft, including image-only sends.
class WorkDraftStatus extends StatelessWidget {
  const WorkDraftStatus(
    this.delivery, {
    super.key,
    required this.retry,
    required this.inline,
  });

  final DraftDelivery delivery;
  final VoidCallback? retry;
  final bool inline;

  @override
  Widget build(BuildContext context) {
    final pending = switch (delivery) {
      DraftDelivery.failed || DraftDelivery.unconfirmed => false,
      _ => true,
    };
    final label = switch (delivery) {
      DraftDelivery.waiting => context.tr('等待发送中', 'Waiting to send'),
      DraftDelivery.sending => context.tr('发送中', 'Sending'),
      DraftDelivery.waitingToCheck => context.tr(
        '重连后核对发送结果',
        'Check delivery after reconnecting',
      ),
      DraftDelivery.checking => context.tr('正在核对发送结果…', 'Checking delivery…'),
      DraftDelivery.offlineDraft => context.tr('草稿未发送', 'Draft not sent'),
      DraftDelivery.failed => context.tr('发送失败，点击重发', 'Failed. Tap to retry'),
      DraftDelivery.unconfirmed => context.tr('结果未确认，点击核对', 'Check delivery'),
    };
    final colors = Theme.of(context).colorScheme;
    final color = pending ? colors.onSurfaceVariant : colors.error;
    final icon = Icon(
      pending ? LucideIcons300.clock : LucideIcons300.circleAlert,
      color: color,
      size: 18,
    );
    final tooltip = pending ? label : context.tr('重新发送', 'Retry send');
    return Semantics(
      liveRegion: true,
      child: Tooltip(
        message: tooltip,
        child: TextButton(
          onPressed: pending ? null : retry,
          style: TextButton.styleFrom(
            minimumSize: const Size(48, 48),
            padding: const EdgeInsets.symmetric(horizontal: 6),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              icon,
              if (!inline) ...[
                const SizedBox(width: 5),
                Flexible(
                  child: Text(
                    label,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: Theme.of(context).textTheme.labelMedium
                        ?.copyWith(color: color),
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class WorkComposerAction extends StatelessWidget {
  const WorkComposerAction({
    super.key,
    required this.tooltip,
    required this.onPressed,
    required this.icon,
    required this.primary,
    this.loading = false,
    this.stopping = false,
  });

  final String tooltip;
  final VoidCallback? onPressed;
  final IconData icon;
  final bool primary;
  final bool loading;
  final bool stopping;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return IconButton(
      tooltip: tooltip,
      onPressed: onPressed,
      style: IconButton.styleFrom(
        padding: EdgeInsets.zero,
        minimumSize: const Size.square(48),
        shape: const CircleBorder(),
      ),
      icon: DecoratedBox(
        decoration: BoxDecoration(
          shape: BoxShape.circle,
          color: primary ? colors.onSurface : colors.surfaceContainerHighest,
        ),
        child: SizedBox.square(
          dimension: 32,
          child: Center(
            child: stopping
                ? const _StoppingIndicator()
                : loading
                ? SizedBox.square(
                    dimension: 15,
                    child: CircularProgressIndicator(
                      strokeWidth: 2,
                      color: colors.onSurfaceVariant,
                    ),
                  )
                : Icon(
                    icon,
                    size: 17,
                    color: primary ? colors.surface : colors.onSurfaceVariant,
                  ),
          ),
        ),
      ),
    );
  }
}

class _StoppingIndicator extends StatelessWidget {
  const _StoppingIndicator();

  @override
  Widget build(BuildContext context) {
    final color = Theme.of(context).colorScheme.onSurfaceVariant;
    return RepeatingAnimationBuilder<double>(
      animatable: Tween(begin: 0.0, end: 2 * pi),
      duration: const Duration(milliseconds: 900),
      paused: MediaQuery.disableAnimationsOf(context),
      builder: (_, angle, child) =>
          Transform.rotate(angle: angle, child: child),
      // The arc length is decorative. The button announces the stopping state.
      child: ExcludeSemantics(
        child: SizedBox.square(
          dimension: 15,
          child: CircularProgressIndicator(
            value: .75,
            strokeWidth: 1.5,
            strokeCap: StrokeCap.round,
            padding: EdgeInsets.zero,
            color: color,
            backgroundColor: color.withValues(alpha: .25),
          ),
        ),
      ),
    );
  }
}

Future<T?> showWorkPanel<T>(
  BuildContext context, {
  required String title,
  String? englishTitle,
  required WidgetBuilder builder,
  bool avoidKeyboard = false,
}) {
  Widget panel(BuildContext context, {bool centered = false}) => ConstrainedBox(
    constraints: BoxConstraints(
      maxHeight: MediaQuery.sizeOf(context).height * 0.78,
    ),
    child: WorkPanel(
      title: englishTitle == null ? title : context.tr(title, englishTitle),
      centered: centered,
      child: builder(context),
    ),
  );

  if (workUsesWideLayout(context) && MediaQuery.sizeOf(context).height >= 600) {
    return showDialog<T>(
      context: context,
      useRootNavigator: false,
      builder: (context) => Dialog(
        insetPadding: const EdgeInsets.symmetric(horizontal: 24, vertical: 16),
        backgroundColor: Colors.transparent,
        elevation: 0,
        child: SizedBox(width: 560, child: panel(context, centered: true)),
      ),
    );
  }

  return showModalBottomSheet<T>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    showDragHandle: false,
    backgroundColor: Colors.transparent,
    elevation: 0,
    constraints: const BoxConstraints(maxWidth: 560),
    builder: (context) => avoidKeyboard
        ? Padding(
            padding: EdgeInsets.only(
              bottom: MediaQuery.viewInsetsOf(context).bottom,
            ),
            child: panel(context),
          )
        : panel(context),
  );
}

class WorkPanel extends StatelessWidget {
  const WorkPanel({
    super.key,
    required this.title,
    required this.child,
    this.centered = false,
  });

  final String title;
  final Widget child;
  final bool centered;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return Material(
      color: colors.surface,
      shape: RoundedRectangleBorder(
        borderRadius: centered
            ? workPanelRadius
            : const BorderRadius.vertical(top: Radius.circular(12)),
        side: BorderSide(color: colors.outlineVariant),
      ),
      clipBehavior: Clip.antiAlias,
      child: SafeArea(
        top: false,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ColoredBox(
              color: colors.surfaceContainerLow,
              child: Padding(
                padding: const EdgeInsetsDirectional.only(start: 16, end: 6),
                child: Row(
                  children: [
                    Expanded(
                      child: Semantics(
                        header: true,
                        child: Text(title, style: theme.textTheme.titleMedium),
                      ),
                    ),
                    IconButton(
                      tooltip: context.tr('关闭', 'Close'),
                      onPressed: () => Navigator.pop(context),
                      icon: const Icon(LucideIcons300.x),
                    ),
                  ],
                ),
              ),
            ),
            const Divider(),
            Flexible(
              child: SingleChildScrollView(
                padding: const EdgeInsets.all(12),
                child: child,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class WorkPanelAction extends StatelessWidget {
  const WorkPanelAction({
    super.key,
    required this.icon,
    required this.label,
    this.description,
    this.descriptionWidget,
    this.indicators = const [],
    this.selected = false,
    this.destructive = false,
    required this.onPressed,
  });

  final IconData icon;
  final String label;
  final String? description;
  final Widget? descriptionWidget;
  final List<Widget> indicators;
  final bool selected;
  final bool destructive;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return SizedBox(
      width: double.infinity,
      child: MergeSemantics(
        child: TextButton(
          onPressed: onPressed,
          style: TextButton.styleFrom(
            minimumSize: const Size(44, 48),
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            backgroundColor: selected ? colors.surfaceContainerHighest : null,
            disabledForegroundColor: colors.onSurfaceVariant,
            foregroundColor: destructive ? colors.error : null,
          ),
          child: Semantics(
            selected: selected,
            child: Row(
              children: [
                Icon(icon, size: 17, color: colors.onSurfaceVariant),
                const SizedBox(width: 10),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(label, maxLines: 2, overflow: TextOverflow.ellipsis),
                      if (descriptionWidget case final content?)
                        content
                      else if (description case final detail?
                          when detail.isNotEmpty)
                        Text(
                          detail,
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.labelMedium?.copyWith(
                            color: colors.onSurfaceVariant,
                          ),
                        ),
                    ],
                  ),
                ),
                ...indicators,
                if (selected) const Icon(LucideIcons300.check, size: 16),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class WorkDialog extends StatelessWidget {
  const WorkDialog({
    super.key,
    required this.title,
    required this.content,
    required this.actions,
  });

  final String title;
  final Widget content;
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return Dialog(
      backgroundColor: colors.surface,
      elevation: 0,
      insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 12),
      constraints: const BoxConstraints(maxWidth: 420),
      clipBehavior: Clip.antiAlias,
      shape: RoundedRectangleBorder(
        borderRadius: workPanelRadius,
        side: BorderSide(color: colors.outlineVariant),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ColoredBox(
            color: colors.surfaceContainerLow,
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 12),
              child: Semantics(
                header: true,
                child: Text(title, style: theme.textTheme.titleMedium),
              ),
            ),
          ),
          const Divider(),
          Flexible(
            child: SingleChildScrollView(
              padding: const EdgeInsets.all(16),
              child: DefaultTextStyle.merge(
                style: theme.textTheme.bodyMedium,
                child: content,
              ),
            ),
          ),
          const Divider(),
          Padding(
            padding: const EdgeInsets.all(8),
            child: OverflowBar(
              alignment: MainAxisAlignment.end,
              overflowAlignment: OverflowBarAlignment.end,
              spacing: 8,
              overflowSpacing: 4,
              children: actions,
            ),
          ),
        ],
      ),
    );
  }
}

Widget workEditableMenu(BuildContext context, EditableTextState editor) =>
    workSelectionMenu(
      context,
      editor.contextMenuAnchors,
      editor.contextMenuButtonItems,
    );

Widget workReadOnlyMenu(BuildContext context, SelectableRegionState region) =>
    workSelectionMenu(
      context,
      region.contextMenuAnchors,
      region.contextMenuButtonItems,
    );

Widget workSelectionMenu(
  BuildContext context,
  TextSelectionToolbarAnchors anchors,
  List<ContextMenuButtonItem> buttons,
) {
  if (buttons.isEmpty) return const SizedBox.shrink();
  return TextSelectionToolbar(
    anchorAbove: anchors.primaryAnchor,
    anchorBelow: anchors.secondaryAnchor ?? anchors.primaryAnchor,
    toolbarBuilder: (context, child) {
      final colors = Theme.of(context).colorScheme;
      return Material(
        color: colors.surface,
        elevation: 3,
        shadowColor: colors.scrim.withValues(alpha: 0.24),
        shape: RoundedRectangleBorder(
          borderRadius: workControlRadius,
          side: BorderSide(color: colors.outline),
        ),
        clipBehavior: Clip.antiAlias,
        child: child,
      );
    },
    children: [
      for (final button in buttons)
        TextButton(
          onPressed: button.onPressed,
          child: Text(
            AdaptiveTextSelectionToolbar.getButtonLabel(context, button),
          ),
        ),
    ],
  );
}

/// Localizes messages generated by the node client and preserves other details.
String workNodeErrorLabel(BuildContext context, NodeException error) {
  final (chinese, english) = workNodeErrorTranslation(error);
  return context.tr(chinese, english);
}

(String, String) workNodeErrorTranslation(NodeException error) {
  final message = error.message;
  final status = error.status;
  return switch (message) {
    '授权已取消，请重新扫码。' => (
      message,
      'Authorization was canceled. Scan the code again.',
    ),
    '共享登录的用户名为 work。' => (message, 'The shared username is work.'),
    '请输入共享密码。' => (message, 'Enter the shared password.'),
    '请输入完整的 HTTPS 节点地址。' => (message, 'Enter the full HTTPS node address.'),
    'The node certificate could not be verified. Scan a new code on the computer.' =>
      ('无法核验节点证书。请在电脑上重新签发二维码并扫码。', message),
    'The node certificate could not be verified.' => ('无法核验节点证书。', message),
    '请使用已开启「工作协同」的 RPI Work 节点地址。' || '请使用已开启「工作协同」的 WorkrPi 节点地址。' => (
      '请使用已开启「工作协同」的 WorkrPi 节点地址。',
      'Enter the address of a WorkrPi node with Work Collaboration enabled.',
    ),
    '登录已取消。' => (message, 'Sign-in was canceled.'),
    '登录未获授权，请检查电脑上的共享密码。' => (
      message,
      'Sign-in was denied. Check the shared password on your computer.',
    ),
    '登录尝试过多，请稍后重试。' => (message, 'Too many sign-in attempts. Try again later.'),
    '节点拒绝了会话操作。' => (message, 'The node rejected the session action.'),
    '节点拒绝了会话配置。' => (message, 'The node rejected the session configuration.'),
    '节点拒绝了停止操作。' => (message, 'The node rejected the stop request.'),
    '节点拒绝恢复会话。' => (message, 'The node rejected the request to resume.'),
    '节点拒绝了队列操作。' => (message, 'The node rejected the queue action.'),
    '请输入 1 至 120 个字符的会话名称，且不要包含控制字符。' => (
      message,
      'Enter a session name of 1 to 120 characters without control characters.',
    ),
    '无效的项目 ID。' => (message, 'Invalid project ID.'),
    '无效的项目路径。' => (message, 'Invalid project path.'),
    '节点返回了重复的目录游标。' => (
      message,
      'The node returned a duplicate directory cursor.',
    ),
    'The request contains an unsupported value.' => ('请求包含不支持的值。', message),
    'Invalid session ID.' => ('无效的会话 ID。', message),
    'Invalid historical entry ID.' => ('无效的历史条目 ID。', message),
    'The node returned an invalid response.' => ('节点返回了无效的响应。', message),
    'The node did not respond in time.' => ('节点响应超时。', message),
    'The connection to the node failed.' => ('无法连接到节点。', message),
    'Enter a fresh code from your authenticator.' => (
      '请输入验证器上的有效验证码。',
      message,
    ),
    'Pairing code has expired. Scan a new code.' => ('授权码已过期，请重新扫码。', message),
    'The pairing code does not match a node with sharing enabled.' => (
      '授权码与已开启「工作协同」的节点不匹配。',
      message,
    ),
    'The address belongs to a different node.' => ('此地址对应的节点已变更。', message),
    'The node did not confirm authorization.' => ('节点未确认授权。', message),
    'Node authorization has ended.' => ('节点授权已结束。', message),
    'Node authorization was denied or has ended.' => ('节点授权被拒绝或已结束。', message),
    'The node returned a redirect.' => ('节点返回了重定向。', message),
    'The node received too many requests.' => ('节点收到过多请求。', message),
    _
        when status != null &&
            message == 'The node request failed (HTTP $status).' =>
      ('节点请求失败（HTTP $status）。', message),
    _ => (message, message),
  };
}
