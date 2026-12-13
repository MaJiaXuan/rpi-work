import 'dart:async';

import 'package:file_selector_platform_interface/file_selector_platform_interface.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/conversation.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_controls.dart';
import 'package:work_mobile/src/work_language.dart';
import 'package:work_mobile/src/work_preferences.dart';

const _preferences = WorkPreferences(
  enterToSend: true,
  messageWidth: 600,
  showContextUsage: false,
);
const _question = '  Earlier question\nsecond line';
const _entry = 'entry /?&';

Widget _app(Widget child, WorkPreferences preferences) => WorkLanguageScope(
  language: WorkLanguage.english,
  select: (_) async => true,
  child: WorkPreferencesScope(
    preferences: preferences,
    child: MaterialApp(home: child),
  ),
);

class _Node extends Fake implements WorkNode {
  _Node({this.running = false, this.queue = false, this.fork = true});
  final bool running, queue, fork;
  final prompts = <String>[], queued = <String>[];
  int aborts = 0;
  @override
  final origin = Uri.parse('https://test.example');
  @override
  final keepsHistory = false;
  SessionSummary get session => SessionSummary(
    id: 'session',
    title: 'Test',
    status: running ? 'running' : 'idle',
    updatedAt: 0,
    lastSeq: 0,
    pinned: false,
    archived: false,
  );
  @override
  Future<SessionSummary> openSession(String id) async => session;
  @override
  Future<SessionSummary> getSession(String id) async => session;
  @override
  Future<Set<String>> sessionManagementCapabilities() async => {
    if (fork) 'fork',
  };
  @override
  Future<SessionAccess> access(String id) async => SessionAccess(
    commands: {
      'prompt',
      'abort',
      'navigate',
      'get_message_summaries',
      'get_message_window',
      if (queue) 'queue_message',
    },
    snapshotLimit: false,
    dialogReply: false,
  );
  @override
  Future<SessionSnapshot> snapshot(String id, {int? limit}) async =>
      SessionSnapshot(
        sessionId: id,
        status: session.status,
        lastSeq: 0,
        messages: const [
          {
            'role': 'user',
            'entryId': _entry,
            'messageId': 'stream-id',
            'content': _question,
          },
        ],
        events: const [],
        pendingDialogs: const [],
        hasMore: false,
      );
  @override
  Stream<WireEvent> events(
    String id, {
    required int afterSeq,
    void Function()? onSubscribed,
  }) {
    scheduleMicrotask(onSubscribed!);
    final events = StreamController<WireEvent>.broadcast();
    addTearDown(events.close);
    return events.stream;
  }

  @override
  Future<void> prompt(String id, String text) async {
    prompts.add(text);
  }

  @override
  Future<bool> enqueueMessage(
    String id,
    String text, {
    String deliverAs = 'followUp',
  }) async {
    queued.add(text);
    return true;
  }

  @override
  Future<List<QueuedMessage>> getQueue(String id) async => [];
  @override
  Future<void> abort(String id) async {
    aborts++;
  }
}

class _Picker extends FileSelectorPlatform {
  @override
  Future<List<XFile>> openFiles({
    List<XTypeGroup>? acceptedTypeGroups,
    String? initialDirectory,
    String? confirmButtonText,
  }) async => [
    XFile.fromData(Uint8List.fromList([65]), path: 'note.txt'),
  ];
}

Future<SessionSubmission> _open(
  WidgetTester t,
  _Node node, {
  Future<void> Function(String)? branch,
  WorkPreferences preferences = _preferences,
}) async {
  final submission = SessionSubmission();
  await t.pumpWidget(
    _app(
      ConversationScreen(
        node: node,
        session: node.session,
        submission: submission,
        close: () {},
        authorizationLost: () => fail('Authorization lost'),
        forkFromQuestion: branch,
      ),
      preferences,
    ),
  );
  await t.pump();
  addTearDown(() async {
    await t.pumpWidget(const SizedBox());
    submission.dispose();
  });
  return submission;
}

Future<void> _menu(WidgetTester t) async {
  final mouse = await t.startGesture(
    // Right-click the bubble padding, outside the text selection toolbar.
    t.getRect(find.byType(SelectableText)).centerLeft - const Offset(8, 0),
    kind: PointerDeviceKind.mouse,
    buttons: kSecondaryMouseButton,
  );
  await mouse.up();
  await t.pumpAndSettle();
}

void main() {
  testWidgets(
    'conversation preferences limit width, hide context alone, and send once',
    (t) async {
      final node = _Node();
      await _open(t, node);
      expect(t.getSize(find.byType(WorkComposerFrame)).width, 600 - 24);
      expect(
        find.byTooltip('Current context usage — / — Token (—)'),
        findsNothing,
      );
      expect(find.byTooltip('Session total · Input — Token'), findsOneWidget);
      expect(find.byTooltip('Session total · Output — Token'), findsOneWidget);
      final field = find.byType(TextField);
      await t.enterText(field, 'draft');
      await t.pump();
      await t.sendKeyDownEvent(LogicalKeyboardKey.enter);
      await t.sendKeyRepeatEvent(LogicalKeyboardKey.enter);
      await t.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await t.pump();
      expect(node.prompts, ['draft']);
    },
  );

  for (final queue in [false, true]) {
    testWidgets(
      'running composer Enter uses only available queue (queue=$queue)',
      (t) async {
        final node = _Node(running: true, queue: queue);
        await _open(t, node);
        await t.enterText(find.byType(TextField), 'follow up');
        await t.pump();
        await t.sendKeyEvent(LogicalKeyboardKey.enter);
        await t.pump();
        expect(node.queued, queue ? ['follow up'] : isEmpty);
        expect(node.aborts, 0);
        expect(node.prompts, isEmpty);
      },
    );
  }

  testWidgets(
    'timeline menu branches from the stable entry and requests draft replacement',
    (t) async {
      final forked = <String>[];
      final submission = await _open(
        t,
        _Node(),
        branch: (entry) async => forked.add(entry),
      );
      await _menu(t);
      final branch = find.text('Branch from this question');
      expect(branch, findsOneWidget);
      final menuCount = find
          .byType(PopupMenuItem<VoidCallback>)
          .evaluate()
          .length;
      for (var i = 0; i <= menuCount; i++) {
        await t.sendKeyEvent(LogicalKeyboardKey.arrowDown);
        await t.pump();
        final selected = FocusManager.instance.primaryFocus?.context
            ?.findAncestorWidgetOfExactType<PopupMenuItem<VoidCallback>>();
        if (selected != null &&
            find
                .descendant(of: find.byWidget(selected), matching: branch)
                .evaluate()
                .isNotEmpty) {
          break;
        }
      }
      await t.sendKeyEvent(LogicalKeyboardKey.enter);
      await t.pumpAndSettle();
      expect(forked, [_entry]);
      submission.changeDraft('keep me');
      await t.pump();
      await t.tap(find.byTooltip('Edit in composer'));
      await t.pumpAndSettle();
      await t.tap(find.text('Keep draft'));
      await t.pumpAndSettle();
      expect(submission.draft, 'keep me');
      submission.changeDraft('');
      await t.pump();
      final previous = FileSelectorPlatform.instance;
      FileSelectorPlatform.instance = _Picker();
      addTearDown(() => FileSelectorPlatform.instance = previous);
      await t.tap(find.byTooltip('Add attachment'));
      await t.pumpAndSettle();
      await t.tap(find.text('Choose files'));
      await t.pumpAndSettle();
      expect(find.byType(WorkPanel), findsNothing);
      expect(find.text('note.txt'), findsOneWidget);
      await t.tap(find.byTooltip('Edit in composer'));
      await t.pumpAndSettle();
      await t.tap(find.text('Replace draft'));
      await t.pumpAndSettle();
      expect(find.text('note.txt'), findsNothing);
      expect(submission.draft, _question);
      expect(
        t.widget<TextField>(find.byType(TextField)).focusNode!.hasFocus,
        isTrue,
      );
    },
  );

  testWidgets('a node without advertised fork keeps editing available', (
    t,
  ) async {
    await _open(
      t,
      _Node(fork: false),
      branch: (_) async => fail('unexpected fork'),
    );
    expect(find.byTooltip('Branch from this question'), findsNothing);
    expect(find.byTooltip('Edit in composer'), findsOneWidget);
  });
}
