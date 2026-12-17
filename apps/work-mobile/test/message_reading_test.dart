// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/draft_attachment.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_preferences.dart';

import 'content_actions_test.dart'
    show captureCopies, chooseMessageAction, message, showContent;

void main() {
  test(
    'restore keeps over-limit text intact and accepts eight files',
    () async {
      for (final count in [8, 9, 200]) {
        final text = [
          'draft',
          for (var i = 0; i < count; i++) '[附件：$i.txt]\nitem$i',
        ].join('\n');
        final original = message({'role': 'user', 'content': text});
        final draft = await original.restoreDraft();
        expect(draft.attachments, hasLength(count == 8 ? 8 : 0));
        expect(draft.text, count == 8 ? 'draft' : text);
        expect(DraftAttachment.promptText(draft.text, draft.attachments), text);
      }
    },
  );

  for (final reading in [false, true]) {
    for (final compact in [false, true]) {
      testWidgets(
        'user stays right after avatar toggles (reading: $reading, compact: $compact)',
        (t) async {
          final prompt = message({'role': 'user', 'content': 'Hi'});
          final reply = message({'role': 'assistant', 'content': 'OK'});
          for (final avatar in ['none', 'star', 'none']) {
            await showContent(
              t,
              SizedBox(
                width: 340,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    ChatMessageTile(message: prompt, compact: compact),
                    ChatMessageTile(message: reply, compact: compact),
                  ],
                ),
              ),
              preferences: WorkPreferences(
                readingLayout: reading,
                userAvatar: avatar,
                assistantAvatar: 'terminal',
              ),
            );
            final row = t.getRect(find.byType(ChatMessageTile).first);
            expect(
              t.getRect(find.widgetWithText(SelectableText, 'Hi')).right,
              closeTo(row.right - (reading ? 0 : 16), 1),
            );
            expect(
              t.getCenter(find.byTooltip('Copy message')).dx,
              greaterThan(row.center.dx),
            );
            expect(
              t.getRect(find.byIcon(Icons.terminal)).left,
              closeTo(row.left, 1),
            );
            if (avatar == 'star') {
              expect(
                t.getCenter(find.byIcon(Icons.star_outline)).dx,
                greaterThan(row.center.dx),
              );
            } else {
              expect(find.byIcon(Icons.star_outline), findsNothing);
            }
          }
        },
      );
    }
  }

  testWidgets('reply actions preserve Markdown and quote every line', (
    t,
  ) async {
    final copies = captureCopies(t);
    const source = '**Title**\n\n- `first`\n- second';
    String? quote;
    await showContent(
      t,
      ChatMessageTile(
        message: message({'role': 'assistant', 'content': source}),
        onQuoteInComposer: (s) => quote = s,
      ),
    );
    await chooseMessageAction(t, 'assistant', 'Copy plain text');
    await t.tap(find.byTooltip('Copy reply as Markdown'));
    await t.pumpAndSettle();
    expect(copies, ['Title\n\n• first\n• second', source]);
    await chooseMessageAction(t, 'assistant', 'Quote in composer');
    expect(quote, '> **Title**\n> \n> - `first`\n> - second\n\n');
  });

  testWidgets('ask again recovers real images and serialized text files', (
    t,
  ) async {
    const pixel =
        'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jD1sAAAAASUVORK5CYII=';
    const source = ' ask \n[附件：a.txt]\n exact\n';
    final prompt = message({
      'role': 'user',
      'content': [
        {'type': 'text', 'text': source},
        {'type': 'image', 'data': pixel, 'mimeType': 'image/png'},
      ],
    });
    ChatMessage? selected;
    await showContent(
      t,
      ChatMessageTile(
        message: prompt,
        onRestoreInComposer: (m) => selected = m,
      ),
    );
    await chooseMessageAction(t, 'user', 'Ask again');
    final draft = await t.runAsync(() => selected!.restoreDraft());
    expect(draft!.text, ' ask ');
    expect(draft.attachments.first.imageBlock()['data'], pixel);
    expect(draft.attachments.last.text, ' exact\n');
    expect(DraftAttachment.promptText(draft.text, draft.attachments), source);
    final missing = message({
      'role': 'user',
      'content': [
        {'type': 'image', 'mimeType': 'image/png'},
      ],
    });
    await expectLater(missing.restoreDraft(), throwsFormatException);
    final partial = message({
      'role': 'user',
      'content': [
        {'type': 'text', 'text': 'caption'},
        {'type': 'text', 'redacted': true, 'text': 'unavailable'},
      ],
    });
    await expectLater(partial.restoreDraft(), throwsFormatException);
  });

  testWidgets(
    'reading layout shows only supplied times and folds independently',
    (t) async {
      await showContent(
        t,
        SingleChildScrollView(
          child: Column(
            children: [
              ChatMessageTile(
                message: message({
                  'role': 'user',
                  'timestamp': '2025-01-02T11:30:00',
                  'content': 'Question',
                }),
              ),
              for (final id in ['a', 'b'])
                ChatMessageTile(
                  message: message({'role': 'assistant', 'content': id * 1200}),
                ),
            ],
          ),
        ),
        preferences: const WorkPreferences(
          readingLayout: true,
          showMessageTime: true,
          userAvatar: 'star',
          assistantAvatar: 'terminal',
        ),
      );
      expect(find.text('2025-01-02 11:30'), findsOneWidget);
      expect(find.byIcon(Icons.star_outline), findsOneWidget);
      expect(find.byIcon(Icons.terminal), findsNWidgets(2));
      expect(find.text('You'), findsOneWidget);
      await t.tap(find.text('Collapse reply').first);
      await t.pumpAndSettle();
      expect(find.byType(MarkdownBody), findsOneWidget);
      await t.tap(find.text('Expand reply'));
      await t.pumpAndSettle();
      expect(find.byType(MarkdownBody), findsNWidgets(2));
    },
  );

  testWidgets('replies share styles until the theme or typography changes', (
    t,
  ) async {
    final replies = [
      for (final value in ['first', 'second'])
        message({'role': 'assistant', 'content': value}),
    ];
    Future<MarkdownStyleSheet> render(
      ThemeData theme,
      WorkPreferences prefs,
    ) async {
      await showContent(
        t,
        Theme(
          data: theme,
          child: Column(
            children: [
              for (final reply in replies) ChatMessageTile(message: reply),
            ],
          ),
        ),
        preferences: prefs,
      );
      final bodies = t.widgetList<MarkdownBody>(find.byType(MarkdownBody));
      expect(bodies.map((body) => body.data), ['first', 'second']);
      expect(bodies.last.styleSheet, same(bodies.first.styleSheet));
      return bodies.first.styleSheet!;
    }

    final light = ThemeData.light();
    final dark = ThemeData.dark();
    const initial = WorkPreferences();
    final original = await render(light, initial);
    expect(
      await render(light.copyWith(), initial.copyWith(showMessageTime: true)),
      same(original),
    );
    final larger = initial.copyWith(messageFontSize: 20);
    expect((await render(light, larger)).p!.fontSize, 20);
    final spaced = larger.copyWith(messageLineHeight: 2);
    final updated = await render(light, spaced);
    expect(updated.p!.height, 2);
    expect(updated.code!.backgroundColor, light.colorScheme.surfaceContainer);
    final night = await render(dark, spaced);
    expect(night.code!.backgroundColor, dark.colorScheme.surfaceContainer);
    expect(night.p!.fontSize, 20);
    expect(night.p!.height, 2);
    expect((await render(light, initial)).p, original.p);
  });

  testWidgets('unchanged history uses the latest project link handlers', (
    t,
  ) async {
    final reply = message({
      'role': 'assistant',
      'content':
          '[Guide](guide.md)\n\n`lib/main.dart:3`\n\n'
          'lib/file_name.dart:42\n\n'
          '[app.js:7](docs/app.js:9)',
    });
    final opened = <String>[];
    Future<void> render(String project) => showContent(
      t,
      ChatMessageTile(
        message: reply,
        openProjectLink: (href) {
          opened.add('$project/$href');
          return true;
        },
      ),
    );
    await render('old');
    final body = t.widget<MarkdownBody>(find.byType(MarkdownBody));
    await render('new');
    expect(t.widget<MarkdownBody>(find.byType(MarkdownBody)), same(body));
    await t.tap(find.text('Guide', findRichText: true));
    await t.tap(find.text('lib/main.dart:3'));
    await t.tap(find.text('lib/file_name.dart:42', findRichText: true));
    await t.tap(find.text('app.js:7', findRichText: true));
    expect(opened, [
      'new/guide.md',
      'new/lib/main.dart#L3',
      'new/lib/file_name.dart#L42',
      'new/docs/app.js:9',
    ]);
  });

  testWidgets(
    'streaming reuses closed code but updates growing code and preferences',
    (t) async {
      final copies = captureCopies(t);
      final transcript = Transcript.fromSnapshot(
        SessionSnapshot(
          sessionId: 'session',
          status: 'running',
          lastSeq: 0,
          messages: const [],
          events: const [],
          pendingDialogs: const [],
          hasMore: false,
        ),
      );
      var seq = 0;
      const wrapped = WorkPreferences(wrapCode: true);
      Future<void> render(
        String delta, [
        WorkPreferences prefs = wrapped,
      ]) async {
        if (delta.isNotEmpty) {
          transcript.apply(
            WireEvent(
              type: 'message_update',
              seq: ++seq,
              data: {'eventType': 'text_delta', 'delta': delta},
            ),
          );
        }
        await showContent(
          t,
          SingleChildScrollView(
            child: ChatMessageTile(message: transcript.streamingReply!),
          ),
          preferences: prefs,
        );
      }

      MarkdownBody body() => t.widget<MarkdownBody>(find.byType(MarkdownBody));
      Text line() => t.widget<Text>(find.text('final x = 1;'));

      await render('```dart\nfinal x');
      expect(find.text('final x'), findsOneWidget);
      await render(' = 1;\nprint(x);\n```\n\nDone');
      expect(find.text('final x'), findsNothing);
      final closed = line();
      final previous = body();
      await render(' now');
      expect(body().data, endsWith('Done now'));
      expect(body().styleSheet, same(previous.styleSheet));
      expect(body().builders, same(previous.builders));
      expect(line(), same(closed));
      await t.tap(find.byTooltip('Copy code'));
      await t.pumpAndSettle();
      expect(copies, ['final x = 1;\nprint(x);\n']);

      await render('', wrapped.copyWith(messageFontSize: 20));
      expect(body().styleSheet!.p!.fontSize, 20);
      await render('', wrapped.copyWith(codeFontSize: 18));
      expect(line().style!.fontSize, 18);
      expect(find.text('2  '), findsOneWidget);
      await render('', wrapped.copyWith(showCodeLineNumbers: false));
      expect(find.text('2  '), findsNothing);
      expect(find.text('final x = 1;\nprint(x);'), findsOneWidget);
      await render('', wrapped.copyWith(wrapCode: false));
      expect(find.text('1\n2'), findsOneWidget);
    },
  );

  testWidgets(
    'wrapped fenced code opens fullscreen and copies without gutter',
    (t) async {
      final copies = captureCopies(t);
      const source = 'a < b && b > c\n  more  \n';
      await showContent(
        t,
        ChatMessageTile(
          message: message({
            'role': 'assistant',
            'content': '```dart\n$source```',
          }),
        ),
        preferences: const WorkPreferences(wrapCode: true, codeFontSize: 18),
      );
      expect(t.widget<Text>(find.text('  more  ')).style!.fontSize, 18);
      await t.tap(find.byTooltip('Fullscreen code'));
      await t.pumpAndSettle();
      await t.tap(find.byTooltip('Wrap code').last);
      await t.pumpAndSettle();
      await t.tap(find.byTooltip('Copy code').last);
      await t.pumpAndSettle();
      expect(copies, [source]);
    },
  );
}
