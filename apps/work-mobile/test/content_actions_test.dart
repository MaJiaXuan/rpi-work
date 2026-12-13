// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_code_view.dart';
import 'package:work_mobile/src/work_language.dart';
import 'package:work_mobile/src/work_preferences.dart';

ChatMessage message(Json row) => Transcript.fromSnapshot(
  SessionSnapshot(
    sessionId: 'session',
    status: 'ready',
    lastSeq: 0,
    messages: [row],
    events: const [],
    pendingDialogs: const [],
    hasMore: false,
  ),
).messages.single;

Future<void> showContent(
  WidgetTester t,
  Widget child, {
  WorkPreferences preferences = const WorkPreferences(),
}) async {
  await t.pumpWidget(
    WorkLanguageScope(
      language: WorkLanguage.english,
      select: (_) async => true,
      child: WorkPreferencesScope(
        preferences: preferences,
        child: MaterialApp(home: Scaffold(body: child)),
      ),
    ),
  );
  await t.pumpAndSettle();
}

List<String> captureCopies(WidgetTester t) {
  final texts = <String>[];
  final messenger = t.binding.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
    if (call.method == 'Clipboard.setData') {
      texts.add((call.arguments as Map)['text'] as String);
    }
    return null;
  });
  addTearDown(
    () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
  );
  return texts;
}

Future<void> chooseMessageAction(
  WidgetTester t,
  String role,
  String label, {
  bool mouse = false,
}) async {
  final tile = find.byWidgetPredicate(
    (widget) => widget is ChatMessageTile && widget.message.role == role,
  );
  final region = find
      .descendant(
        of: tile,
        matching: find.byWidgetPredicate(
          (widget) =>
              widget is GestureDetector &&
              widget.onLongPressStart != null &&
              widget.onSecondaryTapUp != null,
        ),
      )
      .first;
  await t.ensureVisible(region);
  await t.pumpAndSettle();
  final point = t.getTopLeft(region) + const Offset(3, 3);
  if (mouse) {
    final pointer = await t.startGesture(
      point,
      kind: PointerDeviceKind.mouse,
      buttons: kSecondaryMouseButton,
    );
    await pointer.up();
  } else {
    await t.longPressAt(point);
  }
  await t.pumpAndSettle();
  if (find.text(label).evaluate().isEmpty) {
    await t.tap(find.byIcon(Icons.more_vert));
    await t.pumpAndSettle();
  }
  await t.tap(find.text(label).last);
  await t.pumpAndSettle();
}

void main() {
  for (final reading in [false, true]) {
    testWidgets(
      'message and reply shortcuts are visible without ellipses (reading: $reading)',
      (t) async {
        t.view.devicePixelRatio = 1;
        t.view.physicalSize = const Size(320, 640);
        addTearDown(t.view.resetPhysicalSize);
        addTearDown(t.view.resetDevicePixelRatio);
        await showContent(
          t,
          Column(
            children: [
              ChatMessageTile(
                message: message({
                  'role': 'user',
                  'content': 'My question',
                  'entryId': 'q1',
                }),
                onQuoteInComposer: (_) {},
                onEditInComposer: (_) {},
                onBranchFromQuestion: (_) {},
                onRestoreInComposer: (_) {},
              ),
              ChatMessageTile(
                message: message({'role': 'assistant', 'content': 'My reply'}),
                onQuoteInComposer: (_) {},
              ),
            ],
          ),
          preferences: WorkPreferences(readingLayout: reading),
        );
        expect(find.byIcon(Icons.more_horiz), findsNothing);
        expect(find.byIcon(LucideIcons300.ellipsis), findsNothing);
        for (final label in ['Message actions', 'Reply actions']) {
          expect(find.byTooltip(label), findsNothing);
        }
        for (final label in [
          'Copy message',
          'Edit in composer',
          'Branch from this question',
          'Copy reply as Markdown',
        ]) {
          expect(find.byTooltip(label).hitTestable(), findsOneWidget);
        }
        for (final label in [
          'Ask again',
          'Copy plain text',
          'Quote in composer',
        ]) {
          expect(find.byTooltip(label), findsNothing);
        }
        for (final icon in [
          LucideIcons300.rotateCcw,
          LucideIcons300.fileText,
          LucideIcons300.quote,
        ]) {
          expect(find.byIcon(icon), findsNothing);
        }
        expect(
          t.getTopLeft(find.byTooltip('Copy message')).dy,
          greaterThanOrEqualTo(t.getBottomLeft(find.byType(SelectableText)).dy),
        );
        expect(t.takeException(), isNull);
      },
    );
  }

  testWidgets('user actions distinguish the entry ID from the message ID', (
    t,
  ) async {
    String? edited, branched;
    const prompt = '  one\ntwo  ';
    Future<void> render(Json ids) => showContent(
      t,
      ChatMessageTile(
        message: message({'role': 'user', ...ids, 'content': prompt}),
        onEditInComposer: (s) => edited = s,
        onBranchFromQuestion: (s) => branched = s,
      ),
    );
    await render({'entryId': 'saved-question', 'messageId': 'stream'});
    expect(find.byIcon(Icons.more_horiz), findsNothing);
    await t.tap(find.byTooltip('Branch from this question'));
    await t.pumpAndSettle();
    expect(branched, 'saved-question');
    await render({'messageId': 'stream-only'});
    expect(find.byTooltip('Branch from this question'), findsNothing);
    await t.tap(find.byTooltip('Edit in composer'));
    await t.pumpAndSettle();
    expect(edited, prompt);
  });

  testWidgets('attachment copy uses only original text and edit is disabled', (
    t,
  ) async {
    final copies = captureCopies(t);
    final edits = <String>[];
    await showContent(
      t,
      ChatMessageTile(
        message: message({
          'role': 'user',
          'content': [
            {'type': 'text', 'text': 'caption\n'},
            {'type': 'image', 'data': 'pixels'},
          ],
        }),
        onEditInComposer: edits.add,
      ),
    );
    final edit = find.widgetWithIcon(IconButton, LucideIcons300.pencil);
    expect(t.widget<IconButton>(edit).onPressed, isNull);
    await t.tap(find.byTooltip('Editing unavailable for image attachments'));
    await t.pumpAndSettle();
    expect(edits, isEmpty);
    await t.tap(find.byTooltip('Copy message text'));
    await t.pumpAndSettle();
    expect(copies, ['caption\n']);
  });

  testWidgets(
    'line menu uses old and new hunk locations and original patch bytes',
    (t) async {
      const patch =
          '--- a/old.txt\r\n+++ b/new.txt\r\n@@ -31 +98 @@\r\n-old\r\n+new\r\n';
      final copies = captureCopies(t);
      await showContent(
        t,
        WorkCodeView(
          code: WorkCodeContent(patch, isDiff: true, completePatchSource: true),
        ),
      );
      await t.longPress(find.text('-old'));
      await t.pumpAndSettle();
      await t.tap(find.text('Copy path:line'));
      await t.pumpAndSettle();
      final pointer = await t.startGesture(
        t.getCenter(find.text('+new')),
        kind: PointerDeviceKind.mouse,
        buttons: kSecondaryMouseButton,
      );
      await pointer.up();
      await t.pumpAndSettle();
      await t.tap(find.text('Copy path:line'));
      await t.pumpAndSettle();
      await t.longPress(find.text('@@ -31 +98 @@'));
      await t.pumpAndSettle();
      expect(find.text('Copy path:line'), findsNothing);
      await t.tap(find.text('Copy patch'));
      await t.pumpAndSettle();
      expect(copies, ['old.txt:31', 'new.txt:98', patch]);
    },
  );

  testWidgets('file line actions preserve navigation to a requested line', (
    t,
  ) async {
    final copies = captureCopies(t);
    await showContent(
      t,
      WorkCodeView(
        code: WorkCodeContent(List.generate(200, (i) => 'line $i').join('\n')),
        targetLine: 160,
        path: 'src/example.dart',
      ),
    );
    await t.longPress(find.text('line 159').hitTestable());
    await t.pumpAndSettle();
    await t.tap(find.text('Copy path:line'));
    await t.pumpAndSettle();
    expect(copies, ['src/example.dart:160']);
  });

  testWidgets('fenced code gutter updates without changing selectable code', (
    t,
  ) async {
    final tile = ChatMessageTile(
      message: message({
        'role': 'assistant',
        'content': '````\nfirst\nsecond\n````',
      }),
    );
    await showContent(t, tile);
    expect(find.text('1\n2'), findsOneWidget);
    expect(find.text('first\nsecond'), findsOneWidget);
    await showContent(
      t,
      tile,
      preferences: const WorkPreferences(showCodeLineNumbers: false),
    );
    expect(find.text('1\n2'), findsNothing);
    expect(find.text('first\nsecond', findRichText: true), findsWidgets);
  });

  test('an excerpt or incomplete hunk never provides a copyable patch', () {
    const source = '--- a/file\n+++ b/file\n@@ -3 +7 @@\n-before\n';
    expect(
      WorkCodeContent(
        source,
        isDiff: true,
        completePatchSource: true,
      ).completePatch,
      isNull,
    );
    expect(
      WorkCodeContent('$source+after\n', isDiff: true).completePatch,
      isNull,
    );
    expect(
      WorkCodeContent.replacement(['-before', '+after']).completePatch,
      isNull,
    );
  });
}
