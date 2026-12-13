// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/task_alerts.dart';
import 'package:work_mobile/src/work_notice.dart';
import 'package:work_mobile/src/work_preferences.dart';
import 'package:work_mobile/src/work_settings.dart';

SessionSummary session(
  int seq, {
  String id = 'node-session-id',
  String status = 'idle',
  String? activity,
  Json? settlement,
  bool archived = false,
}) => SessionSummary(
  id: id,
  title: 'private task title',
  status: status,
  activity: activity,
  latestSettlement: settlement,
  updatedAt: seq,
  lastSeq: seq,
  pinned: false,
  archived: archived,
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late WorkspaceTaskAlerts alerts;
  setUp(() => alerts = WorkspaceTaskAlerts());
  List<TaskAlertKind> poll(
    SessionSummary value, {
    bool enabled = true,
    String? selected,
  }) => alerts
      .observe([value], enabled: enabled, selectedId: selected)
      .map((entry) => entry.$2)
      .toList();

  test('only transitions into an observed input request prompt', () {
    expect(poll(session(1, activity: 'awaitingApproval')), isEmpty);
    expect(poll(session(2, status: 'running')), isEmpty);
    expect(poll(session(2, activity: 'awaitingApproval')), [
      TaskAlertKind.input,
    ]);
    expect(poll(session(3, status: 'waiting_for_input')), isEmpty);
    expect(poll(session(4, status: 'running')), isEmpty);
    expect(poll(session(5, status: 'awaiting_input')), [TaskAlertKind.input]);
  });

  test('visible, archived and muted requests never replay', () {
    poll(session(1));
    for (final mode in ['visible', 'archived', 'muted']) {
      poll(session(1));
      expect(
        poll(
          session(
            1,
            activity: 'awaitingApproval',
            archived: mode == 'archived',
          ),
          selected: mode == 'visible' ? 'node-session-id' : null,
          enabled: mode != 'muted',
        ),
        isEmpty,
      );
      expect(poll(session(1, activity: 'awaitingApproval')), isEmpty);
    }
  });

  test(
    'resumed refresh reports an observed running task once; reset is silent',
    () {
      poll(session(10, status: 'running'));
      alerts.paused();
      final completed = session(
        11,
        settlement: {'outcome': 'completed', 'seq': 11},
      );
      expect(poll(completed), [TaskAlertKind.completed]);
      expect(poll(completed), isEmpty);
      alerts.paused();
      expect(
        poll(session(13, settlement: {'outcome': 'failed', 'seq': 13})),
        isEmpty,
      );
      alerts.reset();
      expect(poll(session(14, activity: 'awaitingApproval')), isEmpty);
    },
  );

  test('delayed, repeated and rolled back catalog reads never replay', () {
    poll(session(10));
    expect(
      poll(session(11, settlement: {'outcome': 'failed', 'seq': 9})),
      isEmpty,
    );
    final failed = session(
      12,
      settlement: {'outcome': 'failed', 'runId': 'private-run-id'},
    );
    expect(poll(failed), [TaskAlertKind.failed]);
    expect(poll(session(13)), isEmpty);
    expect(poll(session(14, settlement: failed.latestSettlement)), isEmpty);
    expect(poll(session(9, activity: 'awaitingApproval')), isEmpty);
    expect(poll(session(11, activity: 'awaitingApproval')), isEmpty);
  });

  testWidgets(
    'queued top notices advance on dismissal and expire independently',
    (tester) async {
      await tester.pumpWidget(
        const MaterialApp(home: Scaffold(body: Text('Home'))),
      );
      final context = tester.element(find.text('Home'));
      showWorkNotice(context, 'first');
      showWorkNotice(context, 'second');
      await tester.pump();
      expect(find.text('first'), findsOneWidget);
      expect(find.text('second'), findsNothing);
      await tester.pump(const Duration(seconds: 3));
      await tester.tap(find.byTooltip('关闭通知'));
      await tester.pump();
      expect(find.text('first'), findsNothing);
      expect(find.text('second'), findsOneWidget);
      await tester.pump(const Duration(seconds: 2));
      expect(find.text('second'), findsOneWidget);
      showWorkNotice(context, 'replacement', replace: true);
      await tester.pump();
      expect(find.text('second'), findsNothing);
      expect(find.text('replacement'), findsOneWidget);
      await tester.pump(const Duration(seconds: 4));
      expect(find.byType(WorkNotice), findsNothing);
    },
  );

  testWidgets('action notices stay available until acknowledged', (
    tester,
  ) async {
    await tester.pumpWidget(
      const MaterialApp(home: Scaffold(body: Text('Home'))),
    );
    var opened = false;
    showWorkNotice(
      tester.element(find.text('Home')),
      'Update ready',
      action: (label: 'View', onPressed: () => opened = true),
    );
    await tester.pump();
    await tester.pump(const Duration(seconds: 10));
    await tester.tap(find.text('View'));
    await tester.pump();
    expect(opened, isTrue);
    expect(find.byType(WorkNotice), findsNothing);
  });

  testWidgets('inactive results survive muted alerts without replay', (
    tester,
  ) async {
    const channel = MethodChannel('rpi_work/task_notifications');
    final messenger = tester.binding.defaultBinaryMessenger;
    final posts = <Object?>[];
    messenger.setMockMethodCallHandler(channel, (call) async {
      posts.add(call.arguments);
      return true;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    late BuildContext context;
    Future<void> configure(WorkPreferences preferences) => tester.pumpWidget(
      WorkPreferencesScope(
        preferences: preferences,
        child: MaterialApp(
          home: Scaffold(
            body: Builder(
              builder: (value) {
                context = value;
                return const SizedBox();
              },
            ),
          ),
        ),
      ),
    );
    final results = <TaskAlertKind>[];
    void refresh(int seq, {String? outcome, bool selected = false}) =>
        alerts.present(
          context,
          [
            session(
              seq,
              status: outcome == null ? 'awaiting_input' : 'idle',
              settlement: outcome == null
                  ? null
                  : {'seq': seq, 'outcome': outcome},
            ),
          ],
          selectedId: selected ? 'node-session-id' : null,
          openSession: (_) {},
          onResult: (_, kind) => results.add(kind),
        );
    await configure(const WorkPreferences(taskAlerts: false));
    refresh(1, outcome: 'completed');
    refresh(2, outcome: 'completed');
    refresh(3, outcome: 'failed', selected: true);
    await configure(
      const WorkPreferences(
        completionAlerts: false,
        failureAlerts: false,
        approvalAlerts: false,
      ),
    );
    refresh(3, outcome: 'failed');
    refresh(4, outcome: 'failed');
    refresh(5, outcome: 'completed');
    refresh(6);
    await tester.pump();
    expect(results, [
      TaskAlertKind.completed,
      TaskAlertKind.failed,
      TaskAlertKind.completed,
    ]);
    expect(posts, isEmpty);
    expect(find.byType(WorkNotice), findsNothing);
    await configure(const WorkPreferences(notificationSound: false));
    refresh(6);
    refresh(7, outcome: 'failed');
    refresh(7, outcome: 'failed');
    await tester.pump();
    expect(results.length, 4);
    expect(posts.single, {
      'kind': 'failed',
      'message': '会话执行失败',
      'sound': false,
      'vibration': true,
    });
  });

  testWidgets(
    'private session details stay in the app and denied notifications still allow opening a prompt',
    (tester) async {
      const channel = MethodChannel('rpi_work/task_notifications');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final calls = <MethodCall>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call);
        return false;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      late BuildContext context;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Builder(
              builder: (value) {
                context = value;
                return const SizedBox();
              },
            ),
          ),
        ),
      );
      String? opened;
      void refresh(SessionSummary value) => alerts.present(
        context,
        [value],
        selectedId: null,
        openSession: (id) => opened = id,
      );
      refresh(session(1));
      expect(calls, isEmpty);
      refresh(session(2, activity: 'awaitingApproval'));
      await tester.pumpAndSettle();
      expect(calls.map((call) => call.method), ['post']);
      expect(calls.single.arguments, {
        'kind': 'input',
        'message': '会话等待你处理',
        'sound': true,
        'vibration': true,
      });
      expect(find.text('会话等待你处理 · private task title'), findsOneWidget);
      await tester.tap(find.text('打开会话'));
      expect(opened, 'node-session-id');
      expect(await TaskSystemNotifications.requestPermission(), isFalse);
      expect(calls.last.method, 'requestPermission');
    },
  );

  testWidgets(
    'opening settings does not prompt until system permission is tapped',
    (tester) async {
      const channel = MethodChannel('rpi_work/task_notifications');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final methods = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        methods.add(call.method);
        return false;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Builder(
              builder: (context) => TextButton(
                onPressed: () => showWorkSettings(context),
                child: const Text('Settings'),
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.text('Settings'));
      await tester.pumpAndSettle();
      final permission = find.text('系统通知权限');
      await tester.ensureVisible(permission);
      await tester.pumpAndSettle();
      expect(methods, isEmpty);
      await tester.tap(permission);
      await tester.pumpAndSettle();
      expect(methods, ['requestPermission']);
      expect(find.text('可在系统设置中检查 WorkrPi 的通知权限。'), findsOneWidget);
    },
  );

  test('unsupported hosts decline system permission gracefully', () async {
    expect(await TaskSystemNotifications.requestPermission(), isFalse);
  });
}
