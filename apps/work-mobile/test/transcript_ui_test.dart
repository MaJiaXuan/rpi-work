// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/foundation.dart'
    show debugDefaultTargetPlatformOverride;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:work_mobile/src/conversation/skill_prompt.dart';
import 'package:work_mobile/src/conversation/tool_icons.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_theme.dart';

Json _user(Object content, {String id = 'prompt'}) => {
  'role': 'user',
  'entryId': id,
  'content': content,
};

Json _assistant(Object content, {String id = 'reply'}) => {
  'role': 'assistant',
  'entryId': id,
  'content': content,
};

Transcript _snapshot({
  List<Json> messages = const [],
  List<WireEvent> events = const [],
  int cursor = 0,
  String session = 'session',
}) => Transcript.fromSnapshot(
  SessionSnapshot(
    sessionId: session,
    status: 'ready',
    lastSeq: cursor,
    messages: messages,
    events: events,
    pendingDialogs: const [],
    hasMore: false,
  ),
);

WireEvent _event(String type, int seq, Json data) =>
    WireEvent(type: type, seq: seq, data: data);

WireEvent _tool(String stage, int seq, [Json fields = const {}]) =>
    _event('tool_execution_$stage', seq, {'toolCallId': 'read-1', ...fields});

Future<void> _render(
  WidgetTester tester,
  Transcript transcript, {
  Brightness brightness = Brightness.light,
  double scale = 1,
  String? durationLabel,
}) async {
  await tester.binding.setSurfaceSize(const Size(320, 568));
  addTearDown(() => tester.binding.setSurfaceSize(null));
  await tester.pumpWidget(
    MaterialApp(
      theme: workTheme(brightness),
      home: MediaQuery(
        data: MediaQueryData(
          size: const Size(320, 568),
          textScaler: TextScaler.linear(scale),
        ),
        child: Scaffold(
          body: ListView.builder(
            padding: const EdgeInsets.fromLTRB(18, 18, 18, 12),
            itemCount: transcript.messages.length,
            itemBuilder: (_, index) => ChatMessageTile(
              message: transcript.messages[index],
              durationLabel: durationLabel,
            ),
          ),
        ),
      ),
    ),
  );
  if (find.byIcon(LucideIcons300.loaderCircle).evaluate().isNotEmpty) {
    await tester.pump();
  } else {
    await tester.pumpAndSettle();
  }
}

List<MethodCall> _captureLaunches(WidgetTester tester) {
  const channel = MethodChannel('plugins.flutter.io/url_launcher');
  final messenger = tester.binding.defaultBinaryMessenger;
  final calls = <MethodCall>[];
  messenger.setMockMethodCallHandler(channel, (call) async {
    calls.add(call);
    return true;
  });
  addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
  return calls;
}

Finder _text(String text) => find.text(text, findRichText: true);

Finder _styledText(String text) => find.byWidgetPredicate(
  (widget) => widget is Text && widget.textSpan?.toPlainText() == text,
);

Finder _horizontalScroll() => find.byWidgetPredicate(
  (widget) =>
      widget is Scrollable && widget.axisDirection == AxisDirection.right,
);

Iterable<TextSpan> _spans(InlineSpan span) sync* {
  if (span is! TextSpan) return;
  yield span;
  for (final child in span.children ?? const <InlineSpan>[]) {
    yield* _spans(child);
  }
}

void main() {
  const expanded =
      '<skill name="router" location="/Users/test/a&amp;b/router/SKILL.md">\n'
      'References are relative to /Users/test/a&b/router.\n\n'
      '# Master Skills Router\n\n```bash\necho private\n```\n</skill>';

  testWidgets(
    'skill prompt bubble and restored draft show only the command and instructions',
    (tester) async {
      const input = '$expanded\n\n检查布局\n  保留缩进';
      final transcript = _snapshot(messages: [_user(input)]);
      const expected = '/skill:router 检查布局\n  保留缩进';
      await _render(tester, transcript);
      expect(find.widgetWithText(SelectableText, expected), findsOneWidget);
      expect(find.textContaining('Master Skills Router'), findsNothing);
      expect(find.textContaining('/Users/test'), findsNothing);
      expect(transcript.latestPreview, '/skill:router 检查布局');
      expect((await transcript.messages.single.restoreDraft()).text, expected);
      expect(skillPreview(expanded.substring(0, 52)), '/skill:router');
    },
  );

  test(
    'live skill expansion respects role, block order and malformed examples',
    () {
      final transcript = _snapshot()
        ..apply(
          _event('message_end', 1, {
            'message': _user([
              {'type': 'text', 'text': expanded},
              {'type': 'text', 'text': '\nattachment caption'},
            ]),
          }),
        );
      expect(
        transcript.messages.single.text,
        '/skill:router\nattachment caption',
      );
      expect(
        _snapshot(messages: [_assistant(expanded)]).messages.single.text,
        expanded,
      );
      expect(
        _snapshot(
          messages: [
            _user([
              {'type': 'text', 'text': 'example\n'},
              {'type': 'text', 'text': expanded},
            ]),
          ],
        ).messages.single.text,
        'example\n$expanded',
      );
      for (final literal in [
        'quote $expanded',
        '$expanded example',
        expanded.replaceFirst('</skill>', ''),
        expanded.replaceFirst('SKILL.md', 'notes.md'),
        expanded.replaceFirst('a&b', 'other'),
        expanded.replaceFirst('router', 'bad:name'),
      ]) {
        expect(displaySkillPrompt(literal), literal);
      }
    },
  );

  test(
    'skill labels require an actual read with an explicit SKILL.md path',
    () {
      for (final (tool, args) in <(String, Object)>[
        ('write', {'path': 'skills/foo/SKILL.md'}),
        ('read', {'path': 'skills/foo/SKILL.md.bak'}),
        ('read', {'path': 'foo.txt', 'filePath': 'skills/foo/SKILL.md'}),
        ('read', {'description': 'read skills/foo/SKILL.md'}),
        ('read', '{broken'),
      ]) {
        final transcript = _snapshot()
          ..apply(_tool('end', 1, {'toolName': tool, 'arguments': args}));
        expect(transcript.messages.single.skillName, isNull);
      }
    },
  );

  testWidgets('tool cards show Web category and status icons', (tester) async {
    const cases = <(String, IconData)>[
      ('functions.READ_FILE', LucideIcons300.fileText),
      ('apply_patch', LucideIcons300.pencil),
      ('bash', LucideIcons300.terminal),
      ('functions.todo', LucideIcons300.listChecks),
      ('ask_user', LucideIcons300.messageCircleQuestionMark),
      ('delegate_task', LucideIcons300.network),
      ('webfetch', LucideIcons300.globe),
      ('rg', LucideIcons300.search),
      ('custom_tool', LucideIcons300.wrench),
    ];
    final transcript = _snapshot(
      messages: [
        for (final (name, _) in cases)
          {'role': 'toolResult', 'toolCallId': name, 'toolName': name},
        {
          'role': 'toolResult',
          'toolCallId': 'skill',
          'toolName': 'read',
          'arguments': {'path': 'skills/flutter/SKILL.md'},
        },
        {
          'role': 'toolResult',
          'toolCallId': 'failed',
          'toolName': 'read',
          'isError': true,
        },
      ],
    )..apply(_tool('start', 1, {'toolName': 'shell'}));
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SingleChildScrollView(
            child: Column(
              children: [
                for (final message in transcript.messages)
                  ChatMessageTile(message: message),
              ],
            ),
          ),
        ),
      ),
    );
    for (final (name, icon) in cases) {
      final row = find.widgetWithText(
        ListTile,
        name.replaceFirst('functions.', ''),
      );
      expect(
        find.descendant(of: row, matching: find.byIcon(icon)),
        findsOneWidget,
      );
    }
    expect(find.byIcon(LucideIcons300.bookOpen), findsOneWidget);
    expect(find.byIcon(LucideIcons300.check), findsNWidgets(cases.length + 1));
    expect(find.byIcon(LucideIcons300.circleAlert), findsOneWidget);
    expect(find.byIcon(LucideIcons300.loaderCircle), findsOneWidget);
  });

  testWidgets('bash spinner rotates through updates and stops on completion', (
    tester,
  ) async {
    final transcript = _snapshot()
      ..apply(_tool('start', 1, {'toolName': 'bash'}));
    await _render(tester, transcript);
    final loader = find.byIcon(LucideIcons300.loaderCircle);
    final center = tester.getCenter(loader);
    double cosine() => tester
        .widget<Transform>(
          find.ancestor(of: loader, matching: find.byType(Transform)).first,
        )
        .transform
        .entry(0, 0);
    expect(cosine(), closeTo(1, 0.01));
    await tester.pump(const Duration(milliseconds: 250));
    expect(cosine(), closeTo(0, 0.01));
    transcript.apply(_tool('update', 2, {'partialResult': 'working'}));
    await _render(tester, transcript);
    await tester.pump(const Duration(milliseconds: 250));
    expect(cosine(), closeTo(-1, 0.01));
    expect(tester.getCenter(loader), center);
    transcript.apply(_tool('end', 3, {'result': 'done'}));
    await _render(tester, transcript);
    expect(loader, findsNothing);
    expect(find.byIcon(LucideIcons300.check), findsOneWidget);
    expect(tester.binding.hasScheduledFrame, isFalse);
  });

  testWidgets('reduced motion keeps pending and running tool icons still', (
    tester,
  ) async {
    for (final status in ['Pending', 'Running']) {
      await tester.pumpWidget(
        MaterialApp(
          home: MediaQuery(
            data: const MediaQueryData(disableAnimations: true),
            child: ToolStatusIcon(
              kind: LucideIcons300.terminal,
              status: status,
            ),
          ),
        ),
      );
      await tester.pump();
      expect(find.byIcon(LucideIcons300.loaderCircle), findsOneWidget);
      expect(tester.binding.hasScheduledFrame, isFalse);
    }
  });

  for (final brightness in Brightness.values) {
    testWidgets(
      'tool targets and success colors match desktop in $brightness',
      (tester) async {
        final transcript = _snapshot()
          ..apply(
            _tool('start', 1, {
              'toolName': 'functions.read',
              'args': {'path': r'C:\project\src\main.rs', 'offset': 42},
            }),
          );
        await _render(tester, transcript, brightness: brightness, scale: 2);
        expect(find.text('read'), findsOneWidget);
        expect(find.text('main.rs'), findsOneWidget);
        expect(find.byTooltip(r'C:\project\src\main.rs:42'), findsOneWidget);
        expect(find.byIcon(LucideIcons300.check), findsNothing);
        transcript.apply(_tool('end', 2, {'isError': false}));
        await _render(tester, transcript, brightness: brightness, scale: 2);
        final check = tester.widget<Icon>(find.byIcon(LucideIcons300.check));
        expect(
          check.color,
          Color(brightness == Brightness.dark ? 0xffa1d8b6 : 0xff2d694d),
        );
        expect(find.byTooltip('已完成'), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets('tool targets select only useful fields from JSON and lists', (
    tester,
  ) async {
    for (final (name, args, expected) in <(String, Object, String)>[
      (
        'functions.grep',
        {'pattern': 'login', 'path': 'lib/src', 'private': 'hidden'},
        'login · lib/src',
      ),
      ('search', r'{"text":"app  name","directory":"docs"}', 'app name · docs'),
      (
        'list_dir',
        {
          'paths': ['lib', 'test'],
        },
        'lib, test',
      ),
      (
        'durable',
        {'action': 'checkpoint', 'step': 'build'},
        'checkpoint · build',
      ),
      (
        'write',
        {'filePath': 'new/file.dart', 'content': 'hidden'},
        'new/file.dart',
      ),
    ]) {
      await _render(
        tester,
        _snapshot()..apply(_tool('end', 1, {'toolName': name, 'args': args})),
      );
      expect(find.text(expected), findsOneWidget);
      expect(find.textContaining('hidden'), findsNothing);
    }
  });

  testWidgets(
    'failed, cancelled and unconfirmed results never get a green check',
    (tester) async {
      for (final fields in <Json>[
        {'status': 'cancelled'},
        {'status': 'unknown'},
        {'status': 'failed'},
        {
          'result': {'isError': true},
        },
      ]) {
        await _render(
          tester,
          _snapshot()..apply(_tool('end', 1, {'toolName': 'read', ...fields})),
        );
        expect(find.byIcon(LucideIcons300.check), findsNothing);
      }
    },
  );

  testWidgets('069 user text stays literal and end-aligned', (tester) async {
    const prompt = '# 原样显示 **星号**';
    await _render(tester, _snapshot(messages: [_user(prompt)]));
    final content = find.widgetWithText(SelectableText, prompt);
    final row = find.byType(ChatMessageTile);
    expect(content, findsOneWidget);
    expect(
      tester.getRect(content).right,
      closeTo(tester.getRect(row).right - 16, 1),
    );
  });

  testWidgets('070 text attachment preserves order and line breaks', (
    tester,
  ) async {
    const shown = '请检查\n\n附件 · checks.txt\n- 第一行\n  缩进\n';
    final transcript = _snapshot(
      messages: [
        _user([
          {'type': 'text', 'text': '请检查'},
          {'type': 'text', 'text': '\n\n附件 · checks.txt\n- 第一行\n  缩进\n'},
        ]),
      ],
    );
    await _render(tester, transcript);
    expect(transcript.messages.single.text, shown);
    expect(find.widgetWithText(SelectableText, shown), findsOneWidget);
  });

  testWidgets(
    'HTML attachments open offline preview without changing the sent text',
    (tester) async {
      const name = 'SaaS 设计稿.html';
      const html = '<!doctype html><style>h1{color:blue}</style><h1>设计稿</h1>';
      const sent = '请参考这个样式\n[附件：$name]\n$html';
      debugDefaultTargetPlatformOverride = TargetPlatform.android;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      const views = MethodChannel('flutter/platform_views');
      final messenger = tester.binding.defaultBinaryMessenger;
      Map<Object?, Object?>? creation;
      messenger.setMockMethodCallHandler(views, (call) async {
        if (call.method == 'create') {
          creation = call.arguments as Map<Object?, Object?>;
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(views, null));
      final transcript = _snapshot(messages: [_user(sent)]);
      await _render(tester, transcript);
      expect(find.widgetWithText(SelectableText, '请参考这个样式'), findsOneWidget);
      expect(find.textContaining('<!doctype'), findsNothing);
      expect(transcript.messages.single.text, sent);
      final restored = await transcript.messages.single.restoreDraft();
      expect(restored.text, '请参考这个样式');
      expect(restored.attachments.single.text, html);
      await tester.tap(find.text(name));
      await tester.pumpAndSettle();
      expect(find.byType(AndroidView), findsOneWidget);
      expect(creation?['viewType'], 'rpi_work/html_preview');
      final bytes = creation?['params'] as Uint8List;
      final arguments = const StandardMessageCodec().decodeMessage(
        ByteData.sublistView(bytes),
      ) as Map;
      final document = arguments['html'] as String;
      expect(document, endsWith(html));
      expect(
        document.indexOf("default-src 'none'"),
        lessThan(document.indexOf(html)),
      );
      await tester.tap(find.byTooltip('查看源码'));
      await tester.pumpAndSettle();
      expect(find.text(html), findsOneWidget);
      expect(find.byType(AndroidView), findsNothing);
    },
  );

  testWidgets('071 quoted project path renders as inert prompt text', (
    tester,
  ) async {
    final launches = _captureLaunches(tester);
    const prompt = '引用项目文件 · "docs/release notes.md"';
    await _render(tester, _snapshot(messages: [_user(prompt)]));
    await tester.tap(_text(prompt));
    await tester.pumpAndSettle();
    expect(launches, isEmpty);
  });

  const pixel =
      'iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEElEQVR4nGMwXvUOjhiQOQC0ug5ZNh9CuQAAAABJRU5ErkJggg==';
  const image = {'type': 'image', 'mimeType': 'image/png', 'data': pixel};

  testWidgets('history renders the caption and image with a zoomable preview', (
    tester,
  ) async {
    final transcript = _snapshot(
      messages: [
        _user([
          {'type': 'text', 'text': '查看截图'},
          image,
        ]),
      ],
    );
    await _render(tester, transcript, brightness: Brightness.dark);
    final preview = tester.widget<Image>(find.byType(Image));
    final imageContext = tester.element(find.byType(Image));
    await tester.runAsync(() => precacheImage(preview.image, imageContext));
    await tester.pumpAndSettle();
    final pixels = tester.widget<RawImage>(find.byType(RawImage)).image;
    expect(pixels?.width, 4);
    expect(pixels?.height, 2);
    expect(_text('查看截图'), findsOneWidget);
    expect(_text('查看截图\n\n[图片附件]'), findsNothing);
    expect(find.byType(Image), findsOneWidget);
    expect(
      tester.getRect(find.byType(Image)).top,
      greaterThanOrEqualTo(tester.getRect(_text('查看截图')).bottom),
    );
    await tester.tap(find.byType(Image));
    await tester.pumpAndSettle();
    expect(find.byType(InteractiveViewer), findsOneWidget);
    await tester.tap(find.byTooltip('关闭图片'));
    await tester.pumpAndSettle();
    expect(find.byType(InteractiveViewer), findsNothing);
    expect(find.byType(Image), findsOneWidget);
  });

  testWidgets('live and saved image-only messages show each attachment once', (
    tester,
  ) async {
    final row = _user([
      image,
      {'type': 'image', 'mediaType': 'image/png', 'data': pixel},
    ]);
    final event = _event('message_end', 1, {'message': row});
    for (final transcript in [
      _snapshot()..apply(event),
      _snapshot(messages: [row], events: [event], cursor: 1),
    ]) {
      await _render(tester, transcript);
      expect(find.byType(Image), findsNWidgets(2));
      expect(_text('[图片附件]'), findsNothing);
      expect(find.byType(SelectableText), findsNothing);
      expect(tester.takeException(), isNull);
    }
  });

  testWidgets(
    'hidden, missing and malformed images never expose their payload',
    (tester) async {
      for (final part in [
        {...image, 'redacted': true},
        {...image, 'truncated': true},
        {...image, 'data': 'invalid payload'},
        {...image, 'data': null},
        {...image, 'mimeType': 'image/jpeg'},
      ]) {
        await _render(
          tester,
          _snapshot(
            messages: [
              _user([part]),
            ],
          ),
        );
        expect(_text('[图片附件]'), findsOneWidget);
        expect(find.byType(Image), findsNothing);
        expect(find.textContaining(pixel), findsNothing);
      }
    },
  );

  testWidgets('072 user image-only prompt renders one placeholder', (
    tester,
  ) async {
    final transcript = _snapshot(
      messages: [
        _user([
          {'type': 'image', 'data': 'private pixels 1'},
          {'type': 'image', 'data': 'private pixels 2'},
        ]),
      ],
    );
    await _render(tester, transcript);
    expect(_text('[图片附件]'), findsOneWidget);
    expect(find.byType(Image), findsNothing);
    expect(transcript.messages.single.text, '[图片附件]');
  });

  testWidgets('073 private and unknown blocks stay out of prompt text', (
    tester,
  ) async {
    final transcript = _snapshot(
      messages: [
        _user([
          {'type': 'input_text', 'text': '公开'},
          {'type': 'custom', 'content': 'opaque custom'},
          {'type': 'text', 'text': 'opaque redacted', 'redacted': true},
          {'reasoning': 'opaque thought', 'content': 'opaque companion'},
        ]),
      ],
    );
    await _render(tester, transcript);
    expect(transcript.messages.single.text, '公开');
    expect(_text('公开'), findsOneWidget);
    expect(find.textContaining('opaque', findRichText: true), findsNothing);
  });

  testWidgets('074 narrow prompt wraps at large text scale', (tester) async {
    const short = '路径';
    final long = List.filled(5, '目录/发布文档及回归记录').join('/');
    await _render(
      tester,
      _snapshot(
        messages: [
          _user(short),
          _user(long, id: 'long'),
        ],
      ),
      scale: 2,
    );
    final shortText = find.widgetWithText(SelectableText, short);
    final longText = find.widgetWithText(SelectableText, long);
    expect(
      tester.getSize(longText).height,
      greaterThan(tester.getSize(shortText).height * 2),
    );
    expect(tester.getRect(longText).right, lessThan(320));
    expect(tester.takeException(), isNull);
  });

  testWidgets('075 assistant Markdown renders selectable formatted prose', (
    tester,
  ) async {
    await _render(
      tester,
      _snapshot(messages: [_assistant('## 发布说明\n\n- **已完成**\n- 待检查')]),
    );
    expect(find.byType(SelectionArea), findsOneWidget);
    final heading = tester.widget<Text>(_styledText('发布说明'));
    expect(
      heading.textSpan!.style!.fontSize,
      workTheme(Brightness.light).textTheme.titleLarge!.fontSize,
    );
    final bold = tester.widget<Text>(_styledText('已完成'));
    expect(
      _spans(bold.textSpan!)
          .any((span) => span.style?.fontWeight == FontWeight.bold),
      isTrue,
    );
    expect(_text('待检查'), findsOneWidget);
    await tester.longPress(_text('待检查'));
    await tester.pumpAndSettle();
    expect(find.text('Copy'), findsOneWidget);
  });

  testWidgets(
    '076 assistant image alt uses muted inline text in both palettes',
    (tester) async {
      for (final brightness in Brightness.values) {
        await _render(
          tester,
          _snapshot(
            messages: [
              _assistant([
                {'type': 'image', 'content': 'opaque assistant image'},
                {
                  'type': 'text',
                  'text': '前 ![发布 **截图**](https://example.org/preview.png) 后',
                },
                {
                  'type': 'text',
                  'text': '<img src="https://example.org/raw.png" />',
                },
              ]),
            ],
          ),
          brightness: brightness,
        );
        final line = tester.widget<Text>(_styledText('前 图片（未加载）：发布 截图 后'));
        final alt = _spans(line.textSpan!)
            .singleWhere((span) => span.text == '图片（未加载）：发布 截图');
        expect(
          alt.style!.color,
          workTheme(brightness).colorScheme.onSurfaceVariant,
        );
        expect(find.byType(Image), findsNothing);
        expect(find.textContaining('opaque', findRichText: true), findsNothing);
      }
    },
  );

  testWidgets(
    'assistant LAN QR is an explicit load action with a visible origin',
    (tester) async {
      await _render(
        tester,
        _snapshot(
          messages: [
            _assistant(
              '## EasyTier 下载二维码\n\n![EasyTier 下载二维码](http://192.168.3.136:18794/qr.png)',
            ),
          ],
        ),
      );
      expect(find.text('加载内网图片：EasyTier 下载二维码'), findsOneWidget);
      expect(find.text('http://192.168.3.136:18794'), findsOneWidget);
      expect(find.byType(RawImage), findsNothing);
      expect(find.textContaining('图片（未加载）', findRichText: true), findsNothing);
    },
  );

  testWidgets('077 linked assistant image alt itself is inert', (tester) async {
    final launches = _captureLaunches(tester);
    const alt = '图片（未加载）：预览';
    await _render(
      tester,
      _snapshot(
        messages: [
          _assistant(
            '[![预览](https://example.org/preview.png)](https://example.org/file.pdf)',
          ),
        ],
      ),
    );
    expect(_text(alt), findsOneWidget);
    await tester.tap(_text(alt));
    await tester.pumpAndSettle();
    expect(launches, isEmpty);
  });

  testWidgets('078 explicit HTTP(S) file links launch only on tap', (
    tester,
  ) async {
    final launches = _captureLaunches(tester);
    await _render(
      tester,
      _snapshot(
        messages: [
          _assistant(
            '[发行稿](https://example.org/release.pdf)\n\n[镜像](http://example.org/release.pdf)',
          ),
        ],
      ),
    );
    expect(launches, isEmpty);
    await tester.tap(_text('发行稿'));
    await tester.tap(_text('镜像'));
    await tester.pumpAndSettle();
    expect(launches.map((call) => call.arguments['url']), [
      'https://example.org/release.pdf',
      'http://example.org/release.pdf',
    ]);
  });

  testWidgets('079 unsafe Markdown file links never launch', (tester) async {
    final launches = _captureLaunches(tester);
    await _render(
      tester,
      _snapshot(
        messages: [
          _assistant(
            '[相对路径](docs/release.pdf)\n\n[本地文件](file:///tmp/release.pdf)\n\n'
            '[协议相对](//example.org/release.pdf)\n\n[带凭据](https://user@example.org/release.pdf)\n\n'
            '[应用协议](custom://host/release.pdf)',
          ),
        ],
      ),
    );
    for (final label in ['相对路径', '本地文件', '协议相对', '带凭据', '应用协议']) {
      await tester.tap(_text(label));
    }
    await tester.pumpAndSettle();
    expect(launches, isEmpty);
  });

  testWidgets('080 whitespace-only messages occupy zero transcript height', (
    tester,
  ) async {
    await _render(
      tester,
      _snapshot(
        messages: [
          _user('前一条', id: 'before'),
          _user(' \n\t '),
          _assistant('\n  '),
          _assistant('后一条', id: 'after'),
        ],
      ),
    );
    final rows = find.byType(ChatMessageTile);
    expect(rows, findsNWidgets(4));
    expect(tester.getSize(rows.at(1)).height, 0);
    expect(tester.getSize(rows.at(2)).height, 0);
    expect(_text('后一条'), findsOneWidget);
  });

  testWidgets('081 wide fenced code scrolls horizontally', (tester) async {
    final code = 'const name = "${List.filled(18, 'long_value').join('_')}";';
    await _render(
      tester,
      _snapshot(messages: [_assistant('```dart\n$code\n```')]),
    );
    final scroll = _horizontalScroll();
    final position = tester.state<ScrollableState>(scroll).position;
    expect(position.maxScrollExtent, greaterThan(200));
    await tester.drag(scroll, const Offset(-175, 0));
    await tester.pumpAndSettle();
    expect(position.pixels, greaterThan(0));
    expect(find.textContaining(code, findRichText: true), findsWidgets);
    expect(tester.takeException(), isNull);
  });

  testWidgets('082 wide Markdown table exposes the last column by scrolling', (
    tester,
  ) async {
    await _render(
      tester,
      _snapshot(
        messages: [
          _assistant(
            '| 项目 | 版本 | 状态 | 末列 |\n| --- | --- | --- | --- |\n| 工作区 | v1 | 完成 | 末列值 |',
          ),
        ],
      ),
    );
    final scroll = _horizontalScroll();
    final position = tester.state<ScrollableState>(scroll).position;
    expect(position.maxScrollExtent, greaterThan(200));
    expect(_text('末列值').hitTestable(), findsNothing);
    await tester.drag(scroll, const Offset(-600, 0));
    await tester.pumpAndSettle();
    expect(_text('末列值').hitTestable(), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('083 tool summary has an accessible collapsed toggle', (
    tester,
  ) async {
    final transcript = _snapshot()
      ..apply(_tool('end', 1, {'toolName': '读取', 'result': '构建结果'}));
    const elapsed = '耗时 40 毫秒（本机观测）';
    await _render(tester, transcript, scale: 2, durationLabel: '40 毫秒（本机观测）');
    final header = find.byType(ListTile);
    expect(tester.getSize(header).height, greaterThanOrEqualTo(48));
    expect(
      find.bySemanticsLabel(RegExp('读取.*已完成', dotAll: true)),
      findsWidgets,
    );
    expect(_text('构建结果'), findsNothing);
    expect(_text('已完成'), findsNothing);
    expect(_text(elapsed), findsNothing);
    expect(find.byTooltip(elapsed), findsOneWidget);
    expect(find.byIcon(LucideIcons300.timer).hitTestable(), findsOneWidget);
    await tester.tap(_text('读取'));
    await tester.pumpAndSettle();
    expect(_text('工具结果'), findsOneWidget);
    expect(_text(elapsed), findsOneWidget);
    expect(find.widgetWithText(SelectableText, '构建结果'), findsOneWidget);
    await tester.tap(_text('读取'));
    await tester.pumpAndSettle();
    expect(_text('构建结果'), findsNothing);
  });

  testWidgets('084 tool result allowlist validates outer and nested blocks', (
    tester,
  ) async {
    final transcript = _snapshot();
    for (final (seq, payload) in [
      (1, {'type': 'image', 'content': 'opaque image'}),
      (2, {'type': 'custom', 'content': 'opaque custom'}),
      (3, {'reasoning': 'opaque reasoning', 'content': 'opaque companion'}),
    ]) {
      transcript.apply(_tool('update', seq, {'partialResult': payload}));
      expect(transcript.messages.single.text, isEmpty);
    }
    transcript.apply(
      _tool('end', 4, {
        'toolName': '读取',
        'result': {
          'content': [
            {'type': 'output_text', 'text': '第一段\n'},
            {'type': 'image', 'content': 'opaque nested image'},
            {'type': 'text', 'text': '第二段'},
          ],
        },
      }),
    );
    await _render(tester, transcript);
    await tester.tap(_text('读取'));
    await tester.pumpAndSettle();
    expect(transcript.messages.single.text, '第一段\n第二段');
    expect(_text('第一段\n第二段'), findsOneWidget);
    expect(find.textContaining('opaque', findRichText: true), findsNothing);
  });

  testWidgets('085 failed tool shows public error when result is unusable', (
    tester,
  ) async {
    final transcript = _snapshot()
      ..apply(
        _tool('end', 1, {
          'toolName': '读取',
          'result': {'type': 'binary', 'content': 'opaque payload'},
          'error': '读取失败，请重试',
        }),
      );
    await _render(tester, transcript);
    expect(find.text('失败'), findsNothing);
    expect(find.byTooltip('失败'), findsOneWidget);
    final status = tester.widget<Icon>(find.byIcon(LucideIcons300.circleAlert));
    expect(status.color, workTheme(Brightness.light).colorScheme.error);
    await tester.tap(_text('读取'));
    await tester.pumpAndSettle();
    expect(_text('读取失败，请重试'), findsOneWidget);
    expect(find.textContaining('opaque', findRichText: true), findsNothing);
  });

  testWidgets(
    'tool diff counts CRLF once and respects the last unterminated line',
    (tester) async {
      for (final additions in [1997, 1998]) {
        final patch = [
          '--- a/file.txt',
          '+++ b/file.txt',
          '@@ -0,0 +1,$additions @@',
          ...List.filled(additions, '+added'),
        ].join('\r\n');
        final transcript = _snapshot()
          ..apply(
            _tool('end', 1, {
              'toolName': 'edit',
              'details': {'patch': patch},
              'result': 'ok',
            }),
          );
        await _render(tester, transcript);
        expect(
          _text('+$additions'),
          additions == 1997 ? findsOneWidget : findsNothing,
        );
      }
    },
  );

  testWidgets('tool diff renders recorded patch with line numbers and counts', (
    tester,
  ) async {
    const patch =
        '--- a/file.txt\n+++ b/file.txt\n@@ -4,2 +4,3 @@\n-old line\n+new line\n+extra\n \n';
    final transcript = _snapshot()
      ..apply(
        _tool('start', 1, {
          'toolName': 'edit',
          'args': {
            'path': 'file.txt',
            'oldText': 'request old',
            'newText': 'request new',
          },
        }),
      )
      ..apply(
        _tool('end', 2, {
          'details': {'patch': patch},
          'result': patch,
        }),
      );
    await _render(tester, transcript);
    expect(_text('+new line'), findsNothing);
    expect(_text('+2'), findsOneWidget);
    expect(_text('−1'), findsOneWidget);
    await tester.tap(_text('edit'));
    await tester.pumpAndSettle();
    expect(_text('变更差异').hitTestable(), findsOneWidget);
    expect(_text('+2'), findsOneWidget);
    expect(_text('−1'), findsOneWidget);
    expect(_text('4'), findsNWidgets(2));
    expect(_text('6'), findsOneWidget);
    expect(
      tester.widget<Text>(find.text('-old line')).style?.color,
      const Color(0xff82071e),
    );
    expect(
      tester.widget<Text>(find.text('+new line')).style?.color,
      const Color(0xff116329),
    );
    expect(_text('编辑预览'), findsNothing);
    expect(_text(patch), findsNothing);
  });

  testWidgets('narrow tool diff keeps its actions beside the title and wraps', (
    tester,
  ) async {
    final removed =
        '-                ${'read_previous_pixels().zip(expected_pixels) ' * 3}';
    final added =
        '+                ${'assert_eq!(actual_pixels, expected_pixels); ' * 3}';
    final path = '${'nested_directory/' * 4}message_attachments.rs';
    final header = '--- a/$path';
    final patch = '$header\n+++ b/$path\n@@ -2114 +2111 @@\n$removed\n$added\n';
    final transcript = _snapshot()
      ..apply(
        _tool('end', 1, {
          'toolName': 'edit',
          'args': {'path': path},
          'details': {'patch': patch},
          'result': 'ok',
        }),
      );
    await _render(tester, transcript, durationLabel: '19 毫秒（已记录）');
    await tester.tap(_text('edit'));
    await tester.pumpAndSettle();
    final title = _text('变更差异').hitTestable();
    final full = find.byTooltip('全屏').hitTestable();
    expect(tester.getCenter(full).dy, closeTo(tester.getCenter(title).dy, 1));
    final headerLine = find.text(header);
    expect(tester.widget<Text>(headerLine).softWrap, isTrue);
    expect(tester.widget<Text>(headerLine).maxLines, isNull);
    expect(tester.getSize(headerLine).height, greaterThan(24));
    final previewScroll = find
        .descendant(
          of: find.byType(Scrollbar),
          matching: find.byType(Scrollable),
        )
        .first;
    final scroll = tester.state<ScrollableState>(previewScroll).position;
    final line = find.text(removed);
    await tester.scrollUntilVisible(line, 48, scrollable: previewScroll);
    expect(tester.widget<Text>(line).softWrap, isTrue);
    expect(tester.getSize(line).width, greaterThan(145));
    final horizontal = find.byWidgetPredicate(
      (widget) =>
          widget is SingleChildScrollView &&
          widget.scrollDirection == Axis.horizontal,
    );
    expect(horizontal, findsNothing);
    scroll.jumpTo(0);
    await tester.pumpAndSettle();

    final messenger = tester.binding.defaultBinaryMessenger;
    String? copied;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') {
        copied = (call.arguments as Map)['text'] as String;
      }
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await tester.tap(find.byTooltip('差异操作'));
    await tester.pumpAndSettle();
    await tester.tap(_text('复制补丁').hitTestable());
    await tester.pumpAndSettle();
    expect(copied, patch);
    await tester.tap(find.byTooltip('差异操作'));
    await tester.pumpAndSettle();
    await tester.tap(_text('关闭自动换行'));
    await tester.pumpAndSettle();
    expect(horizontal, findsOneWidget);
    await tester.tap(full);
    await tester.pumpAndSettle();
    expect(find.byType(CloseButton).hitTestable(), findsOneWidget);
    await tester.tap(find.byTooltip('并排差异'));
    await tester.pumpAndSettle();
    Finder fullLine(String text) => find.descendant(
      of: find
          .ancestor(
            of: find.byType(CloseButton),
            matching: find.byType(Scaffold),
          )
          .first,
      matching: find.text(text),
    );
    expect(
      tester.getTopLeft(fullLine(removed)).dy,
      tester.getTopLeft(fullLine(added)).dy,
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets('requested edit preview omits unavailable line numbers', (
    tester,
  ) async {
    final transcript = _snapshot()
      ..apply(
        _tool('start', 1, {
          'toolName': 'edit',
          'args': {
            'path': 'file.txt',
            'oldText': 'same\nold',
            'newText': 'same\nnew',
          },
        }),
      );
    await _render(tester, transcript, brightness: Brightness.dark, scale: 2);
    await tester.tap(_text('edit'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    expect(_text('编辑预览').hitTestable(), findsOneWidget);
    expect(_text('+1'), findsOneWidget);
    expect(_text('−1'), findsOneWidget);
    expect(_text('-old'), findsOneWidget);
    expect(_text('+new'), findsOneWidget);
    expect(_text('变更差异'), findsNothing);
    expect(_text('1'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('086 long tool details scroll inside a bounded viewport', (
    tester,
  ) async {
    final output = List.generate(80, (index) => '读到第 $index 行').join('\n');
    final transcript = _snapshot()
      ..apply(_tool('end', 1, {'toolName': '读取', 'result': output}))
      ..apply(_event('message_end', 2, {'message': _assistant('读取后的回复')}));
    await _render(tester, transcript, brightness: Brightness.dark, scale: 2);
    await tester.tap(_text('读取'));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(SelectableText, output), findsOneWidget);
    expect(_text('读取后的回复').hitTestable(), findsOneWidget);
    final detail = find.descendant(
      of: find.byType(Scrollbar),
      matching: find.byType(SingleChildScrollView),
    );
    expect(tester.getSize(detail).height, lessThanOrEqualTo(568 * 0.4));
    final inner = tester.widget<SingleChildScrollView>(detail).controller!;
    expect(inner.position.maxScrollExtent, greaterThan(1000));
    final timeline = tester.state<ScrollableState>(
      find.byType(Scrollable).first,
    );
    final outerOffset = timeline.position.pixels;
    await tester.drag(detail, const Offset(0, -150));
    await tester.pumpAndSettle();
    expect(inner.offset, greaterThan(0));
    expect(timeline.position.pixels, outerOffset);
    inner.jumpTo(inner.position.maxScrollExtent);
    await tester.pumpAndSettle();
    expect(inner.position.extentAfter, 0);
    expect(_text('读取后的回复').hitTestable(), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('structured output and raw details share the same height limit', (
    tester,
  ) async {
    final command = List.filled(20, 'echo progress').join('\n');
    final output = List.filled(80, 'a long command result').join('\n');
    final transcript = _snapshot()
      ..apply(
        _tool('start', 1, {
          'toolName': 'bash',
          'args': {'command': command},
        }),
      )
      ..apply(_tool('end', 2, {'result': output}));
    await _render(tester, transcript);
    await tester.tap(_text('bash'));
    await tester.pumpAndSettle();
    final detail = find.byType(SingleChildScrollView);
    final inner = tester.widget<SingleChildScrollView>(detail).controller!;
    final height = tester.getSize(detail).height;
    expect(height, lessThanOrEqualTo(568 * 0.4));
    expect(find.textContaining('命令 · echo progress'), findsOneWidget);
    await tester.tap(_text('显示完整命令'));
    await tester.pumpAndSettle();
    expect(tester.getSize(detail).height, height);
    inner.jumpTo(inner.position.maxScrollExtent);
    await tester.pumpAndSettle();
    await tester.tap(_text('原始参数和结果'));
    await tester.pumpAndSettle();
    expect(_text('工具参数'), findsOneWidget);
    expect(tester.getSize(detail).height, height);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    '087 expansion survives tool updates and resets across sessions',
    (tester) async {
      final transcript = _snapshot()
        ..apply(_tool('start', 1, {'toolName': '读取'}));
      await _render(tester, transcript);
      await tester.tap(_text('读取'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 300));
      expect(_text('暂无输出'), findsOneWidget);
      transcript.apply(_tool('update', 2, {'partialResult': '部分输出'}));
      await _render(tester, transcript);
      expect(_text('部分输出'), findsOneWidget);
      final next = _snapshot(session: 'next')
        ..apply(_tool('end', 1, {'toolName': '读取', 'result': '另一会话输出'}));
      await _render(tester, next);
      expect(_text('另一会话输出'), findsNothing);
      await tester.tap(_text('读取'));
      await tester.pumpAndSettle();
      expect(_text('另一会话输出'), findsOneWidget);
    },
  );

  testWidgets('088 snapshot history and realtime render the same turn once', (
    tester,
  ) async {
    final prompt = _user([
      {'type': 'text', 'text': '检查附件'},
      {'type': 'image', 'data': 'opaque user image'},
    ]);
    final reply = _assistant('**看过附件**');
    final result = {
      'role': 'toolResult',
      'toolCallId': 'read-1',
      'content': '读取结果',
    };
    final events = [
      _event('message_end', 1, {'message': prompt}),
      _tool('start', 2, {'toolName': '读取'}),
      _tool('end', 3, {'result': '读取结果'}),
      _event('message_end', 4, {'message': reply}),
    ];
    final live = _snapshot();
    events.forEach(live.apply);
    final history = _snapshot(
      messages: [prompt, result, reply],
      events: events,
      cursor: 4,
    );
    for (final transcript in [live, history]) {
      expect(transcript.messages.map((message) => message.id), [
        'prompt',
        'read-1',
        'reply',
      ]);
      expect(transcript.messages.map((message) => message.text), [
        '检查附件\n\n[图片附件]',
        '读取结果',
        '**看过附件**',
      ]);
      await _render(tester, transcript);
      expect(_text('检查附件\n\n[图片附件]'), findsOneWidget);
      expect(_text('读取'), findsOneWidget);
      expect(_text('看过附件'), findsOneWidget);
      await tester.tap(_text('读取'));
      await tester.pumpAndSettle();
      expect(_text('读取结果'), findsOneWidget);
      await tester.tap(_text('读取'));
      await tester.pumpAndSettle();
    }
  });

  test(
    '089 indexed deltas survive canonical acknowledgement without content',
    () {
      final transcript = _snapshot();
      final lateBlock = _event('message_update', 1, {
        'message': {'role': 'assistant', 'id': 'stream'},
        'assistantMessageEvent': {
          'type': 'text_delta',
          'contentIndex': 2,
          'delta': '第二段',
        },
      });
      transcript
        ..apply(lateBlock)
        ..apply(lateBlock)
        ..apply(
          _event('message_update', 2, {
            'message': {'role': 'assistant', 'id': 'stream'},
            'eventType': 'text_delta',
            'contentIndex': 0,
            'delta': '第一段',
          }),
        )
        ..apply(
          _event('message_end', 3, {
            'sessionId': 'session',
            'message': {'role': 'assistant', 'entryId': 'session:assistant:3'},
          }),
        );
      expect(transcript.messages.single.id, 'session:assistant:3');
      expect(transcript.messages.single.text, '第一段\n\n第二段');
    },
  );

  testWidgets('090 resync rejects gaps and renders authoritative replacement', (
    tester,
  ) async {
    final live = _snapshot(messages: [_assistant('过期内容')], cursor: 4);
    final gap = _event('message_end', 6, {'message': _assistant('跳序内容')});
    expect(
      () => live.apply(gap),
      throwsA(
        isA<TranscriptResyncRequired>()
            .having((error) => error.cursor, 'cursor', 4)
            .having((error) => error.receivedSeq, 'receivedSeq', 6),
      ),
    );
    expect(
      () => live.apply(_event('resync_required', 5, {})),
      throwsA(isA<TranscriptResyncRequired>()),
    );
    expect(live.cursor, 4);
    expect(live.messages.single.text, '过期内容');
    final fresh = _snapshot(messages: [_assistant('节点确认内容')], cursor: 6)
      ..apply(gap)
      ..apply(_event('message_end', 7, {'message': _user('继续')}));
    await _render(tester, fresh);
    expect(fresh.cursor, 7);
    expect(_text('节点确认内容'), findsOneWidget);
    expect(_text('继续'), findsOneWidget);
    expect(_text('过期内容'), findsNothing);
    expect(_text('跳序内容'), findsNothing);
  });
}
