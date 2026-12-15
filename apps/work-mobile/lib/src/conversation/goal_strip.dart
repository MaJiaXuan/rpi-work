part of 'conversation.dart';

/// Reads and writes are scoped to the current session. Never put Goal commands
/// into the prompt pipeline or the queue of user follow-ups.
class _GoalStrip extends StatefulWidget {
  const _GoalStrip({
    required super.key,
    required this.node,
    required this.id,
    required this.online,
    required this.generation,
    required this.current,
    required this.updates,
    required this.canChange,
    required this.onBusy,
    required this.onError,
  });
  final WorkNode node;
  final String id;
  final bool online;
  final int generation;
  final bool Function() current;
  final Listenable updates;
  final bool Function() canChange;
  final ValueChanged<bool> onBusy;
  final ValueChanged<NodeException> onError;

  @override
  State<_GoalStrip> createState() => _GoalStripState();
}

class _GoalStripState extends State<_GoalStrip> {
  SessionGoal? _goal;
  Timer? _timer;
  int _revision = 0;
  bool? _supported;
  bool _stale = false;
  bool _reading = false;
  bool _again = false;
  bool _writing = false;

  @override
  void initState() {
    super.initState();
    widget.updates.addListener(_refresh);
    _refresh();
  }

  @override
  void didUpdateWidget(_GoalStrip oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.online != oldWidget.online ||
        widget.generation != oldWidget.generation) {
      _revision++;
      _timer?.cancel();
      _stale = true;
      _supported = null;
      _refresh();
    }
  }

  @override
  void dispose() {
    widget.updates.removeListener(_refresh);
    _timer?.cancel();
    super.dispose();
  }

  bool _current(int revision) =>
      mounted && revision == _revision && widget.online && widget.current();

  void _schedule() {
    if (_again) {
      _again = false;
      _refresh();
    } else if (widget.online && _goal != null) {
      _timer = Timer(const Duration(seconds: 10), _refresh);
    }
  }

  Future<void> _refresh() async {
    if (!widget.online || _supported == false) return;
    if (_reading || _writing) {
      _again = true;
      return;
    }
    _timer?.cancel();
    final revision = _revision;
    _reading = true;
    try {
      if (_supported == null) {
        final supported = await widget.node.hasGoalCommand(widget.id);
        if (!_current(revision)) return;
        _supported = supported;
        if (!supported) {
          if (_goal != null) setState(() => _goal = null);
          return;
        }
      }
      final goal = await widget.node.sessionGoal(widget.id);
      if (!_current(revision)) return;
      setState(() {
        _goal = goal;
        _stale = false;
      });
    } on NodeException catch (error) {
      if (!_current(revision)) return;
      setState(() => _stale = true);
      if (error.authorizationLost || error is NodeCertificateException) {
        widget.onError(error);
      }
    } finally {
      _reading = false;
      if (mounted) _schedule();
    }
  }

  bool get _enabled =>
      widget.online && !_stale && !_writing && widget.canChange();

  Future<void> _change(SessionGoal goal, GoalAction action) async {
    if (!_enabled) return;
    final revision = _revision;
    ({String title, String notes})? edit;
    if (action == GoalAction.clear) {
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(context.tr('清除目标？', 'Clear goal?')),
          content: SingleChildScrollView(
            child: Text(
              context.tr(
                '清除后无法恢复。后续消息和草稿会保留。\n\n${goal.title}',
                'This cannot be undone. Follow-ups and drafts will be kept.\n\n${goal.title}',
              ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: Text(context.tr('取消', 'Cancel')),
            ),
            TextButton(
              onPressed: () => Navigator.pop(context, true),
              child: Text(context.tr('清除目标', 'Clear Goal')),
            ),
          ],
        ),
      );
      if (confirmed != true) return;
    } else if (action == GoalAction.start) {
      edit = await showDialog<({String title, String notes})>(
        context: context,
        builder: (_) => _EditGoal(goal),
      );
      if (edit == null) return;
    }
    if (!_current(revision) || !_enabled || !goal.matches(_goal)) {
      if (mounted) _warn();
      return;
    }
    _timer?.cancel();
    // Invalidate any earlier poll so it cannot undo the confirmed result.
    final write = ++_revision;
    final busy = widget.onBusy;
    setState(() => _writing = true);
    busy(true);
    try {
      final updated = await widget.node.changeGoal(
        widget.id,
        goal,
        action,
        title: edit?.title,
        notes: edit?.notes,
        isCurrent: () => _current(write),
      );
      if (!_current(write)) return;
      setState(() {
        _goal = updated;
        _stale = false;
      });
    } on NodeException catch (error) {
      if (!_current(write)) return;
      _stale = true;
      _again = true;
      if (error.authorizationLost || error is NodeCertificateException) {
        widget.onError(error);
      } else {
        _warn();
      }
    } finally {
      busy(false);
      if (mounted) {
        setState(() => _writing = false);
        _schedule();
      }
    }
  }

  void _warn() => showWorkNotice(
    context,
    context.tr(
      '未能确认操作，请核对当前目标。',
      'Could not confirm the change. Check the current goal.',
    ),
  );

  String _status(SessionGoal goal) => _stale || !widget.online
      ? context.tr('待核对', 'Unverified')
      : switch (goal.status) {
          GoalStatus.active => context.tr('进行中', 'Active'),
          GoalStatus.paused => context.tr('已暂停', 'Paused'),
          GoalStatus.blocked => context.tr('受阻', 'Blocked'),
          GoalStatus.waiting => context.tr('等待中', 'Waiting'),
          GoalStatus.usageLimited => context.tr('用量受限', 'Usage limit'),
          GoalStatus.budgetLimited => context.tr('预算受限', 'Budget limit'),
        };

  String _duration(Duration time) {
    String two(int n) => (n % 60).toString().padLeft(2, '0');
    if (time.inHours > 0) return '${time.inHours}h ${two(time.inMinutes)}m';
    if (time.inMinutes > 0) return '${time.inMinutes}m ${two(time.inSeconds)}s';
    return '${time.inSeconds}s';
  }

  @override
  Widget build(BuildContext context) {
    final goal = _goal;
    if (goal == null) return const SizedBox.shrink();
    final theme = Theme.of(context);
    final muted = theme.colorScheme.onSurfaceVariant;
    final label = _status(goal);
    final title = goal.title.replaceAll(RegExp(r'\s+'), ' ');
    final clock = _ElapsedLabel(
      running:
          widget.online && !_stale && goal.active && goal.activeSince != null,
      elapsed: () => goal.elapsed(DateTime.now().millisecondsSinceEpoch),
      tenthsUntil: 0,
      label: (_, elapsed) => elapsed == null
          ? const SizedBox.shrink()
          : Text(
              _duration(elapsed),
              style: theme.textTheme.labelSmall?.copyWith(color: muted),
              maxLines: 1,
            ),
    );
    Widget button(GoalAction action, String tooltip, IconData icon) =>
        IconButton(
          tooltip: tooltip,
          icon: Icon(icon, size: 18),
          padding: EdgeInsets.zero,
          constraints: const BoxConstraints.tightFor(width: 40, height: 44),
          onPressed: _enabled ? () => _change(goal, action) : null,
        );
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12),
      child: LayoutBuilder(
        builder: (context, box) {
          final compact =
              box.maxWidth < 330 ||
              MediaQuery.textScalerOf(context).scale(12) > 16;
          return Row(
            children: [
              Expanded(
                child: InkWell(
                  onTap: () => showDialog<void>(
                    context: context,
                    builder: (context) => AlertDialog(
                      title: Text('Goal · $label'),
                      content: SingleChildScrollView(
                        child: SelectableText(
                          [
                            goal.title,
                            if (goal.notes.isNotEmpty) goal.notes,
                          ].join('\n\n'),
                        ),
                      ),
                      actions: [
                        TextButton(
                          onPressed: () => Navigator.pop(context),
                          child: Text(context.tr('关闭', 'Close')),
                        ),
                      ],
                    ),
                  ),
                  child: Row(
                    children: [
                      const SizedBox(width: 6),
                      Icon(LucideIcons300.goal, color: muted, size: 16),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Row(
                              children: [
                                Flexible(
                                  child: Text(
                                    label,
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: theme.textTheme.labelMedium,
                                  ),
                                ),
                                if (!compact && !_stale) ...[
                                  const SizedBox(width: 8),
                                  clock,
                                ],
                              ],
                            ),
                            Text(
                              title,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: theme.textTheme.bodySmall?.copyWith(
                                color: muted,
                              ),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
              ),
              if (_writing)
                const SizedBox.square(
                  dimension: 16,
                  child: CircularProgressIndicator(strokeWidth: 2),
                ),
              if (_stale && widget.online)
                IconButton(
                  tooltip: context.tr('刷新目标', 'Refresh goal'),
                  onPressed: _refresh,
                  icon: const Icon(LucideIcons300.refreshCw, size: 18),
                )
              else ...[
                button(
                  GoalAction.clear,
                  context.tr('清除目标', 'Clear Goal'),
                  LucideIcons300.trash2,
                ),
                button(
                  goal.toggle,
                  goal.active
                      ? context.tr('暂停目标', 'Pause Goal')
                      : context.tr('继续目标', 'Resume Goal'),
                  goal.active
                      ? LucideIcons300.circlePause
                      : LucideIcons300.circlePlay,
                ),
                button(
                  GoalAction.start,
                  context.tr('编辑并替换目标', 'Edit and Replace Goal'),
                  LucideIcons300.pencil,
                ),
              ],
            ],
          );
        },
      ),
    );
  }
}

class _EditGoal extends StatefulWidget {
  const _EditGoal(this.goal);
  final SessionGoal goal;
  @override
  State<_EditGoal> createState() => _EditGoalState();
}

class _EditGoalState extends State<_EditGoal> {
  late final title = TextEditingController(text: widget.goal.title);
  late final notes = TextEditingController(text: widget.goal.notes);
  bool invalid = false;
  @override
  void dispose() {
    title.dispose();
    notes.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final goal = widget.goal;
    return AlertDialog(
      scrollable: true,
      title: Text(context.tr('编辑并替换目标', 'Edit and Replace Goal')),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          TextField(
            controller: title,
            autofocus: true,
            minLines: 1,
            maxLines: 4,
            decoration: InputDecoration(labelText: context.tr('目标', 'Goal')),
          ),
          TextField(
            controller: notes,
            minLines: 1,
            maxLines: 4,
            decoration: InputDecoration(labelText: context.tr('备注', 'Notes')),
          ),
          const SizedBox(height: 12),
          Text(
            goal.maxTurns != null || goal.deadlineMs != null
                ? context.tr(
                    '替换后会重新计时，轮次和时限也会重置。',
                    'Replacing restarts the timer and resets turn and time limits.',
                  )
                : context.tr('替换后会重新计时。', 'Replacing restarts the timer.'),
          ),
          if (invalid)
            Text(
              context.tr(
                '请检查目标、长度及引号是否匹配。',
                'Check the objective, length and quotation marks.',
              ),
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(context.tr('取消', 'Cancel')),
        ),
        FilledButton(
          onPressed: () {
            if (goal.replacement(title.text, notes.text) == null) {
              setState(() => invalid = true);
              return;
            }
            Navigator.pop(context, (
              title: title.text.trim(),
              notes: notes.text.trim(),
            ));
          },
          child: Text(context.tr('替换目标', 'Replace Goal')),
        ),
      ],
    );
  }
}
