import 'dart:async';

// Use the same Material snackbar as the workspace.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'node/work_node.dart';
import 'session_status.dart';
import 'work_language.dart';
import 'work_preferences.dart';

enum TaskAlertKind {
  completed('会话已完成', 'Session completed'),
  failed('会话执行失败', 'Session failed'),
  input('会话等待你处理', 'Session needs your input');

  const TaskAlertKind(this.chinese, this.english);
  final String chinese;
  final String english;
}

/// One instance per authorized workspace. Only feed fresh, ordered node reads.
class WorkspaceTaskAlerts {
  Map<String, SessionSummary> _previous = {};
  final _seenSettlements = <(String, Object)>{};
  bool _afterPause = false;

  void paused() => _afterPause = true;

  void reset() {
    _previous.clear();
    _seenSettlements.clear();
    _afterPause = false;
  }

  List<(SessionSummary, TaskAlertKind)> observe(
    List<SessionSummary> sessions, {
    required bool enabled,
    required String? selectedId,
    void Function(SessionSummary session, TaskAlertKind kind)? onResult,
  }) {
    final alerts = <(SessionSummary, TaskAlertKind)>[];
    final next = <String, SessionSummary>{};
    for (final session in sessions) {
      final before = _previous[session.id];
      if (before != null && session.lastSeq < before.lastSeq) {
        next[session.id] = before;
        continue;
      }
      next[session.id] = session;
      final identity = _identity(session.latestSettlement);
      final unseen =
          identity == null || _seenSettlements.add((session.id, identity));
      if (before == null ||
          before.archived ||
          session.archived ||
          session.id == selectedId) {
        continue;
      }
      final status = catalogSessionStatus(session);
      final oldStatus = catalogSessionStatus(before);
      if (_awaitingInput(status)) {
        if (enabled && !_awaitingInput(oldStatus)) {
          alerts.add((session, TaskAlertKind.input));
        }
        continue;
      }
      if (activeSessionStatusLabel(status) != null ||
          session.lastSeq <= before.lastSeq) {
        continue;
      }
      final oldActive = activeSessionStatusLabel(oldStatus) != null;
      if (_afterPause && !oldActive) continue;
      final settlement = session.latestSettlement;
      final kind = switch (settlement?['outcome']) {
        'completed' => TaskAlertKind.completed,
        'failed' || 'error' || 'interrupted' => TaskAlertKind.failed,
        _ => null,
      };
      if (kind == null) continue;
      final seq = settlement?['seq'];
      if (seq is int && (seq <= before.lastSeq || seq > session.lastSeq)) {
        continue;
      }
      if (!unseen || (identity == null && !oldActive)) continue;
      onResult?.call(session, kind);
      if (enabled) alerts.add((session, kind));
    }
    _previous = next;
    _afterPause = false;
    return alerts;
  }

  static Object? _identity(Json? data) =>
      data?['runId'] ?? data?['requestId'] ?? data?['seq'];

  static bool _awaitingInput(String status) =>
      status == 'awaiting_input' || status == 'waiting_for_input';

  void present(
    BuildContext context,
    List<SessionSummary> sessions, {
    required String? selectedId,
    void Function(SessionSummary session, TaskAlertKind kind)? onResult,
    required ValueChanged<String> openSession,
  }) {
    final preferences = WorkPreferences.of(context);
    final events = observe(
      sessions,
      enabled: preferences.taskAlerts,
      onResult: onResult,
      selectedId: selectedId,
    );
    // The system tray keeps one generic entry per kind. Session details and
    // navigation stay inside the authenticated workspace.
    final posted = <TaskAlertKind>{};
    for (final (session, kind) in events) {
      final enabled = switch (kind) {
        TaskAlertKind.completed => preferences.completionAlerts,
        TaskAlertKind.failed => preferences.failureAlerts,
        TaskAlertKind.input => preferences.approvalAlerts,
      };
      if (!enabled) continue;
      final label = context.tr(kind.chinese, kind.english);
      if (posted.add(kind)) {
        unawaited(TaskSystemNotifications._post(kind, label, preferences));
      }
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            '$label · ${session.title}',
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
          ),
          duration: Duration(seconds: kind == TaskAlertKind.completed ? 6 : 12),
          persist: false,
          showCloseIcon: true,
          action: SnackBarAction(
            label: context.tr('打开会话', 'Open session'),
            onPressed: () => openSession(session.id),
          ),
        ),
      );
    }
  }
}

class TaskSystemNotifications {
  static const _channel = MethodChannel('rpi_work/task_notifications');

  /// Invoke only from an explicit user gesture in settings.
  static Future<bool> requestPermission() => _invoke('requestPermission');

  static Future<bool> _post(
    TaskAlertKind kind,
    String label,
    WorkPreferences preferences,
  ) => _invoke('post', {
    'kind': kind.name,
    'message': label,
    'sound': preferences.notificationSound,
    'vibration': preferences.notificationVibration,
  });

  static Future<bool> _invoke(String method, [Object? arguments]) async {
    try {
      return await _channel.invokeMethod<bool>(method, arguments) ?? false;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }
}
