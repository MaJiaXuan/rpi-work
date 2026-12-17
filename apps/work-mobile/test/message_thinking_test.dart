// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';

import 'content_actions_test.dart' show captureCopies, showContent;

Transcript _history(List<Json> messages, {List<WireEvent> events = const []}) =>
    Transcript.fromSnapshot(
      SessionSnapshot(
        sessionId: 'thinking-test',
        status: 'ready',
        lastSeq: events.length,
        messages: messages,
        events: events,
        pendingDialogs: const [],
        hasMore: false,
      ),
    );

Json _answer(Object content) => {
  'role': 'assistant',
  'entryId': 'a',
  'content': content,
};
WireEvent _update(int seq, Json data) =>
    WireEvent(type: 'message_update', seq: seq, data: data);

Future<void> _show(WidgetTester t, Transcript transcript) => showContent(
  t,
  ListView(
    children: [
      for (final row in transcript.displayRows)
        ChatMessageTile(message: row.message),
    ],
  ),
);

void main() {
  final header = find.text('Reasoning');
  testWidgets(
    'nested partial frames show progress even without top-level deltas',
    (t) async {
      final tr = _history([]);
      var seq = 0;
      for (final text in ['', 'First', 'First reply']) {
        tr.apply(
          _update(++seq, {
            'messageId': 'a',
            'assistantMessageEvent': {
              'type': text.isEmpty ? 'thinking_delta' : 'text_delta',
              'contentIndex': text.isEmpty ? 0 : 1,
              'partial': _answer([
                {'type': 'thinking', 'thinking': 'Review'},
                if (text.isNotEmpty) {'type': 'text', 'text': text},
              ]),
            },
          }),
        );
        await _show(t, tr);
        expect(find.text('Review', findRichText: true), findsOneWidget);
        expect(tr.streamingReply!.text, text);
        expect(tr.messages, hasLength(1));
      }
    },
  );

  testWidgets('an empty thinking placeholder cannot mask live deltas', (
    t,
  ) async {
    final tr = _history([]);
    var seq = 0;
    for (final part in ['Checking', ' status']) {
      tr.apply(
        _update(++seq, {
          'eventType': 'thinking_delta',
          'contentIndex': 0,
          'delta': part,
          'message': _answer([
            {'type': 'thinking', 'thinking': ''},
          ]),
        }),
      );
      await _show(t, tr);
      expect(
        find.text(
          seq == 1 ? 'Checking' : 'Checking status',
          findRichText: true,
        ),
        findsOneWidget,
      );
    }
    tr.apply(
      _update(++seq, {
        'eventType': 'thinking_delta',
        'contentIndex': 0,
        'delta': 'hidden',
        'message': _answer([
          {'type': 'thinking', 'thinking': '', 'redacted': true},
        ]),
      }),
    );
    await _show(t, tr);
    expect(header, findsNothing);
    expect(tr.displayRows, isEmpty);
  });

  testWidgets(
    'a mid-stream DeepSeek snapshot restores both channels before message_end',
    (t) async {
      Json frame(String text, String delta) => {
        'eventType': 'text_delta',
        'contentIndex': 1,
        'delta': delta,
        'messageId': 'active',
        'message': {
          'role': 'assistant',
          'content': [
            {'type': 'thinking', 'thinking': 'Checking status'},
            {'type': 'text', 'text': text},
          ],
        },
      };
      final tr = _history(
        [],
        events: [_update(1, frame('First part', ' part'))],
      );
      await _show(t, tr);
      expect(find.text('Checking status', findRichText: true), findsOneWidget);
      expect(tr.streamingReply!.text, 'First part');
      tr.apply(_update(2, frame('First part two', ' two')));
      expect(tr.streamingReply!.text, 'First part two');
      expect(tr.messages, hasLength(1));
    },
  );

  testWidgets(
    'unread thinking snapshots retain indexed fragments and whitespace',
    (t) async {
      final tr = _history([]);
      var seq = 0;
      void append(int slot, String value) {
        tr.apply(
          _update(++seq, {
            'eventType': 'thinking_delta',
            'contentIndex': slot,
            'delta': value,
          }),
        );
      }

      append(2, '  ');
      expect(tr.streamingReply, isNull);
      expect(tr.displayRows, isEmpty);
      append(2, 'last');
      final early = tr.streamingReply!;
      append(0, 'first');
      append(0, ' ');
      append(0, 'part');
      append(2, ' 🌿');
      final middle = tr.streamingReply!;
      tr.apply(
        _update(++seq, {
          'assistantMessageEvent': {
            'type': 'thinking_end',
            'contentIndex': 0,
            'content': 'replacement',
          },
        }),
      );
      await _show(t, tr);
      expect(
        t.widget<MarkdownBody>(find.byType(MarkdownBody)).data,
        'replacement\n\nlast 🌿',
      );
      for (final (message, expected) in [
        (early, 'last'),
        (middle, 'first part\n\nlast 🌿'),
      ]) {
        await showContent(t, ChatMessageTile(message: message));
        expect(
          t.widget<MarkdownBody>(find.byType(MarkdownBody)).data,
          expected,
        );
        expect(message.text, isEmpty);
      }
    },
  );

  testWidgets('answer deltas reuse expanded reasoning until its text changes', (
    t,
  ) async {
    final tr = _history([]);
    var seq = 0;
    Future<void> append(String type, String value) async {
      tr.apply(_update(++seq, {'eventType': type, 'delta': value}));
      await _show(t, tr);
    }

    MarkdownBody summary() =>
        t.widgetList<MarkdownBody>(find.byType(MarkdownBody)).first;
    await append('thinking_delta', 'Checking');
    await append('text_delta', 'A');
    final first = summary();
    expect(first.data, 'Checking');
    await append('text_delta', 'B');
    expect(summary(), same(first));
    expect(tr.messages.single.text, 'AB');
    await append('thinking_delta', ' again');
    expect(summary().data, 'Checking again');
    expect(summary().styleSheet, same(first.styleSheet));
    expect(tr.messages.single.text, 'AB');
  });

  testWidgets(
    'thinking chevron matches tool groups and follows expansion during streaming',
    (t) async {
      final tr = _history([])
        ..apply(
          _update(1, {'eventType': 'thinking_delta', 'delta': 'Checking'}),
        );
      await _show(t, tr);
      final collapsed = find.byIcon(LucideIcons300.chevronRight);
      final expanded = find.byIcon(LucideIcons300.chevronDown);
      final leading = find.byIcon(LucideIcons300.listChecks);
      expect(expanded, findsOneWidget);
      expect(find.text('Checking'), findsOneWidget);
      await t.tap(expanded);
      await t.pumpAndSettle();
      final center = t.getCenter(collapsed);
      expect(t.getSize(collapsed), const Size.square(15));
      expect(center.dy, closeTo(t.getCenter(leading).dy, 0.5));
      expect(
        center.dx,
        closeTo(t.getRect(find.byType(ExpansionTile)).right - 8 - 7.5, 0.5),
      );
      expect(expanded, findsNothing);
      await t.tap(collapsed);
      await t.pumpAndSettle();
      expect(collapsed, findsNothing);
      expect(t.getCenter(expanded), center);
      expect(t.getSize(expanded), const Size.square(15));
      expect(t.widget<Icon>(expanded).color, t.widget<Icon>(leading).color);
      tr.apply(
        _update(2, {
          'eventType': 'text_delta',
          'contentIndex': 1,
          'delta': 'Done',
        }),
      );
      await _show(t, tr);
      expect(expanded, findsOneWidget);
      expect(find.text('Checking'), findsOneWidget);
      await t.tap(header);
      await t.pumpAndSettle();
      expect(collapsed, findsOneWidget);
      expect(expanded, findsNothing);
      expect(find.text('Checking'), findsNothing);
    },
  );

  testWidgets(
    'expanded thinking renders streamed Markdown and keeps images inert',
    (t) async {
      const title = 'Checking status normalization';
      final tr = _history([])
        ..apply(
          _update(1, {
            'eventType': 'thinking_delta',
            'delta': '**Checking status',
          }),
        );
      await _show(t, tr);
      tr.apply(
        _update(2, {
          'eventType': 'thinking_delta',
          'delta': ' normalization**\n\n- Verify `status`\n\n![example](https://example.org/x.png)',
        }),
      );
      await _show(t, tr);
      final bold = find.byWidgetPredicate(
        (widget) => widget is Text && widget.textSpan?.toPlainText() == title,
      );
      expect(bold, findsOneWidget);
      final span = t.widget<Text>(bold).textSpan!;
      bool hasBold(InlineSpan span) =>
          span.style?.fontWeight == FontWeight.bold ||
          (span is TextSpan && (span.children?.any(hasBold) ?? false));
      expect(hasBold(span), isTrue);
      expect(find.text('Verify status', findRichText: true), findsOneWidget);
      expect(
        find.text('Image (not loaded): example', findRichText: true),
        findsOneWidget,
      );
      expect(find.byType(Image), findsNothing);
      expect(find.byType(SelectionArea), findsOneWidget);
      expect(tr.messages.single.text, isEmpty);
    },
  );

  testWidgets('saved thinking renders headings and code on a narrow screen', (
    t,
  ) async {
    t.view.devicePixelRatio = 1;
    t.view.physicalSize = const Size(320, 640);
    addTearDown(t.view.resetDevicePixelRatio);
    addTearDown(t.view.resetPhysicalSize);
    final tr = _history([
      _answer([
        {
          'type': 'thinking',
          'thinking': '## Check status\n\n```dart\nfinal status = normalize(rawStatusFromServer);\n```',
        },
        {'type': 'text', 'text': 'Done'},
      ]),
    ]);
    await _show(t, tr);
    expect(find.byTooltip('Copy code'), findsNothing);
    await t.tap(header);
    await t.pumpAndSettle();
    expect(find.text('Check status', findRichText: true), findsOneWidget);
    expect(find.byTooltip('Copy code'), findsOneWidget);
    expect(tr.messages.single.text, 'Done');
    await t.tap(header);
    await t.pumpAndSettle();
    expect(find.byTooltip('Copy code'), findsNothing);
    expect(t.takeException(), isNull);
  });

  testWidgets(
    'thinking is separate from answer, clipboard and session preview',
    (t) async {
      final copied = captureCopies(t);
      final answer = _answer([
        {
          'type': 'thinking',
          'thinking': 'Checking the inputs',
          'thinkingSignature': 'opaque',
        },
        {'type': 'text', 'text': 'Ready'},
      ]);
      final transcript = _history(
        [answer],
        events: [
          WireEvent(type: 'message_end', seq: 1, data: {'message': answer}),
        ],
      );
      await _show(t, transcript);
      expect(header, findsOneWidget);
      expect(find.text('Checking the inputs'), findsNothing);
      expect(transcript.latestPreview, 'Ready');
      await t.tap(header);
      await t.pumpAndSettle();
      expect(find.text('Checking the inputs'), findsOneWidget);
      expect(find.textContaining('opaque'), findsNothing);
      await t.tap(find.byTooltip('Copy reply as Markdown'));
      await t.pumpAndSettle();
      expect(copied, ['Ready']);
      await t.pump(const Duration(seconds: 5));
      await t.pumpAndSettle();
      await t.tap(header);
      await t.pumpAndSettle();
      expect(find.text('Checking the inputs'), findsNothing);
    },
  );

  testWidgets(
    'compact thinking streams before the answer and snapshots replace deltas',
    (t) async {
      final tr = _history([]);
      final first = _update(1, {
        'eventType': 'thinking_delta',
        'contentIndex': 0,
        'delta': 'Check',
      });
      tr
        ..apply(first)
        ..apply(first);
      await _show(t, tr);
      expect(header, findsOneWidget);
      expect(find.byTooltip('Copy reply as Markdown'), findsNothing);
      expect(find.text('Check'), findsOneWidget);
      tr.apply(
        _update(2, {
          'assistantMessageEvent': {
            'type': 'thinking_delta',
            'contentIndex': 0,
            'delta': ' inputs',
          },
        }),
      );
      await _show(t, tr);
      expect(find.text('Check inputs'), findsOneWidget);
      tr.apply(
        _update(3, {
          'eventType': 'text_delta',
          'contentIndex': 1,
          'delta': 'OK',
        }),
      );
      await _show(t, tr);
      expect(find.text('Check inputs'), findsOneWidget);
      expect(tr.messages.single.text, 'OK');
      tr.apply(
        WireEvent(
          type: 'message_end',
          seq: 4,
          data: {
            'message': _answer([
              {'type': 'thinking', 'thinking': 'Checked inputs'},
              {'type': 'text', 'text': 'Done'},
            ]),
          },
        ),
      );
      await _show(t, tr);
      expect(find.text('Checked inputs'), findsOneWidget);
      expect(tr.justCompletedReply!.text, 'Done');
      expect(tr.messages.single.text, 'Done');
    },
  );

  testWidgets(
    'thinking-only turns stay between tools and do not create an empty reply',
    (t) async {
      final tr = _history([
        {
          'role': 'toolResult',
          'toolCallId': '1',
          'toolName': 'read',
          'content': 'one',
        },
        _answer([
          {'type': 'thinking', 'thinking': 'Checking files'},
        ]),
        {
          'role': 'toolResult',
          'toolCallId': '2',
          'toolName': 'read',
          'content': 'two',
        },
      ]);
      expect(transcriptActivityGroups(tr.displayRows).length, 3);
      await _show(t, tr);
      expect(header, findsOneWidget);
      expect(find.byTooltip('Copy reply as Markdown'), findsNothing);
      expect(tr.latestPreview, isEmpty);
    },
  );

  testWidgets(
    'redacted or malformed content and user blocks cannot create thinking cards',
    (t) async {
      final tr = _history([
        {
          'role': 'user',
          'content': [
            {'type': 'thinking', 'thinking': 'opaque'},
          ],
        },
        _answer([
          {'type': 'thinking', 'redacted': true, 'thinking': 'opaque'},
          {'type': 'thinking', 'text': 'opaque'},
          {'type': 'reasoning', 'reasoning': 'opaque'},
          {'type': 'text', 'text': 'visible'},
        ]),
      ]);
      await _show(t, tr);
      expect(header, findsNothing);
      expect(find.textContaining('opaque', findRichText: true), findsNothing);
      expect(tr.latestPreview, 'visible');
    },
  );
  testWidgets('only leading assistant tags are separated from answer text', (
    t,
  ) async {
    for (final tag in ['think', 'thinking', 'reasoning']) {
      final tr = _history([_answer('<$tag>Checking files</$tag>\nReady')]);
      await _show(t, tr);
      expect(header, findsOneWidget);
      expect(tr.latestPreview, 'Ready');
      expect(tr.messages.single.text, 'Ready');
    }
    for (final example in [
      'Example: <think>test</think>',
      '    <think>code</think>',
      '```\n<think>example</think>\n```',
    ]) {
      expect(_history([_answer(example)]).messages.single.text, example);
    }
    expect(
      _history([
        {'role': 'user', 'content': '<think>example</think>'},
      ]).messages.single.text,
      '<think>example</think>',
    );
  });

  testWidgets(
    'snapshot and delta do not duplicate text, final redaction clears it',
    (t) async {
      final tr = _history([])
        ..apply(
          _update(1, {
            'eventType': 'thinking_delta',
            'delta': 'step',
            'message': _answer([
              {'type': 'thinking', 'thinking': 'step'},
            ]),
          }),
        );
      await _show(t, tr);
      expect(find.text('step'), findsOneWidget);
      tr.apply(
        WireEvent(
          type: 'message_end',
          seq: 2,
          data: {
            'message': _answer([
              {'type': 'thinking', 'redacted': true, 'thinking': 'step'},
            ]),
          },
        ),
      );
      await _show(t, tr);
      expect(header, findsNothing);
      expect(tr.justCompletedReply, isNull);
      expect(tr.displayRows, isEmpty);
    },
  );
  testWidgets(
    'independent indexed summaries stay ordered through compact completion',
    (t) async {
      final tr = _history([])
        ..apply(
          _update(1, {
            'eventType': 'thinking_delta',
            'contentIndex': 2,
            'delta': 'last',
          }),
        )
        ..apply(
          _update(2, {
            'eventType': 'thinking_delta',
            'contentIndex': 0,
            'delta': 'start',
          }),
        )
        ..apply(
          _update(3, {
            'assistantMessageEvent': {
              'type': 'thinking_end',
              'contentIndex': 0,
              'content': 'first',
            },
          }),
        )
        ..apply(
          const WireEvent(
            type: 'message_end',
            seq: 4,
            data: {
              'message': {'role': 'assistant'},
            },
          ),
        );
      await _show(t, tr);
      await t.tap(header);
      await t.pumpAndSettle();
      expect(find.text('first', findRichText: true), findsOneWidget);
      expect(find.text('last', findRichText: true), findsOneWidget);
      expect(
        t.getTopLeft(find.text('first', findRichText: true)).dy,
        lessThan(t.getTopLeft(find.text('last', findRichText: true)).dy),
      );
      expect(tr.justCompletedReply, isNull);
    },
  );

  test('text-stream tag fragments are not exposed as answer text', () {
    final tr = _history([]);
    var seq = 0;
    void append(String text) =>
        tr.apply(_update(++seq, {'eventType': 'text_delta', 'delta': text}));
    append('<thi');
    expect(tr.messages.single.text, isEmpty);
    append('nk>Checking</thi');
    expect(tr.messages.single.text, isEmpty);
    append('nk>\nOK');
    expect(tr.messages.single.text, 'OK');
  });
}
