// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/work_code_view.dart';
import 'package:work_mobile/src/work_language.dart';
import 'package:work_mobile/src/work_preferences.dart';

Widget _app(Widget child, {bool wrap = true}) => WorkLanguageScope(
  language: WorkLanguage.english,
  select: (_) async => true,
  child: WorkPreferencesScope(
    preferences: WorkPreferences(wrapCode: wrap, codeFontSize: 18),
    child: MaterialApp(home: Scaffold(body: child)),
  ),
);

void main() {
  test('deferred widths and change counts keep original code semantics', () {
    final source = WorkCodeContent('x\n\t好𠀀a');
    expect(source.columns, 9);
    expect(source.columns, 9);
    expect(WorkCodeContent('').columns, 0);
    final patch = WorkCodeContent(
      '--- a/file\n+++ b/file\n@@ -1,2 +1,3 @@\n keep\n-old\n+new\n+last',
      isDiff: true,
    );
    expect(patch.hasCompleteDiff, isTrue);
    expect((patch.added, patch.removed), (2, 1));
    final edit = WorkCodeContent.replacement([
      ' file',
      '-old',
      '-old2',
      '+new',
    ]);
    expect((edit.added, edit.removed), (1, 2));
    expect(edit.columns, 5);
  });

  testWidgets(
    'long unwrapped changes keep both columns visible on narrow screens',
    (t) async {
      final before = '-${'x' * 250}';
      final code = WorkCodeContent(
        '@@ -1 +2 @@\n$before\n+after',
        isDiff: true,
      );
      await t.pumpWidget(
        _app(
          SizedBox(width: 300, height: 260, child: WorkCodeView(code: code)),
          wrap: false,
        ),
      );
      await t.tap(find.byTooltip('Side-by-side diff'));
      await t.pumpAndSettle();
      expect(find.text('+after').hitTestable(), findsOneWidget);
      expect(
        t.getTopLeft(find.text(before)).dy,
        t.getTopLeft(find.text('+after')).dy,
      );
    },
  );

  testWidgets(
    'split rows use original paths, context offsets and uneven changes',
    (t) async {
      final refs = <String>[];
      final code = WorkCodeContent(
        '--- a/old.dart\n+++ b/new.dart\n@@ -31,2 +98,3 @@\n-old\n+new\n+extra\n same\n@@ -60 +200 @@\n-later\n+last',
        isDiff: true,
      );
      await t.pumpWidget(_app(WorkCodeView(code: code, onReference: refs.add)));
      await t.tap(find.byTooltip('Side-by-side diff'));
      await t.pumpAndSettle();
      expect(
        t.getTopLeft(find.text('-old')).dy,
        t.getTopLeft(find.text('+new')).dy,
      );
      expect(
        t.getTopLeft(find.text('-old')).dx,
        lessThan(t.getTopLeft(find.text('+new')).dx),
      );
      Future<void> reference(Finder line) async {
        await t.longPress(line);
        await t.pumpAndSettle();
        await t.tap(find.text('Reference line'));
        await t.pumpAndSettle();
      }

      await reference(find.text('-old'));
      await reference(find.text('+extra'));
      await reference(find.text(' same').first);
      await reference(find.text(' same').last);
      await t.tap(find.byTooltip('Unified diff'));
      await t.pumpAndSettle();
      await reference(find.text('+last'));
      expect(refs, [
        'old.dart:31',
        'new.dart:99',
        'old.dart:32',
        'new.dart:100',
        'new.dart:200',
      ]);
    },
  );

  testWidgets('wrapped target survives narrow resize, fullscreen and escape', (
    t,
  ) async {
    final refs = <String>[];
    final long = 'word ' * 18;
    final code = WorkCodeContent(
      List.generate(200, (i) => '$i $long').join('\n'),
    );
    final view = WorkCodeView(
      code: code,
      path: 'src/file',
      targetLine: 160,
      onReference: refs.add,
    );
    await t.pumpWidget(_app(SizedBox(width: 240, height: 260, child: view)));
    final target = find
        .text('159 $long')
        .hitTestable(at: const Alignment(0, -0.95));
    expect(t.widget<Text>(target).style!.fontSize, 18);
    expect(t.widget<Text>(target).softWrap, true);
    await t.tap(find.byTooltip('Full screen'));
    await t.pumpAndSettle();
    await t.binding.setSurfaceSize(const Size(320, 400));
    addTearDown(() => t.binding.setSurfaceSize(null));
    await t.pumpAndSettle();
    await t.tap(find.byTooltip('Disable wrapping').hitTestable());
    await t.pumpAndSettle();
    await t.sendKeyEvent(LogicalKeyboardKey.escape);
    await t.pumpAndSettle();
    expect(find.byTooltip('Full screen').hitTestable(), findsOneWidget);
    expect(t.widget<Text>(find.text('159 $long')).softWrap, false);
    await t.tap(find.byTooltip('Reference file'));
    await t.pumpAndSettle();
    expect(refs, ['src/file']);
  });

  testWidgets('replacing document dismisses its fullscreen preview', (t) async {
    Widget app(String text) =>
        _app(WorkCodeView(code: WorkCodeContent(text), path: 'same'));
    await t.pumpWidget(app('previous'));
    await t.tap(find.byTooltip('Full screen'));
    await t.pumpAndSettle();
    await t.pumpWidget(app('current'));
    await t.pumpAndSettle();
    expect(find.text('previous'), findsNothing);
    expect(find.text('current').hitTestable(), findsOneWidget);
  });
}
