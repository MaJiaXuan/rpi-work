// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/draft_attachment.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/work_preferences.dart';

import 'content_actions_test.dart' show captureCopies, message, showContent;

void main() {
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
    Future<void> choose(String label) async {
      await t.tap(find.byTooltip('Reply actions'));
      await t.pumpAndSettle();
      await t.tap(find.text(label));
      await t.pumpAndSettle();
    }

    await choose('Copy plain text');
    await choose('Copy reply as Markdown');
    expect(copies, ['Title\n\n• first\n• second', source]);
    await choose('Quote in composer');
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
    await t.tap(find.byTooltip('Message actions'));
    await t.pumpAndSettle();
    await t.tap(find.text('Ask again'));
    await t.pumpAndSettle();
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
