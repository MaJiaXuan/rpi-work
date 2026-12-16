// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/main.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';

const _attachmentMessage = <String, Object?>{
  'role': 'user',
  'entryId': 'desktop-prompt',
  'content': [
    {'type': 'text', 'text': '请检查\n\n引用项目文件 · "docs/release notes.md"'},
    {'type': 'image', 'data': 'opaque image payload', 'mimeType': 'image/png'},
    {'type': 'text', 'text': '\n\n附件 · checks.txt\n- Run smoke tests\n'},
    {
      'type': 'image',
      'data': 'another image payload',
      'mimeType': 'image/jpeg',
    },
    {'type': 'custom', 'text': 'opaque text'},
  ],
};

const _attachmentDisplay =
    '请检查\n\n引用项目文件 · "docs/release notes.md"'
    '\n\n附件 · checks.txt\n- Run smoke tests\n\n[图片附件]';

const _toolArgs = {
  'path': 'docs/release.md',
  'options': {'offset': 0, 'headers': false},
};

const _formattedToolArgs = '''{
  "path": "docs/release.md",
  "options": {
    "offset": 0,
    "headers": false
  }
}''';

const _toolStart = WireEvent(
  type: 'tool_execution_start',
  seq: 1,
  data: {'toolCallId': 'read', 'toolName': '读取', 'args': _toolArgs},
);

const _toolEnd = WireEvent(
  type: 'tool_execution_end',
  seq: 2,
  data: {
    'toolCallId': 'read',
    'error': '读取中断',
    'result': {
      'content': [
        {'type': 'text', 'text': '已读取第一段'},
        {'type': 'reasoning', 'text': 'hidden reasoning'},
      ],
      'details': {'token': 'private result metadata'},
    },
  },
);

Transcript _snapshot({
  List<Json> messages = const [],
  List<Json> dialogs = const [],
  List<WireEvent> events = const [],
}) => Transcript.fromSnapshot(
  SessionSnapshot(
    sessionId: 'session',
    status: 'ready',
    lastSeq: 4,
    messages: messages,
    events: events,
    pendingDialogs: dialogs,
    hasMore: false,
  ),
);

void main() {
  test('preview trims the first line before applying the rune limit', () {
    final stem = '𠀀' * 159;
    for (final (text, expected) in [
      ('$stem  x\nnext', '$stem '),
      ('$stem  x', '$stem '),
      ('$stem  \r\nnext', stem),
      ('  hello \rworld', 'hello'),
      ('\n\n a𠀀b', 'a𠀀b'),
    ]) {
      expect(
        _snapshot(
          messages: [
            {'role': 'user', 'content': text},
          ],
        ).latestPreview,
        expected,
      );
    }
  });

  test('preview and prompt presence follow history, edits and replay', () {
    final transcript = _snapshot(
      messages: [
        {'role': 'assistant', 'content': '𠀀' * 170},
      ],
    );
    expect(transcript.hasUserMessages, isFalse);
    expect(transcript.latestPreview, '𠀀' * 160);
    expect(transcript.latestPreview, '𠀀' * 160);
    WireEvent prompt(String text) => WireEvent(
      type: 'message_end',
      data: {
        'message': {'role': 'user', 'id': 'p', 'content': text},
      },
    );
    transcript.apply(prompt('first   \r\nsecond'));
    expect(transcript.hasUserMessages, isTrue);
    expect(transcript.latestPreview, 'first');
    transcript.apply(prompt('edited'));
    expect(transcript.messages, hasLength(2));
    expect(transcript.latestPreview, 'edited');
    final replay = _snapshot(
      messages: const [
        {'role': 'assistant', 'content': 'hello'},
      ],
      events: [prompt('replay')],
    );
    expect(replay.hasUserMessages, isTrue);
    expect(replay.latestPreview, 'replay');
  });

  test(
    'message revision tracks unsequenced edits independently of the cursor',
    () {
      final transcript = _snapshot();
      final empty = transcript.messageRevision;
      transcript.apply(const WireEvent(type: 'agent_start', seq: 5, data: {}));
      expect(transcript.messageRevision, empty);
      const delta = WireEvent(
        type: 'message_update',
        data: {'eventType': 'text_delta', 'delta': 'x'},
      );
      transcript.apply(delta);
      final first = transcript.messageRevision;
      expect(first, greaterThan(empty));
      transcript.apply(delta);
      expect(transcript.cursor, 5);
      expect(transcript.messageRevision, greaterThan(first));
      expect(transcript.displayRows.single.message.text, 'xx');
    },
  );

  test('unread streamed snapshots keep their own indexed text', () {
    final transcript = _snapshot();
    var seq = 4;
    void append(int slot, Object text) {
      transcript.apply(
        WireEvent(
          type: 'message_update',
          seq: ++seq,
          data: {
            'eventType': 'text_delta',
            'contentIndex': slot,
            'delta': text,
          },
        ),
      );
    }

    append(2, ' \n');
    append(1, {'type': 'thinking', 'text': 'hidden'});
    expect(transcript.streamingReply, isNull);
    expect(transcript.displayRows, isEmpty);
    append(2, 'B');
    final early = transcript.streamingReply!;
    append(0, 'A');
    final middle = transcript.displayRows.single.message;
    append(2, '😄');
    append(-1, '1');
    expect(transcript.streamingReply!.text, 'A1\n\n \nB😄');
    // Read the older versions only after the newest version has been joined.
    expect(early.text, ' \nB');
    expect(middle.text, 'A\n\n \nB');
    append(0, '2');
    append(2, '3');
    final latest = transcript.streamingReply!;
    expect(latest.text, 'A12\n\n \nB😄3');
    transcript.apply(
      WireEvent(
        type: 'message_end',
        seq: ++seq,
        data: {
          'message': {'role': 'assistant', 'content': ''},
        },
      ),
    );
    expect(transcript.streamingReply, isNull);
    expect(transcript.displayRows, isEmpty);
    expect(latest.text, 'A12\n\n \nB😄3');
  });

  test('long replay supports interleaving and later authoritative content', () {
    const count = 6000;
    final transcript = Transcript.fromSnapshot(
      SessionSnapshot(
        sessionId: 'session',
        status: 'running',
        lastSeq: count,
        messages: const [],
        events: [
          for (var i = 1; i <= count; i++)
            WireEvent(
              type: 'message_update',
              seq: i,
              data: {
                'eventType': 'text_delta',
                'contentIndex': i % 2,
                'delta': i.isEven ? '字' : 'x',
              },
            ),
        ],
        pendingDialogs: const [],
        hasMore: false,
      ),
    );
    final replay = transcript.streamingReply!;
    transcript.apply(
      const WireEvent(
        type: 'message_update',
        seq: count + 1,
        data: {
          'message': {'role': 'assistant', 'content': 'replacement'},
        },
      ),
    );
    expect(transcript.streamingReply!.text, 'replacement');
    expect(replay.text, '${'字' * (count ~/ 2)}\n\n${'x' * (count ~/ 2)}');
  });

  test('history rows survive appends and rewind across hidden assistant and todo edits', () {
    Json todo(String id) => {
      'role': 'toolResult',
      'toolName': 'functions.todo',
      'toolCallId': id,
      'content': '1/1 completed\n[✓] #0: Done $id',
    };
    final history = <Json>[
      for (var i = 0; i < 500; i++)
        {'role': 'user', 'entryId': 'q$i', 'content': 'question $i'},
      todo('a'),
      {'role': 'assistant', 'entryId': 'hidden', 'content': ''},
      todo('b'),
    ];
    final transcript = _snapshot(messages: history);
    final initial = transcript.displayRows;
    final previous = initial.last.previousTodoUpdates;
    expect(previous.single.id, 'a');
    initial.clear();
    expect(transcript.displayRows.length, 501);

    // A local copy of the old grouping must remain unchanged after a merge.
    final events = <WireEvent>[];
    void project(String type, Json data) {
      final event = WireEvent(type: type, seq: 5 + events.length, data: data);
      events.add(event);
      transcript.apply(event);
      final fresh = _snapshot(messages: history);
      for (final e in events) {
        fresh.apply(e);
      }
      List<Object> snapshot(Transcript t) => [
        for (final row in t.displayRows)
          (
            row.message.id,
            row.message.text,
            row.message.toolStatus,
            row.previousTodoUpdates.map((m) => m.id).join(','),
          ),
      ];
      expect(snapshot(transcript), snapshot(fresh));
    }

    project('tool_execution_end', {...todo('c'), 'isError': false});
    final merged = transcript.displayRows.last.previousTodoUpdates;
    expect(merged.map((m) => m.id), ['a', 'b']);
    expect(previous.single.id, 'a');
    project('message_update', {'eventType': 'text_delta', 'delta': 'hello'});
    project('message_update', {'eventType': 'text_delta', 'delta': '!'});
    expect(transcript.displayRows[500].previousTodoUpdates, same(merged));
    project('message_end', {
      'message': {
        'role': 'assistant',
        'entryId': 'hidden',
        'content': 'visible',
      },
    });
    expect(transcript.displayRows[501].message.text, 'visible');
    project('tool_execution_update', {
      'toolCallId': 'b',
      'partialResult': 'working',
    });
    expect(transcript.displayRows[502].message.toolStatus, 'Running');
    project('tool_execution_end', {...todo('b'), 'isError': false});
    project('message_end', {
      'message': {'role': 'assistant', 'entryId': 'hidden', 'content': ''},
    });
    expect(transcript.displayRows[500].previousTodoUpdates.map((m) => m.id), [
      'a',
      'b',
    ]);
    expect(merged.map((m) => m.id), ['a', 'b']);
  });

  test(
    'prompt matches keep duplicates, image flags and corrected positions',
    () {
      final transcript = _snapshot(
        messages: const [
          {'role': 'user', 'entryId': 'first', 'content': '  same  '},
          {'role': 'assistant', 'content': 'same'},
          {'role': 'user', 'content': 'same'},
          {
            'role': 'user',
            'entryId': 'photo',
            'content': [
              {'type': 'text', 'text': 'same'},
              {'type': 'image', 'data': 'opaque image payload'},
            ],
          },
          {'role': 'assistant', 'content': ''},
        ],
      );
      final prompt = ChatMessage.pendingPrompt('same');
      final photo = transcript.messages[3];
      void check(ChatMessage target, List<int> expected) {
        final matches = transcript.matchingUserPrompts(target).toList();
        expect(matches.map((entry) => entry.$1), expected);
        expect(
          matches,
          transcript.messages.indexed.where(
            (entry) => entry.$2.matchesUserPrompt(target),
          ),
        );
      }

      expect(transcript.lastDisplayMessage, same(photo));
      check(prompt, [0, 2]);
      check(photo, [3]);
      transcript.apply(
        const WireEvent(
          type: 'message_end',
          seq: 5,
          data: {
            'message': {'role': 'user', 'entryId': 'new', 'content': 'same'},
          },
        ),
      );
      check(prompt, [0, 2, 5]);
      expect(transcript.lastDisplayMessage!.id, 'new');
      transcript.apply(
        const WireEvent(
          type: 'message_end',
          seq: 6,
          data: {
            'message': {'role': 'user', 'entryId': 'first', 'content': 'fixed'},
          },
        ),
      );
      check(prompt, [2, 5]);
      check(ChatMessage.pendingPrompt('fixed'), [0]);
      check(photo, [3]);
      expect(
        transcript.lastDisplayMessage,
        same(transcript.displayRows.last.message),
      );
    },
  );

  test(
    'one user turn stays one row across anonymous start and persisted end',
    () {
      const start = WireEvent(
        type: 'message_start',
        seq: 1,
        data: {
          'id': 'event-1',
          'message': {'kind': 'user', 'timestamp': 42, 'content': '继续开发'},
        },
      );
      const end = WireEvent(
        type: 'message_end',
        seq: 2,
        data: {
          'id': 'event-2',
          'messageId': 'saved',
          'message': {'kind': 'user', 'timestamp': 43, 'content': '继续开发'},
        },
      );
      final transcript = _snapshot(events: [start, end]);
      expect(transcript.messages.single.id, 'saved');
      expect(transcript.messages.single.text, '继续开发');
      final restored = _snapshot(
        events: [start, end],
        messages: [
          {
            'entryId': 'saved',
            'role': 'user',
            'timestamp': 43,
            'content': '继续开发',
          },
        ],
      );
      expect(restored.displayMessages.single.id, 'saved');
    },
  );

  test('user replay matches a timestamped history row once even when only history has an ID', () {
    const message = {'role': 'user', 'content': '继续开发', 'timestamp': 42};
    const start = WireEvent(
      type: 'message_start',
      seq: 1,
      data: {'message': message},
    );
    const end = WireEvent(
      type: 'message_end',
      seq: 2,
      data: {'message': message},
    );
    final saved = {...message, 'entryId': 'canonical'};
    final restored = _snapshot(events: [start, end], messages: [saved]);
    expect(restored.messages.single.id, 'canonical');
    final mid = _snapshot(events: [start], messages: [saved]);
    expect(mid.messages.single.id, 'canonical');
    mid.apply(
      const WireEvent(type: 'message_end', seq: 5, data: {'message': message}),
    );
    expect(mid.messages.single.id, 'canonical');
    final repeated = _snapshot(
      events: [
        end,
        const WireEvent(
          type: 'message_end',
          seq: 3,
          data: {'message': message},
        ),
      ],
      messages: [saved],
    );
    expect(repeated.messages, hasLength(2));
  });

  test('open user echo survives a snapshot boundary without consuming a later identical turn', () {
    const message = {'kind': 'user', 'content': '继续开发'};
    final restored = _snapshot(
      messages: [
        {'role': 'assistant', 'content': '前一条'},
      ],
      events: [
        const WireEvent(
          type: 'message_start',
          seq: 3,
          data: {'message': message},
        ),
      ],
    );
    expect(restored.displayMessages.last.text, '继续开发');
    restored.apply(
      const WireEvent(
        type: 'message_end',
        seq: 5,
        data: {
          'message': {'entryId': 'saved', 'content': '继续开发'},
        },
      ),
    );
    expect(restored.messages.last.role, 'user');
    expect(restored.messages.last.id, 'saved');
    expect(restored.messages, hasLength(2));
    restored.apply(
      const WireEvent(
        type: 'message_start',
        seq: 6,
        data: {'message': message},
      ),
    );
    restored.apply(
      const WireEvent(type: 'message_end', seq: 7, data: {'message': message}),
    );
    expect(restored.messages.where((m) => m.role == 'user'), hasLength(2));
  });

  test('same text in different persisted messages keeps both identities', () {
    final transcript = _snapshot(
      messages: const [
        {'role': 'user', 'entryId': 'first', 'content': 'Run the check'},
        {'role': 'user', 'entryId': 'second', 'content': 'Run the check'},
      ],
    );
    expect(transcript.messages.map((message) => message.id), [
      'first',
      'second',
    ]);
  });

  test('snapshot and live prompts use desktop attachment display', () {
    final history = _snapshot(
      messages: const [
        _attachmentMessage,
        {
          'role': 'user',
          'entryId': 'image-only',
          'content': {'type': 'image', 'data': 'opaque image payload'},
        },
      ],
    );
    expect(history.messages.map((message) => message.text), [
      _attachmentDisplay,
      '[图片附件]',
    ]);

    final live = _snapshot();
    live.apply(
      const WireEvent(
        type: 'message_end',
        seq: 5,
        data: {'message': _attachmentMessage},
      ),
    );
    expect(live.messages.single.text, _attachmentDisplay);
  });

  testWidgets(
    'desktop attachment text and inert Markdown images render inline',
    (tester) async {
      final transcript = _snapshot(
        messages: const [
          _attachmentMessage,
          {
            'role': 'assistant',
            'content': [
              {'type': 'image', 'text': 'opaque assistant image'},
              {
                'type': 'text',
                'text':
                    '预览 ![发布 **截图**](https://example.org/screenshot.png) 完成。'
                    '\n\n![](<>)\n\n[发布文档](https://example.org/release.pdf)',
              },
            ],
          },
        ],
      );
      await tester.pumpWidget(
        WorkMobileApp(
          home: Scaffold(
            body: ListView(
              children: transcript.messages
                  .map((message) => ChatMessageTile(message: message))
                  .toList(),
            ),
          ),
        ),
      );
      expect(find.text(_attachmentDisplay), findsOneWidget);
      expect(
        find.text('预览 图片（未加载）：发布 截图 完成。', findRichText: true),
        findsOneWidget,
      );
      expect(find.text('图片（未加载）：', findRichText: true), findsOneWidget);
      expect(find.byType(Image), findsNothing);
      expect(find.textContaining('opaque'), findsNothing);

      const channel = MethodChannel('plugins.flutter.io/url_launcher');
      final messenger = tester.binding.defaultBinaryMessenger;
      final opened = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        opened.add(call.arguments['url'] as String);
        return true;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final markdown = tester.widget<MarkdownBody>(find.byType(MarkdownBody));
      for (final href in [
        'docs/release.pdf',
        'file:///tmp/release.pdf',
        'https:///example.org/release.pdf',
        'https://user@example.org/release.pdf',
        'https://example.org\\\\release.pdf',
      ]) {
        markdown.onTapLink!('', href, '');
      }
      await tester.tap(find.text('发布文档', findRichText: true));
      await tester.pumpAndSettle();
      expect(opened, ['https://example.org/release.pdf']);
    },
  );

  test('projects a streamed turn and requires resync for a sequence gap', () {
    final transcript = _snapshot();
    transcript.apply(const WireEvent(type: 'agent_start', seq: 5, data: {}));
    final delta = const WireEvent(
      type: 'message_update',
      seq: 6,
      data: {
        'message': {'role': 'assistant', 'entryId': 'reply'},
        'assistantMessageEvent': {
          'type': 'text_delta',
          'contentIndex': 0,
          'delta': 'Hel',
        },
      },
    );
    transcript.apply(delta);
    transcript.apply(delta);
    expect(transcript.messages.single.text, 'Hel');
    transcript.apply(
      const WireEvent(
        type: 'message_end',
        seq: 7,
        data: {
          'message': {
            'role': 'assistant',
            'entryId': 'reply',
            'content': 'Hello',
          },
        },
      ),
    );
    transcript.apply(const WireEvent(type: 'agent_end', seq: 8, data: {}));
    expect(transcript.running, true);
    expect(transcript.messages.single.text, 'Hello');
    expect(
      () => transcript.apply(
        const WireEvent(type: 'agent_settled', seq: 10, data: {}),
      ),
      throwsA(isA<TranscriptResyncRequired>()),
    );
    expect(transcript.cursor, 8);
    transcript.apply(const WireEvent(type: 'agent_settled', seq: 9, data: {}));
    expect(transcript.running, false);
    expect(transcript.settlementCount, 1);
  });

  test(
    'tool progress reuses inherited arguments until replaced or cleared',
    () {
      final transcript = _snapshot(events: const [_toolStart]);
      ChatMessage update(Json payload) {
        transcript.apply(
          WireEvent(
            type: 'tool_execution_update',
            data: {'toolCallId': 'read', ...payload},
          ),
        );
        return transcript.messages.single;
      }

      final start = transcript.messages.single;
      final progress = update({'partialResult': 'running'});
      expect(progress.toolArguments, same(start.toolArguments));
      expect(progress.rawToolArguments, same(start.rawToolArguments));
      expect(progress.text, 'running');

      final changed = update({
        'arguments': {'path': 'new.md'},
      });
      expect(changed.toolArguments, contains('new.md'));
      expect(changed.rawToolArguments, {'path': 'new.md'});
      expect(start.toolArguments, _formattedToolArgs);
      final cleared = update({'args': <String, Object?>{}});
      expect(cleared.rawToolArguments, isEmpty);
      expect(cleared.toolArguments, isNull);
      expect(update({'partialResult': 'done'}).toolArguments, isNull);
    },
  );

  test(
    'newest tools follow merged history order and read live replacements',
    () {
      final transcript = _snapshot(
        messages: const [
          {'role': 'toolResult', 'toolCallId': 'saved', 'content': 'old'},
          {'role': 'user', 'content': 'question'},
        ],
        events: const [_toolStart],
      );
      Iterable<String?> ids() => transcript.toolsNewestFirst.map((m) => m.id);
      expect(ids(), ['read', 'saved']);
      transcript.apply(
        const WireEvent(
          type: 'tool_execution_start',
          data: {'toolCallId': 'new', 'toolName': 'ls'},
        ),
      );
      transcript.apply(
        const WireEvent(
          type: 'tool_execution_end',
          data: {'toolCallId': 'read', 'result': 'updated', 'isError': false},
        ),
      );
      expect(ids(), ['new', 'read', 'saved']);
      expect(transcript.toolsNewestFirst.elementAt(1).text, 'updated');
      expect(
        transcript.toolsNewestFirst,
        transcript.messages.reversed.where((m) => m.isTool),
      );
    },
  );

  test('live ACP tool args survive an error-only end with partial output', () {
    final transcript = _snapshot()
      ..apply(
        const WireEvent(
          type: 'tool_execution_start',
          seq: 5,
          data: {
            'toolCallId': 'read',
            'toolName': '读取',
            'arguments': _toolArgs,
          },
        ),
      );
    expect(transcript.messages.single.toolStatusLabel, '运行中');
    transcript
      ..apply(
        const WireEvent(
          type: 'tool_execution_update',
          seq: 6,
          data: {
            'toolCallId': 'read',
            'partialResult': [
              {'type': 'text', 'text': '已读取第一段'},
            ],
          },
        ),
      )
      ..apply(
        const WireEvent(
          type: 'tool_execution_end',
          seq: 7,
          data: {'toolCallId': 'read', 'error': '读取中断', 'result': null},
        ),
      );
    final tool = transcript.messages.single;
    expect(tool.isTool, isTrue);
    expect(tool.toolName, '读取');
    expect(tool.toolStatusLabel, '失败');
    expect(tool.toolArguments, _formattedToolArgs);
    expect(tool.toolError, '读取中断');
    expect(tool.text, '已读取第一段');
  });

  test('saved results recover matching call args and replayed errors', () {
    const savedResult = {
      'role': 'toolResult',
      'toolCallId': 'read',
      'content': '已读取第一段',
    };
    final saved = _snapshot(
      messages: const [
        {
          'role': 'assistant',
          'content': [
            {'type': 'text', 'text': '读取文件'},
            {
              'type': 'toolCall',
              'id': 'read',
              'name': '读取',
              'arguments': _toolArgs,
            },
            {
              'type': 'toolCall',
              'id': 'read',
              'redacted': true,
              'arguments': {'path': 'private call'},
            },
          ],
        },
        savedResult,
      ],
    );
    final savedTool = saved.messages.where((message) => message.isTool).single;
    expect(saved.messages.first.text, '读取文件');
    expect(savedTool.toolName, '读取');
    expect(savedTool.toolArguments, _formattedToolArgs);
    expect(savedTool.toolStatusLabel, '已完成');

    final replayed = _snapshot(
      messages: const [savedResult],
      events: const [_toolStart, _toolEnd],
    ).messages.single;
    expect(replayed.toolArguments, _formattedToolArgs);
    expect(replayed.toolError, '读取中断');
    expect(replayed.toolStatusLabel, '失败');
    expect(replayed.text, '已读取第一段');
  });

  testWidgets('expanded tool shows args, public output, and an error', (
    tester,
  ) async {
    final tool = _snapshot(events: const [_toolStart, _toolEnd])
        .messages
        .single;
    await tester.pumpWidget(
      WorkMobileApp(
        home: Scaffold(
          body: ListView(children: [ChatMessageTile(message: tool)]),
        ),
      ),
    );
    expect(find.text('失败'), findsNothing);
    expect(find.byTooltip('失败'), findsOneWidget);
    expect(find.text('工具参数'), findsNothing);
    expect(find.text('读取中断'), findsNothing);
    await tester.tap(find.text('读取'));
    await tester.pumpAndSettle();
    for (final (label, text) in [
      ('工具参数', _formattedToolArgs),
      ('工具结果', '已读取第一段'),
      ('工具错误', '读取中断'),
    ]) {
      expect(find.text(label), findsOneWidget);
      expect(find.widgetWithText(SelectableText, text), findsOneWidget);
    }
    expect(find.textContaining('private result metadata'), findsNothing);
    expect(find.textContaining('hidden reasoning'), findsNothing);
  });

  test('projected ACP dialog answers retain the negotiated option label', () {
    final transcript = _snapshot(
      dialogs: const [
        {
          'requestId': 'request',
          'ui': {
            'kind': 'selector',
            'question': 'Run tool?',
            'acpPermission': {
              'options': [
                {
                  'name': 'Allow once',
                  'optionId': 'allow-123',
                  'kind': 'allow_once',
                },
              ],
            },
          },
        },
      ],
    );
    final choice = transcript.dialogs.single.choices.single;
    expect(choice.label, 'Allow once');
    expect(choice.value, {
      'kind': 'selector',
      'values': ['Allow once'],
    });
    transcript.apply(
      const WireEvent(
        type: 'ui_dialog_closed',
        seq: 5,
        data: {'requestId': 'request'},
      ),
    );
    expect(transcript.dialogs, isEmpty);
  });
}
