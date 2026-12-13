// Match the framework Material widgets used by the app.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/execution_trace.dart';
import 'package:work_mobile/src/node/work_node.dart';

WireEvent event(int seq, String type, [Json data = const {}]) =>
    WireEvent(seq: seq, type: type, data: data);

SessionSnapshot snapshot({
  List<WireEvent> events = const [],
  List<Json> messages = const [],
  String status = 'idle',
}) => SessionSnapshot(
  sessionId: 'session',
  status: status,
  lastSeq: events.lastOrNull?.seq ?? 0,
  events: events,
  messages: messages,
  pendingDialogs: const [],
  hasMore: false,
);

void main() {
  test('running session keeps the original clock through other screens and cached replay', () {
    var now = Duration.zero;
    final timing = SessionTurnTiming(monotonicNow: () => now);
    final first = ExecutionTrace(timing: timing)..replace(snapshot());
    first.observe(event(1, 'agent_start', {'runId': 'run-a'}), live: true);
    now = const Duration(seconds: 5);
    first.dispose();
    now = const Duration(seconds: 70);
    final again = ExecutionTrace(timing: timing)
      ..replace(snapshot(), cached: true)
      ..replace(
        snapshot(
          status: 'running',
          events: [
            event(1, 'agent_start', {'runId': 'run-a'}),
            event(2, 'message_update'),
          ],
        ),
      );
    addTearDown(again.dispose);
    expect(again.runningDuration, now);
    expect(again.joinedInProgress, isFalse);
    now += const Duration(seconds: 3);
    again.observe(
      event(3, 'agent_settled', {'runId': 'run-a'}),
      live: true,
      replyEntry: 'a',
    );
    expect(timing.finishedFor('a')?.elapsed, now);
    final finished = ExecutionTrace(timing: timing)
      ..replace(
        snapshot(
          events: [
            event(3, 'agent_settled', {'runId': 'run-a'}),
          ],
        ),
        replyEntry: 'a',
      );
    addTearDown(finished.dispose);
    expect(timing.finishedFor('a')?.elapsed, now);
    timing.record('a', const Duration(seconds: 72));
    finished.replace(
      snapshot(
        events: [
          event(3, 'agent_settled', {'runId': 'run-a'}),
        ],
      ),
      replyEntry: 'a',
    );
    expect(timing.finishedFor('a')?.elapsed, const Duration(seconds: 72));
    expect(timing.finishedFor('a')?.source, ExecutionDurationSource.recorded);
    finished.observe(event(4, 'operation_accepted'), live: true);
    expect(timing.finishedFor('a'), isNull);
    expect(finished.runningDuration, Duration.zero);
  });

  test(
    'a joined turn keeps first sighting without inventing a completed time',
    () {
      var now = Duration.zero;
      final timing = SessionTurnTiming(monotonicNow: () => now);
      final first = ExecutionTrace(timing: timing)
        ..replace(snapshot(status: 'running'));
      first.dispose();
      now = const Duration(seconds: 45);
      final again = ExecutionTrace(timing: timing)
        ..replace(
          snapshot(
            status: 'awaiting_input',
            events: [event(1, 'tool_execution_start')],
          ),
        );
      addTearDown(again.dispose);
      expect(again.runningDuration, now);
      expect(again.joinedInProgress, isTrue);
      again.observe(event(2, 'agent_settled'), live: true, replyEntry: 'new');
      expect(again.runningDuration, isNull);
      expect(timing.finishedFor('new'), isNull);
    },
  );

  test('settlement, changed run identity and cursor rollback invalidate a saved start', () {
    for (final next in [
      snapshot(
        status: 'running',
        events: [event(2, 'agent_settled'), event(3, 'agent_start')],
      ),
      snapshot(
        status: 'running',
        events: [
          event(1, 'agent_start', {'runId': 'second'}),
        ],
      ),
      snapshot(status: 'running'),
      const SessionSnapshot(
        sessionId: 'session',
        status: 'running',
        lastSeq: 20,
        messages: [],
        events: [],
        pendingDialogs: [],
        hasMore: true,
        latestSettlement: {'runId': 'first'},
      ),
    ]) {
      var now = Duration.zero;
      final timing = SessionTurnTiming(monotonicNow: () => now);
      final first = ExecutionTrace(timing: timing)..replace(snapshot());
      first.observe(event(1, 'agent_start', {'runId': 'first'}), live: true);
      first.dispose();
      now = const Duration(seconds: 30);
      final trace = ExecutionTrace(timing: timing)..replace(next);
      expect(trace.runningDuration, Duration.zero);
      expect(trace.joinedInProgress, isTrue);
      trace.dispose();
    }
  });

  test('a later turn or a different session cannot inherit an old start', () {
    var now = Duration.zero;
    final timing = SessionTurnTiming(monotonicNow: () => now);
    final trace = ExecutionTrace(timing: timing)
      ..replace(snapshot(status: 'running'));
    addTearDown(trace.dispose);
    now = const Duration(seconds: 12);
    trace.replace(
      snapshot(
        status: 'running',
        events: [
          event(5, 'agent_start', {'runId': 'next'}),
        ],
      ),
    );
    expect(trace.runningDuration, Duration.zero);
    now += const Duration(seconds: 5);
    trace.replace(
      const SessionSnapshot(
        sessionId: 'other',
        status: 'running',
        lastSeq: 6,
        messages: [],
        events: [],
        pendingDialogs: [],
        hasMore: false,
      ),
    );
    expect(trace.runningDuration, Duration.zero);
  });

  test('leaving during a turn never measures the return time as its end', () {
    var now = Duration.zero;
    final timing = SessionTurnTiming(monotonicNow: () => now);
    final trace = ExecutionTrace(timing: timing)..replace(snapshot());
    addTearDown(trace.dispose);
    trace.observe(event(1, 'agent_start'), live: true);
    now = const Duration(hours: 1);
    trace.replace(
      snapshot(events: [event(20, 'agent_settled')]),
      replyEntry: 'reply',
    );
    expect(trace.runningDuration, isNull);
    expect(timing.finishedFor('reply'), isNull);
    timing.record('reply', const Duration(seconds: 19));
    expect(timing.finishedFor('reply')?.elapsed, const Duration(seconds: 19));
    trace.replace(
      snapshot(events: [event(21, 'agent_settled')]),
      replyEntry: 'new',
    );
    expect(timing.finishedFor('reply'), isNull);
    expect(timing.finishedFor('new'), isNull);
  });

  test('group elapsed spans live calls, includes gaps and rejects incomplete intervals', () {
    var now = Duration.zero;
    final trace = ExecutionTrace(monotonicNow: () => now)..replace(snapshot());
    addTearDown(trace.dispose);
    var seq = 0;
    void emit(String id, String stage, int ms) {
      now = Duration(milliseconds: ms);
      trace.observe(
        event(++seq, 'tool_execution_$stage', {'toolCallId': id}),
        live: true,
      );
    }

    const ids = ['a', 'b'];
    emit('a', 'start', 100);
    emit('b', 'start', 300);
    emit('a', 'end', 400);
    expect(
      trace.groupDuration(ids, live: true),
      const Duration(milliseconds: 300),
    );
    expect(trace.groupDuration(ids, live: false), isNull);
    emit('b', 'end', 500);
    expect(
      trace.groupDuration(ids, live: false),
      const Duration(milliseconds: 400),
    );
    emit('c', 'start', 800);
    emit('c', 'end', 1000);
    expect(
      trace.groupDuration([...ids, 'c'], live: true),
      const Duration(milliseconds: 900),
    );
    expect(trace.groupDuration([...ids, 'missing'], live: true), isNull);
    emit('d', 'start', 1100);
    trace.interrupt();
    expect(trace.groupDuration(['d'], live: true), isNull);
  });

  test(
    'turn clock starts at acceptance and never saves a partial observation',
    () {
      var now = Duration.zero;
      final trace = ExecutionTrace(monotonicNow: () => now)
        ..replace(snapshot());
      addTearDown(trace.dispose);
      trace.observe(event(1, 'operation_accepted'), live: true);
      now = const Duration(seconds: 1);
      trace.observe(event(2, 'agent_start'), live: true);
      expect(trace.runningDuration, now);
      expect(trace.joinedInProgress, isFalse);
      trace.observe(event(3, 'agent_settled'), live: true);
      expect(trace.latestRunDuration?.elapsed, now);
      trace.replace(snapshot(status: 'running'));
      now += const Duration(milliseconds: 500);
      expect(trace.runningDuration, const Duration(milliseconds: 500));
      expect(trace.joinedInProgress, isTrue);
      trace.observe(event(1, 'agent_settled'), live: true);
      expect(trace.runningDuration, isNull);
      expect(trace.latestRunDuration, isNull);
    },
  );

  test('replay uses explicit finished timing and ignores unrelated fields', () {
    final trace = ExecutionTrace()
      ..replace(
        snapshot(
          messages: [
            {
              'role': 'toolResult',
              'toolCallId': 'recorded-message',
              'webTiming': {'running': false, 'elapsedMs': 12},
            },
          ],
          events: [
            event(1, 'agent_start', {'timestamp': 100}),
            event(2, 'tool_execution_start', {
              'toolCallId': 'nested',
              'timestamp': 100,
            }),
            event(3, 'tool_execution_end', {
              'toolCallId': 'nested',
              'timestamp': 300,
              'durationMs': 200,
              'result': {
                'webTiming': {'running': false, 'elapsedMs': 200},
              },
            }),
            event(4, 'tool_execution_end', {
              'toolCallId': 'recorded-event',
              'webTiming': {'running': false, 'elapsedMs': 0},
            }),
            event(5, 'tool_execution_end', {
              'toolCallId': 'unfinished-timing',
              'webTiming': {'running': true, 'elapsedMs': 9},
            }),
            event(6, 'agent_settled', {
              'timestamp': 500,
              'outcome': 'completed',
            }),
          ],
        ),
      );
    addTearDown(trace.dispose);

    expect(trace.latestRunDuration, isNull);
    expect(trace.toolDuration('nested'), isNull);
    expect(trace.toolDuration('unfinished-timing'), isNull);
    expect(trace.toolDuration('recorded-message')?.elapsed.inMilliseconds, 12);
    expect(
      trace.toolDuration('recorded-event')?.source,
      ExecutionDurationSource.recorded,
    );
    expect(trace.toolDuration('recorded-event')?.elapsed, Duration.zero);
  });

  test(
    'pairs live run and tool boundaries and prefers recorded tool timing',
    () {
      var now = Duration.zero;
      final trace = ExecutionTrace(monotonicNow: () => now)
        ..replace(snapshot());
      addTearDown(trace.dispose);

      trace.observe(event(1, 'agent_start'), live: true);
      now += const Duration(milliseconds: 30);
      trace.observe(
        event(2, 'tool_execution_start', {'toolCallId': 'a'}),
        live: true,
      );
      trace.observe(
        event(3, 'tool_execution_start', {'toolCallId': 'b'}),
        live: true,
      );
      now += const Duration(milliseconds: 20);
      trace.observe(
        event(4, 'tool_execution_end', {'toolCallId': 'a'}),
        live: true,
      );
      trace.observe(
        event(5, 'tool_execution_end', {
          'toolCallId': 'b',
          'webTiming': {'running': false, 'elapsedMs': 4},
        }),
        live: true,
      );
      trace.observe(event(6, 'agent_end'), live: true);
      expect(trace.latestRunDuration, isNull);

      now += const Duration(milliseconds: 10);
      trace.observe(
        event(7, 'agent_settled', {'outcome': 'completed'}),
        live: true,
      );
      expect(trace.latestRunDuration?.elapsed.inMilliseconds, 60);
      expect(
        trace.latestRunDuration?.source,
        ExecutionDurationSource.localObservation,
      );
      expect(trace.toolDuration('a')?.elapsed.inMilliseconds, 20);
      expect(
        trace.toolDuration('a')?.source,
        ExecutionDurationSource.localObservation,
      );
      expect(trace.toolDuration('b')?.elapsed.inMilliseconds, 4);
      expect(trace.toolDuration('b')?.source, ExecutionDurationSource.recorded);
    },
  );

  test(
    'gaps, interrupts, replay and conflicting identities prevent pairing',
    () {
      final trace = ExecutionTrace()..replace(snapshot());
      addTearDown(trace.dispose);

      trace.observe(event(1, 'agent_start'));
      trace.observe(event(2, 'agent_settled'), live: true);
      expect(trace.latestRunDuration, isNull);

      trace.observe(event(3, 'agent_start', {'executionId': 'a'}), live: true);
      trace.observe(
        event(4, 'agent_settled', {'executionId': 'b'}),
        live: true,
      );
      expect(trace.latestRunDuration, isNull);

      trace.observe(event(5, 'agent_start'), live: true);
      trace.observe(event(7, 'agent_settled'), live: true);
      expect(trace.latestRunDuration, isNull);

      trace.observe(
        event(8, 'tool_execution_start', {'toolCallId': 'a'}),
        live: true,
      );
      trace.interrupt();
      trace.observe(
        event(9, 'tool_execution_end', {'toolCallId': 'a'}),
        live: true,
      );
      expect(trace.toolDuration('a'), isNull);
    },
  );

  test(
    'caps retained tool lookups and clears them on snapshot replacement',
    () {
      final trace = ExecutionTrace()..replace(snapshot());
      addTearDown(trace.dispose);

      for (var i = 1; i <= ExecutionTrace.maxTools + 1; i++) {
        trace.observe(
          event(i, 'tool_execution_end', {
            'toolCallId': '$i',
            'webTiming': {'running': false, 'elapsedMs': i},
          }),
        );
      }
      expect(trace.toolDuration('1'), isNull);
      final newest = '${ExecutionTrace.maxTools + 1}';
      expect(trace.toolDuration(newest), isNotNull);
      trace.replace(snapshot());
      expect(trace.toolDuration(newest), isNull);
    },
  );

  testWidgets('open trace panel refreshes from observed events', (
    tester,
  ) async {
    var now = Duration.zero;
    final trace = ExecutionTrace(monotonicNow: () => now)..replace(snapshot());
    addTearDown(trace.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => Scaffold(
            body: TextButton(
              onPressed: () => showExecutionTrace(context, trace),
              child: const Text('Open'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('Open'));
    await tester.pumpAndSettle();
    expect(find.text('暂无运行或工具记录。'), findsOneWidget);

    trace.observe(event(1, 'agent_start'), live: true);
    await tester.pump();
    expect(find.text('运行中'), findsOneWidget);
    expect(find.text('耗时不可用'), findsOneWidget);

    now = const Duration(milliseconds: 40);
    trace.observe(
      event(2, 'agent_settled', {'outcome': 'completed'}),
      live: true,
    );
    await tester.pump();
    expect(find.text('已完成'), findsOneWidget);
    expect(find.text('40 毫秒（本机观测）'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
  });
}
