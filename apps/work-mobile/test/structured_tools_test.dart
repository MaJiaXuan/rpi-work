import 'dart:convert';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_language.dart';

Transcript _snapshot(List<Json> messages) => Transcript.fromSnapshot(
  SessionSnapshot(
    sessionId: 'structured-tools',
    status: 'ready',
    lastSeq: 4,
    messages: messages,
    events: const [],
    pendingDialogs: const [],
    hasMore: false,
  ),
);

Json _call(String name, Object args) => {
  'role': 'assistant',
  'content': [
    {'type': 'toolCall', 'id': name, 'name': name, 'arguments': args},
  ],
};

Json _result(String name, Object content, {Json? details}) => {
  'role': 'toolResult',
  'toolCallId': name,
  'toolName': name,
  'content': content,
  'details': ?details,
};

Future<void> _show(WidgetTester tester, ChatMessage message) =>
    tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Align(
            alignment: Alignment.topLeft,
            child: SizedBox(
              width: 320,
              child: SingleChildScrollView(
                child: Builder(
                  builder: (context) =>
                      structuredToolDetails(message, Theme.of(context))!,
                ),
              ),
            ),
          ),
        ),
      ),
    );

void main() {
  testWidgets('a projected tool still follows the current language', (
    tester,
  ) async {
    final message = _snapshot([
      _call('bash', {'command': 'echo ok'}),
      _result('bash', 'ok'),
    ]).messages.last;
    expect(structuredToolSummary(message), '命令 · echo ok');
    for (final language in [WorkLanguage.english, WorkLanguage.chinese]) {
      await tester.pumpWidget(
        WorkLanguageScope(
          language: language,
          select: (_) async => true,
          child: Directionality(
            textDirection: TextDirection.ltr,
            child: Builder(
              builder: (context) =>
                  Text(structuredToolSummary(message, context: context)!),
            ),
          ),
        ),
      );
      expect(
        find.text(
          language == WorkLanguage.english
              ? 'Command · echo ok'
              : '命令 · echo ok',
        ),
        findsOneWidget,
      );
    }
  });

  test('command previews preserve rune and line boundaries', () {
    final prefix = '𠀀' * 120;
    for (final (command, label) in [
      ('  $prefix\r\n', prefix),
      ('${prefix}x', '$prefix…'),
      ('echo  \r\nnext', 'echo  …'),
      ('echo\rnext', 'echo…'),
    ]) {
      final message = _snapshot([
        _call('bash', {'command': command}),
        _result('bash', 'ok'),
      ]).messages.last;
      expect(structuredToolSummary(message), '命令 · $label');
    }
  });

  test('tool projections follow progress, corrections and failures', () {
    final transcript = _snapshot([]);
    void update(String type, String result, {bool failed = false}) {
      transcript.apply(
        WireEvent(
          type: 'tool_execution_$type',
          data: {
            'toolCallId': 'x',
            'toolName': 'todo',
            'result': result,
            'isError': failed,
          },
        ),
      );
    }

    update('start', '');
    expect(structuredToolSummary(transcript.messages.single), '任务进度');
    update('update', '1/2 completed');
    final prior = transcript.messages.single;
    expect(isTodoUpdate(prior), isTrue);
    expect(structuredToolSummary(prior), '任务进度 · 1/2 项已完成');
    update('end', '2/2 completed');
    expect(
      structuredToolSummary(transcript.messages.single),
      '任务进度 · 2/2 项已完成',
    );
    expect(structuredToolSummary(prior), '任务进度 · 1/2 项已完成');
    update('end', '2/2 completed', failed: true);
    expect(isTodoUpdate(transcript.messages.single), isFalse);
    expect(structuredToolSummary(transcript.messages.single), isNull);
  });

  testWidgets(
    'consecutive todo cards expose prior tool-only assistant updates',
    (tester) async {
      Json call(String id) => {
        'role': 'assistant',
        'content': [
          {'type': 'toolCall', 'id': id, 'name': 'functions.todo'},
        ],
      };
      Json result(String id, String text) => {
        ..._result('functions.todo', text),
        'toolCallId': id,
      };
      final transcript = _snapshot([
        call('a'),
        result('a', '0/1 completed\n[•] #0: Previous update'),
        call('b'),
        result('b', '1/1 completed\n[✓] #0: Latest update'),
      ]);
      final row = transcript.displayRows.single;
      expect(row.previousTodoUpdates.single.id, 'a');
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ChatMessageTile(
              message: row.message,
              earlierTodoUpdates: row.previousTodoUpdates,
            ),
          ),
        ),
      );
      await tester.tap(find.text('todo'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('先前 1 次更新'));
      await tester.pumpAndSettle();
      await tester.tap(find.textContaining('第 1 次'));
      await tester.pumpAndSettle();
      expect(find.text('Previous update'), findsOneWidget);
      expect(find.text('Latest update'), findsOneWidget);
    },
  );

  testWidgets('todo preserves aggregate progress and the returned scope', (
    tester,
  ) async {
    const name = 'functions.todo';
    final transcript = _snapshot([
      _call(name, {'action': 'list'}),
      _result(
        name,
        const [
          {'type': 'text', 'text': '2/3 completed'},
          {'type': 'text', 'text': '[•] #2: Verify remaining task'},
          {'type': 'reasoning', 'text': '[✓] #4: Hidden reasoning'},
        ],
        details: const {
          'todos': [
            {'text': 'First filtered task', 'status': 'completed'},
            {'text': 'Second filtered task', 'status': 'completed'},
            {'text': 'Verify remaining task', 'status': 'in_progress'},
          ],
          'private': 'Do not show metadata',
        },
      ),
    ]);
    final message = transcript.messages.last;
    expect(isTodoUpdate(message), isTrue);
    expect(structuredToolSummary(message), contains('2/3'));
    await _show(tester, message);
    expect(find.text('显示 1 项，共 3 项'), findsOneWidget);
    expect(find.text('Verify remaining task'), findsOneWidget);
    expect(find.text('First filtered task'), findsNothing);
    expect(find.text('Hidden reasoning'), findsNothing);
    expect(find.text('Do not show metadata'), findsNothing);
    expect(
      tester
          .widget<LinearProgressIndicator>(find.byType(LinearProgressIndicator))
          .value,
      closeTo(2 / 3, 0.001),
    );
  });

  testWidgets('ask matches by stable ID and unique text', (tester) async {
    const name = 'ask_user';
    final transcript = _snapshot([
      _call(
        name,
        jsonEncode({
          'questions': [
            {'id': 'region', 'question': 'Where should it run?'},
            {'id': 'tier', 'question': 'Which tier?'},
            {'id': 'checks', 'question': 'Which checks?'},
          ],
        }),
      ),
      _result(
        name,
        const [
          {'type': 'text', 'text': 'Native summary'},
        ],
        details: const {
          'answers': [
            {
              'values': ['Orphan answer'],
            },
            {
              'id': 'tier',
              'values': ['Premium'],
            },
            {'question': 'Where should it run?', 'text': 'West'},
          ],
        },
      ),
    ]);
    await _show(tester, transcript.messages.last);
    double y(String text) => tester.getTopLeft(find.text(text)).dy;
    expect(y('West'), greaterThan(y('Where should it run?')));
    expect(y('West'), lessThan(y('Which tier?')));
    expect(y('Premium'), greaterThan(y('Which tier?')));
    expect(y('Premium'), lessThan(y('Which checks?')));
    expect(find.text('Orphan answer'), findsNothing);
    expect(find.byType(TextField), findsNothing);
  });

  testWidgets('ask leaves ambiguous question text unassigned', (tester) async {
    const name = 'ask';
    final transcript = _snapshot([
      _call(name, const {
        'questions': [
          {'question': 'Same prompt?'},
          {'question': 'Same prompt?'},
        ],
      }),
      _result(
        name,
        jsonEncode({
          'answers': [
            {'question': 'Same prompt?', 'text': 'Ambiguous answer'},
          ],
        }),
      ),
    ]);
    await _show(tester, transcript.messages.last);
    expect(find.text('未记录可匹配的回答'), findsOneWidget);
    expect(find.text('Ambiguous answer'), findsNothing);
  });

  testWidgets('delegation handles pending, wrapped reports, and failure', (
    tester,
  ) async {
    final transcript = _snapshot([]);
    const args = {'task': 'Review parser', 'role': 'reviewer'};
    transcript.apply(
      const WireEvent(
        type: 'tool_execution_start',
        seq: 5,
        data: {'toolCallId': 'a', 'toolName': 'delegate_task', 'args': args},
      ),
    );
    await _show(tester, transcript.messages.last);
    expect(find.text('角色 · reviewer'), findsOneWidget);
    expect(find.text('等待子代理报告'), findsOneWidget);

    const report = '    indented code\n\n**Parser checked**\n';
    transcript.apply(
      WireEvent(
        type: 'tool_execution_end',
        seq: 6,
        data: {
          'toolCallId': 'a',
          'result': {
            'content': [
              {
                'type': 'text',
                'text': jsonEncode({
                  'kind': 'rpi-delegation',
                  'status': 'completed',
                  'report': report,
                  'turnLimited': true,
                  'childId': 'opaque-id',
                }),
              },
            ],
          },
        },
      ),
    );
    await _show(tester, transcript.messages.last);
    expect(find.text('子代理状态 · 已完成'), findsOneWidget);
    expect(find.text('已达到轮次上限'), findsOneWidget);
    expect(tester.widget<MarkdownBody>(find.byType(MarkdownBody)).data, report);
    expect(find.textContaining('opaque-id'), findsNothing);

    transcript.apply(
      const WireEvent(
        type: 'tool_execution_start',
        seq: 7,
        data: {'toolCallId': 'b', 'toolName': 'delegate_task', 'args': args},
      ),
    );
    transcript.apply(
      const WireEvent(
        type: 'tool_execution_end',
        seq: 8,
        data: {
          'toolCallId': 'b',
          'isError': true,
          'result': {
            'content': [
              {'type': 'text', 'text': 'Worker timed out'},
            ],
          },
        },
      ),
    );
    await _show(tester, transcript.messages.last);
    expect(find.text('委派失败'), findsOneWidget);
    expect(find.text('Worker timed out'), findsOneWidget);
  });

  testWidgets('shell expands a wrapped preview and copies the exact command', (
    tester,
  ) async {
    const name = 'bash';
    final command =
        '  printf "%s\\n" ${List.filled(35, 'argument').join(' ')}\n  ';
    final transcript = _snapshot([
      _call(name, {'command': command, 'private': 'Unrelated shell metadata'}),
      _result(name, 'done'),
    ]);
    String? copied;
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') {
        copied = (call.arguments as Map)['text'] as String;
      }
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await _show(tester, transcript.messages.last);
    expect(tester.widget<Text>(find.text(command)).maxLines, 4);
    expect(find.text('Unrelated shell metadata'), findsNothing);
    await tester.tap(find.byTooltip('复制命令'));
    await tester.pump();
    expect(copied, command);
    await tester.tap(find.text('显示完整命令'));
    await tester.pump();
    final expanded = find.byWidgetPredicate(
      (widget) => widget is SelectableText && widget.data == command,
    );
    expect(expanded, findsOneWidget);
    await tester.tap(find.text('收起命令'));
    await tester.pump();
    expect(tester.widget<Text>(find.text(command)).maxLines, 4);
  });
}
