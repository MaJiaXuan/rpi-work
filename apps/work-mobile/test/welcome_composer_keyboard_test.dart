// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/work_preferences.dart';
import 'package:work_mobile/src/workspace_welcome.dart';

void main() {
  testWidgets(
    'welcome delegates composition and Shift+Enter to text input, then sends once',
    (t) async {
      final draft = TextEditingController(), focus = FocusNode();
      final sends = <String>[];
      Future<void> render(WorkPreferences preferences) => t.pumpWidget(
        WorkPreferencesScope(
          preferences: preferences,
          child: MaterialApp(
            home: Scaffold(
              body: WorkspaceWelcome(
                onAttach: () {},
                onRemove: (_) {},
                files: const [],
                draft: draft,
                focus: focus,
                keyboardOpen: true,
                online: true,
                busy: false,
                onInput: () {},
                onConfigure: (_) {},
                onSend: () => sends.add(draft.text),
              ),
            ),
          ),
        ),
      );
      await render(const WorkPreferences(enterToSend: true));
      await t.showKeyboard(find.byType(TextField));
      t.testTextInput.updateEditingValue(
        const TextEditingValue(
          text: 'qi',
          selection: TextSelection.collapsed(offset: 2),
          composing: TextRange(start: 0, end: 2),
        ),
      );
      await t.pump();
      expect(await t.sendKeyDownEvent(LogicalKeyboardKey.enter), isFalse);
      await t.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await t.enterText(find.byType(TextField), '气');
      await t.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      expect(await t.sendKeyDownEvent(LogicalKeyboardKey.enter), isFalse);
      await t.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await t.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await t.enterText(find.byType(TextField), '气\n下一行');
      await t.testTextInput.receiveAction(TextInputAction.newline);
      expect(sends, isEmpty);
      await render(const WorkPreferences());
      await t.sendKeyEvent(LogicalKeyboardKey.enter);
      expect(sends, isEmpty);
      await render(const WorkPreferences(enterToSend: true));
      await t.sendKeyDownEvent(LogicalKeyboardKey.numpadEnter);
      await t.sendKeyRepeatEvent(LogicalKeyboardKey.numpadEnter);
      await t.sendKeyUpEvent(LogicalKeyboardKey.numpadEnter);
      expect(sends, ['气\n下一行']);
      await t.pumpWidget(const SizedBox());
      focus.dispose();
      draft.dispose();
    },
  );
}
