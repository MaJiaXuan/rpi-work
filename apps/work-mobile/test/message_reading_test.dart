// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/draft_attachment.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/work_preferences.dart';

import 'content_actions_test.dart'
    show captureCopies, chooseMessageAction, message, showContent;

void main() {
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
