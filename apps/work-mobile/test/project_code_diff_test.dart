import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/project_browser.dart';
import 'package:work_mobile/src/work_code_view.dart';
import 'package:work_mobile/src/work_language.dart';

import 'support/node_tls.dart';

const _bundle = 'dist/WorkrPi-rpi-agent-flow.app';

Future<WorkNode> _browserNode({List<String>? images}) async {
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
    final path = uri.queryParameters['path'];
    if (images != null && uri.path == '/api/v1/projects/one/image') {
      images.add(path!);
      response.headers.contentType = ContentType('image', 'png');
      response.add(
        base64Decode(
          'iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEElEQVR4nGMwXvUOjhiQOQC0ug5ZNh9CuQAAAABJRU5ErkJggg==',
        ),
      );
      await response.close();
      return;
    }
    final failure = switch ((uri.pathSegments.last, path)) {
      ('file', _bundle) => 'select a regular file',
      ('file', 'invalid') => 'private server details',
      ('diff', 'missing') => 'select a changed file',
      ('diff', 'no-repo') => 'project is not a Git repository',
      _ => null,
    };
    if (failure != null) {
      response.statusCode = HttpStatus.badRequest;
      response.headers.contentType = ContentType.json;
      response.write(jsonEncode({'error': failure}));
      await response.close();
      return;
    }
    final value = switch (uri.pathSegments.last) {
      'files' => {
        'path': path,
        'entries': [
          for (final (parent, name, kind) in [
            ('dist', 'WorkrPi-rpi-agent-flow.app', 'directory'),
            (_bundle, 'Contents', 'directory'),
            ('$_bundle/Contents', 'Info.plist', 'file'),
          ])
            if (path == parent)
              {'name': name, 'path': '$parent/$name', 'kind': kind, 'size': 0},
        ],
        'pagination': {'complete': true},
      },
      'file'
          when path == '$_bundle/Contents/Info.plist' ||
              path == 'regular.app' =>
        {'path': path, 'content': 'text preview'},
      'health' => {'sharingEnabled': true, 'nodeId': id},
      'auth' || 'redeem' => {'authenticated': true},
      'file' when path == 'src/app.js' => {
        'path': path,
        'content': '// first line\n// second line\nconst target = 3;\n',
      },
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
  test(
    'project folder links accept a trailing slash but keep path restrictions',
    () {
      expect(projectFileLink('./$_bundle/')?.path, _bundle);
      for (final link in [
        '../dist/',
        './.git/',
        'dist/%2e%2e/',
        'dist/%2F/',
        'dist//',
      ]) {
        expect(projectFileLink(link), isNull, reason: link);
      }
    },
  );

  test('absolute message links are limited to the current project root', () {
    const root = '/host/work/project';
    expect(
      projectFileLink('$root/docs/Setup%20Guide.md#L18', projectRoot: root),
      (path: 'docs/Setup Guide.md', line: 18),
    );
    expect(
      projectFileLink('docs/a.png', projectRoot: root)?.path,
      'docs/a.png',
    );
    expect(projectFileLink('src/app.js:2696'), (
      path: 'src/app.js',
      line: 2696,
    ));
    expect(
      projectFileLink(
        r'D:\work\project\src\app.js:42',
        projectRoot: r'D:\work\project',
      ),
      (path: 'src/app.js', line: 42),
    );
    expect(projectFileLink('src/app.js:0'), isNull);
    expect(
      projectFileLink(
        r'D:\work\project\docs\photo.png',
        projectRoot: r'D:\work\project',
      )?.path,
      'docs/photo.png',
    );
    for (final root in ['', 'project', '//host/work/project']) {
      expect(
        projectFileLink('/host/work/project/a.png', projectRoot: root),
        isNull,
      );
    }
    for (final href in [
      '$root-backup/docs/a.png',
      '$root/../outside.png',
      '$root/%2e%2e/outside.png',
      '$root/docs/a%2Fb.png',
      '$root/docs/a%5Cb.png',
      '$root/docs/.git/config',
      '$root/.env.local',
      'file://$root/docs/a.png',
      '//$root/docs/a.png',
      'https://example.org$root/docs/a.png',
      r'D:\work\other\photo.png',
    ]) {
      expect(projectFileLink(href, projectRoot: root), isNull, reason: href);
    }
  });

  testWidgets('reply links open the source line and the project image', (
    t,
  ) async {
    final images = <String>[];
    final node = (await t.runAsync(() => _browserNode(images: images)))!;
    const root = '/host/work/project';
    final transcript = Transcript.fromSnapshot(
      SessionSnapshot(
        sessionId: 'fixture',
        status: 'idle',
        lastSeq: 1,
        events: const [],
        pendingDialogs: const [],
        hasMore: false,
        messages: const [
          {
            'role': 'assistant',
            'content':
                '1. [争议截图]($root/artifacts/02-payout-proposal.png)\n'
                '2. [其他项目]($root-backup/artifacts/02-payout-proposal.png)\n\n'
                'src/app.js:3',
          },
        ],
      ),
    );
    await t.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Builder(
            builder: (context) => ChatMessageTile(
              message: transcript.messages.single,
              openProjectLink: (href) {
                final target = projectFileLink(href, projectRoot: root);
                if (target == null) return false;
                showProjectBrowser(
                  context,
                  node,
                  'one',
                  initialPath: target.path,
                  line: target.line,
                );
                return true;
              },
            ),
          ),
        ),
      ),
    );
    await t.pumpAndSettle();
    await t.tap(find.text('其他项目', findRichText: true));
    await t.pumpAndSettle();
    expect(images, isEmpty);
    await t.runAsync(() async {
      await t.tap(find.text('src/app.js:3', findRichText: true));
      for (var i = 0; i < 150; i++) {
        await t.pump(const Duration(milliseconds: 40));
        if (find.byType(WorkCodeView).evaluate().isNotEmpty) return;
        await Future<void>.delayed(const Duration(milliseconds: 10));
      }
    });
    await t.pumpAndSettle();
    final preview = find.byType(WorkCodeView);
    final source = t.widget<WorkCodeView>(preview);
    expect(source.path, 'src/app.js');
    expect(source.targetLine, 3);
    Navigator.of(t.element(preview)).pop();
    await t.pumpAndSettle();
    await t.runAsync(() async {
      await t.tap(find.text('争议截图', findRichText: true));
      for (
        var i = 0;
        i < 150 && find.byType(InteractiveViewer).evaluate().isEmpty;
        i++
      ) {
        await t.pump(const Duration(milliseconds: 40));
        await Future<void>.delayed(const Duration(milliseconds: 10));
      }
    });
    await t.pumpAndSettle();
    expect(images, ['artifacts/02-payout-proposal.png']);
    expect(find.byType(InteractiveViewer), findsOneWidget);
    expect(t.takeException(), isNull);
  });

  test('Git preview preserves only known node rejection reasons', () async {
    final node = await _browserNode();
    for (final (path, reason) in [
      ('missing', 'select a changed file'),
      ('no-repo', 'project is not a Git repository'),
    ]) {
      await expectLater(
        node.projectDiff('one', path, staged: false),
        throwsA(
          isA<NodeException>()
              .having((e) => e.status, 'status', 400)
              .having((e) => e.message, 'message', reason),
        ),
      );
    }
  });

  testWidgets(
    'bundle link opens the directory and can navigate to a file and back',
    (t) async {
      final node = (await t.runAsync(_browserNode))!;
      t.view.devicePixelRatio = 1;
      t.view.physicalSize = const Size(390, 820);
      addTearDown(t.view.resetPhysicalSize);
      addTearDown(t.view.resetDevicePixelRatio);
      await t.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Builder(
              builder: (context) => Column(
                children: [
                  for (final path in [_bundle, 'regular.app', 'invalid'])
                    TextButton(
                      onPressed: () => showProjectBrowser(
                        context,
                        node,
                        'one',
                        initialPath: path,
                      ),
                      child: Text(path),
                    ),
                ],
              ),
            ),
          ),
        ),
      );
      Future<void> open(Finder button, String result) async {
        await t.runAsync(() async {
          await t.tap(button);
          for (var i = 0; i < 120; i++) {
            await t.pump(const Duration(milliseconds: 40));
            if (find.text(result).evaluate().isNotEmpty) return;
            await Future<void>.delayed(const Duration(milliseconds: 10));
          }
          expect(find.text(result), findsOneWidget);
        });
        await t.pumpAndSettle();
        expect(t.takeException(), isNull);
      }

      await open(find.text(_bundle), 'Contents');
      expect(find.textContaining('400'), findsNothing);
      await open(find.text('Contents'), 'Info.plist');
      await open(find.text('Info.plist'), 'text preview');
      await open(find.byIcon(Icons.arrow_upward), 'Info.plist');
      await open(find.byIcon(Icons.arrow_upward), 'Contents');
      await open(find.byIcon(Icons.arrow_upward), 'WorkrPi-rpi-agent-flow.app');
      await open(find.byIcon(Icons.arrow_upward), '此目录为空。');
      await t.pageBack();
      await t.pumpAndSettle();
      await open(find.text('regular.app'), 'text preview');
      await open(find.byIcon(Icons.arrow_upward), '此目录为空。');
      await t.pageBack();
      await t.pumpAndSettle();
      await open(find.text('invalid'), '节点请求失败（HTTP 400）。');
      expect(find.textContaining('private server details'), findsNothing);
    },
  );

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
