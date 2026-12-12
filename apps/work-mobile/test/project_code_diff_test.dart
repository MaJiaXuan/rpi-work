import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/project_browser.dart';
import 'package:work_mobile/src/work_language.dart';

import 'support/node_tls.dart';

Future<WorkNode> _browserNode() async {
  const id = 'browser-test';
  final tls = await NodeTls.start();
  addTearDown(() => tls.server.close(force: true));
  tls.server.listen((request) async {
    await request.drain<void>();
    final response = request.response;
    final uri = request.uri;
    if (uri.path.endsWith('/redeem')) {
      final hash = sha256
          .convert(utf8.encode('mobile-tls:$id'))
          .toString()
          .substring(0, 16);
      response.headers.add(
        HttpHeaders.setCookieHeader,
        'rpi_work_desktop_$hash=${'ab' * 32}; Path=/; Secure; HttpOnly',
      );
    }
    final value = switch (uri.pathSegments.last) {
      'health' => {'sharingEnabled': true, 'nodeId': id},
      'auth' || 'redeem' => {'authenticated': true},
      'file' => {'path': 'a.txt', 'content': 'from ${uri.pathSegments[3]}'},
      'status' => {
        'isRepository': true,
        'branch': 'main',
        'files': [
          {'path': 'a.txt', 'status': 'MM', 'staged': true, 'unstaged': true},
        ],
      },
      'diff' => {
        'path': 'a.txt',
        'patch':
            '@@ -1 +3 @@\n-before\n+staged=${uri.queryParameters['staged']}\n',
      },
      _ => throw StateError('Unexpected request $uri'),
    };
    response.headers.contentType = ContentType.json;
    response.write(jsonEncode(value));
    await response.close();
  });
  final node = await tls.connect(id);
  addTearDown(node.close);
  return node;
}

void main() {
  testWidgets(
    'embedded browser isolates project and Git scopes across resize',
    (t) async {
      final node = (await t.runAsync(_browserNode))!;
      final references = <String>[];
      var closed = false;
      Widget pane(String project, {double height = 540}) => WorkLanguageScope(
        language: WorkLanguage.english,
        select: (_) async => true,
        child: MaterialApp(
          home: Scaffold(
            body: SizedBox(
              width: height < 200 ? 190 : 280,
              height: height,
              child: MediaQuery(
                data: MediaQueryData(
                  textScaler: TextScaler.linear(height < 200 ? 1.8 : 1),
                ),
                child: ProjectBrowserPane(
                  node: node,
                  projectId: project,
                  initialPath: 'a.txt',
                  onReference: references.add,
                  onClose: () => closed = true,
                  authorizationLost: () => fail('lost authorization'),
                ),
              ),
            ),
          ),
        ),
      );
      Future<void> load(Future<void> Function() open, String text) async {
        await t.runAsync(() async {
          await open();
          for (var i = 0; i < 150; i++) {
            await t.pump(const Duration(milliseconds: 40));
            if (find.text(text).evaluate().isNotEmpty) return;
            await Future<void>.delayed(const Duration(milliseconds: 10));
          }
          expect(find.text(text), findsOneWidget);
        });
        await t.pumpAndSettle();
      }

      await load(() => t.pumpWidget(pane('one')), 'from one');
      await t.tap(find.byTooltip('Reference file'));
      expect(references, ['a.txt']);
      await load(() => t.pumpWidget(pane('two')), 'from two');
      expect(find.text('from one', skipOffstage: false), findsNothing);
      await load(() => t.tap(find.text('Changes')), 'main');
      await load(() => t.tap(find.text('a.txt')), '+staged=false');
      await load(() => t.tap(find.text('Staged')), '+staged=true');
      expect(find.text('+staged=false', skipOffstage: false), findsNothing);
      await t.pumpWidget(pane('two', height: 145));
      await t.pumpAndSettle();
      await t.tap(find.byType(CloseButton));
      expect(closed, isTrue);
      await t.pumpWidget(
        WorkLanguageScope(
          language: WorkLanguage.english,
          select: (_) async => true,
          child: MaterialApp(
            home: Scaffold(
              body: Builder(
                builder: (context) => TextButton(
                  onPressed: () => showProjectBrowser(
                    context,
                    node,
                    'three',
                    initialPath: 'a.txt',
                    onReference: references.add,
                  ),
                  child: const Text('Browse'),
                ),
              ),
            ),
          ),
        ),
      );
      await load(() => t.tap(find.text('Browse')), 'from three');
      await t.tap(find.byTooltip('Full screen'));
      await t.pumpAndSettle();
      await t.longPress(find.text('from three').hitTestable());
      await t.pumpAndSettle();
      await t.tap(find.text('Reference line'));
      await t.pumpAndSettle();
      expect(find.text('Browse').hitTestable(), findsOneWidget);
      expect(references, ['a.txt', 'a.txt:1']);
    },
  );
}
