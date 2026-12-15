// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';

import 'content_actions_test.dart' show showContent;

Transcript _history(
  List<Json> messages, {
  String status = 'idle',
  List<WireEvent> events = const [],
}) => Transcript.fromSnapshot(
  SessionSnapshot(
    sessionId: 's',
    status: status,
    lastSeq: events.length,
    messages: messages,
    events: events,
    pendingDialogs: const [],
    hasMore: false,
  ),
);

const _start = 'Work on the active goal until it is complete.';
const _resume =
    'The user explicitly resumed the paused goal. Continue working toward it.';
const _auto =
    'Continue the active goal until it is complete. This is automatic continuation #3; the full objective persists across turns.';
String _prompt(String heading) =>
    '$heading\n\nHeader\n\n<goal_objective>\nBuild A &amp; B &lt;now&gt;\n</goal_objective>\n\n<goal_id>\ninternal-guard\n</goal_id>\nGuard text\n\nGoal-mode rules:\nPrivate instructions';
Json _goal(
  String id,
  Json details, {
  Object content = 'Private instructions',
}) => {
  'entryId': id,
  'role': 'custom',
  'content': content,
  'data': {'customType': 'goal', 'display': true, 'details': details},
};
WireEvent _frame(
  int seq,
  Json message, {
  String type = 'message_end',
  String? id,
}) => WireEvent(
  type: type,
  seq: seq,
  data: {'message': message, 'messageId': ?id},
);
Future<void> _show(WidgetTester t, Transcript tr) => showContent(
  t,
  ListView(
    children: [
      for (final row in tr.displayRows) ChatMessageTile(message: row.message),
    ],
  ),
);

void main() {
  test(
    'Goal notices do not leak hidden text, notes, guards, or instructions',
    () {
      final tr = _history([
        {
          'role': 'custom',
          'content': 'hidden',
          'data': {'customType': 'goal', 'display': false},
        },
        {
          'role': 'custom',
          'content': 'hidden',
          'data': {'customType': 'goal-state', 'display': true},
        },
        {
          'role': 'custom',
          'content': 'hidden',
          'data': {'customType': 'goal'},
        },
        _goal('a', {'iteration': 1, 'title': 'First', 'notes': 'private'}),
        _goal('b', {
          'iteration': 0,
          'goalId': 'guard',
        }, content: _prompt(_resume)),
        _goal(
          'c',
          {'status': 'paused', 'iteration': 2},
          content: [
            {'type': 'text', 'text': 'Paused'},
            {'type': 'text', 'redacted': true, 'text': 'redacted'},
            {'type': 'text', 'truncated': true, 'text': 'truncated'},
            {'type': 'thinking', 'text': 'private'},
          ],
        ),
        _goal('empty', {'status': 'active'}, content: ' '),
        _goal('damaged', {}, content: '<goal_id>\nprivate'),
      ]);
      expect(tr.messages.map((m) => m.text), [
        'First',
        'Build A & B <now>',
        'Paused',
      ]);
      expect(tr.messages.map((m) => m.startsTurn), [true, true, false]);
      expect(tr.hasUserMessages, isFalse);
      expect(
        tr.matchingUserPrompts(ChatMessage.pendingPrompt('First')),
        isEmpty,
      );
      expect(tr.latestPreview, isEmpty);
      expect(tr.justCompletedReply, isNull);
    },
  );
  test('legacy generated prompts need both a known heading and a complete single text block', () {
    final prompt = _prompt(_start);
    final tr = _history([
      {'role': 'user', 'content': prompt},
      {
        'kind': 'user',
        'content': [
          {'type': 'text', 'text': _prompt(_resume)},
        ],
      },
      {'role': 'user', 'content': '$_start\n\nMy instructions'},
      {'role': 'user', 'content': _prompt('An example')},
      {
        'role': 'user',
        'content': [
          {'type': 'text', 'text': prompt},
          {'type': 'image', 'data': 'fixture'},
        ],
      },
    ]);
    expect(tr.messages.map((m) => m.role), [
      'goal',
      'goal',
      'user',
      'user',
      'user',
    ]);
    expect(tr.messages.first.text, 'Build A & B <now>');
    expect(tr.messages[2].text, contains('My instructions'));
  });
  test('history and live frames reuse the same host entry without merging unrelated roles', () {
    final entry = _goal('goal', {'iteration': 1, 'title': 'First'});
    final raw = Json.of(entry)..remove('entryId');
    final events = [
      _frame(1, raw, id: 'goal', type: 'message_start'),
      _frame(2, raw, id: 'goal'),
    ];
    for (final saved in [
      <Json>[],
      [entry],
    ]) {
      final tr = _history(saved, events: events);
      expect(tr.messages.single.id, 'goal');
      expect(tr.messages.single.text, 'First');
      tr.apply(
        _frame(3, {'role': 'user', 'entryId': 'goal', 'content': 'Human'}),
      );
      expect(tr.messages, hasLength(2));
      expect(tr.latestPreview, 'Human');
    }
  });
  test('only the running continuation is visible and historical turns separate replies', () {
    final rows = [
      _goal('old', {'iteration': 2, 'title': 'Old'}),
      <String, Object?>{
        'role': 'assistant',
        'entryId': 'reply',
        'content': 'Done',
      },
      <String, Object?>{
        'role': 'user',
        'entryId': 'auto',
        'content': _prompt(_auto),
      },
    ];
    for (final state in ['idle', 'failed', 'stopping', 'interrupted']) {
      final tr = _history(rows, status: state);
      expect(tr.displayMessages.single.id, 'reply');
      expect(tr.latestReplyEntry, isNull);
    }
    final tr = _history(rows, status: 'running');
    expect(tr.displayMessages.map((m) => m.id), ['reply', 'auto']);
    expect(tr.latestPreview, 'Done');
    tr.apply(
      _frame(
        1,
        _goal('done', {
          'status': 'complete',
          'iteration': 3,
        }, content: 'Completed'),
      ),
    );
    expect(tr.displayMessages.map((m) => m.id), ['reply', 'done']);
    tr.apply(_frame(2, _goal('next', {'iteration': 4, 'title': 'Next'})));
    expect(tr.displayMessages.last.isAutoGoal, isTrue);
    tr.apply(
      _frame(3, {'role': 'user', 'entryId': 'real', 'content': 'New request'}),
    );
    expect(tr.displayMessages.any((m) => m.isAutoGoal), isFalse);
  });
  testWidgets(
    'Goal notices collapse objectives and expand public status Markdown',
    (t) async {
      final tr = _history([
        _goal('a', {'iteration': 1, 'title': 'First task'}),
        _goal('b', {'iteration': 0, 'title': 'Next task'}),
        _goal('c', {'status': 'paused'}, content: '**Paused**'),
      ]);
      await _show(t, tr);
      expect(find.byIcon(LucideIcons300.goal), findsNWidgets(3));
      expect(find.text('Goal · Continuing'), findsOneWidget);
      expect(find.text('Goal · Status update'), findsOneWidget);
      expect(find.byType(MarkdownBody), findsOneWidget);
      expect(find.text('Paused', findRichText: true), findsOneWidget);
      expect(find.text('First task', findRichText: true), findsNothing);
      await t.tap(find.text('Goal · Started'));
      await t.pumpAndSettle();
      expect(find.text('First task', findRichText: true), findsOneWidget);
      expect(
        find.textContaining('Private instructions', findRichText: true),
        findsNothing,
      );
      await t.tap(find.text('Goal · Status update'));
      await t.pumpAndSettle();
      expect(find.text('Paused', findRichText: true), findsNothing);
    },
  );
}
