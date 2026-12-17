part of 'transcript.dart';

// Keep the public projection in sync with work-client/transcript_extensions.rs.
enum _GoalPhase {
  started,
  resumed,
  continued,
  status;

  String label(BuildContext context) => switch (this) {
    started => context.tr('Goal · 开始执行', 'Goal · Started'),
    resumed => context.tr('Goal · 继续执行', 'Goal · Continuing'),
    continued => context.tr('Goal · 自动继续', 'Goal · Auto-continued'),
    status => context.tr('Goal · 状态更新', 'Goal · Status update'),
  };
}

typedef _GoalNotice = ({_GoalPhase phase, String text});

_GoalNotice? _goalNotice(Json message, String role) {
  if (_hiddenPart(message) ||
      message['hidden'] == true ||
      message['private'] == true) {
    return null;
  }
  final content = message['content'];
  int? iteration;
  String? title;
  final String source;
  if (role == 'custom') {
    final data = message['data'];
    if (data is! Json ||
        data['hidden'] == true ||
        data['private'] == true ||
        data['customType'] != 'goal' ||
        data['display'] != true ||
        _hiddenPart(data)) {
      return null;
    }
    final details = data['details'];
    if (details is Json) {
      if (_hiddenPart(details)) return null;
      if (details['iteration'] case final int n
          when n >= 0 && details['status'] == null) {
        iteration = n;
        title = _string(details['title']);
      }
    }
    source = _goalText(content);
  } else {
    // Only one exact text block is eligible. Never reclassify a human
    // message just because it mentions a goal or includes an example.
    switch (content) {
      case final String text:
        source = text;
      case [final Json part]
          when part['type'] == 'text' &&
              !_hiddenPart(part) &&
              part['text'] is String:
        source = part['text'] as String;
      default:
        return null;
    }
    iteration = _goalIteration(source);
    if (iteration == null) return null;
  }
  final objective = _goalObjective(source);
  if (role == 'user' && objective == null) return null;
  if (objective != null) iteration ??= _goalIteration(source);
  final phase = switch (iteration) {
    0 => _GoalPhase.resumed,
    1 => _GoalPhase.started,
    null => _GoalPhase.status,
    _ => _GoalPhase.continued,
  };
  // A damaged prompt must never fall through as public status Markdown.
  final text =
      objective ??
      (iteration != null ||
              source.contains('<goal_id>') ||
              source.contains('<goal_objective>') ||
              source.contains('Goal-mode rules:')
          ? title ?? ''
          : source);
  if (phase == _GoalPhase.status && text.trim().isEmpty) return null;
  return (phase: phase, text: text);
}

String _goalText(Object? value) {
  if (value is List) return value.map(_goalText).join();
  if (value is Json) {
    if (_hiddenPart(value) ||
        value['display'] == false ||
        value['hidden'] == true ||
        value['private'] == true) {
      return '';
    }
    if (value.containsKey('type') &&
        !const {'text', 'input_text', 'output_text'}.contains(value['type'])) {
      return '';
    }
    return _goalText(value['content'] ?? value['text']);
  }
  return value is String ? value : '';
}

String? _goalObjective(String text) {
  const start = '\n<goal_objective>\n';
  const guard = '\n</goal_objective>\n\n<goal_id>\n';
  const end = '\n</goal_id>\n';
  final a = text.indexOf(start);
  if (a < 0) return null;
  final b = text.indexOf(guard, a + start.length);
  if (b < 0) return null;
  final c = text.indexOf(end, b + guard.length);
  if (c < 0 ||
      text.substring(b + guard.length, c).trim().isEmpty ||
      !text.contains('\n\nGoal-mode rules:\n', c + end.length - 1)) {
    return null;
  }
  return text
      .substring(a + start.length, b)
      .trim()
      .replaceAll('&lt;', '<')
      .replaceAll('&gt;', '>')
      .replaceAll('&amp;', '&');
}

final _goalResume = RegExp(
  r'^The user explicitly resumed the (paused|blocked|waiting|usage_limited|budget_limited) goal\. Continue working toward it\.$',
);
final _goalAuto = RegExp(
  r'^Continue the active goal until it is complete\. This is automatic continuation #([0-9]+); the full objective persists across turns\.$',
);

int? _goalIteration(String text) {
  final split = text.indexOf('\n\n');
  if (split < 0) return null;
  final heading = text.substring(0, split);
  if (heading == 'Work on the active goal until it is complete.') return 1;
  if (_goalResume.hasMatch(heading) ||
      heading ==
          'The goal was waiting for an external event and the user resumed it. Recheck that external state before continuing.' ||
      heading ==
          'The active goal objective was updated and supersedes every previous objective. Do not keep working on work that only served the previous objective.' ||
      heading ==
          'The completion claim for the active goal was reviewed by an external verifier and rejected. Keep working on the same goal; do not narrow the objective to make the rejection go away.') {
    return 0;
  }
  final match = _goalAuto.firstMatch(heading);
  return match == null ? null : int.tryParse(match[1]!);
}

class _GoalSection extends StatelessWidget {
  const _GoalSection(this.message, this.onExpansionChanged);
  final ChatMessage message;
  final void Function(BuildContext, bool)? onExpansionChanged;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final phase = message._goal!;
    final color = theme.brightness == Brightness.dark
        ? const Color(0xff91caff)
        : const Color(0xff1766a5);
    final title = Text(
      phase.label(context),
      style: theme.textTheme.labelMedium?.copyWith(color: color),
    );
    final icon = Icon(LucideIcons300.goal, size: 16, color: color);
    return DecoratedBox(
      decoration: BoxDecoration(
        border: Border(top: BorderSide(color: colors.outlineVariant)),
      ),
      child: ListTileTheme.merge(
        minLeadingWidth: 16,
        horizontalTitleGap: 8,
        child: message.text.trim().isEmpty
            ? ListTile(
                leading: icon,
                title: title,
                minTileHeight: 44,
                contentPadding: const EdgeInsets.symmetric(horizontal: 8),
              )
            : ExpansionTile(
                key: PageStorageKey((
                  message._sessionId,
                  'goal',
                  message._displayIdentity,
                )),
                initiallyExpanded: phase == _GoalPhase.status,
                expansionAnimationStyle: AnimationStyle.noAnimation,
                onExpansionChanged: (open) =>
                    onExpansionChanged?.call(context, open),
                tilePadding: const EdgeInsets.symmetric(horizontal: 8),
                minTileHeight: 44,
                shape: const Border(),
                collapsedShape: const Border(),
                leading: icon,
                title: title,
                trailing: const WorkDisclosureChevron(),
                expandedCrossAxisAlignment: CrossAxisAlignment.stretch,
                childrenPadding: const EdgeInsetsDirectional.fromSTEB(
                  32,
                  0,
                  8,
                  8,
                ),
                children: [_NoticeMarkdown(message)],
              ),
      ),
    );
  }
}
