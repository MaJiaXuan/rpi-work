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

const _articlePath = 'content/blog/WorkrPi 插件.MD';
const _article =
    '+++\r\ntitle = "Metadata only"\r\ndraft = true\r\n+++\r\n'
    '# 插件接入指南\n\n**正文示例**\n\n'
    '![界面截图](../assets/screen.png)\n\n'
    '![禁止越界](../../../outside.png)\n\n'
    '[打开说明的第二行](./notes.md#L2)\n';

Future<WorkNode> _browserNode({
  List<String>? images,
  List<String?>? folderPages,
}) async {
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
      'files' when path == 'gallery' && folderPages != null => () {
        final cursor = uri.queryParameters['cursor'];
        folderPages.add(cursor);
        final first = cursor == null;
        return {
          'path': path,
          'entries': [
            for (final (name, kind)
                in first
                    ? [('first.txt', 'file'), ('subfolder', 'directory')]
                    : [('photo.png', 'file'), ('last.txt', 'file')])
              {'name': name, 'path': '$path/$name', 'kind': kind, 'size': 0},
          ],
          'pagination': {'complete': !first, if (first) 'nextCursor': 'page-2'},
        };
      }(),
      'files' => {
        'path': path,
        'entries': [
          for (final (parent, name, kind) in [
            if (folderPages != null) ('', 'gallery', 'directory'),
            ('dist', 'WorkrPi-rpi-agent-flow.app', 'directory'),
            (_bundle, 'Contents', 'directory'),
            ('$_bundle/Contents', 'Info.plist', 'file'),
          ])
            if ((path ?? '') == parent)
              {
                'name': name,
                'path': parent.isEmpty ? name : '$parent/$name',
                'kind': kind,
                'size': 0,
              },
        ],
        'pagination': {'complete': true},
      },
      'file'
          when path == '$_bundle/Contents/Info.plist' ||
              path == 'regular.app' =>
        {'path': path, 'content': 'text preview'},
      'health' => {'sharingEnabled': true, 'nodeId': id},
      'auth' || 'redeem' => {'authenticated': true},
      'file' when path == _articlePath => {'path': path, 'content': _article},
      'file' when path == 'content/blog/notes.md' => {
        'path': path,
        'content': '---\ntitle: 说明\n---\n\n# 正文说明',
      },
      'file' when path == 'src/app.js' => {
        'path': path,
        'content': '// first line\n// second line\nconst target = 3;\n',
      },
      'file' when path?.startsWith('gallery/') == true => {
        'path': path,
        'content': 'preview of ${path!.split('/').last}',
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

  for (final direct in [false, true]) {
    testWidgets('swipe files in directory order (direct link: $direct)', (
      t,
    ) async {
      final pages = <String?>[];
      final images = <String>[];
      final node = (await t.runAsync(
        () => _browserNode(images: images, folderPages: pages),
      ))!;
      t.view.devicePixelRatio = 1;
      t.view.physicalSize = const Size(390, 820);
      addTearDown(t.view.resetPhysicalSize);
      addTearDown(t.view.resetDevicePixelRatio);
      await t.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Builder(
              builder: (context) => TextButton(
                onPressed: () => showProjectBrowser(
                  context,
                  node,
                  'one',
                  initialPath: direct ? 'gallery/photo.png' : null,
                ),
                child: const Text('Open'),
              ),
            ),
          ),
        ),
      );
      Future<void> waitFor(
        Future<void> Function() action,
        Finder target,
      ) async {
        await t.runAsync(() async {
          await action();
          for (var i = 0; i < 150; i++) {
            await t.pump(const Duration(milliseconds: 40));
            if (target.evaluate().isNotEmpty) return;
            await Future<void>.delayed(const Duration(milliseconds: 10));
          }
          expect(target, findsOneWidget);
        });
        await t.pumpAndSettle();
      }

      final first = find.text('preview of first.txt');
      final last = find.text('preview of last.txt');
      final image = find.byType(InteractiveViewer);
      final next = find.widgetWithIcon(IconButton, Icons.chevron_right);
      final previous = find.widgetWithIcon(IconButton, Icons.chevron_left);
      if (direct) {
        await waitFor(() => t.tap(find.text('Open')), image);
        await waitFor(() async {}, next);
        await waitFor(() => t.drag(image, const Offset(220, 0)), first);
        expect(pages, [null, 'page-2']);
      } else {
        await waitFor(() => t.tap(find.text('Open')), find.text('gallery'));
        await waitFor(
          () => t.tap(find.text('gallery')),
          find.text('first.txt'),
        );
        await waitFor(() => t.tap(find.text('first.txt')), first);
        expect(pages, [null]);
      }
      expect(t.widget<IconButton>(previous).onPressed, isNull);
      await t.drag(find.byType(WorkCodeView), const Offset(210, 0));
      await t.pumpAndSettle();
      expect(first, findsOneWidget);
      await waitFor(
        () => t.drag(find.byType(WorkCodeView), const Offset(-220, 0)),
        image,
      );
      expect(pages, [null, 'page-2']);
      expect(images.last, 'gallery/photo.png');

      final transform = t
          .widget<InteractiveViewer>(image)
          .transformationController!;
      transform.value = Matrix4.diagonal3Values(2, 2, 1);
      await t.pump();
      await t.drag(image, const Offset(-180, 0));
      await t.pumpAndSettle();
      expect(image, findsOneWidget);
      expect(last, findsNothing);
      transform.value = Matrix4.identity();
      await t.pump();
      await waitFor(() => t.drag(image, const Offset(-200, 0)), last);
      expect(t.widget<IconButton>(next).onPressed, isNull);
      await waitFor(() => t.tap(previous), image);
      await waitFor(() => t.tap(next), last);
      await waitFor(
        () => t.tap(find.byTooltip('返回上一级')),
        find.text('subfolder'),
      );
      expect(find.text('first.txt'), findsOneWidget);
      expect(find.text('last.txt'), findsOneWidget);
      expect(pages, [null, 'page-2']);

      if (direct) {
        await waitFor(() => t.tap(find.text('first.txt')), first);
        await t.tap(find.byType(BackButton));
      } else {
        await t.binding.handlePopRoute();
      }
      await t.pumpAndSettle();
      expect(find.text('Open'), findsOneWidget);
      expect(find.text('subfolder'), findsNothing);
      expect(t.takeException(), isNull);
    });
  }

  testWidgets('Markdown opens as a document and preserves line-linked source', (
    t,
  ) async {
    final images = <String>[];
    final node = (await t.runAsync(() => _browserNode(images: images)))!;
    await t.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ProjectBrowserPane(
            node: node,
            projectId: 'one',
            initialPath: _articlePath,
            authorizationLost: () => fail('lost authorization'),
          ),
        ),
      ),
    );
    Future<void> waitFor(
      Future<void> Function() action,
      Finder expected,
    ) async {
      await t.runAsync(() async {
        await action();
        for (var i = 0; i < 150; i++) {
          await t.pump(const Duration(milliseconds: 32));
          if (expected.evaluate().isNotEmpty) return;
          await Future<void>.delayed(const Duration(milliseconds: 10));
        }
        expect(expected, findsOneWidget);
      });
      await t.pumpAndSettle();
    }

    final heading = find.text('插件接入指南', findRichText: true);
    await waitFor(() async {}, heading);
    expect(find.text('正文示例', findRichText: true), findsOneWidget);
    expect(find.byType(WorkCodeView), findsNothing);
    expect(
      find.textContaining('Metadata only', findRichText: true),
      findsNothing,
    );
    expect(find.text('图片（未加载）：禁止越界'), findsOneWidget);
    expect(images, isEmpty);
    await waitFor(() => t.tap(find.text('加载项目图片：界面截图')), find.byType(RawImage));
    expect(images, ['content/assets/screen.png']);

    await t.tap(find.text('查看源码'));
    await t.pumpAndSettle();
    expect(
      t.widget<WorkCodeView>(find.byType(WorkCodeView)).code.lines.first,
      '+++',
    );
    expect(heading, findsNothing);
    await t.tap(find.text('预览正文'));
    await t.pumpAndSettle();
    expect(heading, findsOneWidget);

    final source = find.byType(WorkCodeView);
    await waitFor(
      () => t.tap(find.text('打开说明的第二行', findRichText: true)),
      source,
    );
    expect(t.widget<WorkCodeView>(source).path, 'content/blog/notes.md');
    expect(t.widget<WorkCodeView>(source).targetLine, 2);
    await t.tap(find.text('预览正文'));
    await t.pumpAndSettle();
    expect(find.text('正文说明', findRichText: true), findsOneWidget);
    expect(find.text('title: 说明', findRichText: true), findsNothing);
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
