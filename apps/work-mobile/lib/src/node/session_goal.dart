part of 'work_node.dart';

enum GoalStatus {
  active,
  paused,
  waiting,
  blocked,
  usageLimited,
  budgetLimited,
}

enum GoalAction { pause, resume, clear, start }

/// An authoritative branch checkpoint. Transcript notices may be historical.
class SessionGoal {
  const SessionGoal({
    required this.id,
    required this.title,
    required this.status,
    this.notes = '',
    this.activeMs,
    this.activeSince,
    this.tokenBudget,
    this.maxTurns,
    this.deadlineMs,
  });

  final String id;
  final String title;
  final GoalStatus status;
  final String notes;
  final int? activeMs, activeSince, tokenBudget, maxTurns, deadlineMs;

  static SessionGoal? _read(String session, Json data) {
    final entries = data['entries'];
    if (data['sessionId'] != session ||
        data['filtered'] != true ||
        entries is! List ||
        entries.length > 1) {
      throw const FormatException();
    }
    if (entries.isEmpty) return null;
    final entry = _object(entries.single);
    final checkpoint = _object(entry['data']);
    if (entry['customType'] != 'goal-state' ||
        !checkpoint.containsKey('active')) {
      throw const FormatException();
    }
    if (checkpoint['active'] == null) return null;
    final value = _object(checkpoint['active']);
    if (value['status'] == 'complete') return null;
    final status = switch (value['status']) {
      'active' => GoalStatus.active,
      'paused' => GoalStatus.paused,
      'blocked' => GoalStatus.blocked,
      'waiting' => GoalStatus.waiting,
      'usage_limited' => GoalStatus.usageLimited,
      'budget_limited' => GoalStatus.budgetLimited,
      _ => throw const FormatException(),
    };
    final id = _string(value['id']);
    final title = _string(value['title']);
    final notes = value['notes'] ?? '';
    if (id.trim().isEmpty || title.trim().isEmpty || notes is! String) {
      throw const FormatException();
    }
    int? count(String field) => switch (value[field]) {
      null => null,
      final int n when n >= 0 => n,
      _ => throw const FormatException(),
    };
    return SessionGoal(
      id: id,
      title: title,
      status: status,
      notes: notes,
      activeMs: count('activeMs'),
      activeSince: count('activeSince'),
      tokenBudget: count('tokenBudget'),
      maxTurns: count('maxTurns'),
      deadlineMs: count('deadlineMs'),
    );
  }

  bool get active => status == GoalStatus.active;
  GoalAction get toggle => active ? GoalAction.pause : GoalAction.resume;
  Duration? elapsed(int now) {
    final since = active ? activeSince : null;
    if (activeMs == null && since == null) return null;
    return Duration(
      milliseconds: (activeMs ?? 0) + (since == null ? 0 : max(0, now - since)),
    );
  }

  bool matches(SessionGoal? other) =>
      other != null &&
      id == other.id &&
      status == other.status &&
      title == other.title &&
      notes == other.notes &&
      tokenBudget == other.tokenBudget &&
      maxTurns == other.maxTurns &&
      deadlineMs == other.deadlineMs;

  // rpi-goal toggles grouping on double quotes, treats backslashes literally,
  // then strips one surrounding pair of quotes and joins parts with a space.
  static String? _argument(String value) {
    bool inside = false, innerSpace = false, outerSpace = false;
    final parts = <String>[];
    int start = 0;
    for (var i = 0; i < value.length; i++) {
      final c = value[i];
      if (c == '"') inside = !inside;
      if (c.trim().isEmpty) {
        if (inside) {
          innerSpace = true;
        } else {
          outerSpace = true;
          if (c == ' ') {
            parts.add(value.substring(start, i));
            start = i + 1;
          }
        }
      }
    }
    if (inside) return null;
    if (!innerSpace) return '"$value"';
    if (!outerSpace) return "'$value'";
    if (parts.isEmpty) return null;
    parts.add(value.substring(start));
    final quoted = parts.map(_argument).toList();
    return quoted.contains(null) ? null : quoted.join(' ');
  }

  String? replacement(String title, String notes) {
    if (title.trim().isEmpty ||
        title.runes.length > 4000 ||
        notes.runes.length > 20000) {
      return null;
    }
    final objective = _argument(title.trim());
    final detail = _argument(notes.trim());
    if (objective == null || detail == null) return null;
    return [
      'start',
      objective,
      if (notes.trim().isNotEmpty) '--notes $detail',
      if (tokenBudget != null) '--tokens $tokenBudget',
    ].join(' ');
  }
}
