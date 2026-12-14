import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/conversation.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_language.dart';

import 'content_actions_test.dart' show chooseMessageAction;
import 'support/node_tls.dart';

void main() {
  testWidgets(
    'background stop reclaims once into the latest draft and restores images on open',
    (t) async {
      final submission = SessionSubmission()..changeDraft('initial');
      final requests = <Json>[];
      await t.runAsync(() async {
        final node = await _queueNode(requests);
        final stop = submission.stopRun(node, 'target', recoverQueue: true);
        submission.changeDraft('still typing');
        await submission.stopRun(node, 'target', recoverQueue: true);
        await stop;
      });
      expect(requests, [
        {'type': 'abort'},
      ]);
      expect(submission.draft, 'first\n\nsecond\n\nstill typing');
      await _open(t, submission);
      for (
        var i = 0;
        i < 30 && find.text('Returned image 1.png').evaluate().isEmpty;
        i++
      ) {
        await t.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await t.pump();
      }
      expect(find.text('Returned image 1.png'), findsOneWidget);
    },
  );

  testWidgets('sidebar and open composer share the outstanding stop', (
    t,
  ) async {
    final node = _Node(running: true);
    final submission = SessionSubmission();
    final statuses = <String?>[];
    await _open(t, submission, node: node, onStatus: statuses.add);
    final stopping = find.byWidgetPredicate(
      (widget) => widget is IconButton && widget.tooltip == 'Stopping…',
    );
    expect(find.byTooltip('Stop generation'), findsOneWidget);
    final stop = submission.stopRun(node, 'target', recoverQueue: false);
    await t.pump();
    expect(t.widget<IconButton>(stopping).onPressed, isNull);
    await t.tap(stopping);
    node.abortReply.complete();
    await stop;
    await t.pump();
    expect(statuses.last, 'stopping');
    await submission.stopRun(node, 'target', recoverQueue: false);
    expect(t.widget<IconButton>(stopping).onPressed, isNull);
    await t.tap(stopping);
    expect(node.aborts, 1);
  });

  testWidgets('changed draft invalidates an open replacement confirmation', (
    t,
  ) async {
    final submission = SessionSubmission()..changeDraft('old');
    await _open(t, submission);
    await chooseMessageAction(t, 'user', 'Ask again');
    submission.changeDraft('recovered while asking');
    await t.pump();
    await t.tap(find.text('Replace draft'));
    await t.pumpAndSettle();
    expect(submission.draft, 'recovered while asking');
    expect(find.text('note.txt'), findsNothing);
  });

  testWidgets('quote preserves draft, ask again confirms and restores files', (
    t,
  ) async {
    final submission = SessionSubmission()..changeDraft('draft');
    await _open(t, submission);
    final editor = t.widget<EditableText>(
      find.descendant(
        of: find.byType(TextField),
        matching: find.byType(EditableText),
      ),
    );
    editor.controller.value = const TextEditingValue(
      text: 'draft',
      selection: TextSelection.collapsed(offset: 1),
      composing: TextRange(start: 0, end: 2),
    );
    await _quoteReply(t);
    expect(submission.draft, 'draft\n\n> answer\n\n');
    expect(editor.controller.value.composing, TextRange.empty);
    expect(editor.controller.selection.baseOffset, submission.draft.length);
    expect(editor.focusNode.hasFocus, isTrue);
    await chooseMessageAction(t, 'user', 'Ask again');
    await t.tap(find.text('Keep draft'));
    await t.pumpAndSettle();
    expect(submission.draft, 'draft\n\n> answer\n\n');
    await chooseMessageAction(t, 'user', 'Ask again');
    await t.tap(find.text('Replace draft'));
    await t.pumpAndSettle();
    expect(submission.draft, 'ask');
    expect(find.text('note.txt'), findsOneWidget);
    expect(editor.focusNode.hasFocus, isTrue);
  });

  testWidgets('bulk group actions allow subsequent individual overrides', (
    t,
  ) async {
    await _open(t, SessionSubmission());
    await _choose(t, 'Session actions', 'Expand all tool groups');
    expect(find.text('read'), findsOneWidget);
    expect(find.text('write'), findsOneWidget);
    await t.tap(find.text('Run commands ×1 · Write files ×1'));
    await t.pumpAndSettle();
    expect(find.text('read'), findsOneWidget);
    expect(find.text('write'), findsNothing);
    await _choose(t, 'Session actions', 'Collapse all tool groups');
    expect(find.text('read'), findsNothing);
    expect(find.text('write'), findsNothing);
  });

  testWidgets('tabs and toggle disappear during fullscreen reading', (t) async {
    var toggles = 0;
    await _open(t, SessionSubmission(), toggle: () => toggles++);
    final toggle = find.byTooltip('Toggle session sidebar');
    await t.tap(toggle);
    expect(toggles, 1);
    expect(find.text('Tabs'), findsOneWidget);
    await t.tap(find.byTooltip('Fullscreen reading'));
    await t.pumpAndSettle();
    expect(toggle, findsNothing);
    expect(find.text('Tabs'), findsNothing);
    await _quoteReply(t);
    expect(find.text('Tabs'), findsOneWidget);
    expect(
      t
          .widget<EditableText>(
            find.descendant(
              of: find.byType(TextField),
              matching: find.byType(EditableText),
            ),
          )
          .focusNode
          .hasFocus,
      isTrue,
    );
  });
}

Future<void> _quoteReply(WidgetTester tester) =>
    chooseMessageAction(tester, 'assistant', 'Quote in composer');

Future<void> _choose(WidgetTester t, String tooltip, String label) async {
  await t.tap(find.byTooltip(tooltip));
  await t.pumpAndSettle();
  await t.tap(find.text(label));
  await t.pumpAndSettle();
}

Future<void> _open(
  WidgetTester t,
  SessionSubmission submission, {
  VoidCallback? toggle,
  _Node? node,
  ValueChanged<String?>? onStatus,
}) async {
  t.view.devicePixelRatio = 1;
  t.view.physicalSize = Size(toggle == null ? 850 : 320, 1200);
  addTearDown(t.view.resetPhysicalSize);
  addTearDown(t.view.resetDevicePixelRatio);
  node ??= _Node();
  await t.pumpWidget(
    WorkLanguageScope(
      language: WorkLanguage.english,
      select: (_) async => true,
      child: MaterialApp(
        home: ConversationScreen(
          node: node,
          session: node.session,
          submission: submission,
          close: () {},
          authorizationLost: () {},
          toggleSidebar: toggle,
          sessionStatusChanged: onStatus,
          drawer: toggle == null ? null : const Drawer(),
          sessionTabs: const Text('Tabs'),
        ),
      ),
    ),
  );
  await t.pumpAndSettle();
}

class _Node extends Fake implements WorkNode {
  _Node({this.running = false});
  final bool running;
  final abortReply = Completer<void>();
  int aborts = 0;
  @override
  Future<void> abort(String id) {
    aborts++;
    return abortReply.future;
  }

  @override
  final origin = Uri.parse('https://test.example');
  @override
  final keepsHistory = false;
  late final session = SessionSummary(
    id: 'target',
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
  Future<SessionAccess> access(String id) async => SessionAccess(
    commands: {'prompt', 'abort'},
    snapshotLimit: false,
    dialogReply: false,
  );
  @override
  Future<SessionSnapshot> snapshot(String id, {int? limit}) async =>
      SessionSnapshot(
        sessionId: id,
        status: running ? 'running' : 'idle',
        lastSeq: 0,
        messages: [
          {'role': 'user', 'content': 'ask\n[附件：note.txt]\nfile'},
          for (final tool in ['read', 'edit', 'write', 'bash']) ...[
            if (tool == 'write') {'role': 'assistant', 'content': 'answer'},
            {
              'role': 'toolResult',
              'toolName': tool,
              'toolCallId': tool,
              'content': 'result',
            },
          ],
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
    final stream = StreamController<WireEvent>.broadcast();
    addTearDown(stream.close);
    return stream.stream;
  }
}

Future<WorkNode> _queueNode(List<Json> requests) async {
  const nodeId = 'queue-stop';
  final hash = sha256
      .convert(utf8.encode('mobile-tls:$nodeId'))
      .toString()
      .substring(0, 16);
  final tls = await NodeTls.start();
  addTearDown(() => tls.server.close(force: true));
  tls.server.listen((request) async {
    final response = request.response;
    final body = await utf8.decoder.bind(request).join();
    if (request.uri.path.endsWith('/redeem')) {
      response.cookies.add(
        Cookie('rpi_work_desktop_$hash', 'a' * 64)
          ..path = '/'
          ..secure = true,
      );
    }
    if (request.uri.path == '/api/v1/sessions/target/commands') {
      requests.add(jsonDecode(body) as Json);
    }
    response.headers.contentType = ContentType.json;
    response.write(
      jsonEncode(switch (request.uri.path) {
        '/api/v1/health' => {'sharingEnabled': true, 'nodeId': nodeId},
        '/api/v1/auth' || '/api/v1/auth/qr/redeem' => {'authenticated': true},
        '/api/v1/sessions/target/commands' => {
          'type': 'response',
          'command': 'abort',
          'success': true,
          'data': {
            'steer': [
              {'text': 'first'},
            ],
            'followUp': [
              {
                'text': 'second',
                'images': [
                  {
                    'mediaType': 'image/png',
                    'data': 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jD1sAAAAASUVORK5CYII=',
                  },
                ],
              },
            ],
          },
        },
        _ => throw StateError('Unexpected endpoint ${request.uri}'),
      }),
    );
    await response.close();
  });
  final node = await tls.connect(nodeId);
  addTearDown(node.close);
  return node;
}
