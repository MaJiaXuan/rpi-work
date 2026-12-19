import 'dart:async';
import 'dart:collection';
import 'dart:convert';
import 'dart:io' show File;

import 'package:file_selector_platform_interface/file_selector_platform_interface.dart';

// Use the same framework Material widgets as the app.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_localizations/flutter_localizations.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:work_mobile/src/work_controls.dart';
import 'package:work_mobile/src/work_theme.dart';
import 'package:work_mobile/src/conversation/agent_model_picker.dart';
import 'package:work_mobile/src/conversation/conversation.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/conversation/draft_attachment.dart';
import 'package:work_mobile/src/conversation/draft_store.dart';
import 'package:work_mobile/src/conversation/history_rail.dart';
import 'package:work_mobile/src/node/work_node.dart';

final _input = find.byWidgetPredicate(
  (widget) => widget is TextField && widget.decoration?.hintText != null,
);
Finder _icon(String tooltip) => find.byWidgetPredicate(
  (widget) => widget is IconButton && widget.tooltip == tooltip,
);
final _send = _icon('发送消息');
final _stop = _icon('停止生成');
final _stopping = find.descendant(
  of: find.byType(WorkComposerAction),
  matching: _icon('正在停止…'),
);
final _stopRing = find.descendant(
  of: _stopping,
  matching: find.byType(CircularProgressIndicator),
);
final _notice = _icon('会话提示');
const _unknown = NodeException('回复超时', outcomeUnknown: true);
const _saved = {'role': 'user', 'content': '已保存的消息'};

List<Decoration> _waitingDots(WidgetTester tester) => [
  for (var index = 0; index < 3; index++)
    tester
        .widget<DecoratedBox>(find.byKey(ValueKey('waiting-dot-$index')))
        .decoration,
];

Future<void> _expectNotice(WidgetTester t, String message) async {
  expect(_notice.hitTestable(), findsOneWidget);
  await t.tap(_notice);
  await t.pumpAndSettle();
  expect(find.text('会话提示'), findsOneWidget);
  expect(find.widgetWithText(SelectableText, message), findsOneWidget);
  await t.tap(find.text('关闭'));
  await t.pumpAndSettle();
}

class _CountedMarks extends UnmodifiableListView<HistoryMark> {
  _CountedMarks(super.source);
  int reads = 0;

  @override
  HistoryMark operator [](int index) {
    reads++;
    return super[index];
  }
}

void main() {
  testWidgets(
    'Goal ignores stale dialog confirmations and follows remote replacements',
    (t) async {
      final node = _GoalNode();
      final submission = await _open(t, node, draft: '草稿');
      await t.pumpAndSettle();
      await t.tap(_icon('清除目标'));
      await t.pumpAndSettle();
      node.goal = const SessionGoal(
        id: 'replacement',
        title: '电脑端新目标',
        status: GoalStatus.waiting,
      );
      await t.pump(const Duration(seconds: 10));
      await t.pump();
      await t.tap(find.widgetWithText(TextButton, '清除目标'));
      await t.pumpAndSettle();
      expect(node.changes, isEmpty);
      expect(find.text('电脑端新目标'), findsOneWidget);
      expect(_icon('继续目标'), findsOneWidget);
      expect(submission.draft, '草稿');
      expect(node.cancelledEntries, isEmpty);
    },
  );

  testWidgets(
    'Goal handles live arrival, a stale read and recovery without consuming the queue',
    (t) async {
      final node = _GoalNode()..goal = null;
      await _open(t, node);
      await t.pumpAndSettle();
      expect(_icon('暂停目标'), findsNothing);
      node.goal = const SessionGoal(
        id: 'g',
        title: '手机目标',
        status: GoalStatus.active,
      );
      node.emit('message_end', 8, {
        'message': {
          'role': 'custom',
          'entryId': 'status',
          'content': '已启动',
          'data': {
            'customType': 'goal',
            'display': true,
            'details': {'status': 'active'},
          },
        },
      });
      await t.pumpAndSettle();
      expect(_icon('暂停目标'), findsOneWidget);
      node.failRead = true;
      await t.pump(const Duration(seconds: 10));
      await t.pumpAndSettle();
      expect(_icon('暂停目标'), findsNothing);
      expect(find.text('待核对'), findsOneWidget);
      expect(_enabled(t, _icon('立即发送')), isTrue);
      node.failRead = false;
      await t.tap(_icon('刷新目标'));
      await t.pumpAndSettle();
      expect(_icon('暂停目标'), findsOneWidget);
      expect(node.cancelledEntries, isEmpty);
      expect(node.queuedTexts, isEmpty);
    },
  );

  for (final width in [320.0, 390.0, 800.0]) {
    testWidgets('Goal stays below the queue and above the composer at $width', (
      t,
    ) async {
      _display(t, Size(width, 800), scale: width == 320 ? 1.5 : 1);
      final node = _GoalNode();
      final submission = await _open(t, node, draft: '自己的草稿');
      await t.pumpAndSettle();
      final goal = find.text('优化手机布局');
      final queue = find.text('后续消息');
      expect(goal, findsOneWidget);
      expect(t.getBottomLeft(queue).dy, lessThan(t.getTopLeft(goal).dy));
      expect(t.getBottomLeft(goal).dy, lessThan(t.getTopLeft(_input).dy));
      if (width >= 390) expect(find.text('14m 34s'), findsOneWidget);
      final y = t.getCenter(goal).dy;
      await t.tap(queue);
      await t.pumpAndSettle();
      expect(_icon('移除'), findsNothing);
      expect(t.getCenter(goal).dy, y);
      await t.tap(_icon('暂停目标'));
      await t.pumpAndSettle();
      expect(_icon('继续目标'), findsOneWidget);
      expect(_icon('移除'), findsNothing);
      await t.tap(_icon('继续目标'));
      await t.pumpAndSettle();
      expect(node.changes, [GoalAction.pause, GoalAction.resume]);
      expect(node.cancelledEntries, isEmpty);
      expect(node.prompts, isEmpty);
      expect(node.queuedTexts, isEmpty);
      expect(submission.draft, '自己的草稿');
      await t.tap(queue);
      await t.pumpAndSettle();
      expect(_icon('立即发送'), findsOneWidget);
      t.view.viewInsets = const FakeViewPadding(bottom: 460);
      addTearDown(t.view.resetViewInsets);
      await t.pumpAndSettle();
      expect(goal.hitTestable(), findsOneWidget);
      expect(_input.hitTestable(), findsOneWidget);
      expect(t.takeException(), isNull);
    });
  }

  testWidgets(
    'Goal edit and clear leave drafts and queued messages untouched',
    (t) async {
      final node = _GoalNode();
      final submission = await _open(t, node, draft: '请保留我的输入');
      await t.pumpAndSettle();
      await t.tap(_icon('编辑并替换目标'));
      await t.pumpAndSettle();
      final fields = find.descendant(
        of: find.byType(AlertDialog),
        matching: find.byType(TextField),
      );
      await t.enterText(fields.first, '修复窄屏');
      await t.enterText(fields.last, '检查键盘');
      await t.tap(find.text('替换目标'));
      await t.pumpAndSettle();
      expect(node.goal?.notes, '检查键盘');
      expect(find.text('修复窄屏'), findsOneWidget);
      await t.tap(_icon('清除目标'));
      await t.pumpAndSettle();
      await t.tap(find.text('取消'));
      await t.pumpAndSettle();
      expect(node.changes, [GoalAction.start]);
      await t.tap(_icon('清除目标'));
      await t.pumpAndSettle();
      await t.tap(find.widgetWithText(TextButton, '清除目标'));
      await t.pumpAndSettle();
      expect(node.changes, [GoalAction.start, GoalAction.clear]);
      expect(find.text('修复窄屏'), findsNothing);
      expect(node.cancelledEntries, isEmpty);
      expect(node.queuedTexts, isEmpty);
      expect(node.prompts, isEmpty);
      expect(submission.draft, '请保留我的输入');
      await t.tap(_icon('立即发送'));
      await t.pumpAndSettle();
      expect(node.queuedTexts, ['还要改这个']);
      expect(node.deliveryModes, ['steer']);
      expect(submission.draft, '请保留我的输入');
    },
  );

  testWidgets(
    'Goal completion and unsupported extensions leave queue controls usable',
    (t) async {
      final node = _GoalNode();
      await _open(t, node);
      await t.pumpAndSettle();
      expect(_icon('暂停目标'), findsOneWidget);
      node.goal = null;
      await t.pump(const Duration(seconds: 10));
      await t.pumpAndSettle();
      expect(_icon('暂停目标'), findsNothing);
      final reads = node.reads;
      await t.pump(const Duration(minutes: 1));
      expect(node.reads, reads);
      expect(_icon('立即发送'), findsOneWidget);
      node.supported = false;
      await t.tap(_icon('重新同步'));
      await t.pumpAndSettle();
      expect(node.reads, reads);
      expect(_icon('立即发送'), findsOneWidget);
    },
  );

  testWidgets(
    'Goal actions wait for a queue transfer and do not repeat while writing',
    (t) async {
      final node = _GoalNode()..writeGate = Completer<void>();
      await _open(t, node);
      await t.pumpAndSettle();
      await t.tap(_icon('暂停目标'));
      await t.pump();
      expect(_enabled(t, _icon('暂停目标')), isFalse);
      expect(_enabled(t, _icon('立即发送')), isFalse);
      node.writeGate!.complete();
      await t.pumpAndSettle();
      node.cancelRequest = Completer<void>();
      await t.tap(_icon('立即发送'));
      await t.pump();
      expect(_enabled(t, _icon('继续目标')), isFalse);
      node.cancelRequest!.complete();
      await t.pumpAndSettle();
      expect(node.changes, [GoalAction.pause]);
      expect(node.queuedTexts, ['还要改这个']);
    },
  );

  testWidgets(
    'live Goal continuation disappears on settlement without a new message',
    (t) async {
      final node = _Node()..frame = _snapshot(messages: [_saved]);
      final submission = await _open(t, node, draft: '保留草稿');
      const entry = {
        'role': 'custom',
        'content': 'Internal instructions',
        'data': {
          'customType': 'goal',
          'display': true,
          'details': {'iteration': 2, 'title': '检查界面'},
        },
      };
      node.emit('agent_start', 8);
      node.emit('message_start', 9, {'messageId': 'auto', 'message': entry});
      await t.pumpAndSettle();
      final header = find.text('Goal · 自动继续');
      expect(header, findsOneWidget);
      await t.tap(header);
      await t.pumpAndSettle();
      node.emit('message_end', 10, {'messageId': 'auto', 'message': entry});
      await t.pumpAndSettle();
      expect(header, findsOneWidget);
      expect(find.text('检查界面', findRichText: true), findsOneWidget);
      expect(
        find.textContaining('Internal instructions', findRichText: true),
        findsNothing,
      );
      node.emit('agent_settled', 11, {'outcome': 'completed'});
      await t.pumpAndSettle();
      expect(header, findsNothing);
      expect(find.text('检查界面', findRichText: true), findsNothing);
      expect(submission.draft, '保留草稿');
      expect(node.prompts, isEmpty);
      node.emit('agent_start', 12);
      await t.pump();
      expect(header, findsNothing);
    },
  );

  testWidgets(
    'Goal status and start survive a refresh while old continuations stay hidden',
    (t) async {
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            for (final n in [1, 2])
              {
                'role': 'custom',
                'entryId': 'goal-$n',
                'data': {
                  'customType': 'goal',
                  'display': true,
                  'details': {'iteration': n, 'title': '目标内容'},
                },
              },
            {
              'role': 'custom',
              'entryId': 'status',
              'content': '**目标已暂停**',
              'data': {
                'customType': 'goal',
                'display': true,
                'details': {'status': 'paused', 'iteration': 2},
              },
            },
          ],
        );
      await _open(t, node);
      await t.pumpAndSettle();
      expect(find.text('Goal · 开始执行'), findsOneWidget);
      expect(find.text('Goal · 自动继续'), findsNothing);
      expect(find.text('Goal · 状态更新'), findsOneWidget);
      expect(find.text('目标已暂停', findRichText: true), findsOneWidget);
      await t.tap(find.text('Goal · 开始执行'));
      await t.pumpAndSettle();
      await t.tap(_icon('重新同步'));
      await t.pumpAndSettle();
      expect(find.text('目标内容', findRichText: true), findsOneWidget);
      expect(find.text('Goal · 自动继续'), findsNothing);
    },
  );

  testWidgets('model search picks up refreshed entries and callbacks', (
    tester,
  ) async {
    final node = _Node();
    String? picked;
    Future<void> show(String label) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: AgentModelPicker(
              node: node,
              title: 'Models',
              levels: const [],
              models: [
                PickerEntry(
                  'id',
                  label,
                  false,
                  () => picked = label,
                  provider: 'Vendor',
                ),
              ],
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
    }

    await show('Alpha');
    final search = find.byKey(const ValueKey('agent-model-search'));
    await tester.enterText(search, 'ALP  vendor');
    await tester.pumpAndSettle();
    expect(find.text('Alpha'), findsOneWidget);
    await show('Beta');
    expect(find.text('Beta'), findsNothing);
    await tester.enterText(search, 'vEndor beta');
    await tester.pumpAndSettle();
    await tester.tap(find.text('Beta'));
    expect(picked, 'Beta');
  });

  testWidgets('typing in a long thread preserves the visible history', (
    t,
  ) async {
    _display(t, const Size(520, 1280), scale: 1);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (var i = 0; i < 200; i++)
            {'role': 'user', 'entryId': 'q$i', 'content': 'Question $i'},
        ],
      );
    final writer = _TestWriter();
    final submission = await _open(t, node, writer: writer);
    await t.pumpAndSettle();
    await t.enterText(_input, 'a');
    await t.pumpAndSettle();
    final tiles = find.byType(ChatMessageTile);
    final before = t.widgetList<ChatMessageTile>(tiles).toList();
    expect(before, isNotEmpty);
    for (var i = 2; i <= 11; i++) {
      final text = 'a' * i;
      await t.enterText(_input, text);
      await t.pump();
      expect(submission.draft, text);
      expect(writer.latest.text, text);
      expect(t.widgetList<ChatMessageTile>(tiles), orderedEquals(before));
    }
    expect(t.widget<IconButton>(_send).onPressed, isNotNull);
    await t.enterText(_input, '   ');
    await t.pump();
    expect(t.widget<IconButton>(_send).onPressed, isNull);
  });

  testWidgets(
    'timeline reuses unchanged history and refreshes edits and appends',
    (t) async {
      _display(t, const Size(520, 950), scale: 1);
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            for (var i = 0; i < 200; i++)
              {'role': 'user', 'entryId': 'q$i', 'content': 'Question $i'},
          ],
        );
      await _open(t, node);
      await t.pumpAndSettle();
      await t.tap(_icon('显示历史消息导航'));
      await t.pumpAndSettle();
      final screen = t.element(find.byType(ConversationScreen));
      List<HistoryMark> marks() => t
          .widget<ConversationHistoryRail>(find.byType(ConversationHistoryRail))
          .marks;
      final before = marks();
      expect(before, hasLength(200));
      screen.markNeedsBuild();
      await t.pump();
      expect(marks(), same(before));

      void question(int seq, String id, String text) {
        node.emit('message_end', seq, {
          'message': {'role': 'user', 'entryId': id, 'content': text},
        });
      }

      question(8, 'q199', 'Corrected');
      await t.pumpAndSettle();
      expect(marks(), hasLength(200));
      expect(marks().last.preview(screen), 'Corrected');
      expect(find.widgetWithText(SelectableText, 'Corrected'), findsOneWidget);
      question(9, 'q200', 'Next');
      await t.pumpAndSettle();
      expect(marks(), hasLength(201));
      expect(marks().last.preview(screen), 'Next');
      expect(before, hasLength(200));
      expect(before.last.preview(screen), 'Question 199');
    },
  );

  testWidgets('bursts follow the latest reply only while near the end', (
    t,
  ) async {
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (var i = 0; i < 35; i++)
            {'role': 'user', 'content': 'history $i'},
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    final scroll = t.widget<ListView>(find.byType(ListView)).controller!;
    void append(int seq) => node.emit('message_update', seq, {
      'eventType': 'text_delta',
      'delta': 'x',
    });
    node.emit('agent_start', 8);
    append(9);
    await t.pump();
    await t.pump();
    scroll.jumpTo(50);
    for (var seq = 10; seq < 20; seq++) {
      append(seq);
    }
    await t.pump();
    expect(scroll.offset, 0);
    scroll.jumpTo(60);
    append(20);
    await t.pump();
    expect(scroll.offset, 0);
    scroll.jumpTo(240);
    append(21);
    append(22);
    await t.pump();
    expect(scroll.offset, 240);
    node.emit('agent_settled', 23, {'outcome': 'completed'});
    await t.pumpAndSettle();
  });

  testWidgets('parallel tool updates leave other active cards intact', (
    t,
  ) async {
    final aggregate = ValueNotifier(false);
    addTearDown(aggregate.dispose);
    final node = _Node();
    await _open(t, node, aggregateTools: aggregate);
    await t.pumpAndSettle();
    node.emit('agent_start', 8);
    for (final (seq, id) in [(9, 'a'), (10, 'b')]) {
      node.emit('tool_execution_start', seq, {
        'toolCallId': id,
        'toolName': 'bash',
      });
    }
    await t.pump();
    await t.pump();
    ChatMessageTile tile(String id) => t
        .widgetList<ChatMessageTile>(find.byType(ChatMessageTile))
        .singleWhere((w) => w.message.id == id);
    final other = tile('b');
    for (var seq = 11; seq <= 20; seq++) {
      node.emit('tool_execution_update', seq, {
        'toolCallId': 'a',
        'partialResult': 'step $seq',
      });
      await t.pump();
      expect(tile('a').message.text, 'step $seq');
      expect(tile('b'), same(other));
    }
    node.emit('tool_execution_end', 21, {'toolCallId': 'a', 'isError': false});
    node.emit('tool_execution_update', 22, {
      'toolCallId': 'b',
      'partialResult': 'still running',
    });
    await t.pump();
    expect(tile('b').message.text, 'still running');
    node.emit('tool_execution_end', 23, {'toolCallId': 'b', 'isError': false});
    node.emit('agent_settled', 24, {'outcome': 'completed'});
    await t.pumpAndSettle();
    expect(tile('b').message.toolStatus, 'Completed');
  });

  testWidgets('text deltas update the reply without rebuilding earlier tiles', (
    t,
  ) async {
    final node = _Node()..frame = _snapshot(messages: [_saved]);
    await _open(t, node);
    await t.pumpAndSettle();
    node.emit('agent_start', 8);
    void append(int seq, String text) => node.emit('message_update', seq, {
      'eventType': 'text_delta',
      'delta': text,
    });
    append(9, 'a');
    await t.pump();
    await t.pump();
    final tiles = find.byType(ChatMessageTile);
    expect(tiles, findsNWidgets(2));
    ChatMessageTile tile(String role) => t
        .widgetList<ChatMessageTile>(tiles)
        .singleWhere((tile) => tile.message.role == role);
    final earlier = tile('user');
    for (final (seq, delta) in [(10, 'b'), (11, 'c'), (12, 'd')]) {
      append(seq, delta);
      await t.pump();
      expect(tile('user'), same(earlier));
      expect(tile('assistant').message.text, 'abcd'.substring(0, seq - 8));
    }
    node.emit('message_end', 13, {
      'message': {'role': 'assistant', 'content': 'final'},
    });
    node.emit('agent_settled', 14, {'outcome': 'completed'});
    await t.pumpAndSettle();
    expect(tile('assistant').message.text, 'final');
    expect(_stop, findsNothing);
  });

  testWidgets(
    'history taps use the pointed index and follow moved marks by ID',
    (t) async {
      final selected = <Object>[];
      final marks = _CountedMarks([
        for (var i = 0; i < 2000; i++)
          (id: i, preview: (BuildContext context) => 'Question $i'),
      ]);
      Future<void> render(List<HistoryMark> items) => t.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ConversationHistoryRail(
              marks: items,
              active: 1999,
              followingLatest: true,
              latestRevision: 0,
              onSelect: (mark) => selected.add(mark.id),
            ),
          ),
        ),
      );
      await render(marks);
      final last = find.byKey(
        const ValueKey<(String, Object)>(('history-mark', 1999)),
      );
      marks.reads = 0;
      await t.tap(last);
      expect(selected, [1999]);
      expect(marks.reads, lessThan(20));
      await t.pump();

      final tap = await t.startGesture(t.getCenter(last));
      await render([
        (id: -1, preview: (BuildContext context) => 'Earlier'),
        ...marks,
      ]);
      await tap.up();
      expect(selected, [1999, 1999]);
    },
  );

  testWidgets('the history rail only requests previews for visible marks', (
    t,
  ) async {
    final requested = <int>{};
    await t.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ConversationHistoryRail(
            marks: [
              for (var i = 0; i < 500; i++)
                (
                  id: i,
                  preview: (BuildContext context) {
                    requested.add(i);
                    return 'question $i';
                  },
                ),
            ],
            active: 499,
            followingLatest: true,
            latestRevision: 0,
            onSelect: (_) {},
          ),
        ),
      ),
    );
    expect(requested, {for (var i = 490; i < 500; i++) i});
    requested.clear();
    await t.tap(find.byTooltip('更早的提问'));
    await t.pump();
    expect(requested, {for (var i = 480; i < 490; i++) i});
  });

  testWidgets('tool history reuses unchanged cards and keeps the newest 50', (
    t,
  ) async {
    _display(t, const Size(980, 900), scale: 1);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (var i = 0; i < 100; i++) _toolResult('call-$i', 'bash'),
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    await t.tap(_icon('工具记录'));
    await t.pumpAndSettle();
    final tiles = find.descendant(
      of: find.byType(WorkPanel),
      matching: find.byType(ChatMessageTile),
    );
    List<ChatMessageTile> cards() =>
        t.widgetList<ChatMessageTile>(tiles).toList();
    expect(tiles, findsNWidgets(50));
    expect(cards().last.message.id, 'call-50');
    expect(find.textContaining('这里显示最近 50 条'), findsOneWidget);
    node.emit('agent_start', 8);
    node.emit('tool_execution_start', 9, {
      'toolCallId': 'new',
      'toolName': 'bash',
    });
    await t.pump();
    await t.pump();
    final before = cards();
    expect(before.first.message.id, 'new');
    expect(before.last.message.id, 'call-51');
    for (var seq = 10; seq < 20; seq++) {
      node.emit('tool_execution_update', seq, {
        'toolCallId': 'new',
        'partialResult': 'step $seq',
      });
      await t.pump();
      final now = cards();
      expect(now.first.message.text, 'step $seq');
      expect(now.skip(1), orderedEquals(before.skip(1)));
    }
    node.emit('tool_execution_end', 20, {
      'toolCallId': 'new',
      'isError': false,
    });
    node.emit('agent_settled', 21, {'outcome': 'completed'});
    await t.pumpAndSettle();
    expect(cards().first.message.toolStatus, 'Completed');
    // A late duration can change without replacing the original message.
    final finished = cards().first;
    node.emit('message_end', 22, {
      'message': {
        ..._toolResult('new', 'bash'),
        'webTiming': {'running': false, 'elapsedMs': 4200},
      },
    });
    await t.pumpAndSettle();
    final timed = cards().first;
    expect(timed.message, same(finished.message));
    expect(timed.compactDurationLabel, '4 s');
    expect(timed.durationLabel, contains('已记录'));
    await t.tap(_icon('关闭'));
    await t.pumpAndSettle();
  });

  testWidgets('narrowing a capped search still finds older matches', (t) async {
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          {'role': 'user', 'content': 'Find[old] 🌿'},
          for (var i = 0; i < 35; i++)
            {'role': 'assistant', 'content': 'Find $i'},
          {'role': 'user', 'content': 'Find[other]'},
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    await t.tap(_icon('搜索消息'));
    await t.pumpAndSettle();
    final panel = find.byType(WorkPanel);
    final field = find.descendant(of: panel, matching: find.byType(TextField));
    Future<List<String>> search(String query) async {
      await t.enterText(field, query);
      await t.pump();
      return t
          .widgetList<WorkPanelAction>(
            find.descendant(of: panel, matching: find.byType(WorkPanelAction)),
          )
          .map((action) => action.label)
          .toList();
    }

    expect(await search('find'), hasLength(30));
    expect(await search('find['), ['Find[other]', 'Find[old] 🌿']);
    expect(await search('find[ol'), ['Find[old] 🌿']);
    expect(await search('find[olx'), isEmpty);
    expect(await search('find[olxy'), isEmpty);
    expect(await search('find['), ['Find[other]', 'Find[old] 🌿']);
    expect(await search('🌿'), ['Find[old] 🌿']);
    await t.tap(_icon('关闭'));
    await t.pumpAndSettle();
  });

  testWidgets(
    'message search respects Unicode boundaries and clears stale matches',
    (t) async {
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            {'role': 'user', 'content': '🌿${'a' * 31}Needle${'🌿' * 300}'},
            _saved,
          ],
        );
      await _open(t, node);
      await t.pumpAndSettle();
      await t.tap(_icon('搜索消息'));
      await t.pumpAndSettle();
      final panel = find.byType(WorkPanel);
      final field = find.descendant(
        of: panel,
        matching: find.byType(TextField),
      );
      await t.enterText(field, 'needle');
      await t.pump();
      final excerpt = find.widgetWithText(
        WorkPanelAction,
        '…${'a' * 31}Needle${'🌿' * 113}…',
      );
      expect(excerpt, findsOneWidget);
      await t.enterText(field, '  ');
      await t.pump();
      expect(excerpt, findsNothing);
      await t.enterText(field, '已保存');
      await t.pump();
      expect(
        find.widgetWithText(WorkPanelAction, _saved['content']!),
        findsOneWidget,
      );
      await t.tap(_icon('关闭'));
      await t.pumpAndSettle();
    },
  );

  testWidgets(
    'the left history marks preview, scrub and jump to the exact question',
    (t) async {
      _display(t, const Size(360, 760), scale: 1);
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            for (var index = 0; index < 26; index++) ...[
              {'role': 'user', 'entryId': 'q$index', 'content': '提问 $index'},
              {
                'role': 'assistant',
                'content': List.filled(index % 4 + 1, '回复 $index').join('\n\n'),
              },
            ],
          ],
        );
      final submission = await _open(t, node, draft: '未发送的草稿');
      await t.pumpAndSettle();
      final rail = find.byKey(const ValueKey('conversation-history-marks'));
      final hideHistory = _icon('隐藏历史消息导航');
      final showHistory = _icon('显示历史消息导航');
      expect(rail, findsNothing);
      expect(showHistory.hitTestable(), findsOneWidget);
      await t.tap(showHistory);
      await t.pumpAndSettle();
      final preview = find.byKey(
        const ValueKey('conversation-history-preview'),
      );
      Finder mark(int index) => find.byKey(
        ValueKey<(String, Object)>((
          'history-mark',
          ValueKey<(String, Object)>(('user', 'q$index')),
        )),
      );
      expect(t.getRect(rail).left, 0);
      expect(mark(16), findsOneWidget);
      expect(mark(15), findsNothing);
      final hover = await t.createGesture(kind: PointerDeviceKind.mouse);
      await hover.addPointer(location: t.getCenter(mark(23)));
      await t.pump();
      expect(t.widget<Text>(preview).data, '提问 23');
      await hover.moveTo(t.getCenter(_input));
      await hover.removePointer();
      await t.pump();
      expect(preview, findsNothing);

      final hold = await t.startGesture(t.getCenter(mark(19)));
      await t.pump(const Duration(milliseconds: 500));
      expect(t.widget<Text>(preview).data, '提问 19');
      await hold.up();
      await t.pumpAndSettle();
      expect(_icon('回到最新消息'), findsNothing);

      final up = await t.startGesture(t.getCenter(mark(19)));
      await up.moveTo(t.getRect(rail).topCenter + const Offset(0, 2));
      await t.pump(const Duration(milliseconds: 500));
      final older = t.widget<Text>(preview).data!;
      expect(int.parse(older.split(' ').last), lessThan(16));
      await up.up();
      await t.pumpAndSettle();
      final target = find.widgetWithText(SelectableText, older);
      expect(target.hitTestable(), findsOneWidget);
      expect(t.getTopLeft(target).dy, lessThan(125));
      expect(_icon('回到最新消息').hitTestable(), findsOneWidget);

      final down = await t.startGesture(t.getCenter(rail));
      await down.moveTo(t.getRect(rail).bottomCenter - const Offset(0, 2));
      await t.pump(const Duration(milliseconds: 500));
      final newer = t.widget<Text>(preview).data!;
      expect(
        int.parse(newer.split(' ').last),
        greaterThan(int.parse(older.split(' ').last)),
      );
      await down.up();
      await t.pumpAndSettle();
      expect(
        find.widgetWithText(SelectableText, newer).hitTestable(),
        findsOneWidget,
      );
      final selected = find.widgetWithText(SelectableText, newer);
      final anchoredTop = t.getTopLeft(selected).dy;
      await t.tap(hideHistory);
      await t.pumpAndSettle();
      expect(rail, findsNothing);
      expect(showHistory.hitTestable(), findsOneWidget);
      expect(selected.hitTestable(), findsOneWidget);
      expect(t.getTopLeft(selected).dy, anchoredTop);
      expect(_icon('回到最新消息').hitTestable(), findsOneWidget);
      expect(submission.draft, '未发送的草稿');
      await t.tap(showHistory);
      await t.pumpAndSettle();
      expect(rail, findsOneWidget);
      expect(hideHistory.hitTestable(), findsOneWidget);
      expect(t.getTopLeft(selected).dy, anchoredTop);

      await t.tap(_icon('全屏阅读'));
      await t.pumpAndSettle();
      expect(_icon('退出全屏阅读').hitTestable(), findsOneWidget);
      expect(_input, findsNothing);
      expect(rail, findsNothing);
      expect(t.getTopLeft(selected).dy, anchoredTop);
      expect(_icon('回到最新消息').hitTestable(), findsOneWidget);
      await t.tap(_icon('退出全屏阅读'));
      await t.pumpAndSettle();
      expect(rail, findsOneWidget);
      expect(t.getTopLeft(selected).dy, anchoredTop);
      expect(_editor(t).controller.text, '未发送的草稿');

      await t.tap(_icon('回到最新消息'));
      await t.pumpAndSettle();
      expect(mark(25), findsOneWidget);
      expect(_icon('回到最新消息'), findsNothing);
      expect(submission.draft, '未发送的草稿');
    },
  );

  testWidgets('history marks can load earlier messages on a legacy node', (
    t,
  ) async {
    _display(t, const Size(320, 568), scale: 2);
    const recent = {'role': 'user', 'entryId': 'recent', 'content': '最近的提问'};
    const older = {'role': 'user', 'entryId': 'older', 'content': '很早的提问'};
    final node = _Node()..frame = _snapshot(hasMore: true, messages: [recent]);
    await _open(t, node);
    await t.pumpAndSettle();
    node.frame = _snapshot(messages: [older, recent]);
    await t.tap(_icon('显示历史消息导航'));
    await t.pumpAndSettle();
    await t.tap(find.byTooltip('更早的提问'));
    await t.pumpAndSettle();
    expect(node.snapshotLimits, [80, 180]);
    final mark = find.byKey(
      const ValueKey<(String, Object)>((
        'history-mark',
        ValueKey<(String, Object)>(('user', 'older')),
      )),
    );
    await t.tap(mark);
    await t.pumpAndSettle();
    expect(
      find.widgetWithText(SelectableText, '很早的提问').hitTestable(),
      findsOneWidget,
    );
    expect(t.takeException(), isNull);
  });

  testWidgets('the header opens a floating conversation node panel', (t) async {
    final node = _Node();
    await _open(t, node);
    await t.pumpAndSettle();
    final address = _icon('会话节点 ${node.origin.authority}');
    expect(address.hitTestable(), findsOneWidget);
    expect(t.getRect(address).top, lessThan(t.getRect(_send).top));
    expect(
      t.getRect(find.byTooltip('已连接')).top,
      lessThan(t.getRect(_send).top),
    );
    await t.tap(address);
    await t.pumpAndSettle();
    expect(find.text('会话节点'), findsOneWidget);
    expect(find.text(node.origin.toString()), findsOneWidget);
    expect(find.text(node.nodeId), findsOneWidget);
  });

  testWidgets(
    'the footer aggregates assistant usage and estimates the latest context',
    (t) async {
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            {
              'role': 'assistant',
              'content': 'Earlier answer',
              'usage': {
                'input': 90,
                'output': 5,
                'cacheRead': 0,
                'cacheWrite': 0,
              },
            },
            {
              'role': 'assistant',
              'content': 'Latest answer',
              'usage': {
                'input': 100,
                'output': 25,
                'cacheRead': 400,
                'cacheWrite': 10,
                'cacheName': 'Prompt cache',
              },
            },
          ],
        );
      await _open(t, node);
      await t.pumpAndSettle();
      final input = find.byTooltip('会话累计 · 输入 600 Token');
      final output = find.byTooltip('会话累计 · 输出 30 Token');
      final cache = find.byTooltip('会话累计 · 缓存命中 67%\n缓存读取 / 含缓存的总输入');
      final contextUsage = find.byTooltip('当前上下文占用（估算） 535 / — Token (—)');
      expect(find.text('600'), findsOneWidget);
      expect(find.text('30'), findsOneWidget);
      expect(find.text('67%'), findsOneWidget);
      for (final metric in [input, output, cache, contextUsage]) {
        expect(metric.hitTestable(), findsOneWidget);
        expect(t.getCenter(metric).dy, t.getCenter(input).dy);
      }
      expect(find.text('≈535 / — (—)'), findsOneWidget);
      expect(find.byTooltip('暂无本轮计时记录 · —'), findsOneWidget);
    },
  );

  testWidgets('the footer labels an observed duration as the latest run', (
    t,
  ) async {
    final node = _Node();
    await _open(t, node);
    await t.pumpAndSettle();
    final timing = find.byWidgetPredicate(
      (widget) =>
          widget is Tooltip && widget.message?.startsWith('最近一轮耗时') == true,
    );
    expect(timing, findsNothing);
    node.emit('agent_start', 8);
    await t.pump();
    await t.pump(const Duration(milliseconds: 150));
    expect(
      find.byWidgetPredicate(
        (w) => w is Tooltip && w.message?.startsWith('本轮耗时（本机观测） · ') == true,
      ),
      findsOneWidget,
    );
    node.emit('agent_settled', 9, {'outcome': 'completed'});
    await t.pumpAndSettle();
    expect(timing, findsOneWidget);
    expect(t.widget<Tooltip>(timing).message, contains('本机观测'));
    expect(t.getRect(timing).top, greaterThan(t.getRect(_send).bottom));
  });

  testWidgets('a loaded page identifies partial totals and recorded time', (
    t,
  ) async {
    final node = _Node()
      ..timing = Future.value(const Duration(seconds: 73))
      ..frame = _snapshot(
        hasMore: true,
        messages: [
          {
            'role': 'assistant',
            'entryId': 'final',
            'content': 'done',
            'usage': {'totalTokens': 2100, 'output': 100},
          },
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    expect(node.timingRequests, ['final']);
    expect(find.byTooltip('已加载消息的部分统计 · 输入 2,000 Token'), findsOneWidget);
    expect(find.text('2.0k'), findsOneWidget);
    expect(find.byTooltip('最近一轮耗时（节点记录） · 1:13'), findsOneWidget);
  });

  testWidgets('late timing from a previous reply cannot replace a new turn', (
    t,
  ) async {
    final timing = Completer<Duration?>();
    final node = _Node()
      ..timing = timing.future
      ..frame = _snapshot(
        messages: [
          {'role': 'assistant', 'entryId': 'old', 'content': 'old reply'},
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    expect(node.timingRequests, ['old']);
    node.emit('operation_accepted', 8);
    await t.pump();
    timing.complete(const Duration(seconds: 123));
    node.emit('message_end', 9, {
      'message': {'role': 'user', 'content': 'next question'},
    });
    node.emit('agent_settled', 10, {'outcome': 'completed'});
    await t.pumpAndSettle();
    expect(node.timingRequests, ['old']);
    expect(find.text('2:03'), findsNothing);
  });

  testWidgets(
    'runtime controls stay inside the composer with a narrow keyboard',
    (t) async {
      _display(t, const Size(320, 568), scale: 2);
      final node = _Node()
        ..commands = {
          'prompt',
          'abort',
          'get_state',
          'get_available_models',
          'set_model',
          'get_available_thinking_levels',
          'set_thinking_level',
        };
      await _open(t, node, draft: '待发送的消息');
      await t.showKeyboard(_input);
      t.state<EditableTextState>(find.byType(EditableText)).hideToolbar();
      t.view.viewInsets = const FakeViewPadding(bottom: 248);
      await t.pumpAndSettle();
      final model = find.byTooltip('选择模型');
      final thinking = find.byTooltip('选择思考等级');
      expect(t.getRect(_icon('添加附件')).left, lessThan(40));
      expect(model.hitTestable(), findsOneWidget);
      expect(thinking.hitTestable(), findsOneWidget);
      expect(t.getCenter(model).dy, t.getCenter(_send).dy);
      expect(t.getCenter(thinking).dy, t.getCenter(_send).dy);
      expect(t.getRect(model).bottom, lessThanOrEqualTo(320));
      expect(_send.hitTestable(), findsOneWidget);
      expect(t.takeException(), isNull);

      node.emit('agent_start', 8);
      await t.pumpAndSettle();
      final initial = _waitingDots(t);
      await t.pump(const Duration(milliseconds: 240));
      expect(_waitingDots(t), isNot(initial));
      for (final control in [model, thinking]) {
        final button = find.descendant(
          of: control,
          matching: find.byType(TextButton),
        );
        expect(t.widget<TextButton>(button).onPressed, isNotNull);
      }
      expect(_stop, findsNothing);
      expect(_send.hitTestable(), findsOneWidget);
      expect(_enabled(t, _send), isFalse);
      await t.enterText(_input, '');
      await t.pump();
      expect(_send, findsNothing);
      expect(_stop.hitTestable(), findsOneWidget);
    },
  );

  testWidgets(
    'idle thinking slider stays open across writes until barrier tap',
    (t) async {
      final node = _Node()
        ..commands = {
          'prompt',
          'get_state',
          'get_available_thinking_levels',
          'set_thinking_level',
        };
      final submission = await _open(t, node, draft: 'preserved');
      await t.pumpAndSettle();
      await t.tap(find.byTooltip('选择思考等级'));
      await t.pumpAndSettle();
      final slider = find.byKey(const ValueKey('thinking-slider'));
      await t.drag(slider, const Offset(300, 0));
      await t.pumpAndSettle();
      expect(t.widget<Slider>(slider).value, 1);
      expect(node.configWrites, ['high']);
      await t.tap(find.text('低').last);
      await t.pumpAndSettle();
      expect(t.widget<Slider>(slider).value, 0);
      expect(node.configWrites, ['high', 'low']);
      await t.tapAt(const Offset(10, 10));
      await t.pumpAndSettle();
      expect(slider, findsNothing);
      expect(submission.draft, 'preserved');
      expect(node.prompts, isEmpty);
    },
  );

  for (final applied in [true, false]) {
    testWidgets('running settings apply in order with readback ($applied)', (
      t,
    ) async {
      final node = _Node()
        ..frame = _snapshot(status: 'running')
        ..commands = {
          'prompt',
          'abort',
          'get_state',
          'get_available_models',
          'set_model',
          'get_available_thinking_levels',
          'set_thinking_level',
        }
        ..acceptModel = applied;
      final submission = await _open(t, node, draft: '保留的草稿');
      await t.pumpAndSettle();
      await t.tap(find.byTooltip('选择模型'));
      await t.pumpAndSettle();
      await t.tap(find.text('第二个模型'));
      await t.pumpAndSettle();
      await t.tap(find.byTooltip('选择思考等级'));
      await t.pumpAndSettle();
      await t.tap(find.text('高'));
      await t.pumpAndSettle();
      final slider = find.byKey(const ValueKey('thinking-slider'));
      expect(t.widget<Slider>(slider).value, 1);
      await t.tapAt(const Offset(10, 10));
      await t.pumpAndSettle();
      expect(slider, findsNothing);
      expect(node.configWrites, isEmpty);
      expect(submission.draft, '保留的草稿');

      node.emit('agent_settled', 8);
      await t.pumpAndSettle();
      expect(node.configWrites, ['provider-b/shared', if (applied) 'high']);
      expect(node.prompts, isEmpty);
      expect(_enabled(t, _send), applied);
      if (!applied) {
        node.selectedModel = node.availableModels.last;
        await t.tap(find.byTooltip('核对当前配置'));
        await t.pumpAndSettle();
        expect(node.configWrites, ['provider-b/shared', 'high']);
        expect(_enabled(t, _send), isTrue);
      }
      expect(submission.draft, '保留的草稿');
    });
  }

  testWidgets(
    'discarding a pending model leaves the active run and draft alone',
    (t) async {
      final node = _Node()
        ..frame = _snapshot(status: 'running')
        ..commands = {
          'prompt',
          'abort',
          'get_state',
          'get_available_models',
          'set_model',
        };
      final submission = await _open(t, node, draft: '原有草稿');
      await t.pumpAndSettle();
      await t.tap(find.byTooltip('选择模型'));
      await t.pumpAndSettle();
      await t.tap(find.text('第二个模型'));
      await t.pumpAndSettle();
      expect(find.text('配置待应用 · 会话空闲后生效'), findsOneWidget);
      await t.tap(find.byTooltip('选择模型'));
      await t.pumpAndSettle();
      await t.tap(find.text('取消待应用设置'));
      await t.pumpAndSettle();
      node.emit('agent_settled', 8);
      await t.pumpAndSettle();
      expect(node.configWrites, isEmpty);
      expect(submission.draft, '原有草稿');
      expect(_enabled(t, _send), isTrue);
    },
  );

  for (final (newer, size) in [
    (0, const Size(390, 780)),
    (2, const Size(390, 780)),
    (2, const Size(640, 360)),
  ]) {
    testWidgets(
      'reveal full ask_user panel with $newer newer messages at $size',
      (t) async {
        _display(t, size, scale: 1);
        final node = _Node()
          ..frame = _snapshot(
            messages: [
              for (var i = 0; i < 18; i++)
                {'role': 'user', 'content': 'history $i'},
              {
                'role': 'assistant',
                'content': [
                  {
                    'type': 'toolCall',
                    'id': 'question',
                    'name': 'ask_user',
                    'arguments': {
                      'question': '你希望手机端浏览和新建项目时默认用哪个位置？',
                      'header': '确认项目默认位置',
                      'context': '这台电脑上的项目分布在多个父目录。',
                      'options': [for (var i = 0; i < 14; i++) '位置 $i'],
                    },
                  },
                ],
              },
              _toolResult('question', 'ask_user'),
              for (var i = 0; i < newer; i++)
                {'role': 'user', 'content': 'later $i'},
            ],
          );
        await _open(t, node);
        await t.pumpAndSettle();
        final title = find.text('ask_user');
        if (title.hitTestable().evaluate().isEmpty) {
          await t.dragUntilVisible(
            title.hitTestable(),
            find.byType(ListView),
            const Offset(0, 48),
          );
        }
        await t.pumpAndSettle();
        await t.tap(title);
        await t.pumpAndSettle();
        final timeline = t.getRect(find.byType(ListView));
        final panel = find
            .ancestor(
              of: find.text('确认项目默认位置'),
              matching: find.byType(SingleChildScrollView),
            )
            .first;
        final rect = t.getRect(panel);
        final latest = find.byTooltip('回到最新消息');
        expect(title.hitTestable(), findsOneWidget);
        expect(rect.bottom, lessThanOrEqualTo(timeline.bottom));
        if (newer == 0) {
          expect(latest, findsNothing);
        } else {
          expect(latest.hitTestable(), findsOneWidget);
          expect(rect.overlaps(t.getRect(latest)), isFalse);
        }
        final last = find.text('位置 13').hitTestable();
        for (var i = 0; i < 16 && last.evaluate().isEmpty; i++) {
          await t.drag(panel, const Offset(0, -56));
          await t.pumpAndSettle();
        }
        expect(last, findsOneWidget);
        expect(t.getRect(panel), rect);
        final inner = t.widget<SingleChildScrollView>(panel).controller!;
        inner.jumpTo(inner.position.maxScrollExtent);
        await t.pumpAndSettle();
        final raw = find.text('原始参数和结果');
        await t.tap(raw);
        await t.pumpAndSettle();
        expect(find.text('工具参数').hitTestable(), findsOneWidget);
      },
    );
  }

  for (final (label, message) in <(String, Json)>[
    (
      '思考过程',
      {
        'role': 'assistant',
        'content': '<think>${'detail\n\n' * 50}</think>answer',
      },
    ),
    ('已压缩会话上下文', {'role': 'compaction', 'summary': 'detail\n' * 60}),
  ]) {
    testWidgets('reveal the start of tall $label without losing its title', (
      t,
    ) async {
      _display(t, const Size(390, 780), scale: 1);
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            for (var i = 0; i < 12; i++)
              {'role': 'user', 'content': 'history $i'},
            message,
          ],
        );
      await _open(t, node);
      await t.pumpAndSettle();
      final title = find.text(label);
      await t.tap(title);
      await t.pumpAndSettle();
      final timeline = t.getRect(find.byType(ListView));
      expect(title.hitTestable(), findsOneWidget);
      expect(t.getBottomLeft(title).dy, lessThan(timeline.top + 80));
      await t.tap(title);
      await t.pumpAndSettle();
      expect(title.hitTestable(), findsOneWidget);
    });
  }

  testWidgets('reveal a folded long reply from its heading', (t) async {
    _display(t, const Size(390, 780), scale: 1);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (var i = 0; i < 12; i++)
            {'role': 'user', 'content': 'history $i'},
          {'role': 'assistant', 'content': '${'long reply\n\n' * 32}end'},
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    final title = find.text('折叠回复');
    await t.dragUntilVisible(
      title.hitTestable(),
      find.byType(ListView),
      const Offset(0, 240),
    );
    await t.pumpAndSettle();
    await t.tap(title);
    await t.pumpAndSettle();
    final folded = find.widgetWithText(TextButton, '展开回复');
    expect(folded.hitTestable(), findsOneWidget);
    expect(
      find.descendant(
        of: folded,
        matching: find.byIcon(LucideIcons300.chevronRight),
      ),
      findsOneWidget,
    );
    await t.tap(folded);
    await t.pumpAndSettle();
    expect(title.hitTestable(), findsOneWidget);
    expect(
      find.descendant(
        of: find.widgetWithText(TextButton, '折叠回复'),
        matching: find.byIcon(LucideIcons300.chevronDown),
      ),
      findsOneWidget,
    );
    expect(
      t.getBottomLeft(title).dy,
      lessThan(t.getTopLeft(find.byType(ListView)).dy + 80),
    );
  });

  testWidgets('reveal a long tool result in centered history', (t) async {
    _display(t, const Size(390, 780), scale: 1);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          {'role': 'user', 'entryId': 'first', 'content': 'selected question'},
          for (var i = 0; i < 3; i++) {'role': 'user', 'content': 'history $i'},
          {..._toolResult('a', 'read'), 'content': 'result\n' * 50},
          for (var i = 0; i < 6; i++)
            {'role': 'assistant', 'content': 'later $i'},
        ],
      );
    final aggregate = ValueNotifier(false);
    addTearDown(aggregate.dispose);
    await _open(t, node, aggregateTools: aggregate);
    await t.pumpAndSettle();
    await t.tap(_icon('显示历史消息导航'));
    await t.pumpAndSettle();
    await t.tap(
      find.byKey(
        const ValueKey<(String, Object)>((
          'history-mark',
          ValueKey<(String, Object)>(('user', 'first')),
        )),
      ),
    );
    await t.pumpAndSettle();
    final title = find.text('read');
    expect(title.hitTestable(), findsOneWidget);
    await t.tap(title);
    await t.pumpAndSettle();
    final panel = find.descendant(
      of: find.byType(ChatMessageTile),
      matching: find.byType(SingleChildScrollView),
    );
    expect(title.hitTestable(), findsOneWidget);
    expect(
      t.getBottomLeft(panel).dy,
      lessThan(t.getTopLeft(_icon('回到最新消息')).dy),
    );
  });

  testWidgets('tool details open immediately below a stationary title', (
    t,
  ) async {
    _display(t, const Size(390, 780), scale: 1);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (var i = 0; i < 18; i++) {'role': 'user', 'content': '较早消息 $i'},
          _toolResult('a', 'read'),
          for (var i = 0; i < 4; i++) {'role': 'user', 'content': '较新消息 $i'},
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    final title = find.text('read');
    final detail = find.text('工具输出 a');
    expect(title.hitTestable(), findsOneWidget);
    final tile = find.ancestor(of: title, matching: find.byType(ExpansionTile));
    Finder arrow(IconData icon) =>
        find.descendant(of: tile, matching: find.byIcon(icon));
    expect(arrow(LucideIcons300.chevronRight), findsOneWidget);
    final top = t.getTopLeft(title).dy;
    await t.tap(title);
    await t.pump();
    await t.pump();
    expect(t.getTopLeft(title).dy, closeTo(top, 1));
    expect(arrow(LucideIcons300.chevronDown), findsOneWidget);
    expect(arrow(LucideIcons300.chevronRight), findsNothing);
    expect(detail.hitTestable(), findsOneWidget);
    expect(t.getTopLeft(detail).dy, greaterThan(t.getBottomLeft(title).dy));
    await t.tap(title);
    await t.pump();
    await t.pump();
    expect(detail, findsNothing);
    expect(arrow(LucideIcons300.chevronRight), findsOneWidget);
    expect(t.getTopLeft(title).dy, closeTo(top, 1));
  });

  testWidgets('the latest tool makes room above the composer for details', (
    t,
  ) async {
    _display(t, const Size(390, 780), scale: 1);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (var i = 0; i < 18; i++) {'role': 'user', 'content': '较早消息 $i'},
          _toolResult('a', 'read'),
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    final title = find.text('read');
    await t.tap(title);
    await t.pumpAndSettle();
    final result = find.text('工具输出 a');
    expect(title.hitTestable(), findsOneWidget);
    expect(result.hitTestable(), findsOneWidget);
    expect(t.getTopLeft(result).dy, greaterThan(t.getBottomLeft(title).dy));
    expect(
      t.getBottomLeft(result).dy,
      lessThan(t.getTopLeft(find.byType(WorkComposerFrame)).dy),
    );
  });

  testWidgets('skill reads remain visible between collapsed tool groups', (
    t,
  ) async {
    _display(t, const Size(390, 780), scale: 1);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          _toolResult('a', 'ls'),
          _toolResult('b', 'edit'),
          {
            'role': 'assistant',
            'content': [
              {
                'type': 'toolCall',
                'id': 'skill',
                'name': 'functions.read',
                'arguments': {'path': '/long/path/skills/work-basics/SKILL.md'},
              },
            ],
          },
          _toolResult('skill', 'read'),
          _toolResult('c', 'grep'),
          _toolResult('d', 'bash'),
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    expect(find.textContaining('工具过程 ·'), findsNothing);
    final skill = find.text('skills');
    expect(skill.hitTestable(), findsOneWidget);
    expect(find.text('work-basics').hitTestable(), findsOneWidget);
    final before = find.text('列出文件 1 次 · 编辑文件 1 次');
    final after = find.text('运行命令 1 次 · 搜索 1 次');
    expect(t.getCenter(skill).dy, greaterThan(t.getCenter(before).dy));
    expect(t.getCenter(skill).dy, lessThan(t.getCenter(after).dy));
    expect(find.text('ls'), findsNothing);
    await t.tap(skill);
    await t.pumpAndSettle();
    expect(find.text('工具输出 skill'), findsOneWidget);
    expect(find.text('bash'), findsNothing);
  });

  testWidgets('live skill reads keep their name and distinguish failures', (
    t,
  ) async {
    final node = _Node()
      ..frame = _snapshot(messages: [_toolResult('a', 'read')]);
    await _open(t, node);
    node.emit('agent_start', 8);
    node.emit('tool_execution_start', 9, {
      'toolCallId': 'b',
      'toolName': 'functions.view_file',
      'args': jsonEncode({'file': r'C:\skills\router\SKILL.md'}),
    });
    await t.pump();
    await t.pump(const Duration(milliseconds: 100));
    expect(find.text('正在读取技能'), findsOneWidget);
    expect(find.text('router'), findsOneWidget);
    node.emit('tool_execution_end', 10, {'toolCallId': 'b', 'isError': true});
    await t.pumpAndSettle();
    expect(find.text('读取技能失败'), findsOneWidget);
    expect(find.text('router'), findsOneWidget);
    expect(find.text('skills'), findsNothing);
    node.emit('tool_execution_start', 11, {
      'toolCallId': 'c',
      'toolName': 'read',
      'arguments': {'path': 'SKILL.md'},
    });
    node.emit('tool_execution_end', 12, {'toolCallId': 'c', 'isError': false});
    await t.pumpAndSettle();
    expect(find.text('skills'), findsOneWidget);
    expect(find.text('SKILL.md'), findsOneWidget);
    expect(find.text('读取技能失败'), findsOneWidget);
  });

  testWidgets('collapsed tool groups reveal their rows below the title', (
    t,
  ) async {
    _display(t, const Size(390, 780), scale: 1);
    final aggregate = ValueNotifier(true);
    addTearDown(aggregate.dispose);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (var i = 0; i < 18; i++) {'role': 'user', 'content': '较早消息 $i'},
          _toolResult('a', 'ls'),
          _toolResult('b', 'edit'),
          for (var i = 0; i < 4; i++) {'role': 'user', 'content': '较新消息 $i'},
        ],
      );
    await _open(t, node, aggregateTools: aggregate);
    await t.pumpAndSettle();
    final title = find.text('列出文件 1 次 · 编辑文件 1 次');
    expect(title.hitTestable(), findsOneWidget);
    final groupArrow = find.byWidgetPredicate(
      (widget) => widget is WorkDisclosureChevron && widget.expanded != null,
    );
    Finder arrow(IconData icon) =>
        find.descendant(of: groupArrow, matching: find.byIcon(icon));
    expect(arrow(LucideIcons300.chevronRight), findsOneWidget);
    final top = t.getTopLeft(title).dy;
    await t.tap(title);
    await t.pumpAndSettle();
    expect(t.getTopLeft(title).dy, closeTo(top, 1));
    expect(arrow(LucideIcons300.chevronDown), findsOneWidget);
    expect(arrow(LucideIcons300.chevronRight), findsNothing);
    final list = find.text('ls');
    final edit = find.text('edit');
    expect(list.hitTestable(), findsOneWidget);
    expect(edit.hitTestable(), findsOneWidget);
    expect(t.getTopLeft(list).dy, greaterThan(t.getBottomLeft(title).dy));
    expect(t.getTopLeft(edit).dy, greaterThan(t.getBottomLeft(list).dy));
  });

  testWidgets('mixed timing sources omit elapsed time in narrow tool groups', (
    t,
  ) async {
    _display(t, const Size(320, 568), scale: 2);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          {
            ..._toolResult('a', 'grep'),
            'webTiming': {'running': false, 'elapsedMs': 500},
          },
        ],
      );
    await _open(t, node);
    node.emit('agent_start', 8);
    node.emit('tool_execution_start', 9, {
      'toolCallId': 'b',
      'toolName': 'bash',
    });
    await t.pump();
    await t.pump(const Duration(milliseconds: 100));
    expect(find.text('运行命令 1 次 · 搜索 1 次').hitTestable(), findsOneWidget);
    expect(find.text('grep'), findsNothing);
    expect(find.text('bash'), findsNothing);
    expect(find.byTooltip('本组耗时'), findsNothing);
    expect(find.text('0.5 s+'), findsNothing);
    expect(find.byTooltip('工具运行中'), findsOneWidget);
    expect(find.byTooltip('工具全部完成'), findsNothing);
    node.emit('tool_execution_end', 10, {
      'toolCallId': 'b',
      'webTiming': {'running': false, 'elapsedMs': 1000},
    });
    await t.pumpAndSettle();
    expect(find.byTooltip('本组耗时'), findsNothing);
    expect(find.byTooltip('工具运行中'), findsNothing);
    expect(find.byTooltip('工具全部完成'), findsNothing);
    expect(find.text('bash'), findsNothing);
    expect(t.takeException(), isNull);
  });

  testWidgets(
    'even one call has a compact header and recorded answers stay separate',
    (t) async {
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            _toolResult('a', 'bash'),
            _toolResult('question', 'ask_user'),
            _toolResult('b', 'custom'),
          ],
        );
      await _open(t, node);
      await t.pumpAndSettle();
      expect(find.text('运行命令 1 次'), findsOneWidget);
      expect(find.text('1 次工具调用'), findsOneWidget);
      expect(find.text('ask_user'), findsOneWidget);
      expect(find.text('bash'), findsNothing);
      await t.tap(find.text('运行命令 1 次'));
      await t.pumpAndSettle();
      expect(find.text('bash'), findsOneWidget);
      expect(find.text('custom'), findsNothing);
    },
  );

  testWidgets('manual collapse survives new calls in a read group', (t) async {
    final node = _Node();
    await _open(t, node);
    node.emit('agent_start', 8);
    node.emit('tool_execution_start', 9, {
      'toolCallId': 'a',
      'toolName': 'read',
    });
    await t.pump();
    await t.pump(const Duration(milliseconds: 100));
    expect(find.text('read'), findsNothing);
    node.emit('tool_execution_end', 10, {
      'toolCallId': 'a',
      'result': 'content',
    });
    await t.pumpAndSettle();
    expect(find.text('read'), findsOneWidget);
    await t.tap(find.text('读取文件 1 次'));
    await t.pumpAndSettle();
    node.emit('tool_execution_start', 11, {
      'toolCallId': 'b',
      'toolName': 'read',
    });
    node.emit('tool_execution_end', 12, {'toolCallId': 'b', 'result': 'more'});
    await t.pumpAndSettle();
    expect(find.text('读取文件 2 次'), findsOneWidget);
    expect(find.text('read'), findsNothing);
    await t.tap(find.text('读取文件 2 次'));
    await t.pumpAndSettle();
    expect(find.text('read'), findsNWidgets(2));
  });

  testWidgets(
    'only public image results open their group and expose thumbnails',
    (t) async {
      const image = {'type': 'image', 'mimeType': 'image/png', 'data': _pixel};
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            {
              ..._toolResult('a', 'webfetch'),
              'content': [image],
            },
            {'role': 'assistant', 'content': 'after'},
            {
              ..._toolResult('b', 'private'),
              'redacted': true,
              'content': [image],
            },
          ],
        );
      await _open(t, node);
      await t.pumpAndSettle();
      expect(find.text('webfetch'), findsOneWidget);
      expect(find.text('private'), findsNothing);
      await t.tap(find.text('webfetch'));
      await t.pumpAndSettle();
      expect(find.bySemanticsLabel('查看图片 1'), findsOneWidget);
      expect(find.textContaining(_pixel), findsNothing);
    },
  );

  testWidgets('parallel calls use wall time and a compact ranked summary', (
    t,
  ) async {
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (final (id, name, end, ms) in [
            ('a', 'bash', 5000, 3000),
            ('b', 'grep', 7000, 4000),
            ('c', 'bash', 6000, 500),
            ('d', 'edit', 4500, 200),
          ])
            {
              ..._toolResult(id, name),
              'timestamp': end,
              'webTiming': {'running': false, 'elapsedMs': ms},
            },
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    final title = find.text('运行命令 2 次 · 搜索 1 次 +1');
    expect(title, findsOneWidget);
    expect(find.byTooltip('本组耗时'), findsOneWidget);
    expect(find.text('5 s'), findsOneWidget);
    expect(t.getCenter(title).dy, closeTo(t.getCenter(find.text('5 s')).dy, 1));
    expect(find.textContaining('工具过程 ·'), findsNothing);
  });

  testWidgets('tool progress updates collapsed and open rows in place', (
    t,
  ) async {
    final node = _Node()..frame = _snapshot(messages: [_saved]);
    await _open(t, node);
    await t.pumpAndSettle();
    node.emit('agent_start', 8);
    node.emit('tool_execution_start', 9, {
      'toolCallId': 'worker',
      'toolName': 'delegate_task',
    });
    await t.pump();
    await t.pump();
    ChatMessageTile tile(String role) => t
        .widgetList<ChatMessageTile>(find.byType(ChatMessageTile))
        .singleWhere((tile) => tile.message.role == role);
    void progress(int seq, int percent) =>
        node.emit('tool_execution_update', seq, {
          'toolCallId': 'worker',
          'partialResult': {
            'content': [
              {'type': 'text', 'text': 'step $percent'},
            ],
            'details': {'progressPercent': percent},
          },
        });
    final earlier = tile('user');
    progress(10, 45);
    await t.pump();
    expect(find.text('45%'), findsOneWidget);
    expect(tile('user'), same(earlier));
    await t.tap(find.text('委派任务 1 次'));
    await t.pump();
    await t.pump(const Duration(milliseconds: 300));
    expect(tile('tool').message.text, 'step 45');
    final expanded = tile('user');
    for (final (seq, percent) in [(11, 60), (12, 80)]) {
      progress(seq, percent);
      await t.pump();
      expect(tile('tool').message.text, 'step $percent');
      expect(tile('user'), same(expanded));
    }
    node.emit('tool_execution_end', 13, {
      'toolCallId': 'worker',
      'isError': false,
    });
    await t.pumpAndSettle();
    expect(tile('tool').message.toolStatus, 'Completed');
  });

  testWidgets('a partial image opens a previously collapsed tool group', (
    t,
  ) async {
    final node = _Node();
    await _open(t, node);
    node.emit('agent_start', 8);
    node.emit('tool_execution_start', 9, {
      'toolCallId': 'fetch',
      'toolName': 'webfetch',
    });
    await t.pump();
    expect(find.text('webfetch'), findsNothing);
    node.emit('tool_execution_update', 10, {
      'toolCallId': 'fetch',
      'partialResult': {
        'content': [
          {'type': 'image', 'mimeType': 'image/png', 'data': _pixel},
        ],
      },
    });
    await t.pump();
    expect(find.text('webfetch'), findsOneWidget);
  });

  testWidgets('a collapsed delegated call reports progress then success', (
    t,
  ) async {
    final node = _Node();
    await _open(t, node);
    node.emit('agent_start', 8);
    node.emit('tool_execution_start', 9, {
      'toolCallId': 'worker',
      'toolName': 'delegate_task',
    });
    node.emit('tool_execution_update', 10, {
      'toolCallId': 'worker',
      'partialResult': {
        'details': {'progressPercent': 45},
      },
    });
    await t.pump();
    await t.pump(const Duration(milliseconds: 100));
    expect(find.text('45%'), findsOneWidget);
    expect(find.byTooltip('本组耗时'), findsOneWidget);
    node.emit('tool_execution_end', 11, {
      'toolCallId': 'worker',
      'isError': false,
    });
    await t.pumpAndSettle();
    expect(find.byTooltip('工具全部完成'), findsOneWidget);
    expect(find.text('45%'), findsNothing);
    await t.tap(find.text('委派任务 1 次'));
    await t.pumpAndSettle();
    expect(find.byTooltip('工具全部完成'), findsNothing);
    expect(find.byTooltip('已完成'), findsOneWidget);
  });

  testWidgets('grouped tools preserve message boundaries and toggle live', (
    t,
  ) async {
    final aggregate = ValueNotifier(false);
    addTearDown(aggregate.dispose);
    _display(t, const Size(380, 1100), scale: 1.4);
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          _saved,
          _toolResult('a', 'read'),
          _toolResult('b', 'edit'),
          const {'role': 'assistant', 'content': '中间回复'},
          _toolResult('c', 'write'),
          _toolResult('d', 'bash', failed: true),
          const {'role': 'assistant', 'content': '最新回复'},
        ],
      );
    await _open(t, node, aggregateTools: aggregate);
    await t.pumpAndSettle();
    final group = find.byIcon(LucideIcons300.layers);
    expect(group, findsNothing);
    expect(find.text('read'), findsOneWidget);
    expect(find.text('edit'), findsOneWidget);

    aggregate.value = true;
    await t.pumpAndSettle();
    expect(group, findsNWidgets(2));
    expect(find.text('中间回复'), findsOneWidget);
    expect(find.text('最新回复'), findsOneWidget);
    expect(find.byTooltip('有未成功的工具'), findsOneWidget);
    expect(find.byTooltip('工具全部完成'), findsNothing);
    expect(find.text('运行命令 1 次 · 写入文件 1 次'), findsOneWidget);
    expect(find.text('read'), findsOneWidget);
    expect(find.text('edit'), findsOneWidget);
    expect(find.text('write'), findsNothing);
    expect(find.text('bash'), findsNothing);
    await t.tap(find.text('运行命令 1 次 · 写入文件 1 次'));
    await t.pumpAndSettle();
    expect(find.text('bash'), findsOneWidget);
    await t.tap(find.text('读取文件 1 次 · 编辑文件 1 次'));
    await t.pumpAndSettle();
    expect(find.text('read'), findsNothing);
    expect(find.text('edit'), findsNothing);

    await t.pumpWidget(const SizedBox.shrink());
    await _open(t, _Node()..frame = node.frame, aggregateTools: aggregate);
    await t.pumpAndSettle();
    expect(group, findsNWidgets(2));
    expect(find.text('read'), findsOneWidget);
    expect(find.text('bash'), findsNothing);
    aggregate.value = false;
    await t.pumpAndSettle();
    expect(group, findsNothing);
    expect(find.text('read'), findsOneWidget);
    expect(find.text('bash'), findsOneWidget);
  });

  testWidgets(
    'explicit continue creates a user turn after failure without a recovery queue',
    (t) async {
      final node = _Node();
      final submission = await _open(t, node);
      await t.pumpAndSettle();
      node.emit('agent_start', 8);
      node.emit('agent_settled', 9, {'outcome': 'failed', 'error': '执行失败，请重试'});
      await t.pumpAndSettle();
      await _expectNotice(t, '执行失败，请重试');
      expect(_enabled(t, _icon('继续')), isTrue);
      await t.tap(_icon('继续'));
      await t.pumpAndSettle();
      expect(node.prompts, ['请继续。']);
      expect(submission.draft, isEmpty);
      node.emit('agent_start', 10);
      node.emit('agent_settled', 11, {'outcome': 'completed'});
      await t.pumpAndSettle();
      expect(_icon('继续'), findsNothing);
    },
  );

  testWidgets('the attachment panel closes after a file joins the draft', (
    t,
  ) async {
    final node = _Node();
    final submission = await _open(t, node);
    final picker = _picker('checks.txt', 'lint passed');
    _clipboard(
      t,
      () => throw StateError('A file picker must not read the clipboard.'),
    );
    await t.tap(_icon('添加附件'));
    await t.pumpAndSettle();
    expect(find.byType(WorkPanel), findsOneWidget);
    expect(picker.openCount, 0);
    await t.tap(find.text('选择文件'));
    expect(picker.openCount, 1);
    await t.pumpAndSettle();
    expect(find.byType(WorkPanel), findsNothing);
    expect(find.text('checks.txt'), findsOneWidget);
    expect(node.prompts, isEmpty);
    expect(_enabled(t, _send), isTrue);
    await t.tap(_send);
    await t.pumpAndSettle();
    expect(node.prompts, ['[附件：checks.txt]\nlint passed']);
    expect(submission.draft, isEmpty);
    expect(find.text('checks.txt'), findsNothing);
  });

  testWidgets('failed send retains the attachment through the compact editor', (
    t,
  ) async {
    _display(t, const Size(320, 510), scale: 2);
    final node = _Node()..promptFailure = const NodeException('节点拒绝发送');
    await _open(t, node, draft: '检查');
    _picker('notes.md', '# 备注');
    t.view.viewInsets = const FakeViewPadding(bottom: 270);
    await t.pumpAndSettle();
    await t.tap(_icon('添加附件'));
    await t.pumpAndSettle();
    await t.tap(find.text('选择文件'));
    await t.pumpAndSettle();
    expect(find.byType(WorkPanel), findsNothing);
    expect(_send.hitTestable(), findsOneWidget);
    await t.tap(_send);
    await t.pumpAndSettle();
    expect(node.prompts, ['检查\n[附件：notes.md]\n# 备注']);
    await t.tap(_icon('添加附件'));
    await t.pumpAndSettle();
    expect(find.text('notes.md'), findsOneWidget);
    await t.tap(_icon('移除 notes.md'));
    await t.pumpAndSettle();
    expect(find.text('notes.md'), findsNothing);
    expect(t.takeException(), isNull);
  });

  testWidgets('choosing a screenshot closes the sheet and keeps the draft', (
    t,
  ) async {
    _display(t, const Size(390, 780), scale: 1);
    final node = _Node()..imagePrompts = true;
    final submission = await _open(t, node, draft: '检查截图');
    _picker().files.add(
      XFile.fromData(base64Decode(_pixel), path: 'screenshot.png'),
    );
    await t.tap(_icon('添加附件'));
    await t.pumpAndSettle();
    await t.runAsync(() async {
      await t.tap(find.text('选择文件'));
      await t.pump();
      // Image decoding finishes outside the widget test clock.
      for (
        var i = 0;
        i < 40 && find.text('screenshot.png').evaluate().isEmpty;
        i++
      ) {
        await Future<void>.delayed(const Duration(milliseconds: 10));
        await t.pump();
      }
    });
    await t.pumpAndSettle();
    expect(find.byType(WorkPanel), findsNothing);
    expect(find.text('screenshot.png'), findsOneWidget);
    await t.tap(find.byType(Image));
    await t.pumpAndSettle();
    expect(find.byType(InteractiveViewer), findsOneWidget);
    await t.tap(_icon('关闭图片'));
    await t.pumpAndSettle();
    expect(find.byType(InteractiveViewer), findsNothing);
    await t.tap(_icon('添加附件'));
    await t.pumpAndSettle();
    await t.tap(
      find.descendant(
        of: find.byType(WorkPanel),
        matching: find.text('screenshot.png'),
      ),
    );
    await t.pumpAndSettle();
    expect(find.byType(InteractiveViewer), findsOneWidget);
    await t.binding.handlePopRoute();
    await t.pumpAndSettle();
    expect(find.byType(InteractiveViewer), findsNothing);
    expect(find.byType(WorkPanel), findsOneWidget);
    await t.tap(_icon('关闭'));
    await t.pumpAndSettle();
    expect(find.text('screenshot.png'), findsOneWidget);
    expect(submission.draft, '检查截图');
    expect(_send.hitTestable(), findsOneWidget);
    expect(node.imageRequests, isEmpty);
  });

  testWidgets('invalid selection keeps the panel open for a successful retry', (
    t,
  ) async {
    final node = _Node();
    final submission = await _open(t, node, draft: '已有草稿');
    final picker = _picker('bad.pdf', '%PDF-');
    await t.tap(_icon('添加附件'));
    await t.pumpAndSettle();
    await t.tap(find.text('选择文件'));
    await t.pumpAndSettle();
    expect(find.byType(WorkPanel), findsOneWidget);
    expect(find.text('仅支持 PNG、JPEG 图片及 UTF-8 文本文件。'), findsOneWidget);
    picker.files[0] = XFile.fromData(utf8.encode('ok'), path: 'retry.txt');
    await t.tap(find.text('选择文件'));
    await t.pumpAndSettle();
    expect(find.byType(WorkPanel), findsNothing);
    expect(find.text('retry.txt'), findsOneWidget);
    expect(submission.draft, '已有草稿');
    expect(node.prompts, isEmpty);
  });

  testWidgets('canceling the file picker keeps the saved draft', (t) async {
    final submission = await _open(t, _Node(), draft: '已有草稿');
    final picker = _picker();
    await t.tap(_icon('添加附件'));
    await t.pumpAndSettle();
    await t.tap(find.text('选择文件'));
    await t.pumpAndSettle();
    expect(picker.openCount, 1);
    expect(find.byType(WorkPanel), findsOneWidget);
    await t.tap(_icon('关闭'));
    await t.pumpAndSettle();
    expect(submission.draft, '已有草稿');
    expect(_enabled(t, _send), isTrue);
  });

  testWidgets(
    'ordinary Paste replaces selected text without creating an attachment',
    (t) async {
      final submission = await _open(t, _Node(), draft: 'one two');
      _clipboard(t, () => []);
      final messenger = t.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
        return switch (call.method) {
          'Clipboard.getData' => {'text': 'three'},
          'Clipboard.hasStrings' => {'value': true},
          _ => null,
        };
      });
      addTearDown(
        () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
      );
      await t.showKeyboard(_input);
      _editor(t).controller.selection = const TextSelection(
        baseOffset: 4,
        extentOffset: 7,
      );
      await _pasteShortcut(t);
      await t.pumpAndSettle();
      expect(submission.draft, 'one three');
      expect(find.byTooltip('移除 three'), findsNothing);
    },
  );

  testWidgets('PNG paste is retained when the session lacks image support', (
    t,
  ) async {
    final node = _Node();
    await _open(t, node);
    _clipboard(
      t,
      () => [
        {'name': 'clip.png', 'bytes': base64Decode(_pixel)},
      ],
    );
    await _pasteImage(t);
    expect(find.text('clip.png'), findsOneWidget);
    await t.tap(_send);
    await t.pumpAndSettle();
    expect(node.prompts, isEmpty);
    await _expectNotice(t, '当前会话不支持发送图片。请移除图片或切换会话。');
    expect(find.text('clip.png'), findsOneWidget);
  });

  testWidgets('clipboard images are sent as ordered content blocks', (t) async {
    final node = _Node()..imagePrompts = true;
    await _open(t, node, draft: '截图');
    _clipboard(
      t,
      () => [
        {'name': 'clip.png', 'bytes': base64Decode(_pixel)},
        {'name': 'build.txt', 'bytes': Uint8List.fromList(utf8.encode('OK'))},
      ],
    );
    await _pasteImage(t, shortcut: true);
    expect(find.text('clip.png'), findsOneWidget);
    await t.tap(_send);
    await t.pumpAndSettle();
    expect(node.prompts, isEmpty);
    final (text, images) = node.imageRequests.single;
    expect(text, '截图\n[附件：build.txt]\nOK');
    expect(images, [
      {'type': 'image', 'mimeType': 'image/png', 'data': _pixel},
    ]);
    expect(find.text('clip.png'), findsNothing);
    final thumbnail = find.descendant(
      of: find.byType(ChatMessageTile),
      matching: find.byType(Image),
    );
    expect(thumbnail, findsOneWidget);
    expect(find.textContaining('[图片附件]'), findsNothing);
    node.emit('agent_start', 8);
    node.emit('message_end', 9, {
      'message': {
        'role': 'user',
        'entryId': 'sent-image',
        'content': [
          {'type': 'text', 'text': text},
          ...images,
        ],
      },
    });
    await t.pumpAndSettle();
    expect(thumbnail, findsOneWidget);
    expect(find.text(text), findsOneWidget);
    expect(find.textContaining('[图片附件]'), findsNothing);
  });

  testWidgets('047 initial history loading gates refresh and send', (t) async {
    final node = _Node()..snapshotRequest = Completer<SessionSnapshot>();
    await _open(t, node, draft: '保留草稿');
    expect(find.byTooltip('正在加载聊天记录…'), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(find.text('此会话暂无消息'), findsNothing);
    expect(_enabled(t, _icon('重新同步')), isFalse);
    expect(_enabled(t, _send), isFalse);
    node.snapshotRequest!.complete(node.frame);
    await t.pumpAndSettle();
  });

  testWidgets('048 completed empty history has its own connected state', (
    t,
  ) async {
    await _open(t, _Node());
    expect(find.text('此会话暂无消息'), findsOneWidget);
    expect(find.byTooltip('已连接'), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsNothing);
  });

  testWidgets('049 an empty limited page still loads older history', (t) async {
    final cleanup = Completer<void>();
    final node = _Node()
      ..frame = _snapshot(hasMore: true)
      ..nextStreamCleanup = cleanup;
    await _open(t, node);
    final previous = node.stream!;
    final earlier = find.text('加载更早的消息');
    expect(earlier.hitTestable(), findsOneWidget);
    node.frame = _snapshot(messages: [_saved]);
    try {
      await t.tap(earlier);
      await t.pumpAndSettle();
      expect(previous.hasListener, isFalse);
      expect(node.stream, isNot(same(previous)));
      expect(node.snapshotLimits, [80, 180]);
      expect(node.afterSequences, [7, 7]);
      expect(find.text(_saved['content']!), findsOneWidget);
    } finally {
      cleanup.complete();
    }
    await t.pump();
  });

  testWidgets('pulling down at the old edge automatically loads one page', (
    t,
  ) async {
    final messages = [
      for (var i = 0; i < 45; i++)
        {'role': 'user', 'entryId': 'q$i', 'content': '历史 $i'},
    ];
    final node = _Node()
      ..frame = _snapshot(hasMore: true, messages: messages.sublist(15));
    final submission = await _open(t, node, draft: '保留草稿');
    await t.pumpAndSettle();
    final timeline = find.byType(ListView);
    final position = t
        .state<ScrollableState>(
          find
              .descendant(of: timeline, matching: find.byType(Scrollable))
              .first,
        )
        .position;
    expect(node.snapshotLimits, [80]);
    await t.drag(timeline, const Offset(0, -200));
    await t.pumpAndSettle();
    expect(node.snapshotLimits, [80]);

    final pending = Completer<SessionSnapshot>();
    node.snapshotRequest = pending;
    for (var i = 0; i < 12 && node.snapshotLimits.length == 1; i++) {
      await t.drag(timeline, const Offset(0, 400));
      await t.pump();
    }
    expect(node.snapshotLimits, [80, 180]);
    await t.drag(timeline, const Offset(0, 200));
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    expect(position.outOfRange, isFalse);
    expect(node.snapshotLimits, [80, 180]);
    final previousOffset = position.pixels;
    pending.complete(_snapshot(messages: messages));
    await t.pumpAndSettle();
    expect(position.pixels, closeTo(previousOffset, 1));
    for (
      var i = 0;
      i < 12 && find.text('历史 0').hitTestable().evaluate().isEmpty;
      i++
    ) {
      await t.drag(timeline, const Offset(0, 400));
      await t.pumpAndSettle();
    }
    expect(find.text('历史 0').hitTestable(), findsOneWidget);
    expect(node.snapshotLimits, [80, 180]);
    expect(submission.draft, '保留草稿');
  });

  testWidgets('a short history can load older messages by pulling down', (
    t,
  ) async {
    final node = _Node()..frame = _snapshot(hasMore: true);
    await _open(t, node);
    await t.pumpAndSettle();
    node.frame = _snapshot(messages: [_saved]);
    await t.drag(find.byType(ListView), const Offset(0, 160));
    await t.pumpAndSettle();
    expect(node.snapshotLimits, [80, 180]);
    expect(find.text(_saved['content']!), findsOneWidget);
  });

  testWidgets('050 dragging saved history dismisses the draft keyboard', (
    t,
  ) async {
    final node = _Node()
      ..frame = _snapshot(
        messages: [
          for (var i = 0; i < 35; i++) {'role': 'user', 'content': '历史消息 $i'},
        ],
      );
    final submission = await _open(t, node, draft: '未发送');
    final latest = _icon('回到最新消息');
    expect(find.text('历史消息 34').hitTestable(), findsOneWidget);
    expect(latest, findsNothing);
    await t.showKeyboard(_input);
    await t.drag(find.byType(ListView), const Offset(0, 220));
    await t.pumpAndSettle();
    expect(_editor(t).focusNode.hasFocus, isFalse);
    expect(latest.hitTestable(), findsOneWidget);

    node.emit('message_end', 8, {
      'message': {'role': 'user', 'content': '最新收到的消息'},
    });
    await t.pumpAndSettle();
    expect(latest.hitTestable(), findsOneWidget);
    expect(find.text('最新收到的消息').hitTestable(), findsNothing);
    await t.tap(latest);
    await t.pumpAndSettle();
    expect(find.text('最新收到的消息').hitTestable(), findsOneWidget);
    expect(latest, findsNothing);
    expect(submission.draft, '未发送');
  });

  for (final streamed in [false, true]) {
    testWidgets(
      'copy reply preserves the original Markdown and the draft (streamed: $streamed)',
      (t) async {
        const reply = '**检查完成**\n\n```sh\nflutter analyze\n```';
        String? copied;
        final messenger = t.binding.defaultBinaryMessenger;
        messenger.setMockMethodCallHandler(SystemChannels.platform, (
          call,
        ) async {
          if (call.method == 'Clipboard.setData') {
            copied = (call.arguments as Map)['text'] as String;
          }
          return null;
        });
        addTearDown(
          () =>
              messenger.setMockMethodCallHandler(SystemChannels.platform, null),
        );
        final node = _Node()
          ..frame = _snapshot(
            messages: [
              if (!streamed) {'role': 'assistant', 'content': reply},
            ],
          );
        final submission = await _open(t, node, draft: '后续问题');
        if (streamed) {
          node.emit('agent_start', 8);
          void append(int seq, int index, String delta) => node.emit(
            'message_update',
            seq,
            {'eventType': 'text_delta', 'contentIndex': index, 'delta': delta},
          );
          append(9, 0, '**检查');
          await t.pump();
          append(10, 1, '```sh\nflutter');
          append(11, 0, '完成**');
          append(12, 1, ' analyze\n```');
          node.emit('message_end', 13, {
            'message': {'role': 'assistant'},
          });
          node.emit('agent_settled', 14, {'outcome': 'completed'});
          await t.pumpAndSettle();
        }
        await t.tap(_icon('复制回复 Markdown'));
        await t.pumpAndSettle();
        expect(copied, reply);
        expect(find.text('已复制回复 Markdown'), findsOneWidget);
        expect(submission.draft, '后续问题');
        expect(node.prompts, isEmpty);
      },
    );
  }

  testWidgets('the session shortcut grid scrolls on a short screen', (t) async {
    _display(t, const Size(390, 340), scale: 2);
    t.view.padding = const FakeViewPadding(top: 24, bottom: 16);
    t.view.viewPadding = t.view.padding;
    addTearDown(t.view.resetPadding);
    addTearDown(t.view.resetViewPadding);
    final node = _Node()
      ..commands = {'prompt', 'abort', 'get_queue'}
      ..frame = _snapshot(messages: [_saved, _toolResult('a', 'read')]);
    final submission = await _open(t, node, draft: '保留草稿');
    await t.showKeyboard(_input);
    await t.pump();
    expect(_editor(t).focusNode.hasFocus, isTrue);

    final more = find.byTooltip('会话操作');
    expect(find.byIcon(LucideIcons300.ellipsis), findsNothing);
    expect(find.byIcon(LucideIcons300.layoutGrid), findsOneWidget);
    final search = find.widgetWithText(TextButton, '搜索消息');
    await t.tap(more);
    await t.pumpAndSettle();
    expect(_editor(t).focusNode.hasFocus, isFalse);
    final menu = find.ancestor(of: search, matching: find.byType(Scrollable));
    final rect = t.getRect(menu);
    expect(
      rect.top,
      greaterThanOrEqualTo(t.getRect(find.byType(AppBar)).bottom),
    );
    expect(rect.bottom, lessThanOrEqualTo(324));
    final settings = find.widgetWithText(TextButton, '设置');
    await t.scrollUntilVisible(settings, 100, scrollable: menu);
    expect(settings.hitTestable(), findsOneWidget);

    await t.binding.handlePopRoute();
    await t.pumpAndSettle();
    await t.tap(more);
    await t.pumpAndSettle();
    await t.ensureVisible(search);
    await t.pumpAndSettle();
    await t.tap(search);
    await t.pumpAndSettle();
    expect(find.widgetWithText(WorkPanel, '搜索消息'), findsOneWidget);
    expect(find.byType(PopupMenuItem<VoidCallback>), findsNothing);
    expect(submission.draft, '保留草稿');
    expect(t.takeException(), isNull);
  });

  testWidgets(
    'message search opens a read-only result without moving the timeline',
    (t) async {
      final node = _Node()
        ..frame = _snapshot(
          messages: [
            {'role': 'assistant', 'content': '**检查完成**。编号 [Release-1]，请核对。'},
            for (var i = 0; i < 20; i++) {'role': 'user', 'content': '历史消息 $i'},
          ],
        );
      final submission = await _open(t, node, draft: '已有草稿');
      final latest = find.text('历史消息 19');
      expect(latest.hitTestable(), findsOneWidget);
      await t.tap(_icon('搜索消息'));
      await t.pumpAndSettle();
      final panel = find.byType(WorkPanel);
      final searchField = find.descendant(
        of: panel,
        matching: find.byType(TextField),
      );
      await t.enterText(searchField, '未知关键字');
      await t.pumpAndSettle();
      expect(find.text('已加载的消息中没有匹配结果。'), findsOneWidget);
      await t.enterText(searchField, ' [release-1] ');
      await t.pumpAndSettle();
      await t.tap(
        find.widgetWithText(WorkPanelAction, '**检查完成**。编号 [Release-1]，请核对。'),
      );
      await t.pumpAndSettle();
      expect(find.text('返回搜索结果'), findsOneWidget);
      expect(
        find.descendant(of: panel, matching: _icon('复制回复 Markdown')),
        findsOneWidget,
      );
      await t.tap(find.text('返回搜索结果'));
      await t.pumpAndSettle();
      expect(find.textContaining('Release-1'), findsOneWidget);
      await t.tap(_icon('关闭'));
      await t.pumpAndSettle();
      expect(latest.hitTestable(), findsOneWidget);
      expect(submission.draft, '已有草稿');
      expect(node.prompts, isEmpty);
    },
  );

  testWidgets(
    'live thinking is visible before completion and respects manual collapse',
    (t) async {
      final node = _Node()..frame = _snapshot(status: 'running');
      await _open(t, node);
      await t.pumpAndSettle();
      var seq = 7;
      Future<void> update(String chunk) async {
        node.emit('message_update', ++seq, {
          'messageId': 'streaming',
          'eventType': 'thinking_delta',
          'contentIndex': 0,
          'delta': chunk,
        });
        await t.pump();
        await t.pump(const Duration(milliseconds: 16));
      }

      await update('检查');
      expect(find.text('检查', findRichText: true).hitTestable(), findsOneWidget);
      await update('连接');
      expect(
        find.text('检查连接', findRichText: true).hitTestable(),
        findsOneWidget,
      );
      await t.tap(find.text('思考过程'));
      await t.pumpAndSettle();
      await update('状态');
      expect(find.text('检查连接状态', findRichText: true), findsNothing);
      node.emit('message_update', ++seq, {
        'messageId': 'streaming',
        'eventType': 'text_delta',
        'contentIndex': 1,
        'delta': '已完成',
      });
      await t.pumpAndSettle();
      expect(find.text('检查连接状态', findRichText: true), findsNothing);
      expect(find.text('已完成', findRichText: true), findsOneWidget);
      await t.tap(find.text('思考过程'));
      await t.pumpAndSettle();
      expect(find.text('检查连接状态', findRichText: true), findsOneWidget);
      expect(t.takeException(), isNull);
    },
  );

  testWidgets('051 subscription handshake displays connecting and gates send', (
    t,
  ) async {
    _display(t, const Size(320, 780), scale: 1);
    final node = _Node()..autoSubscribe = false;
    await _open(t, node, draft: '待发送', drawer: const Drawer());
    final header = find.byType(AppBar);
    Finder mark(Finder finder) => find.descendant(of: header, matching: finder);
    expect(mark(find.byTooltip('正在握手并恢复实时消息…')), findsOneWidget);
    final bars = mark(
      find.descendant(
        of: find.byType(WorkReconnectIndicator),
        matching: find.byType(DecoratedBox),
      ),
    );
    List<double> opacities() => [
      for (final bar in t.widgetList<DecoratedBox>(bars))
        (bar.decoration as BoxDecoration).color!.a,
    ];
    expect(bars, findsNWidgets(3));
    final initial = opacities();
    await t.pump(const Duration(milliseconds: 400));
    expect(opacities(), isNot(initial));
    expect(find.byTooltip('实时连接中断'), findsNothing);
    expect(_enabled(t, _send), isFalse);
    node.subscribe!();
    await t.pump();
    expect(_enabled(t, _send), isTrue);
    expect(mark(find.byTooltip('已连接')), findsOneWidget);
    expect(
      t
          .widget<WorkReconnectIndicator>(
            mark(find.byType(WorkReconnectIndicator)),
          )
          .connected,
      isTrue,
    );
    expect(mark(find.byIcon(LucideIcons300.circleCheck)), findsNothing);
  });

  testWidgets(
    'the conversation marks completion, failure and intentional stop separately',
    (t) async {
      final node = _Node();
      await _open(t, node);
      final header = find.byType(AppBar);
      Finder icon(IconData data) =>
          find.descendant(of: header, matching: find.byIcon(data));
      expect(find.byTooltip('已连接'), findsOneWidget);
      expect(find.byTooltip('本轮已完成'), findsNothing);

      node.emit('agent_start', 8);
      node.emit('agent_settled', 9, {'outcome': 'completed'});
      await t.pumpAndSettle();
      expect(find.byTooltip('本轮已完成'), findsOneWidget);
      expect(icon(LucideIcons300.circleCheck), findsOneWidget);
      expect(find.byTooltip('已连接'), findsOneWidget);

      node.emit('agent_start', 10);
      await t.pump();
      await t.pump();
      expect(find.byTooltip('本轮已完成'), findsNothing);
      expect(find.byType(WorkRunningDot), findsOneWidget);
      node.emit('agent_settled', 11, {'outcome': 'failed', 'error': '运行失败的详情'});
      await t.pumpAndSettle();
      expect(find.byTooltip('已中断'), findsOneWidget);
      final error = t.widget<Icon>(icon(LucideIcons300.circleAlert));
      expect(error.color, Theme.of(t.element(header)).colorScheme.error);

      node.emit('agent_start', 12);
      node.emit('agent_settled', 13, {'outcome': 'aborted'});
      await t.pumpAndSettle();
      expect(find.byTooltip('已中断'), findsNothing);
      expect(find.byTooltip('本轮已停止'), findsOneWidget);
      expect(icon(LucideIcons300.circleStop), findsOneWidget);
    },
  );

  testWidgets('model errors appear in the live timeline and history', (
    t,
  ) async {
    const partial = '已经生成的回复';
    const liveError = 'HTTP 429: insufficient_quota';
    const historyError = 'HTTP 503: model unavailable';
    final node = _Node()
      ..frame = _snapshot(
        messages: const [
          {
            'role': 'assistant',
            'entryId': 'previous-failure',
            'stop_reason': 'error',
            'error_message': historyError,
            'content': [],
          },
          {
            'role': 'assistant',
            'entryId': 'failure-without-detail',
            'stopReason': 'error',
            'content': [],
          },
        ],
      );
    await _open(t, node);
    await t.pumpAndSettle();
    expect(find.text(historyError), findsOneWidget);
    expect(find.text('模型回复失败'), findsOneWidget);

    node.emit('agent_start', 8);
    node.emit('message_start', 9, {
      'message': {
        'role': 'assistant',
        'entryId': 'current',
        'content': partial,
      },
    });
    node.emit('message_end', 10, {
      'message': {
        'role': 'assistant',
        'entryId': 'current',
        'stopReason': 'error',
        'errorMessage': liveError,
        'content': [],
      },
    });
    node.emit('agent_settled', 11, {'outcome': 'failed'});
    await t.pumpAndSettle();
    expect(find.text(partial, findRichText: true), findsOneWidget);
    expect(find.text(liveError), findsOneWidget);
  });

  testWidgets('reopening a settled conversation restores the completion mark', (
    t,
  ) async {
    final node = _Node()
      ..frame = _snapshot(latestSettlement: const {'outcome': 'completed'});
    await _open(t, node);
    await t.pumpAndSettle();
    expect(find.byTooltip('本轮已完成'), findsOneWidget);
    expect(
      t
          .widget<WorkReconnectIndicator>(find.byType(WorkReconnectIndicator))
          .connected,
      isTrue,
    );
  });

  testWidgets(
    'a known completion remains visible during a separate reconnect',
    (t) async {
      _display(t, const Size(320, 780), scale: 1);
      final node = _Node()
        ..frame = _snapshot(latestSettlement: const {'outcome': 'completed'});
      node.recovery.networkChanged('wifi:1');
      await _open(t, node, drawer: const Drawer());
      final completed = find.byTooltip('本轮已完成');
      expect(completed.hitTestable(), findsOneWidget);
      expect(find.byTooltip('已连接').hitTestable(), findsOneWidget);
      node.recovery.networkChanged('offline');
      await t.pump();
      expect(completed.hitTestable(), findsOneWidget);
      expect(find.byTooltip('已连接'), findsNothing);
      final indicator = find.byType(WorkReconnectIndicator);
      expect(t.widget<WorkReconnectIndicator>(indicator).connected, isFalse);
      expect(
        t
            .widget<WorkOfflineNotice>(find.byType(WorkOfflineNotice))
            .showIndicator,
        isFalse,
      );
      node.autoSubscribe = false;
      node.recovery.networkChanged('mobile:1');
      await t.pump();
      expect(completed.hitTestable(), findsOneWidget);
      expect(find.byTooltip('正在握手并恢复实时消息…').hitTestable(), findsOneWidget);
      node.subscribe!();
      await t.pumpAndSettle();
      expect(completed.hitTestable(), findsOneWidget);
      expect(find.byTooltip('已连接').hitTestable(), findsOneWidget);
      expect(node.prompts, isEmpty);
      expect(t.takeException(), isNull);
    },
  );

  testWidgets(
    'reconnect reports permissions, handshake and message progress in order',
    (t) async {
      final node = _Node()..frame = _snapshot(messages: [_saved]);
      node.recovery
        ..networkChanged('wifi:1')
        ..ownerEpoch = 'same';
      await _open(t, node, draft: '保留');
      final access = node.pendingAccess = Completer<SessionAccess>();
      node.autoSubscribe = false;
      node.recovery.networkChanged('mobile:2');
      await t.pump();
      final banner = find.byType(WorkOfflineNotice);
      expect(find.text('正在恢复会话权限…').hitTestable(), findsOneWidget);
      expect(_enabled(t, _send), isFalse);
      access.complete(
        SessionAccess(
          commands: node.commands,
          snapshotLimit: true,
          dialogReply: true,
        ),
      );
      await t.pump();
      expect(find.text('正在握手并恢复实时消息…').hitTestable(), findsOneWidget);
      final summary = node.pendingSummary = Completer<SessionSummary>();
      node.subscribe!();
      await t.pump();
      expect(find.text('握手成功，正在核对消息进度…').hitTestable(), findsOneWidget);
      expect(_enabled(t, _send), isFalse);
      summary.complete(node.summary);
      await t.pumpAndSettle();
      expect(find.text('连接已恢复').hitTestable(), findsOneWidget);
      expect(_enabled(t, _send), isTrue);
      await t.pump(const Duration(seconds: 2));
      expect(banner, findsNothing);
      expect(node.prompts, isEmpty);
    },
  );

  testWidgets(
    'manual reconnect can replace a stalled subscription on a reachable node',
    (t) async {
      final node = _Node()..frame = _snapshot(messages: [_saved]);
      node.recovery
        ..networkChanged('wifi:1')
        ..ownerEpoch = 'same';
      final submission = await _open(t, node, draft: '保留');
      node.autoSubscribe = false;
      node.recovery.networkChanged('mobile:2');
      await t.pump();
      final stale = node.subscribe!;
      node.recovery.verified(); // Catalog succeeded, session did not.
      final retry = find.widgetWithText(TextButton, '重连');
      expect(t.widget<TextButton>(retry).onPressed, isNull);
      await t.pump(const Duration(seconds: 3));
      expect(t.widget<TextButton>(retry).onPressed, isNotNull);
      expect(_enabled(t, _send), isFalse);
      node.frame = _snapshot(seq: 18, messages: [_saved]);
      await t.tap(retry);
      await t.pump();
      expect(node.afterSequences, [7, 7, 18]);
      stale();
      await t.pump();
      expect(_enabled(t, _send), isFalse);
      node.subscribe!();
      await t.pumpAndSettle();
      expect(find.text('连接已恢复').hitTestable(), findsOneWidget);
      await t.pump(const Duration(seconds: 2));
      expect(find.byType(WorkOfflineNotice), findsNothing);
      expect(submission.draft, '保留');
      expect(node.prompts, isEmpty);
      expect(_enabled(t, _send), isTrue);
    },
  );

  for (final phase in ['subscription', 'summary', 'snapshot']) {
    testWidgets(
      'a stalled $phase expires and late callbacks cannot undo a fresh sync',
      (t) async {
        final node = _Node()..frame = _snapshot(messages: [_saved]);
        node.recovery
          ..networkChanged('wifi:1')
          ..ownerEpoch = 'same';
        final submission = await _open(t, node, draft: '保留');
        final summary = Completer<SessionSummary>();
        final snapshot = Completer<SessionSnapshot>();
        if (phase == 'summary') node.pendingSummary = summary;
        if (phase == 'subscription') node.autoSubscribe = false;
        if (phase == 'snapshot') {
          node.snapshotRequest = snapshot;
          await t.tap(_icon('重新同步'));
        } else {
          node.recovery.networkChanged('mobile:2');
        }
        await t.pump();
        final late = node.subscribe!;
        final obsolete = node.summary;
        node.recovery.verified();
        final label = find.text(switch (phase) {
          'subscription' => '正在握手并恢复实时消息…',
          'summary' => '握手成功，正在核对消息进度…',
          _ => '正在加载聊天记录…',
        });
        expect(label.hitTestable(), findsOneWidget);
        await t.pump(const Duration(seconds: 3));
        expect(label.hitTestable(), findsOneWidget);
        expect(_enabled(t, _send), isFalse);
        expect(find.text('已保存的消息'), findsOneWidget);
        node
          ..pendingSummary = null
          ..snapshotRequest = null
          ..autoSubscribe = true
          ..frame = _snapshot(
            seq: 22,
            messages: [
              {'role': 'user', 'content': '新记录'},
            ],
          );
        await t.pump(Duration(seconds: phase == 'snapshot' ? 32 : 12));
        await t.pump(const Duration(seconds: 1));
        await t.pump();
        expect(node.afterSequences.last, 22);
        expect(node.recovery.lastFailure, LinkFailure.timeout);
        if (phase == 'subscription') late();
        summary.complete(obsolete);
        snapshot.complete(_snapshot(messages: [_saved]));
        await t.pump(const Duration(minutes: 1));
        await t.pumpAndSettle();
        expect(find.text('新记录'), findsOneWidget);
        expect(find.text('已保存的消息'), findsNothing);
        expect(_enabled(t, _send), isTrue);
        expect(node.recovery.recoveries, 1);
        expect(submission.draft, '保留');
        expect(node.prompts, isEmpty);
      },
    );
  }

  testWidgets('failed replay retries from a fresh cursor without resending', (
    t,
  ) async {
    final node = _Node();
    node.recovery
      ..networkChanged('wifi:1')
      ..ownerEpoch = 'same';
    await _open(t, node, draft: '保留');
    node.autoSubscribe = false;
    node.recovery.networkChanged('mobile:2');
    await t.pump();
    node.stream!.addError(const NodeException('replay stream closed'));
    await t.pump();
    node
      ..autoSubscribe = true
      ..frame = _snapshot(seq: 42, messages: [_saved]);
    await t.pump(const Duration(seconds: 1));
    await t.pump();
    expect(node.afterSequences, [7, 7, 42]);
    expect(_enabled(t, _send), isTrue);
    expect(node.prompts, isEmpty);
  });

  testWidgets(
    'a later ready frame cannot leave a silent replay pending forever',
    (t) async {
      final node = _Node();
      await _open(t, node, draft: '保留');
      node.emit('ready', 8, {'lastSeq': 42});
      await t.pump();
      expect(_enabled(t, _send), isFalse);
      node.frame = _snapshot(seq: 42, messages: [_saved]);
      await t.pump(const Duration(seconds: 8));
      await t.pump(const Duration(seconds: 1));
      await t.pumpAndSettle();
      expect(node.afterSequences, [7, 42]);
      expect(_enabled(t, _send), isTrue);
      expect(node.prompts, isEmpty);
    },
  );

  testWidgets('052 live replay must reach the readback cursor before send', (
    t,
  ) async {
    final node = _Node()..summarySeq = 9;
    await _open(t, node, draft: '待发送');
    expect(find.byTooltip('正在补齐消息…'), findsOneWidget);
    node.emit('message_end', 8, {'message': _saved});
    await t.pump();
    expect(_enabled(t, _send), isFalse);
    node.emit('agent_settled', 9);
    await t.pump();
    expect(find.byTooltip('已连接'), findsOneWidget);
    expect(_enabled(t, _send), isTrue);
  });

  testWidgets(
    'a path change replays only missing events without sending the offline draft',
    (t) async {
      final node = _Node()..frame = _snapshot(messages: [_saved]);
      node.recovery
        ..networkChanged('wifi:1')
        ..ownerEpoch = 'one';
      final submission = await _open(t, node);
      node.emit('agent_start', 8);
      await t.pump();
      node.recovery.networkChanged('offline');
      await t.pump();
      expect(find.text('当前离线，网络恢复后自动连接'), findsOneWidget);
      await t.enterText(_input, '接着写');
      await t.pump(const Duration(minutes: 2));
      expect(find.byTooltip('草稿未发送'), findsOneWidget);
      expect(node.afterSequences, [7]);
      node.summarySeq = 10;
      node.recovery.networkChanged('mobile:2');
      node.recovery.networkChanged('mobile:2');
      await t.pump();
      expect(node.afterSequences, [7, 8]);
      expect(node.snapshotLimits, [80]);
      expect(find.text('正在补齐消息…'), findsOneWidget);
      node.emit('message_end', 9, {
        'message': {'role': 'assistant', 'content': '断线时的回复'},
      });
      node.emit('agent_settled', 10);
      await t.pump();
      expect(find.text('已保存的消息'), findsOneWidget);
      expect(find.text('断线时的回复'), findsOneWidget);
      expect(node.recovery.recoveries, 1);
      expect(node.prompts, isEmpty);
      expect(submission.draft, '接着写');
      expect(_enabled(t, _send), isTrue);
    },
  );

  for (final reason in ['restart', 'gap', 'rollback']) {
    testWidgets('incremental recovery falls back to a snapshot on $reason', (
      t,
    ) async {
      final node = _Node();
      node.recovery
        ..networkChanged('wifi:1')
        ..ownerEpoch = 'one';
      await _open(t, node, draft: '保留');
      node.recovery.networkChanged('offline');
      node.frame = _snapshot(
        seq: reason == 'rollback' ? 3 : 10,
        messages: [_saved],
      );
      final fresh = node.snapshotRequest = Completer<SessionSnapshot>();
      if (reason == 'restart') node.recovery.ownerEpoch = 'two';
      node.recovery.networkChanged('wifi:2');
      await t.pump();
      if (reason == 'gap') {
        node.emit('agent_settled', 10);
        await t.pump();
      }
      expect(
        find.widgetWithText(WorkOfflineNotice, '正在加载聊天记录…'),
        findsOneWidget,
      );
      expect(_enabled(t, _send), isFalse);
      fresh.complete(node.frame);
      await t.pumpAndSettle();
      expect(node.snapshotLimits, [80, 80]);
      expect(node.afterSequences, [7, 7, node.frame.lastSeq]);
      expect(find.text('已保存的消息'), findsOneWidget);
      expect(node.prompts, isEmpty);
    });
  }

  testWidgets(
    'resume ignores stale data and does not repeat an uncertain prompt',
    (t) async {
      final node = _Node()..promptRequest = Completer<void>();
      node.recovery
        ..networkChanged('wifi:1')
        ..ownerEpoch = 'one';
      final submission = await _open(t, node, draft: '一次');
      await t.tap(_send);
      await t.pump();
      node.recovery.networkChanged('offline');
      node.promptRequest!.completeError(_unknown);
      await t.pump();
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      node.recovery.networkChanged('wifi:3');
      await t.pump(const Duration(minutes: 1));
      expect(node.afterSequences, [7]);
      node.frame = _snapshot(
        seq: 9,
        messages: [
          {'role': 'user', 'content': '一次'},
        ],
      );
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await t.pump();
      await t.pump(const Duration(seconds: 3));
      expect(node.prompts, ['一次']);
      expect(submission.unknown, isFalse);
      expect(node.snapshotLimits, [80, 80]);
    },
  );

  testWidgets(
    'manual reconnect recovers a missed online hint and waits for live confirmation',
    (t) async {
      final node = _Node()..frame = _snapshot(messages: [_saved]);
      final submission = await _open(t, node, draft: '保留');
      node.recovery.networkChanged('offline');
      await t.pump();
      node.autoSubscribe = false;
      final reconnect = find.widgetWithText(TextButton, '重连');
      expect(t.widget<TextButton>(reconnect).onPressed, isNotNull);
      await t.tap(reconnect);
      await t.pump();
      expect(node.afterSequences, [7, 7]);
      expect(find.text('正在握手并恢复实时消息…'), findsOneWidget);
      expect(t.widget<TextButton>(reconnect).onPressed, isNull);
      expect(_enabled(t, _send), isFalse);
      node.subscribe!();
      await t.pumpAndSettle();
      expect(node.recovery.recoveries, 1);
      expect(find.text('连接已恢复').hitTestable(), findsOneWidget);
      await t.pump(const Duration(seconds: 2));
      expect(find.byType(WorkOfflineNotice), findsNothing);
      expect(submission.draft, '保留');
      expect(node.prompts, isEmpty);
      expect(_enabled(t, _send), isTrue);
    },
  );

  testWidgets(
    'a delayed subscription from the old network cannot finish recovery',
    (t) async {
      final node = _Node()..frame = _snapshot(messages: [_saved]);
      node.recovery
        ..networkChanged('wifi:1')
        ..ownerEpoch = 'one';
      await _open(t, node, draft: '保留');
      node.autoSubscribe = false;
      node.recovery.networkChanged('mobile:2');
      await t.pump();
      final lateSubscription = node.subscribe!;
      node.recovery.networkChanged('wifi:3');
      await t.pump();
      lateSubscription();
      await t.pump();
      expect(find.text('正在握手并恢复实时消息…'), findsOneWidget);
      expect(find.byType(WorkReconnectIndicator), findsOneWidget);
      expect(_enabled(t, _send), isFalse);
      expect(node.recovery.recoveries, 0);
      node.subscribe!();
      await t.pumpAndSettle();
      expect(node.recovery.recoveries, 1);
      expect(node.afterSequences, [7, 7, 7]);
      expect(node.prompts, isEmpty);
      expect(_enabled(t, _send), isTrue);
    },
  );

  testWidgets('connection bars pulse in place and respect reduced motion', (
    t,
  ) async {
    Future<void> render(bool reduce, Brightness brightness) => t.pumpWidget(
      MaterialApp(
        theme: workTheme(brightness),
        themeAnimationDuration: Duration.zero,
        home: MediaQuery(
          data: MediaQueryData(disableAnimations: reduce),
          child: const Center(
            child: WorkNodeConnectionIndicator(
              WorkNodeConnectionStatus.connecting,
            ),
          ),
        ),
      ),
    );
    final bars = find.descendant(
      of: find.byType(WorkReconnectIndicator),
      matching: find.byType(DecoratedBox),
    );
    List<double> brightnesses() => [
      for (final bar in t.widgetList<DecoratedBox>(bars))
        (bar.decoration as BoxDecoration).color!.a,
    ];
    for (final brightness in Brightness.values) {
      await render(false, brightness);
      expect(find.byTooltip('正在连接节点'), findsOneWidget);
      expect(find.byIcon(LucideIcons300.refreshCw), findsNothing);
      expect(bars, findsNWidgets(3));
      final before = t.getRect(find.byType(WorkReconnectIndicator));
      expect(before.size, const Size(14, 13));
      final initial = brightnesses();
      await t.pump(const Duration(milliseconds: 400));
      expect(brightnesses(), isNot(initial));
      expect(t.getRect(find.byType(WorkReconnectIndicator)), before);
      await render(true, brightness);
      await t.pump(const Duration(milliseconds: 400));
      expect(brightnesses(), [1, 1, 1]);
      expect(t.binding.hasScheduledFrame, isFalse);
    }
  });

  testWidgets(
    'connected bars are static and change color at latency thresholds',
    (t) async {
      Future<Set<Color>> colors(int latency) async {
        await t.pumpWidget(
          MaterialApp(
            theme: workTheme(Brightness.light),
            home: Center(
              child: WorkReconnectIndicator(
                connected: true,
                latency: Duration(milliseconds: latency),
              ),
            ),
          ),
        );
        return t
            .widgetList<DecoratedBox>(
              find.descendant(
                of: find.byType(WorkReconnectIndicator),
                matching: find.byType(DecoratedBox),
              ),
            )
            .map((w) => (w.decoration as BoxDecoration).color!)
            .toSet();
      }

      final green = await colors(149);
      expect(green, {const Color(0xff086939)});
      expect(await colors(150), {const Color(0xff896000)});
      expect(await colors(399), {const Color(0xff896000)});
      final red = Theme.of(t.element(find.byType(WorkReconnectIndicator)))
          .colorScheme
          .error;
      expect(await colors(400), {red});
      await t.pump(const Duration(milliseconds: 400));
      expect(t.binding.hasScheduledFrame, isFalse);
    },
  );

  testWidgets('the header signal opens connection latency details', (t) async {
    final node = _Node();
    await _open(t, node);
    await t.tap(find.byKey(const ValueKey('conversation-link-signal')));
    await t.pumpAndSettle();
    expect(find.text('连接延迟'), findsOneWidget);
    expect(find.text('到电脑的往返延迟'), findsOneWidget);
    expect(find.text('暂无延迟读数'), findsOneWidget);
    expect(node.prompts, isEmpty);
  });

  testWidgets('053 realtime loss retains the history and draft across retry', (
    t,
  ) async {
    _display(t, const Size(320, 568), scale: 2);
    final node = _Node()
      ..frame = _snapshot(status: 'running', messages: [_saved]);
    final submission = await _open(t, node, draft: '未发送');
    expect(find.byType(WorkRunningDot), findsOneWidget);
    node.stream!.addError(const NodeException('连接已断开'));
    await t.pump();
    expect(find.byTooltip('连接中断，稍后自动重连'), findsOneWidget);
    final offline = find.byType(WorkOfflineNotice);
    final reconnect = find.widgetWithText(TextButton, '重连');
    expect(
      find.widgetWithText(WorkOfflineNotice, '连接中断，稍后自动重连').hitTestable(),
      findsOneWidget,
    );
    expect(reconnect.hitTestable(), findsOneWidget);
    expect(find.byType(WorkRunningDot), findsNothing);
    expect(find.text(_saved['content']!), findsOneWidget);
    expect(_enabled(t, _send), isFalse);
    final snapshot = Completer<SessionSnapshot>();
    node.snapshotRequest = snapshot;
    await t.tap(reconnect);
    await t.pump();
    expect(
      find.widgetWithText(WorkOfflineNotice, '正在加载聊天记录…').hitTestable(),
      findsOneWidget,
    );
    expect(t.widget<TextButton>(reconnect).onPressed, isNull);
    node.frame = _snapshot(seq: 9, messages: [_saved]);
    node.autoSubscribe = false;
    snapshot.complete(node.frame);
    await t.pump();
    expect(find.byType(WorkReconnectIndicator), findsOneWidget);
    expect(find.text('正在握手并恢复实时消息…'), findsOneWidget);
    expect(offline.hitTestable(), findsOneWidget);
    expect(_enabled(t, _send), isFalse);
    node.subscribe!();
    await t.pumpAndSettle();
    expect(find.text('连接已恢复').hitTestable(), findsOneWidget);
    await t.pump(const Duration(seconds: 2));
    expect(offline, findsNothing);
    expect(node.afterSequences, [7, 9]);
    expect(node.prompts, isEmpty);
    expect(find.text(_saved['content']!), findsOneWidget);
    expect(submission.draft, '未发送');
    expect(_enabled(t, _send), isTrue);
  });

  testWidgets('054 read-only access cannot submit an editable saved draft', (
    t,
  ) async {
    final node = _Node()..commands = {};
    final submission = await _open(t, node);
    expect(find.text('当前会话仅供查看'), findsOneWidget);
    await t.enterText(_input, '带走的草稿');
    await t.tap(_send, warnIfMissed: false);
    expect(node.prompts, isEmpty);
    expect(submission.draft, '带走的草稿');
  });

  testWidgets('055 input opens the keyboard on touch and has a 48dp target', (
    t,
  ) async {
    await _open(t, _Node());
    expect(_editor(t).focusNode.hasFocus, isFalse);
    expect(t.testTextInput.isVisible, isFalse);
    expect(t.getSize(_input).height, greaterThanOrEqualTo(48));
    await t.tap(_input);
    await t.pump();
    expect(_editor(t).focusNode.hasFocus, isTrue);
    expect(t.testTextInput.isVisible, isTrue);
  });

  testWidgets('056 IME newline keeps a long draft multiline and never sends', (
    t,
  ) async {
    final node = _Node();
    final submission = await _open(t, node);
    const text = '第一行\n第二行\n第三行\n第四行\n第五行\n第六行';
    await t.showKeyboard(_input);
    expect(
      t.testTextInput.setClientArgs!['inputAction'],
      'TextInputAction.newline',
    );
    t.testTextInput.updateEditingValue(
      const TextEditingValue(
        text: text,
        selection: TextSelection.collapsed(offset: text.length),
      ),
    );
    await t.testTextInput.receiveAction(TextInputAction.newline);
    await t.pump();
    expect(submission.draft, text);
    expect(_editor(t).maxLines, 4);
    expect(_editor(t).focusNode.hasFocus, isTrue);
    expect(node.prompts, isEmpty);
  });

  testWidgets('057 send touch target dispatches once and keeps input focus', (
    t,
  ) async {
    final node = _Node()..promptRequest = Completer<void>();
    final submission = await _open(t, node, draft: '第一行\n第二行');
    await t.showKeyboard(_input);
    expect(t.getSize(_send).shortestSide, greaterThanOrEqualTo(48));
    await t.tapAt(t.getRect(_send).centerRight - const Offset(2, 0));
    await t.pump();
    expect(_enabled(t, _send), isFalse);
    await t.tap(_send, warnIfMissed: false);
    expect(node.prompts, ['第一行\n第二行']);
    expect(_editor(t).focusNode.hasFocus, isTrue);
    node.promptRequest!.complete();
    await t.pumpAndSettle();
    expect(submission.draft, isEmpty);
    expect(find.byTooltip('等待节点处理'), findsOneWidget);
  });

  testWidgets('sending returns to the latest message before and after echo', (
    t,
  ) async {
    const text = '同一条消息';
    final node = _Node()
      ..promptRequest = Completer<void>()
      ..frame = _snapshot(
        messages: [
          const {'role': 'user', 'entryId': 'earlier', 'content': text},
          for (var i = 0; i < 35; i++) {'role': 'user', 'content': '历史消息 $i'},
        ],
      );
    await _open(t, node, draft: text);
    await t.drag(find.byType(ListView), const Offset(0, 310));
    await t.pumpAndSettle();
    expect(_icon('回到最新消息'), findsOneWidget);
    await t.tap(_send);
    await t.pump();
    await t.pump();
    final bubble = find.widgetWithText(SelectableText, text);
    expect(bubble.hitTestable(), findsOneWidget);
    expect(_icon('回到最新消息'), findsNothing);
    node.promptRequest!.complete();
    await t.pumpAndSettle();
    expect(bubble.hitTestable(), findsOneWidget);
    node.emit('agent_start', 8);
    node.emit('message_end', 9, {
      'message': {'role': 'user', 'entryId': 'new', 'content': text},
    });
    await t.pump();
    await t.pump();
    expect(bubble, findsOneWidget);
    expect(bubble.hitTestable(), findsOneWidget);
    final tile = find.ancestor(
      of: bubble,
      matching: find.byType(ChatMessageTile),
    );
    expect(t.widget<ChatMessageTile>(tile).message.id, 'new');
  });

  testWidgets('the sent message stays visible above a landscape keyboard', (
    t,
  ) async {
    _display(t, const Size(568, 320), scale: 2);
    t.view.viewInsets = const FakeViewPadding(bottom: 132);
    final node = _Node()..promptRequest = Completer<void>();
    await _open(t, node, draft: '短消息');
    await t.showKeyboard(_input);
    await t.tap(_send);
    await t.pump();
    await t.pump();
    final bubble = find.widgetWithText(SelectableText, '短消息');
    expect(bubble.hitTestable(), findsOneWidget);
    expect(t.getRect(bubble).bottom, lessThan(t.getTopLeft(_input).dy));
    expect(_editor(t).focusNode.hasFocus, isTrue);
    node.promptRequest!.complete();
    await t.pumpAndSettle();
    expect(bubble.hitTestable(), findsOneWidget);
    node.emit('agent_start', 8);
    node.emit('message_end', 9, {
      'message': {'role': 'user', 'entryId': 'sent', 'content': '短消息'},
    });
    await t.pumpAndSettle();
    expect(bubble.hitTestable(), findsOneWidget);
    expect(t.takeException(), isNull);
  });

  testWidgets('waiting for a reply shows only one user bubble for one send', (
    t,
  ) async {
    const text = '继续开发';
    final node = _Node()..promptRequest = Completer<void>();
    final submission = await _open(t, node, draft: text);
    await t.tap(_send);
    await t.pump();
    final bubbles = find.widgetWithText(SelectableText, text);
    expect(bubbles, findsOneWidget);
    const message = {'kind': 'user', 'content': text};
    node.emit('agent_start', 8);
    node.emit('message_start', 9, {'message': message});
    await t.pump();
    expect(bubbles, findsOneWidget);
    await t.enterText(_input, '下一条');
    node.emit('message_end', 10, {
      'messageId': 'persisted',
      'message': message,
    });
    node.promptRequest!.complete();
    await t.pump();
    expect(bubbles, findsOneWidget);
    expect(node.prompts, [text]);
    expect(submission.draft, '下一条');
    node.recovery.networkChanged('offline');
    await t.pump();
    expect(bubbles, findsOneWidget);
  });

  testWidgets('sent messages survive settlement when a node omits the echo', (
    t,
  ) async {
    const text = '发送记录';
    const reply = {'role': 'assistant', 'entryId': 'reply', 'content': '已收到'};
    const echo = {'role': 'user', 'entryId': 'new', 'content': text};
    final node = _Node();
    await _open(t, node, draft: text);
    await t.tap(_send);
    await t.pumpAndSettle();
    node.emit('agent_start', 8);
    node.frame = _snapshot(seq: 10, messages: [reply]);
    node.emit('message_end', 9, {'message': reply});
    node.emit('agent_settled', 10);
    await t.pumpAndSettle();
    final bubble = find.widgetWithText(SelectableText, text);
    expect(bubble.hitTestable(), findsOneWidget);
    expect(
      t.getTopLeft(bubble).dy,
      lessThan(t.getTopLeft(find.text('已收到')).dy),
    );

    await t.enterText(_input, text);
    await t.pump();
    expect(_enabled(t, _send), isTrue);
    await t.tap(_send);
    await t.pump();
    await t.pump();
    expect(node.prompts, [text, text]);
    expect(bubble, findsNWidgets(2));
    node.emit('agent_start', 11);
    node.frame = _snapshot(seq: 13, messages: [reply, echo]);
    node.emit('message_end', 12, {'message': echo});
    node.emit('agent_settled', 13);
    await t.pumpAndSettle();
    expect(bubble, findsNWidgets(2));
    final tiles = t.widgetList<ChatMessageTile>(
      find.ancestor(of: bubble, matching: find.byType(ChatMessageTile)),
    );
    expect(
      tiles.map((tile) => tile.message.id),
      unorderedEquals(['new', null]),
    );
  });

  testWidgets(
    'a settled prompt outside the loaded history never jumps below newer replies',
    (t) async {
      const text = '登录时需要输入二次验证码吗？';
      const anchor = {
        'role': 'assistant',
        'entryId': 'before',
        'content': '上一条回复',
      };
      const reply = {
        'role': 'assistant',
        'entryId': 'answer',
        'content': '登录方式已更新',
      };
      const later = {
        'role': 'assistant',
        'entryId': 'later',
        'content': '目录导航测试已通过',
      };
      final node = _Node()..frame = _snapshot(messages: [anchor]);
      final submission = await _open(t, node, draft: text);
      await t.tap(_send);
      await t.pumpAndSettle();
      node.emit('agent_start', 8);
      node.emit('message_end', 9, {'message': reply});
      node.emit('agent_settled', 10);
      await t.pumpAndSettle();
      final bubble = find.widgetWithText(SelectableText, text);
      expect(bubble, findsOneWidget);
      await t.enterText(_input, '正在编辑的下一条');
      Future<void> refresh(List<Json> messages, {bool hasMore = true}) async {
        node.frame = _snapshot(
          seq: 110,
          status: 'running',
          messages: messages,
          hasMore: hasMore,
        );
        await t.tap(_icon('重新同步'));
        await t.pumpAndSettle();
      }

      await refresh([later]);
      expect(find.text('目录导航测试已通过'), findsOneWidget);
      expect(bubble, findsNothing);
      await refresh([reply, later]);
      expect(bubble, findsOneWidget);
      expect(
        t.getTopLeft(bubble).dy,
        lessThan(t.getTopLeft(find.text('登录方式已更新')).dy),
      );
      await refresh([
        anchor,
        {'role': 'user', 'entryId': 'saved', 'content': text},
        reply,
        later,
      ], hasMore: false);
      expect(bubble, findsOneWidget);
      final tile = find.ancestor(
        of: bubble,
        matching: find.byType(ChatMessageTile),
      );
      expect(t.widget<ChatMessageTile>(tile).message.id, 'saved');
      expect(submission.draft, '正在编辑的下一条');
      expect(node.prompts, [text]);
      expect(node.queuedTexts, isEmpty);
    },
  );

  testWidgets('the first sent prompt stays out of a later partial page', (
    t,
  ) async {
    const text = '第一条提问';
    final node = _Node()..frame = _snapshot(hasMore: true);
    await _open(t, node, draft: text);
    await t.tap(_send);
    await t.pumpAndSettle();
    expect(find.widgetWithText(SelectableText, text), findsOneWidget);
    node.emit('agent_settled', 8);
    await t.pumpAndSettle();
    node.frame = _snapshot(
      seq: 105,
      hasMore: true,
      messages: [
        {'role': 'assistant', 'entryId': 'last', 'content': '另一个任务的回复'},
      ],
    );
    await t.tap(_icon('重新同步'));
    await t.pumpAndSettle();
    expect(find.widgetWithText(SelectableText, text), findsNothing);
    expect(node.prompts, [text]);
  });

  testWidgets('resync only merges a matching message after the send anchor', (
    t,
  ) async {
    const text = '已提交的消息';
    const old = {'role': 'user', 'entryId': 'old', 'content': text};
    const anchor = {
      'role': 'assistant',
      'entryId': 'anchor',
      'content': '上一条回复',
    };
    const echo = {'role': 'user', 'entryId': 'echo', 'content': text};
    final node = _Node()..frame = _snapshot(messages: [anchor]);
    await _open(t, node, draft: text);
    await t.tap(_send);
    await t.pumpAndSettle();

    final tiles = find.byWidgetPredicate(
      (widget) => widget is ChatMessageTile && widget.message.text == text,
    );
    node.frame = _snapshot(seq: 8, messages: [old, anchor]);
    await t.tap(_icon('重新同步'));
    await t.pumpAndSettle();
    expect(
      t.widgetList<ChatMessageTile>(tiles).map((tile) => tile.message.id),
      unorderedEquals(['old', null]),
    );

    node.frame = _snapshot(seq: 9, messages: [old, anchor, echo]);
    await t.tap(_icon('重新同步'));
    await t.pumpAndSettle();
    expect(
      t.widgetList<ChatMessageTile>(tiles).map((tile) => tile.message.id),
      unorderedEquals(['old', 'echo']),
    );
  });

  testWidgets('058 Tab reaches Send and hardware activation submits', (
    t,
  ) async {
    final node = _Node();
    await _open(t, node, draft: '硬件键盘发送');
    await t.showKeyboard(_input);
    for (final label in ['添加附件', '发送消息']) {
      await t.sendKeyEvent(LogicalKeyboardKey.tab);
      await t.pump();
      final focusContext = FocusManager.instance.primaryFocus!.context!;
      expect(
        focusContext.findAncestorWidgetOfExactType<Tooltip>()?.message,
        label,
      );
    }
    await t.sendKeyEvent(LogicalKeyboardKey.space);
    await t.pumpAndSettle();
    expect(node.prompts, ['硬件键盘发送']);
  });

  testWidgets(
    '059 320dp at 200% keeps the composer focused above the keyboard',
    (t) async {
      _display(t, const Size(320, 568), scale: 2);
      final node = _Node();
      final submission = await _open(t, node);
      await t.enterText(_input, '第一行\n第二行\n第三行');
      t.view.viewInsets = const FakeViewPadding(bottom: 248);
      await t.pumpAndSettle();
      expect(
        t.getRect(find.byTooltip('会话累计 · 输入 — Token')).top,
        greaterThanOrEqualTo(t.getRect(_send).bottom),
      );
      expect(_editor(t).focusNode.hasFocus, isTrue);
      expect(submission.draft, '第一行\n第二行\n第三行');
      expect(_editor(t).maxLines, 2);
      expect(_send.hitTestable(), findsOneWidget);
      expect(t.getRect(_send).bottom, lessThanOrEqualTo(320));
      expect(t.takeException(), isNull);
    },
  );

  testWidgets(
    '060 landscape notices open an icon and keep long details scrollable',
    (t) async {
      _display(t, const Size(568, 320), scale: 2);
      t.view.viewInsets = const FakeViewPadding(bottom: 132);
      final node = _Node()
        ..promptFailure = NodeException(
          List.filled(16, '操作被拒绝，请检查节点配置。').join(),
        );
      final submission = await _open(t, node, draft: '第一行\n第二行\n第三行');
      await t.showKeyboard(_input);
      await t.tap(_send);
      await t.pumpAndSettle();
      expect(_notice.hitTestable(), findsOneWidget);
      expect(_send.hitTestable(), findsOneWidget);
      expect(_input.hitTestable(), findsOneWidget);
      expect(t.getCenter(_notice).dy, t.getCenter(_send).dy);
      expect(t.getRect(_send).bottom, lessThanOrEqualTo(188));
      expect(submission.draft, '第一行\n第二行\n第三行');
      await t.tap(_notice);
      await t.pumpAndSettle();
      final scrollable = find
          .descendant(
            of: find.byType(SingleChildScrollView),
            matching: find.byType(Scrollable),
          )
          .first;
      expect(
        t.state<ScrollableState>(scrollable).position.maxScrollExtent,
        greaterThan(0),
      );
      expect(find.text('关闭').hitTestable(), findsOneWidget);
      expect(t.takeException(), isNull);
    },
  );

  testWidgets(
    'one running action switches between stop and sending a follow-up',
    (t) async {
      final node = _Node()
        ..commands = {'prompt', 'queue_message', 'abort'}
        ..frame = _snapshot(status: 'running');
      final submission = await _open(t, node);
      final queue = _icon('加入消息队列');
      final button = find.byType(WorkComposerAction);
      final position = t.getCenter(button);
      void expectAction(IconData icon) {
        expect(button, findsOneWidget);
        expect(t.getCenter(button), position);
        expect(t.widget<WorkComposerAction>(button).icon, icon);
        expect(
          _stop,
          icon == LucideIcons300.square ? findsOneWidget : findsNothing,
        );
        expect(
          queue,
          icon == LucideIcons300.arrowUp ? findsOneWidget : findsNothing,
        );
      }

      expectAction(LucideIcons300.square);
      await t.enterText(_input, '后续问题');
      await t.pump();
      expectAction(LucideIcons300.arrowUp);
      await t.enterText(_input, '   ');
      await t.pump();
      expectAction(LucideIcons300.square);
      await t.enterText(_input, '后续问题');
      await t.pump();
      await t.tap(queue);
      await t.pumpAndSettle();
      expect(node.queuedTexts, ['后续问题']);
      expect(node.aborts, 0);
      expect(submission.draft, isEmpty);
      expectAction(LucideIcons300.square);
    },
  );

  testWidgets('an attachment alone switches stop to send until removed', (
    t,
  ) async {
    final node = _Node()
      ..commands = {'prompt', 'queue_message', 'abort'}
      ..frame = _snapshot(status: 'running');
    await _open(t, node, writer: _TestWriter());
    _picker('note.txt', 'hello');
    await t.tap(_icon('添加附件'));
    await t.pumpAndSettle();
    await t.tap(find.text('选择文件'));
    await t.pumpAndSettle();
    expect(_stop, findsNothing);
    expect(_icon('保存在本机，空闲后发送').hitTestable(), findsOneWidget);
    await t.tap(_icon('移除 note.txt'));
    await t.pumpAndSettle();
    expect(_stop.hitTestable(), findsOneWidget);
    expect(_icon('保存在本机，空闲后发送'), findsNothing);
    expect(node.aborts, 0);
  });

  testWidgets(
    '061 stop is touchable, single-flight, and gated until settlement',
    (t) async {
      final node = _Node()
        ..frame = _snapshot(status: 'running')
        ..abortRequest = Completer<void>();
      await _open(t, node);
      final stopping = find.descendant(
        of: find.byTooltip('正在停止…'),
        matching: find.byKey(const ValueKey('waiting-dot-0')),
      );
      expect(find.byTooltip('运行中'), findsOneWidget);
      expect(find.byType(WorkRunningDot), findsOneWidget);
      final running = find.byTooltip('执行中');
      expect(running, findsOneWidget);
      expect(
        find.descendant(of: running, matching: find.byType(Icon)),
        findsNothing,
      );
      final composer = find.byType(WorkComposerFrame);
      expect(t.getRect(running).bottom, lessThan(t.getRect(composer).top));
      final button = t.getRect(_stop);
      expect(button.shortestSide, greaterThanOrEqualTo(48));
      double cosine() => t
          .widget<Transform>(
            find
                .ancestor(of: _stopRing, matching: find.byType(Transform))
                .first,
          )
          .transform
          .entry(0, 0);
      await t.tap(_stop);
      await t.pump();
      expect(stopping, findsOneWidget);
      expect(find.byType(WorkRunningDot), findsNothing);
      expect(find.byTooltip('执行中'), findsNothing);
      expect(_stopRing, findsOneWidget);
      expect(t.getRect(_stopping), button);
      expect(_enabled(t, _stopping), isFalse);
      final beforeResponse = _waitingDots(t);
      await t.pump(const Duration(milliseconds: 225));
      expect(cosine(), closeTo(0, 0.01));
      await t.pump(const Duration(milliseconds: 15));
      expect(_waitingDots(t), isNot(beforeResponse));
      await t.tap(_stopping, warnIfMissed: false);
      expect(node.aborts, 1);
      node.abortRequest!.complete();
      await t.pump();
      expect(find.byTooltip('正在停止…'), findsNWidgets(3));
      expect(stopping, findsOneWidget);
      expect(_stopRing, findsOneWidget);
      expect(t.getRect(_stopping), button);
      expect(_enabled(t, _stopping), isFalse);
      final afterResponse = _waitingDots(t);
      await t.pump(const Duration(milliseconds: 660));
      expect(cosine(), closeTo(1, 0.01));
      expect(_waitingDots(t), isNot(afterResponse));
      await t.enterText(_input, '下一条');
      await t.pump();
      expect(_stopping, findsNothing);
      expect(_stop, findsNothing);
      expect(_enabled(t, _send), isFalse);
      node.emit('agent_settled', 8);
      await t.pumpAndSettle();
      expect(find.byTooltip('已连接'), findsOneWidget);
      expect(stopping, findsNothing);
      expect(find.byKey(const ValueKey('waiting-dot-0')), findsNothing);
      expect(_stopping, findsNothing);
      expect(_stop, findsNothing);
      expect(_enabled(t, _send), isTrue);
    },
  );

  testWidgets(
    'stopping snapshot shows a static ring with reduced motion until settlement',
    (t) async {
      t.platformDispatcher.accessibilityFeaturesTestValue =
          const FakeAccessibilityFeatures(disableAnimations: true);
      addTearDown(t.platformDispatcher.clearAccessibilityFeaturesTestValue);
      final node = _Node()..frame = _snapshot(status: 'cancelling');
      await _open(t, node);
      await t.pumpAndSettle();
      expect(t.widget<CircularProgressIndicator>(_stopRing).value, .75);
      expect(_enabled(t, _stopping), isFalse);
      node.emit('agent_settled', 8);
      await t.pumpAndSettle();
      expect(_stopping, findsNothing);
      expect(_send, findsOneWidget);
      expect(node.aborts, 0);
    },
  );

  testWidgets('a rejected stop returns to the running indicator', (t) async {
    final node = _Node()
      ..frame = _snapshot(status: 'running')
      ..abortRequest = Completer<void>();
    await _open(t, node);
    await t.tap(_stop);
    await t.pump();
    expect(_stopRing, findsOneWidget);
    node.abortRequest!.completeError(const NodeException('节点拒绝停止。'));
    await t.pumpAndSettle();
    await _expectNotice(t, '节点拒绝停止。');
    expect(find.byTooltip('正在停止…'), findsNothing);
    expect(find.byTooltip('执行中'), findsOneWidget);
    expect(_enabled(t, _stop), isTrue);
  });

  testWidgets(
    '062 successful send leaves edits made during the request intact',
    (t) async {
      final node = _Node()..promptRequest = Completer<void>();
      final submission = await _open(t, node, draft: '原消息');
      await t.tap(_send);
      await t.enterText(_input, '新草稿');
      node.promptRequest!.complete();
      await t.pumpAndSettle();
      expect(node.prompts, ['原消息']);
      expect(submission.draft, '新草稿');
      expect(_editor(t).controller.text, '新草稿');
    },
  );

  testWidgets('slow receipt shows the prompt once and restores a rejection', (
    t,
  ) async {
    const text = '弱网下的第一条消息';
    final writer = _TestWriter();
    final node = _Node()..promptRequest = Completer<void>();
    final submission = await _open(t, node, draft: text, writer: writer);
    await t.showKeyboard(_input);
    await t.tap(_send);
    await t.pump();
    await t.pump(const Duration(seconds: 4));
    final bubble = find.widgetWithText(SelectableText, text);
    expect(bubble.hitTestable(), findsOneWidget);
    expect(_editor(t).controller.text, isEmpty);
    expect(_editor(t).focusNode.hasFocus, isTrue);
    expect(find.text('发送中'), findsOneWidget);
    expect(writer.latest.text, text);
    expect(writer.latest.unconfirmed, isTrue);
    await t.tap(_send, warnIfMissed: false);
    expect(node.prompts, [text]);
    node.promptRequest!.completeError(const NodeException('rejected'));
    await t.pumpAndSettle();
    expect(bubble, findsNothing);
    expect(_editor(t).controller.text, text);
    expect(submission.draft, text);
    expect(writer.latest.unconfirmed, isFalse);
    expect(find.byTooltip('重新发送'), findsOneWidget);
  });

  for (final lostReceipt in [false, true]) {
    testWidgets(
      'slow send hides text attachments and restores them if unsent ($lostReceipt)',
      (t) async {
        _display(t, const Size(390, 780), scale: 1);
        final writer = _TestWriter();
        final node = _Node()..promptRequest = Completer<void>();
        node.recovery.networkChanged('wifi:1');
        await _open(t, node, draft: '检查', writer: writer);
        _picker('notes.md', '# 备注');
        await t.tap(_icon('添加附件'));
        await t.pumpAndSettle();
        await t.tap(find.text('选择文件'));
        await t.pumpAndSettle();
        expect(find.text('notes.md'), findsOneWidget);

        await t.tap(_send);
        await t.pump(const Duration(seconds: 4));
        expect(_editor(t).controller.text, isEmpty);
        expect(find.text('notes.md'), findsNothing);
        expect(_enabled(t, _icon('添加附件')), isFalse);
        expect(writer.latest.text, '检查');
        expect(writer.latest.files.single.name, 'notes.md');
        expect(writer.latest.unconfirmed, isTrue);
        expect(node.prompts, ['检查\n[附件：notes.md]\n# 备注']);

        t.view.viewInsets = const FakeViewPadding(bottom: 535);
        await t.pump();
        final badge = find.descendant(
          of: _icon('添加附件'),
          matching: find.byType(Badge),
        );
        expect(badge, findsNothing);
        if (lostReceipt) {
          node.recovery.networkChanged('offline');
          node.promptRequest!.completeError(_unknown);
          await t.pump();
          expect(find.byTooltip('重连后核对发送结果'), findsOneWidget);
          expect(_editor(t).controller.text, isEmpty);
          expect(badge, findsNothing);
          node.frame = _snapshot(seq: 8);
          node.recovery.networkChanged('mobile:1');
          await t.pumpAndSettle();
          await t.pump(const Duration(seconds: 1));
        } else {
          node.promptRequest!.completeError(const NodeException('rejected'));
        }
        await t.pumpAndSettle();
        expect(_editor(t).controller.text, '检查');
        expect(badge, findsOneWidget);
        expect(writer.latest.files.single.name, 'notes.md');
        expect(writer.latest.unconfirmed, lostReceipt);
        expect(node.prompts, hasLength(1));
        t.view.viewInsets = const FakeViewPadding();
        await t.pumpAndSettle();
        expect(find.text('notes.md'), findsOneWidget);
      },
    );
  }

  testWidgets('slow image receipt keeps the sent image out of a newer draft', (
    t,
  ) async {
    final writer = _TestWriter();
    final node = _Node()
      ..imagePrompts = true
      ..promptRequest = Completer<void>();
    await _open(t, node, writer: writer);
    _clipboard(
      t,
      () => [
        {'name': 'clip.png', 'bytes': base64Decode(_pixel)},
      ],
    );
    await _pasteImage(t, shortcut: true);
    expect(find.text('clip.png'), findsOneWidget);
    await t.tap(_send);
    await t.pump();
    expect(_editor(t).controller.text, isEmpty);
    expect(find.text('clip.png'), findsNothing);
    expect(writer.latest.files.single.name, 'clip.png');

    await t.enterText(_input, '下一条草稿');
    await t.pump();
    expect(find.text('clip.png'), findsNothing);
    final (text, images) = node.imageRequests.single;
    expect(text, isEmpty);
    expect(images.single['data'], _pixel);
    final bubbleImage = find.descendant(
      of: find.byType(ChatMessageTile),
      matching: find.byType(Image),
    );
    expect(bubbleImage, findsOneWidget);

    node.emit('agent_start', 8);
    node.emit('message_end', 9, {
      'message': {'role': 'user', 'entryId': 'sent-image', 'content': images},
    });
    await t.pump();
    expect(bubbleImage, findsOneWidget);
    expect(find.text('clip.png'), findsNothing);
    expect(_editor(t).controller.text, '下一条草稿');
    expect(writer.latest.files, isEmpty);
    node.promptRequest!.completeError(_unknown);
    await t.pumpAndSettle();
    expect(node.imageRequests, hasLength(1));
    expect(_editor(t).controller.text, '下一条草稿');
  });

  testWidgets(
    'slow receipt yields to a matching live echo and cannot unlock a later send',
    (t) async {
      final first = Completer<void>();
      final node = _Node()..promptRequest = first;
      final submission = await _open(t, node, draft: 'first');
      await t.tap(_send);
      await t.pump();
      node.emit('agent_start', 8);
      node.emit('message_end', 9, {
        'message': {'role': 'user', 'entryId': 'other', 'content': 'other'},
      });
      await t.pump();
      expect(submission.sending, isTrue);
      node.emit('message_end', 10, {
        'message': {'role': 'user', 'entryId': 'one', 'content': 'first'},
      });
      await t.pump();
      expect(submission.sending, isFalse);
      expect(_stop.hitTestable(), findsOneWidget);
      node.emit('agent_settled', 11);
      await t.pump();
      node.promptRequest = Completer<void>();
      await t.enterText(_input, 'second');
      await t.pump();
      await t.tap(_send);
      await t.pump();
      first.completeError(_unknown);
      await t.pump();
      expect(submission.sending, isTrue);
      expect(submission.unknown, isFalse);
      expect(node.prompts, ['first', 'second']);
      node.promptRequest!.complete();
      await t.pumpAndSettle();
      expect(submission.sending, isFalse);
    },
  );

  testWidgets(
    'slow receipt preserves an intentionally repeated identical draft',
    (t) async {
      final node = _Node()..promptRequest = Completer<void>();
      final submission = await _open(t, node, draft: '继续');
      await t.tap(_send);
      await t.pump();
      await t.enterText(_input, '继续');
      node.promptRequest!.complete();
      await t.pumpAndSettle();
      expect(submission.draft, '继续');
      expect(_editor(t).controller.text, '继续');
      expect(node.prompts, ['继续']);
    },
  );

  testWidgets(
    'slow receipt survives reopening without repeating the draft or the write',
    (t) async {
      final node = _Node()..promptRequest = Completer<void>();
      final submission = await _open(t, node, draft: 'reopen');
      await t.tap(_send);
      await t.pump();
      final screen = t.widget<MaterialApp>(find.byType(MaterialApp));
      await t.pumpWidget(const SizedBox.shrink());
      await t.pumpWidget(screen);
      await t.pump();
      await t.pump();
      expect(find.widgetWithText(SelectableText, 'reopen'), findsOneWidget);
      expect(_editor(t).controller.text, isEmpty);
      expect(submission.draft, 'reopen');
      expect(node.prompts, ['reopen']);
      node.promptRequest!.completeError(const NodeException('rejected'));
      await t.pumpAndSettle();
      expect(_editor(t).controller.text, 'reopen');
      expect(find.byTooltip('重新发送'), findsOneWidget);
      expect(node.prompts, ['reopen']);
    },
  );

  testWidgets('063 definitive rejection retains the draft and allows a retry', (
    t,
  ) async {
    final node = _Node()..promptFailure = const NodeException('节点拒绝了会话操作。');
    final submission = await _open(t, node, draft: '原消息');
    await t.tap(_send);
    await t.pumpAndSettle();
    await _expectNotice(t, '节点拒绝了会话操作。');
    expect(submission.draft, '原消息');
    expect(_editor(t).controller.text, '原消息');
    expect(find.widgetWithText(SelectableText, '原消息'), findsNothing);
    expect(_enabled(t, _send), isTrue);
    node.promptFailure = null;
    await t.tap(find.byTooltip('重新发送'));
    await t.pumpAndSettle();
    expect(node.prompts, ['原消息', '原消息']);
    expect(submission.draft, isEmpty);
    expect(find.byTooltip('重新发送'), findsNothing);
  });

  testWidgets('a failed receipt never offers to resend an edited draft', (
    t,
  ) async {
    final node = _Node()..promptRequest = Completer<void>();
    final submission = await _open(t, node, draft: 'first');
    await t.tap(_send);
    await t.pump();
    expect(find.text('发送中'), findsOneWidget);
    await t.enterText(_input, 'new draft');
    node.promptRequest!.completeError(const NodeException('rejected'));
    await t.pumpAndSettle();
    expect(find.byTooltip('重新发送'), findsNothing);
    expect(submission.draft, 'new draft');
    expect(node.prompts, ['first']);
  });

  testWidgets(
    'a short timeline shows disconnection and keeps the send receipt separate',
    (t) async {
      _display(t, const Size(320, 780), scale: 2);
      final node = _Node()..promptRequest = Completer<void>();
      node.recovery.networkChanged('wifi:1');
      final submission = await _open(
        t,
        node,
        draft: '弱网发送',
        drawer: const Drawer(),
      );
      t.view.viewInsets = const FakeViewPadding(bottom: 560);
      await t.pump();
      await t.tap(_send);
      await t.pump();
      node.recovery.networkChanged('offline');
      node.promptRequest!.completeError(_unknown);
      await t.pump();
      await t.pump();
      final banner = find.byType(WorkOfflineNotice);
      expect(t.widget<WorkOfflineNotice>(banner).compact, isTrue);
      expect(find.text('当前离线，网络恢复后自动连接').hitTestable(), findsOneWidget);
      expect(find.byTooltip('当前离线，网络恢复后自动连接'), findsOneWidget);
      expect(
        t.getTopLeft(banner).dy,
        closeTo(t.getBottomLeft(find.byType(AppBar)).dy, 1),
      );
      expect(t.getBottomLeft(banner).dy, lessThan(t.getTopLeft(_input).dy));
      expect(find.byTooltip('重连后核对发送结果'), findsOneWidget);
      expect(find.byTooltip('正在核对发送结果…'), findsNothing);
      expect(_enabled(t, _send), isFalse);
      node.frame = _snapshot(
        seq: 9,
        messages: const [
          {'role': 'user', 'entryId': 'sent', 'content': '弱网发送'},
        ],
      );
      node.recovery.networkChanged('mobile:1');
      await t.pumpAndSettle();
      expect(find.byTooltip('重连后核对发送结果'), findsNothing);
      expect(find.text('连接已恢复').hitTestable(), findsOneWidget);
      await t.pump(const Duration(seconds: 2));
      expect(banner, findsNothing);
      expect(submission.draft, isEmpty);
      expect(node.prompts, ['弱网发送']);
    },
  );

  testWidgets(
    'fullscreen reading shows a fast network switch above the history',
    (t) async {
      _display(t, const Size(320, 700), scale: 1);
      final node = _Node()..frame = _snapshot(messages: [_saved]);
      node.recovery.networkChanged('wifi:1');
      await _open(t, node, drawer: const Drawer());
      await t.pumpAndSettle();
      await t.tap(_icon('全屏阅读'));
      await t.pumpAndSettle();
      expect(find.byType(WorkOfflineNotice), findsNothing);
      node.recovery
        ..networkChanged('offline')
        ..networkChanged('mobile:1');
      await t.pumpAndSettle();
      final restored = find.text('连接已恢复');
      expect(restored.hitTestable(), findsOneWidget);
      expect(
        t
            .widget<WorkReconnectIndicator>(find.byType(WorkReconnectIndicator))
            .connected,
        isTrue,
      );
      expect(find.byTooltip('连接已恢复'), findsNothing);
      expect(
        t.getBottomLeft(restored).dy,
        lessThan(t.getTopLeft(find.text('已保存的消息')).dy),
      );
      expect(_input, findsNothing);
      node.recovery.networkChanged('offline');
      await t.pump(const Duration(seconds: 3));
      expect(restored, findsNothing);
      expect(find.text('当前离线，网络恢复后自动连接').hitTestable(), findsOneWidget);
      expect(node.prompts, isEmpty);
      expect(t.takeException(), isNull);
    },
  );

  testWidgets('064 sends once and confirms a lost receipt from the snapshot', (
    t,
  ) async {
    const text = '刚发送的消息';
    final old = {'role': 'user', 'entryId': 'old', 'content': text};
    final sent = {'role': 'user', 'entryId': 'new', 'content': text};
    final node = _Node()
      ..promptFailure = _unknown
      ..frame = _snapshot(messages: [old]);
    final submission = await _open(t, node, draft: text);
    await t.tap(_send);
    await t.pumpAndSettle();
    expect(find.byTooltip('正在核对发送结果…'), findsOneWidget);
    expect(_enabled(t, _send), isFalse);
    expect(_editor(t).controller.text, isEmpty);
    expect(submission.draft, text);
    node.frame = _snapshot(seq: 8, messages: [old, sent]);
    await t.pump(const Duration(seconds: 1));
    await t.pumpAndSettle();
    expect(find.byTooltip('已连接'), findsOneWidget);
    expect(find.widgetWithText(SelectableText, text), findsNWidgets(2));
    expect(submission.draft, isEmpty);
    expect(node.prompts, [text]);
    expect(find.byType(Dialog), findsNothing);
  });

  testWidgets(
    '065 a missing echo preserves the draft and unlocks automatically',
    (t) async {
      _display(t, const Size(320, 568), scale: 2);
      t.view.viewInsets = const FakeViewPadding(bottom: 368);
      const text = '结果未知的草稿';
      final node = _Node()..promptFailure = _unknown;
      final submission = await _open(t, node, draft: text);
      await t.showKeyboard(_input);
      await t.tap(_send);
      await t.pumpAndSettle();
      expect(_enabled(t, _send), isFalse);
      await t.pump(const Duration(seconds: 1));
      await t.pumpAndSettle();
      expect(_enabled(t, _send), isTrue);
      expect(_input.hitTestable(), findsOneWidget);
      expect(find.widgetWithText(SelectableText, text), findsNothing);
      expect(submission.draft, text);
      expect(_editor(t).controller.text, text);
      expect(node.prompts, [text]);
      expect(find.byType(Dialog), findsNothing);
      expect(t.takeException(), isNull);
    },
  );

  testWidgets('retry after a missing receipt requires explicit confirmation', (
    t,
  ) async {
    final node = _Node()..promptFailure = _unknown;
    final submission = await _open(t, node, draft: 'Check receipt');
    await t.tap(_send);
    await t.pumpAndSettle();
    final retry = find.byTooltip('重新发送');
    expect(retry, findsNothing);
    await t.pump(const Duration(seconds: 1));
    await t.pumpAndSettle();
    await t.tap(retry);
    await t.pumpAndSettle();
    expect(find.text('上次发送结果未确认'), findsOneWidget);
    await t.tap(find.text('返回核对'));
    await t.pumpAndSettle();
    expect(node.prompts, ['Check receipt']);
    expect(submission.draft, 'Check receipt');
    node.promptFailure = null;
    await t.tap(retry);
    await t.pumpAndSettle();
    await t.tap(find.text('仍然发送'));
    await t.pumpAndSettle();
    expect(node.prompts, ['Check receipt', 'Check receipt']);
    expect(submission.draft, isEmpty);
  });

  testWidgets(
    'a live echo confirms a lost receipt while preserving later edits',
    (t) async {
      const text = '刚发送的消息';
      final node = _Node()..promptRequest = Completer<void>();
      final submission = await _open(t, node, draft: text);
      await t.tap(_send);
      await t.pump();
      await t.enterText(_input, '下一条草稿');
      node.emit('agent_start', 8);
      node.emit('message_end', 9, {
        'message': {'role': 'user', 'entryId': 'sent', 'content': text},
      });
      node.emit('agent_settled', 10);
      await t.pump();
      node.promptRequest!.completeError(_unknown);
      await t.pumpAndSettle();
      expect(_enabled(t, _send), isTrue);
      expect(submission.draft, '下一条草稿');
      expect(find.widgetWithText(SelectableText, text), findsOneWidget);
      expect(node.prompts, [text]);
      expect(node.snapshotLimits, [80]);
    },
  );

  final fixture = jsonDecode(
    File('../../tests/fixtures/session-interactions.json').readAsStringSync(),
  ) as Json;
  for (final item in (fixture['drafts'] as List).cast<Json>()) {
    testWidgets(
      'Shared draft lifecycle · ${item['outcome']} · edit ${item['edit'] != null}',
      (t) async {
        final node = _Node()
          ..promptRequest = Completer<void>()
          ..promptFailure = switch (item['outcome']) {
            'rejected' => const NodeException('拒绝'),
            'unknown' => _unknown,
            'accepted' => null,
            _ => throw StateError('Unexpected outcome'),
          };
        final submission = await _open(t, node, draft: '原文');
        await t.tap(_send);
        await t.pump();
        if (item['edit'] case final String edit) {
          await t.enterText(_input, edit);
        }
        node.promptRequest!.complete();
        await t.pump();
        expect(submission.draft, item['expected']);
        expect(submission.unknown, item['outcome'] == 'unknown');
        expect(node.prompts, ['原文']);
      },
    );
  }

  for (final status in ['stopping', 'cancelling']) {
    testWidgets('Node $status disables enqueue and a second stop', (t) async {
      final node = _Node()
        ..commands = {'prompt', 'queue_message', 'abort'}
        ..frame = _snapshot(status: status);
      final submission = await _open(t, node, draft: '保留');
      expect(_icon('加入消息队列'), findsNothing);
      expect(_stop, findsNothing);
      expect(_enabled(t, _send), isFalse);
      expect(submission.draft, '保留');
      expect(node.queuedTexts, isEmpty);
    });
  }

  testWidgets(
    'Android arms delivery while visible and catches a missed settlement without unlocking',
    (t) async {
      final window = _DeliveryHost(t);
      final node = _Node()
        ..commands = {'prompt', 'get_queue', 'cancel_queued'}
        ..frame = _snapshot(status: 'running')
        ..queueItems = [_QueueItem('q1', '优先发送')];
      await _open(t, node);
      await t.pumpAndSettle();
      await t.tap(_icon('下一轮优先'));
      await t.pumpAndSettle();
      final callsBeforeLock = List.of(window.calls);
      window.lock();
      await t.pump();
      await t.pump(const Duration(seconds: 6));
      expect(node.prompts, isEmpty);
      expect(node.snapshotLimits, [80]);
      // The stream stays open but the lock-screen network missed agent_settled.
      node.frame = _snapshot(seq: 8);
      await t.pump(const Duration(seconds: 6));
      await t.pump();
      expect(node.prompts, ['优先发送']);
      expect(callsBeforeLock, ['start']);
      expect(window.calls, ['start', 'end']);
      await t.pump(const Duration(seconds: 20));
      window.unlock();
      await t.pumpAndSettle();
      expect(node.prompts, ['优先发送']);
    },
  );

  testWidgets(
    'a late idle read cannot dispatch after the background window expires',
    (t) async {
      final window = _DeliveryHost(t);
      final node = _Node()
        ..commands = {'prompt', 'get_queue', 'cancel_queued'}
        ..frame = _snapshot(status: 'running')
        ..queueItems = [_QueueItem('q1', '保留')];
      await _open(t, node);
      await t.pumpAndSettle();
      await t.tap(_icon('下一轮优先'));
      await t.pumpAndSettle();
      final summary = node.pendingSummary = Completer<SessionSummary>();
      window.lock();
      await t.pump(const Duration(seconds: 6));
      window.expire();
      await t.pump();
      node.frame = _snapshot(seq: 8);
      node.pendingSummary = null;
      summary.complete(node.summary);
      await t.pump(const Duration(seconds: 20));
      expect(node.prompts, isEmpty);
      expect(node.snapshotLimits, [80]);
      window.unlock();
      await t.pumpAndSettle();
      expect(node.prompts, ['保留']);
    },
  );

  testWidgets(
    'screen lock retries a lost queue read after reconnection without replaying a write',
    (t) async {
      final window = _DeliveryHost(t);
      final writer = _TestWriter();
      final node = _Node()
        ..commands = {'prompt', 'queue_message', 'get_queue'}
        ..frame = _snapshot(status: 'running');
      await _open(t, node, writer: writer, draft: '检查');
      _picker('notes.md', '内容');
      await t.tap(_icon('添加附件'));
      await t.pumpAndSettle();
      await t.tap(find.text('选择文件'));
      await t.pumpAndSettle();
      await t.tap(_icon('保存在本机，空闲后发送'));
      await t.pumpAndSettle();
      window.lock();
      await t.pump();
      final read = node.pendingQueueRead = Completer<List<QueuedMessage>>();
      node.frame = _snapshot(seq: 8);
      node.emit('agent_settled', 8);
      await t.pump();
      node.pendingQueueRead = null;
      read.completeError(
        const TransportFailure('network', LinkFailure.network),
      );
      await t.pump();
      expect(node.prompts, isEmpty);
      expect(window.calls, ['start']);
      await t.pump(const Duration(seconds: 1));
      await t.pump();
      expect(node.prompts, ['检查\n[附件：notes.md]\n内容']);
      expect(window.calls, ['start', 'end']);
      window.unlock();
      await t.pumpAndSettle();
      expect(node.prompts, hasLength(1));
    },
  );

  testWidgets(
    'screen lock delivers local follow-ups in order and releases after the last one',
    (t) async {
      final window = _DeliveryHost(t);
      final writer = _TestWriter();
      final node = _Node()
        ..commands = {'prompt', 'queue_message', 'get_queue', 'abort'}
        ..frame = _snapshot(status: 'running')
        ..imagePrompts = true;
      await _open(t, node, writer: writer, draft: '检查截图');
      _clipboard(
        t,
        () => [
          {'name': 'clip.png', 'bytes': base64Decode(_pixel)},
        ],
      );
      await _pasteImage(t, shortcut: true);
      final save = _icon('保存在本机，空闲后发送');
      await t.tap(save);
      await t.pumpAndSettle();
      await t.enterText(_input, '第二条');
      await t.pump();
      await t.tap(save);
      await t.pumpAndSettle();
      expect(writer.latest.followUps, hasLength(2));
      window.lock();
      await t.pump();
      node.emit('agent_settled', 8);
      await t.pump();
      await t.pump();
      final (caption, images) = node.imageRequests.single;
      expect(caption, '检查截图');
      expect(images.single['data'], _pixel);
      expect(node.prompts, isEmpty);
      expect(writer.latest.followUps.single.text, '第二条');
      expect(window.calls, ['start']);
      node.emit('agent_start', 9);
      node.emit('agent_settled', 10);
      await t.pump();
      await t.pump();
      expect(node.prompts, ['第二条']);
      expect(writer.latest.followUps, isEmpty);
      expect(window.calls, ['start', 'end']);
      node.frame = _snapshot(seq: 10);
      window.unlock();
      await t.pumpAndSettle();
      expect(node.imageRequests, hasLength(1));
      expect(node.prompts, ['第二条']);
    },
  );

  for (final expired in [false, true]) {
    testWidgets(
      'screen lock preserves a waiting follow-up (expired: $expired)',
      (t) async {
        final window = _DeliveryHost(t);
        final writer = _TestWriter();
        final node = _Node()
          ..commands = {'prompt', 'queue_message', 'get_queue', 'abort'}
          ..frame = _snapshot(status: 'running');
        await _open(t, node, writer: writer, draft: '检查');
        _picker('notes.md', '内容');
        await t.tap(_icon('添加附件'));
        await t.pumpAndSettle();
        await t.tap(find.text('选择文件'));
        await t.pumpAndSettle();
        await t.tap(_icon('保存在本机，空闲后发送'));
        await t.pumpAndSettle();
        await t.enterText(_input, '稍后再发');
        expect(writer.latest.followUps, hasLength(1));
        window.lock();
        await t.pump();
        expect(window.calls, ['start']);
        if (expired) {
          window.expire();
          await t.pump();
          expect(node.stream!.hasListener, isFalse);
        }
        node.frame = _snapshot(seq: 8);
        if (!expired) node.emit('agent_settled', 8);
        await t.pump(const Duration(seconds: 2));
        await t.pump();
        const followUp = '检查\n[附件：notes.md]\n内容';
        expect(node.prompts, expired ? isEmpty : [followUp]);
        expect(writer.latest.followUps, expired ? hasLength(1) : isEmpty);
        if (!expired) expect(window.calls, ['start', 'end']);
        window.unlock();
        await t.pumpAndSettle();
        expect(node.prompts, [followUp]);
        expect(writer.latest.followUps, isEmpty);
        expect(_editor(t).controller.text, '稍后再发');
      },
    );
  }

  testWidgets(
    'unlock refreshes a consumed node queue without replaying the accepted text',
    (t) async {
      final window = _DeliveryHost(t);
      final node = _Node()
        ..commands = {'prompt', 'queue_message', 'get_queue'}
        ..frame = _snapshot(status: 'running')
        ..exposeAcceptedQueue = true;
      await _open(t, node, draft: '交给节点');
      await t.pumpAndSettle();
      await t.tap(_icon('加入消息队列'));
      await t.pumpAndSettle();
      expect(find.text('后续消息'), findsOneWidget);
      window.lock();
      await t.pump();
      node.queueItems.clear();
      node.frame = _snapshot(seq: 9);
      window.unlock();
      await t.pumpAndSettle();
      expect(find.text('后续消息'), findsNothing);
      expect(node.queuedTexts, ['交给节点']);
      expect(node.prompts, isEmpty);
    },
  );

  testWidgets('locking during queue preflight hands text to the node once', (
    t,
  ) async {
    final window = _DeliveryHost(t);
    final node = _Node()
      ..commands = {'prompt', 'queue_message', 'get_queue', 'abort'}
      ..frame = _snapshot(status: 'running');
    final submission = await _open(t, node, draft: '排队');
    await t.pumpAndSettle();
    final preflight = node.pendingQueueRead = Completer<List<QueuedMessage>>();
    await t.tap(_icon('加入消息队列'));
    await t.pump();
    expect(node.queuedTexts, isEmpty);
    expect(window.calls, ['start']);
    window.lock();
    await t.pump();
    node.pendingQueueRead = null;
    preflight.complete([]);
    await t.pump();
    await t.pump();
    expect(node.queuedTexts, ['排队']);
    expect(window.calls, ['start', 'end']);
    expect(submission.draft, isEmpty);
    window.unlock();
    await t.pumpAndSettle();
    expect(node.queuedTexts, ['排队']);
    expect(node.prompts, isEmpty);
  });

  testWidgets(
    'locking during a priority withdrawal retains the handoff until sent',
    (t) async {
      final window = _DeliveryHost(t);
      final node = _Node()
        ..commands = {'prompt', 'get_queue', 'cancel_queued'}
        ..frame = _snapshot(status: 'running')
        ..queueItems = [_QueueItem('q1', '优先发送')]
        ..cancelRequest = Completer<void>();
      await _open(t, node);
      await t.pumpAndSettle();
      await t.tap(_icon('下一轮优先'));
      await t.pump();
      window.lock();
      await t.pump();
      expect(window.calls, ['start']);
      node.cancelRequest!.complete();
      await t.pump();
      expect(node.prompts, isEmpty);
      node.emit('agent_settled', 8);
      await t.pump();
      await t.pump();
      expect(window.calls, ['start', 'end']);
      expect(node.prompts, ['优先发送']);
      node.frame = _snapshot(seq: 8);
      window.unlock();
      await t.pumpAndSettle();
      expect(node.cancelledEntries, ['q1']);
      expect(node.prompts, ['优先发送']);
    },
  );

  testWidgets(
    'a confirmed running prompt can replay the missed reply without a second snapshot',
    (t) async {
      final window = _DeliveryHost(t);
      final node = _Node()..recovery.ownerEpoch = 'owner';
      await _open(t, node, draft: 'only once');
      await t.tap(_send);
      await t.pump();
      node.emit('agent_start', 8);
      await t.pump();
      window.lock();
      node.frame = _snapshot(seq: 10);
      window.unlock();
      await t.pump();
      expect(node.snapshotLimits, [80]);
      expect(node.afterSequences, [7, 8]);
      expect(find.text('正在补齐消息…'), findsOneWidget);
      node.emit('message_end', 9, {
        'message': {'role': 'assistant', 'content': '后台完成的回复'},
      });
      node.emit('agent_settled', 10);
      await t.pumpAndSettle();
      expect(find.text('后台完成的回复'), findsOneWidget);
      expect(node.prompts, ['only once']);
    },
  );

  testWidgets('a draft alone never starts background work on lock', (t) async {
    final window = _DeliveryHost(t);
    final node = _Node()..frame = _snapshot(status: 'running');
    await _open(t, node, draft: '草稿');
    window.lock();
    await t.pump();
    expect(window.calls, isEmpty);
    expect(node.stream!.hasListener, isFalse);
    window.unlock();
    await t.pumpAndSettle();
    expect(_editor(t).controller.text, '草稿');
    expect(node.prompts, isEmpty);
  });

  for (final saved in [true, false]) {
    testWidgets(
      'Local attachment queue publishes before clearing (saved: $saved)',
      (t) async {
        final node = _Node()
          ..commands = {'prompt', 'queue_message', 'get_queue', 'abort'}
          ..frame = _snapshot(status: 'running');
        final writer = _TestWriter()..succeeds = saved;
        final submission = await _open(t, node, writer: writer, draft: '检查');
        _picker('notes.md', '# 备注');
        await t.tap(_icon('添加附件'));
        await t.pumpAndSettle();
        await t.tap(find.text('选择文件'));
        await t.pumpAndSettle();
        expect(find.byType(WorkPanel), findsNothing);
        expect(_stop, findsNothing);
        await t.tap(_icon('保存在本机，空闲后发送'));
        await t.pumpAndSettle();
        expect(node.queuedTexts, isEmpty);
        expect(node.prompts, isEmpty);
        expect(submission.draft, saved ? '' : '检查');
        if (saved) {
          expect(writer.latest.followUps.single.files.single.name, 'notes.md');
          expect(find.textContaining('本机待发送'), findsOneWidget);
          await t.enterText(_input, '后来编辑');
        } else {
          expect(writer.latest.files.single.name, 'notes.md');
          expect(writer.latest.followUps, isEmpty);
        }
        node.emit('agent_settled', 8);
        await t.pumpAndSettle();
        expect(node.prompts, saved ? ['检查\n[附件：notes.md]\n# 备注'] : <String>[]);
        expect(writer.latest.followUps, isEmpty);
        expect(submission.draft, saved ? '后来编辑' : '检查');
      },
    );
  }

  testWidgets(
    'Recovered follow-up remains paused and restores the complete file',
    (t) async {
      final writer = _TestWriter();
      final file = await DraftAttachment.fromBytes(
        'file.md',
        utf8.encode('notes'),
      );
      writer.latest = DraftSnapshot(
        '现有草稿',
        followUps: [
          LocalFollowUp('检查', [file]),
        ],
      );
      final node = _Node();
      final submission = await _open(t, node, writer: writer, restore: true);
      await t.pumpAndSettle();
      expect(node.prompts, isEmpty);
      expect(find.textContaining('本机已暂停'), findsOneWidget);
      await t.tap(_icon('放回草稿'));
      await t.pumpAndSettle();
      expect(submission.draft, '现有草稿\n\n检查');
      expect(writer.latest.files.single.name, 'file.md');
      expect(writer.latest.followUps, isEmpty);
      expect(node.prompts, isEmpty);
    },
  );

  testWidgets('Missing echo requires confirmation before a manual resend', (
    t,
  ) async {
    final node = _Node()..promptFailure = _unknown;
    await _open(t, node, draft: '原文');
    await t.tap(_send);
    await t.pumpAndSettle();
    await t.pump(const Duration(seconds: 1));
    await t.pumpAndSettle();
    await t.tap(_send);
    await t.pumpAndSettle();
    expect(find.text('上次发送结果未确认'), findsOneWidget);
    await t.tap(find.text('返回核对'));
    await t.pumpAndSettle();
    expect(node.prompts, ['原文']);
  });

  for (final hasQueuedMessage in [false, true]) {
    testWidgets(
      'queue read failure during disconnect only shows known work ($hasQueuedMessage)',
      (t) async {
        const text = '已在节点排队';
        final node = _Node()
          ..commands = {'prompt', 'get_queue', 'cancel_queued'}
          ..frame = _snapshot(status: 'running')
          ..queueItems = [if (hasQueuedMessage) _QueueItem('q1', text)];
        await _open(t, node);
        await t.pumpAndSettle();
        final heading = find.text('后续消息');
        final reload = _icon('重新读取队列');
        final visible = hasQueuedMessage ? findsOneWidget : findsNothing;
        expect(heading, visible);

        final read = node.pendingQueueRead = Completer<List<QueuedMessage>>();
        node.frame = _snapshot(seq: 8, status: 'running');
        node.emit('agent_start', 8);
        await t.pump();
        node.stream!.addError(const NodeException('连接已断开'));
        await t.pump();
        expect(find.byType(WorkOfflineNotice), findsOneWidget);
        read.completeError(
          const TransportFailure(
            'The connection to the node failed.',
            LinkFailure.network,
          ),
        );
        await t.pump();
        expect(heading, visible);
        expect(reload, visible);
        expect(find.text('无法连接到节点。'), visible);
        if (hasQueuedMessage) {
          expect(find.text(text), findsOneWidget);
          expect(_enabled(t, _icon('移除')), isFalse);
        }

        node.pendingQueueRead = null;
        node.queueItems = [if (!hasQueuedMessage) _QueueItem('q2', text)];
        await t.tap(find.widgetWithText(TextButton, '重连'));
        await t.pumpAndSettle();
        expect(heading, hasQueuedMessage ? findsNothing : findsOneWidget);
        expect(reload, findsNothing);
        expect(node.queuedTexts, isEmpty);
        expect(node.cancelledEntries, isEmpty);
      },
    );
  }

  for (final width in [320.0, 420.0, 800.0]) {
    testWidgets('queue chevron stays at the end of the heading at $width', (
      t,
    ) async {
      _display(t, Size(width, 850), scale: width == 320 ? 1.5 : 1);
      final node = _Node()
        ..commands = {'prompt', 'get_queue', 'cancel_queued'}
        ..frame = _snapshot(status: 'running')
        ..queueItems = [_QueueItem('first', '一条很长的后续消息' * 20)];
      await _open(t, node);
      await t.pumpAndSettle();
      final heading = find.text('后续消息');
      final card = find
          .ancestor(of: heading, matching: find.byType(Card))
          .first;
      Finder arrow(IconData icon) =>
          find.descendant(of: card, matching: find.byIcon(icon));
      final down = arrow(LucideIcons300.chevronDown);
      final right = arrow(LucideIcons300.chevronRight);
      final edge = t.getCenter(_icon('移除')).dx;
      expect(t.getCenter(down).dx, closeTo(edge, 1));
      expect(t.getCenter(down).dy, closeTo(t.getCenter(heading).dy, 1));
      await t.tap(down);
      await t.pumpAndSettle();
      expect(_icon('移除'), findsNothing);
      expect(t.getCenter(right).dx, closeTo(edge, 1));
      expect(t.getCenter(right).dy, closeTo(t.getCenter(heading).dy, 1));
      await t.tap(heading);
      await t.pumpAndSettle();
      expect(t.getCenter(down).dx, closeTo(edge, 1));
      expect(_icon('移除'), findsOneWidget);
      expect(t.takeException(), isNull);
    });
  }

  testWidgets(
    'send now hands a follow-up to the running task before settlement',
    (t) async {
      final node = _Node()
        ..commands = {
          'prompt',
          'abort',
          'queue_message',
          'get_queue',
          'cancel_queued',
        }
        ..frame = _snapshot(status: 'running')
        ..queueItems = [_QueueItem('q1', '放回这一条'), _QueueItem('q2', '优先这一条')];
      final submission = await _open(t, node, draft: '原有草稿');
      await t.pumpAndSettle();
      expect(find.text('后续消息'), findsOneWidget);
      expect(
        t.getBottomLeft(find.text('后续消息')).dy,
        lessThan(t.getTopLeft(_input).dy),
      );

      await t.tap(_icon('放回草稿').first);
      await t.pumpAndSettle();
      expect(submission.draft, '原有草稿\n\n放回这一条');
      expect(_editor(t).controller.text, submission.draft);

      await t.tap(_icon('立即发送'));
      await t.pumpAndSettle();
      expect(node.cancelledEntries, ['q1', 'q2']);
      expect(node.queuedTexts, ['优先这一条']);
      expect(node.deliveryModes, ['steer']);
      expect(node.prompts, isEmpty);
      expect(find.text('已发送给当前任务，正在执行的工具可能会先完成。'), findsOneWidget);
      node.emit('agent_settled', 8);
      await t.pumpAndSettle();
      expect(node.queuedTexts, ['优先这一条']);
      expect(node.prompts, isEmpty);
      expect(submission.draft, '原有草稿\n\n放回这一条');
      expect(find.text('后续消息'), findsNothing);
    },
  );

  _Node runningWithQueue() => _Node()
    ..commands = {'prompt', 'get_queue', 'cancel_queued', 'queue_message'}
    ..frame = _snapshot(status: 'running')
    ..queueItems = [_QueueItem('q1', '更改方向')];

  testWidgets('settlement during recall keeps the message paused', (t) async {
    final node = runningWithQueue()..cancelRequest = Completer<void>();
    await _open(t, node);
    await t.pumpAndSettle();
    await t.tap(_icon('立即发送'));
    await t.pump();
    node.emit('agent_settled', 8);
    await t.pump();
    node.cancelRequest!.complete();
    await t.pumpAndSettle();
    expect(node.queuedTexts, isEmpty);
    expect(node.prompts, isEmpty);
    expect(find.text('更改方向 · 已暂停'), findsOneWidget);
  });

  testWidgets('rejected steer can be retried without a second recall', (
    t,
  ) async {
    final node = runningWithQueue()..acceptQueue = false;
    final submission = await _open(t, node, draft: '正在编辑');
    await t.pumpAndSettle();
    await t.tap(_icon('立即发送'));
    await t.pumpAndSettle();
    expect(find.text('更改方向 · 已暂停'), findsOneWidget);
    expect(submission.draft, '正在编辑');
    node
      ..acceptQueue = true
      ..exposeAcceptedQueue = true;
    await t.tap(_icon('立即发送'));
    await t.pumpAndSettle();
    expect(node.cancelledEntries, ['q1']);
    expect(node.deliveryModes, ['steer', 'steer']);
    expect(find.text('更改方向 · 已发送 · 等待处理'), findsOneWidget);
    expect(_icon('立即发送'), findsNothing);
  });

  for (final confirmed in [false, true]) {
    testWidgets(
      'uncertain steer checks the queue kind without replay ($confirmed)',
      (t) async {
        final node = runningWithQueue()..queueFailure = _unknown;
        final submission = await _open(t, node, draft: '另一个草稿');
        await t.pumpAndSettle();
        await t.tap(_icon('立即发送'));
        await t.pumpAndSettle();
        expect(find.text('更改方向 · 等待节点确认'), findsOneWidget);
        node.queueItems.add(
          _QueueItem('new', '更改方向', confirmed ? 'steer' : 'followUp'),
        );
        node.emit('queue_enqueued', 8);
        await t.pump(const Duration(seconds: 1));
        await t.pumpAndSettle();
        expect(submission.queueOutcomeUnknown, !confirmed);
        node.emit('agent_settled', 9);
        await t.pumpAndSettle();
        expect(node.deliveryModes, ['steer']);
        expect(node.prompts, isEmpty);
        expect(submission.draft, '另一个草稿');
        expect(
          find.text('更改方向 · 已暂停'),
          confirmed ? findsNothing : findsOneWidget,
        );
      },
    );
  }

  testWidgets('Send next spins on the selected row during dispatch', (t) async {
    const text = '优先这一条';
    final node = _Node()
      ..commands = {'prompt', 'get_queue', 'cancel_queued'}
      ..frame = _snapshot(status: 'running')
      ..queueItems = [_QueueItem('q1', text), _QueueItem('q2', '稍后发送')]
      ..cancelRequest = Completer<void>()
      ..promptRequest = Completer<void>();
    await _open(t, node);
    await t.pumpAndSettle();

    final sendNext = _icon('下一轮优先');
    final sending = _icon('正在发送');
    final spinner = find.descendant(
      of: sending,
      matching: find.byType(CircularProgressIndicator),
    );
    final buttonSize = t.getSize(sendNext.first);
    await t.tap(sendNext.first);
    await t.pump();
    expect(node.cancelledEntries, ['q1']);
    expect(spinner, findsOneWidget);
    expect(t.getSize(sending), buttonSize);
    expect(sendNext, findsOneWidget);
    expect(_enabled(t, sending), isFalse);

    node.cancelRequest!.complete();
    await t.pumpAndSettle();
    expect(sending, findsNothing);
    expect(find.text('$text · 下一轮优先'), findsOneWidget);
    expect(node.prompts, isEmpty);

    node.emit('agent_settled', 8);
    await t.pump();
    expect(node.prompts, [text]);
    await t.pump();
    expect(spinner, findsOneWidget);
    expect(t.getSize(sending), buttonSize);
    expect(_icon('立即发送'), findsOneWidget);

    node.promptRequest!.completeError(_unknown);
    await t.pumpAndSettle();
    expect(sending, findsNothing);
    expect(find.text('$text · 等待节点确认'), findsOneWidget);
    expect(_enabled(t, _icon('立即发送').first), isFalse);
  });

  testWidgets('a rejected priority follow-up remains available for retry', (
    t,
  ) async {
    final node = _Node()
      ..commands = {'prompt', 'get_queue', 'cancel_queued'}
      ..queueItems = [_QueueItem('q1', '重试这一条')]
      ..promptFailure = const NodeException('节点拒绝了会话操作。');
    await _open(t, node);
    await t.pumpAndSettle();
    await t.tap(_icon('立即发送'));
    await t.pumpAndSettle();
    expect(node.prompts, ['重试这一条']);
    expect(find.text('重试这一条 · 已暂停'), findsOneWidget);

    node.promptFailure = null;
    await t.tap(_icon('立即发送'));
    await t.pumpAndSettle();
    expect(node.cancelledEntries, ['q1']);
    expect(node.prompts, ['重试这一条', '重试这一条']);
    expect(find.text('后续消息'), findsNothing);
  });

  for (final accepted in [false, true]) {
    testWidgets(
      'uncertain queue submission checks new IDs (accepted: $accepted)',
      (t) async {
        const text = '排队的消息';
        final node = _Node()
          ..commands = {'prompt', 'abort', 'queue_message', 'get_queue'}
          ..frame = _snapshot(status: 'running')
          ..queueFailure = _unknown
          ..queueItems = [_QueueItem('old', text)];
        final submission = await _open(t, node, draft: text);
        await t.tap(_icon('加入消息队列'));
        await t.pumpAndSettle();
        if (accepted) node.queueItems.add(_QueueItem('new', text));
        await t.pump(const Duration(seconds: 1));
        await t.pumpAndSettle();
        expect(node.queuedTexts, [text]);
        expect(submission.draft, accepted ? '' : text);
        expect(submission.queueOutcomeUnknown, !accepted);
        if (!accepted) {
          node.emit('agent_settled', 8);
          await t.pumpAndSettle();
          expect(submission.queueOutcomeUnknown, isFalse);
          expect(_enabled(t, _send), isTrue);
          expect(submission.draft, text);
        }
        expect(find.byType(Dialog), findsNothing);
      },
    );
  }

  testWidgets(
    '066 selector sends its wire value and holds the reply lock after close',
    (t) async {
      final second = _dialog('second', 'confirm');
      final node = _Node()
        ..frame = _snapshot(
          status: 'awaiting_input',
          dialogs: [
            _dialog(
              'first',
              'selector',
              options: [
                {'title': '选第一项', 'name': 'wire-key'},
              ],
            ),
            second,
          ],
        )
        ..replyRequest = Completer<void>();
      await _open(t, node);
      final option = find.text('选第一项');
      await t.ensureVisible(option);
      await t.tap(option);
      await t.pump();
      final (id, value, cancelled) = node.replies.single;
      expect(id, 'first');
      expect(value, {
        'kind': 'selector',
        'values': ['wire-key'],
      });
      expect(cancelled, isFalse);
      node.emit('ui_dialog_closed', 8, {'requestId': 'first'});
      await t.pumpAndSettle();
      final confirm = find.widgetWithText(OutlinedButton, '确认');
      expect(t.widget<OutlinedButton>(confirm).onPressed, isNull);
      await t.tap(confirm, warnIfMissed: false);
      expect(node.replies, hasLength(1));
      node.frame = _snapshot(
        seq: 8,
        status: 'awaiting_input',
        dialogs: [second],
      );
      node.replyRequest!.complete();
      await t.pumpAndSettle();
      expect(t.widget<OutlinedButton>(confirm).onPressed, isNotNull);
    },
  );

  testWidgets(
    '067 negative confirmation and explicit cancellation stay distinct',
    (t) async {
      final node = _Node()
        ..frame = _snapshot(
          status: 'awaiting_input',
          dialogs: [_dialog('approval', 'confirm')],
        );
      await _open(t, node, draft: '暂缓发送');
      expect(find.byTooltip('等待回答'), findsOneWidget);
      expect(_stop, findsNothing);
      expect(_enabled(t, _send), isFalse);
      expect(_editor(t).controller.text, '暂缓发送');
      node.frame = _snapshot(
        seq: 8,
        status: 'awaiting_input',
        dialogs: [_dialog('desktop', 'unsupported')],
      );
      await t.tap(find.text('拒绝'));
      await t.pumpAndSettle();
      expect(find.text('请在电脑上处理此请求。'), findsOneWidget);
      expect(find.text('确认'), findsNothing);
      node.frame = _snapshot(seq: 9);
      await t.tap(find.text('取消请求'));
      await t.pumpAndSettle();
      expect(node.replies, [
        ('approval', false, false),
        ('desktop', null, true),
      ]);
    },
  );

  testWidgets(
    '068 editor preserves a multiline reply and checks reply capability',
    (t) async {
      final node = _Node()
        ..canReply = false
        ..frame = _snapshot(
          status: 'awaiting_input',
          dialogs: [_dialog('editor', 'editor')],
        );
      await _open(t, node);
      final answer = find.widgetWithText(TextField, '回答');
      expect(t.widget<TextField>(answer).enabled, isFalse);
      node.canReply = true;
      await t.tap(_icon('重新同步'));
      await t.pumpAndSettle();
      expect(t.widget<TextField>(answer).enabled, isTrue);
      expect(find.text('提交回答'), findsNothing);
      const reply = '保留第一行\n也保留第二行';
      await t.enterText(answer, reply);
      await t.pump();
      final submit = find.text('提交回答');
      await t.ensureVisible(submit);
      node.frame = _snapshot(seq: 8);
      await t.tap(submit);
      await t.pumpAndSettle();
      final (id, value, cancelled) = node.replies.single;
      expect(id, 'editor');
      expect(value, {
        'kind': 'input',
        'text': reply,
        'value': reply,
        'values': [reply],
      });
      expect(cancelled, isFalse);
      expect(answer, findsNothing);
    },
  );
}

const _pixel =
    'iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEElEQVR4nGMwXvUOjhiQOQC0ug5ZNh9CuQAAAABJRU5ErkJggg==';

Future<void> _pasteImage(WidgetTester t, {bool shortcut = false}) async {
  if (shortcut) {
    await t.showKeyboard(_input);
  } else {
    await t.longPress(_input);
    await t.pumpAndSettle();
  }
  await t.runAsync(() async {
    if (shortcut) {
      await _pasteShortcut(t);
    } else {
      final paste = find.text('粘贴');
      expect(paste, findsOneWidget);
      expect(
        find.ancestor(of: paste, matching: find.byType(TextSelectionToolbar)),
        findsOneWidget,
      );
      expect(find.byType(AdaptiveTextSelectionToolbar), findsNothing);
      await t.tap(paste);
    }
    await t.pumpAndSettle();
    // The image descriptor completes outside widget-test fake time.
    for (
      var attempt = 0;
      attempt < 40 && find.text('clip.png').evaluate().isEmpty;
      attempt++
    ) {
      await Future<void>.delayed(const Duration(milliseconds: 10));
      await t.pump();
    }
  });
}

Future<void> _pasteShortcut(WidgetTester t) async {
  await t.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
  await t.sendKeyEvent(LogicalKeyboardKey.keyV);
  await t.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
}

_FilePicker _picker([String? name, String? content]) {
  final previous = FileSelectorPlatform.instance;
  final picker = _FilePicker([
    if (name != null)
      XFile.fromData(Uint8List.fromList(utf8.encode(content!)), path: name),
  ]);
  FileSelectorPlatform.instance = picker;
  addTearDown(() => FileSelectorPlatform.instance = previous);
  return picker;
}

class _FilePicker extends FileSelectorPlatform {
  _FilePicker(this.files);

  final List<XFile> files;
  int openCount = 0;

  @override
  Future<List<XFile>> openFiles({
    List<XTypeGroup>? acceptedTypeGroups,
    String? initialDirectory,
    String? confirmButtonText,
  }) async {
    openCount += 1;
    return files;
  }
}

void _clipboard(WidgetTester t, List<Json> Function() read) {
  const channel = MethodChannel('rpi_work/clipboard_attachments');
  final messenger = t.binding.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(channel, (call) async {
    expect(call.method, 'read');
    return read();
  });
  addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
}

EditableText _editor(WidgetTester t) => t.widget<EditableText>(
  find.descendant(of: _input, matching: find.byType(EditableText)),
);

bool _enabled(WidgetTester t, Finder button) =>
    t.widget<IconButton>(button).onPressed != null;

void _display(WidgetTester t, Size size, {required double scale}) {
  t.view.devicePixelRatio = 1;
  t.view.physicalSize = size;
  t.platformDispatcher.textScaleFactorTestValue = scale;
  addTearDown(t.view.resetDevicePixelRatio);
  addTearDown(t.view.resetPhysicalSize);
  addTearDown(t.view.resetViewInsets);
  addTearDown(t.platformDispatcher.clearTextScaleFactorTestValue);
}

class _DeliveryHost {
  _DeliveryHost(this.t) {
    const channel = MethodChannel('rpi_work/follow_up_delivery');
    final messenger = t.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call.method);
      if (call.method == 'start') {
        token = call.arguments as int;
        await _done.future;
      } else {
        expect(call.arguments, token);
        expire();
      }
      return null;
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(channel, null);
      if (t.binding.lifecycleState == AppLifecycleState.paused) unlock();
    });
  }

  final WidgetTester t;
  final calls = <String>[];
  final _done = Completer<void>();
  int? token;

  void expire() => _done.complete();
  void lock() {
    t.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    t.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    t.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
  }

  void unlock() {
    t.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    t.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    t.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
  }
}

class _TestWriter implements DraftWriter {
  DraftSnapshot latest = DraftSnapshot('');
  bool succeeds = true;
  @override
  Future<bool> flush() async => succeeds;
  @override
  Future<DraftSnapshot> restore() async => latest;
  @override
  void update(DraftSnapshot next) => latest = next;
}

Future<SessionSubmission> _open(
  WidgetTester t,
  _Node node, {
  String draft = '',
  Widget? drawer,
  ValueNotifier<bool>? aggregateTools,
  DraftWriter? writer,
  bool restore = false,
}) async {
  final submission = SessionSubmission(writer: writer)..changeDraft(draft);
  if (restore) {
    await submission.restoreDraft(onError: () => fail('Restore failed'));
  }
  addTearDown(() async {
    await t.pumpWidget(const SizedBox.shrink());
    await node.stream?.close();
    submission.dispose();
  });
  await t.pumpWidget(
    MaterialApp(
      locale: const Locale('zh', 'CN'),
      supportedLocales: const [Locale('zh', 'CN')],
      // Match the app's framework Material widgets and localizations.
      // ignore: deprecated_member_use
      localizationsDelegates: GlobalMaterialLocalizations.delegates,
      theme: workTheme(Brightness.light),
      home: ValueListenableBuilder(
        valueListenable: aggregateTools ?? const AlwaysStoppedAnimation(true),
        builder: (context, aggregate, _) => ConversationScreen(
          node: node,
          session: node.summary,
          submission: submission,
          close: () {},
          drawer: drawer,
          aggregateTools: aggregate,
          authorizationLost: () => fail('Unexpected authorization loss'),
        ),
      ),
    ),
  );
  await t.pump();
  return submission;
}

SessionSnapshot _snapshot({
  int seq = 7,
  String status = 'idle',
  List<Json> messages = const [],
  List<Json> dialogs = const [],
  bool hasMore = false,
  Json? latestSettlement,
}) => SessionSnapshot(
  sessionId: 'conversation',
  status: status,
  lastSeq: seq,
  messages: messages,
  events: const [],
  pendingDialogs: dialogs,
  hasMore: hasMore,
  latestSettlement: latestSettlement,
);

Json _toolResult(String id, String tool, {bool failed = false}) => {
  'role': 'toolResult',
  'toolCallId': id,
  'toolName': tool,
  'content': '工具输出 $id',
  'isError': failed,
};

Json _dialog(String id, String method, {List<Json>? options}) => {
  'requestId': id,
  'ui': {'method': method, 'title': '请求 $id', 'options': ?options},
};

class _QueueItem extends Fake implements QueuedMessage {
  _QueueItem(this.entryId, this.text, [this.queue = 'followUp']);

  @override
  final String queue;

  @override
  final String entryId;
  @override
  final String text;
  @override
  bool get isPending => true;
  @override
  bool get isUserMessage => true;
  @override
  bool get canEdit => true;
  @override
  String get editableText => text;
}

class _RuntimeModel extends Fake implements RuntimeModel {
  @override
  int? get contextWindow => null;
  _RuntimeModel(this.provider, this.name);

  @override
  final String provider;
  @override
  final String name;
  @override
  String get id => 'shared';
}

class _RuntimeSummary extends Fake implements RuntimeSummary {
  _RuntimeSummary(this.model, this.thinkingLevel, this.busy);

  final RuntimeModel model;
  @override
  final String thinkingLevel;
  @override
  final bool busy;
  @override
  String get modelId => model.id;
  @override
  String get provider => model.provider;
  @override
  Json get stats => const {};
  @override
  Json get context => const {};
}

class _RuntimeConfiguration extends Fake implements RuntimeConfiguration {
  _RuntimeConfiguration(this.commands);

  @override
  final Set<String> commands;
  @override
  String get protocol => 'rpi';
}

class _Node extends Fake implements WorkNode {
  @override
  Future<List<AgentBackend>> agentBackends() async => const [
    AgentBackend.rpi,
    AgentBackend('pi', 'Pi', true),
  ];

  @override
  bool get keepsHistory => false;

  @override
  final origin = Uri.parse('https://workstation.example:13031');

  @override
  final nodeId = 'workstation-fixture';

  StreamController<WireEvent>? stream;
  Completer<void>? nextStreamCleanup;
  final afterSequences = <int>[];
  Future<Duration?>? timing;
  final timingRequests = <String>[];
  @override
  Future<Duration?> runTiming(String id, String entry) async {
    timingRequests.add(entry);
    return timing;
  }

  final snapshotLimits = <int?>[];
  final prompts = <String>[];
  final imageRequests = <(String, List<Json>)>[];
  final replies = <(String, Object?, bool)>[];
  int aborts = 0;
  Completer<SessionSummary>? pendingSummary;
  Completer<SessionAccess>? pendingAccess;
  int? summarySeq;
  Set<String> commands = {'prompt', 'abort'};
  bool canReply = true;
  bool imagePrompts = false;
  bool autoSubscribe = true;
  void Function()? subscribe;
  SessionSnapshot frame = _snapshot();
  Completer<SessionSnapshot>? snapshotRequest;
  Completer<void>? promptRequest;
  Completer<void>? cancelRequest;
  Completer<void>? abortRequest;
  Completer<void>? replyRequest;
  NodeException? promptFailure;
  NodeException? queueFailure;
  List<QueuedMessage> queueItems = [];
  bool exposeAcceptedQueue = false;
  bool acceptQueue = true;
  final queuedTexts = <String>[];
  final deliveryModes = <String>[];
  final cancelledEntries = <String>[];
  final availableModels = [
    _RuntimeModel('provider-a', '第一个模型'),
    _RuntimeModel('provider-b', '第二个模型'),
  ];
  late RuntimeModel selectedModel = availableModels.first;
  String selectedLevel = 'low';
  bool acceptModel = true;
  final configWrites = <String>[];

  @override
  Future<RuntimeConfiguration> runtimeConfiguration(String id) async =>
      _RuntimeConfiguration(commands);

  @override
  Future<RuntimeSummary> runtimeSummary(String id) async => _RuntimeSummary(
    selectedModel,
    selectedLevel,
    frame.status == 'running' && configWrites.isEmpty,
  );

  @override
  Future<List<RuntimeModel>> runtimeModels(String id) async => availableModels;

  @override
  Future<List<String>> runtimeThinkingLevels(String id) async => [
    'low',
    'high',
  ];

  @override
  Future<void> setRuntimeModel(
    String id,
    RuntimeModel model, {
    bool rememberDefault = false,
  }) async {
    expect(rememberDefault, isTrue);
    configWrites.add('${model.provider}/${model.id}');
    if (acceptModel) selectedModel = model;
  }

  @override
  Future<void> setRuntimeThinking(
    String id,
    String level, {
    bool rememberDefault = false,
  }) async {
    expect(rememberDefault, isTrue);
    configWrites.add(level);
    selectedLevel = level;
  }

  Completer<List<QueuedMessage>>? pendingQueueRead;
  @override
  Future<List<QueuedMessage>> getQueue(String id) async =>
      pendingQueueRead?.future ?? List.of(queueItems);

  @override
  Future<QueueCancellation> cancelQueued(String id, String entryId) async {
    cancelledEntries.add(entryId);
    if (cancelRequest case final request?) await request.future;
    queueItems.removeWhere((item) => item.entryId == entryId);
    return QueueCancellation.cancelled;
  }

  @override
  Future<bool> enqueueMessage(
    String id,
    String text, {
    String deliverAs = 'followUp',
  }) async {
    queuedTexts.add(text);
    deliveryModes.add(deliverAs);
    if (queueFailure case final error?) throw error;
    if (!acceptQueue) return false;
    if (exposeAcceptedQueue) {
      queueItems.add(
        _QueueItem('queued-${queuedTexts.length}', text, deliverAs),
      );
    }
    return true;
  }

  SessionSummary get summary => SessionSummary(
    id: frame.sessionId,
    title: '会话标题',
    status: frame.status!,
    updatedAt: 0,
    lastSeq: summarySeq ?? frame.lastSeq,
    pinned: false,
    archived: false,
  );

  @override
  Future<SessionSummary> openSession(String id) async => summary;

  @override
  Future<SessionSummary> getSession(String id) async =>
      pendingSummary?.future ?? summary;

  @override
  Future<SessionAccess> access(String id) async =>
      pendingAccess?.future ??
      SessionAccess(
        commands: commands,
        snapshotLimit: true,
        dialogReply: canReply,
        imagePrompts: imagePrompts,
      );

  @override
  Future<SessionSnapshot> snapshot(String id, {int? limit}) async {
    snapshotLimits.add(limit);
    return snapshotRequest?.future ?? frame;
  }

  @override
  Stream<WireEvent> events(
    String id, {
    required int afterSeq,
    void Function()? onSubscribed,
  }) {
    afterSequences.add(afterSeq);
    subscribe = onSubscribed;
    final cleanup = nextStreamCleanup;
    nextStreamCleanup = null;
    final controller = StreamController<WireEvent>(
      onListen: () {
        if (autoSubscribe && onSubscribed != null) {
          scheduleMicrotask(onSubscribed);
        }
      },
      onCancel: () => cleanup?.future ?? Future<void>.value(),
    );
    stream = controller;
    return controller.stream;
  }

  void emit(String type, int seq, [Json data = const {}]) =>
      stream!.add(WireEvent(type: type, seq: seq, data: data));

  @override
  Future<void> prompt(String id, String text) async {
    prompts.add(text);
    await promptRequest?.future;
    if (promptFailure case final error?) throw error;
  }

  @override
  Future<void> promptWithImages(
    String id,
    String text,
    List<Json> images,
  ) async {
    imageRequests.add((text, images));
    await promptRequest?.future;
    if (promptFailure case final error?) throw error;
  }

  @override
  Future<void> abort(String id) async {
    aborts++;
    await abortRequest?.future;
  }

  @override
  Future<void> respondToDialog(
    String id,
    String requestId, {
    Object? value,
    bool cancelled = false,
  }) async {
    replies.add((requestId, value, cancelled));
    await replyRequest?.future;
  }
}

class _GoalNode extends _Node {
  _GoalNode() {
    commands = {
      'get_session_branch',
      'execute_command',
      'get_queue',
      'cancel_queued',
      'queue_message',
      'prompt',
      'abort',
    };
    frame = _snapshot(status: 'running');
    queueItems = [_QueueItem('q', '还要改这个')];
  }
  SessionGoal? goal = const SessionGoal(
    id: 'goal-1',
    title: '优化手机布局',
    status: GoalStatus.active,
    activeMs: 874000,
  );
  bool supported = true;
  bool failRead = false;
  int reads = 0;
  final changes = <GoalAction>[];
  Completer<void>? writeGate;
  @override
  Future<bool> hasGoalCommand(String id) async => supported;
  @override
  Future<SessionGoal?> sessionGoal(String id) async {
    reads++;
    if (failRead) throw const NodeException('Goal read failed');
    return goal;
  }

  @override
  Future<SessionGoal?> changeGoal(
    String id,
    SessionGoal expected,
    GoalAction action, {
    required bool Function() isCurrent,
    String? title,
    String? notes,
  }) async {
    await writeGate?.future;
    if (!isCurrent()) throw const NodeException('stale');
    changes.add(action);
    return goal = action == GoalAction.clear
        ? null
        : SessionGoal(
            id: expected.id,
            title: title ?? expected.title,
            notes: notes ?? expected.notes,
            status: action == GoalAction.pause
                ? GoalStatus.paused
                : GoalStatus.active,
          );
  }
}
