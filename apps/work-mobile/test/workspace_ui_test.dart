import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:file_selector_platform_interface/file_selector_platform_interface.dart';
import 'package:work_mobile/src/conversation/draft_attachment.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';

// Keep widget tests on the same Material theme as WorkMobileApp.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:work_mobile/main.dart';
import 'package:work_mobile/src/project_browser.dart';
import 'package:work_mobile/src/conversation/conversation.dart';
import 'package:work_mobile/src/conversation/agent_model_picker.dart';
import 'package:work_mobile/src/conversation/draft_store.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_controls.dart';
import 'package:work_mobile/src/work_theme.dart';
import 'package:work_mobile/src/work_notice.dart';
import 'package:work_mobile/src/work_preferences.dart';
import 'package:work_mobile/src/workspace.dart';

import 'support/empty_recent_nodes.dart';

class _TabletStore extends WorkPreferenceStore {
  WorkPreferences prefs = const WorkPreferences();
  @override
  Future<WorkPreferences> load() async => prefs;
  @override
  Future<void> save(WorkPreferences next) async {
    prefs = next;
  }
}

void main() {
  setUp(() => FlutterSecureStorage.setMockInitialValues({}));
  testWidgets(
    'tablet sidebar resize, shortcuts, tabs and scope survive navigation',
    (t) async {
      _setViewport(t, const Size(1194, 834));
      FlutterSecureStorage.setMockInitialValues({});
      final store = _TabletStore();
      final draft = TextEditingController();
      addTearDown(draft.dispose);
      final node = _Node(
        _catalog(sessions: [_session('a', 'First'), _session('b', 'Second')]),
      )..commands = {'prompt'};
      final other = _RecentTestEntry('other.example');
      final switched = <RecentNode>[];
      Widget app() => WorkMobileApp(
        preferenceStore: store,
        home: WorkspaceScreen(
          node: node,
          welcomeDraft: draft,
          disconnect: (_) {},
          authorizationLost: () {},
          recentEntries: [other, _RecentTestEntry('third.example')],
          openRecentNode: (entry) async => switched.add(entry),
        ),
      );
      await t.pumpWidget(app());
      await t.pumpAndSettle();
      final sidebar = find.byKey(const ValueKey('session-sidebar'));
      Future<void> shortcut(LogicalKeyboardKey key) async {
        await t.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
        await t.sendKeyEvent(key);
        await t.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
        await t.pumpAndSettle();
      }

      await t.tap(find.text('other.example'));
      await t.pumpAndSettle();
      expect(switched, [other]);
      await t.drag(
        find.byKey(const ValueKey('sidebar-resize')),
        const Offset(44, 0),
      );
      await t.pumpAndSettle();
      expect(t.getSize(sidebar).width, greaterThan(280));
      expect(t.getSize(sidebar).width, store.prefs.sidebarWidth);
      await shortcut(LogicalKeyboardKey.keyB);
      expect(sidebar, findsNothing);
      await shortcut(LogicalKeyboardKey.keyB);
      expect(sidebar, findsOneWidget);
      await t.tap(find.byKey(const ValueKey('a')));
      await t.pumpAndSettle();
      await t.tap(find.byKey(const ValueKey('toggle-project-pane')));
      await t.pumpAndSettle();
      final pane = find.byType(ProjectBrowserPane);
      expect(pane, findsOneWidget);
      expect(t.getRect(pane).left, greaterThan(t.getRect(sidebar).right));
      final insert = t.widget<ProjectBrowserPane>(pane).onReference!;
      insert('src/main.dart:17');
      await t.pumpAndSettle();
      expect(find.text('src/main.dart:17\n'), findsOneWidget);
      final width = t.getSize(pane).width;
      await t.drag(
        find.byKey(const ValueKey('files-resize')),
        const Offset(-40, 0),
      );
      await t.pumpAndSettle();
      expect(t.getSize(pane).width, greaterThan(width));
      await shortcut(LogicalKeyboardKey.keyK);
      expect(find.byType(WorkPanel), findsOneWidget);
      await t.tap(find.byKey(const ValueKey('switch-b')));
      await t.pumpAndSettle();
      expect(find.byKey(const ValueKey('tab-b')), findsOneWidget);
      expect(pane, findsNothing);
      insert('stale.txt');
      await t.pumpAndSettle();
      expect(find.textContaining('stale.txt'), findsNothing);
      await t.tap(find.byTooltip('关闭标签 Second'));
      await t.pumpAndSettle();
      expect(find.byKey(const ValueKey('tab-b')), findsNothing);
      expect(node.openedSessions, ['a', 'b', 'a']);
      await shortcut(LogicalKeyboardKey.keyN);
      expect(find.byKey(const ValueKey('welcome-composer')), findsOneWidget);
      await t.tap(find.byTooltip('Beta：项目操作'));
      await t.pumpAndSettle();
      await _pickPanelAction(t, '设为默认项目');
      expect(
        find.descendant(
          of: find.byTooltip('切换会话'),
          matching: find.text('Beta'),
        ),
        findsOneWidget,
      );
      await t.tap(find.byKey(const ValueKey('project-beta')));
      await t.pumpAndSettle();
      await t.pumpWidget(const SizedBox.shrink());
      await t.pumpAndSettle();
      store.prefs = store.prefs.copyWith(restoreLastSession: true);
      await t.pumpWidget(app());
      await t.pumpAndSettle();
      expect(find.byKey(const ValueKey('tab-a')), findsOneWidget);
      expect(find.text('此目录暂无会话。'), findsOneWidget);
      expect(t.takeException(), isNull);
    },
  );

  testWidgets('conversation links stay in the current node and project', (
    t,
  ) async {
    final node =
        _Node(
            _catalog(
              sessions: [
                _session('a', 'First'),
                _session('b', 'Second'),
                _session('c', 'Other project', project: 'beta'),
              ],
            ),
          )
          ..messages = const [
            {
              'role': 'assistant',
              'content': '[Open elsewhere](workrpi://session/c)\n\n[Open second](workrpi://session/b)',
            },
          ];
    await _show(t, node);
    await t.tap(find.text('First'));
    await t.pumpAndSettle();
    await t.tap(find.text('Open elsewhere', findRichText: true));
    await t.pumpAndSettle();
    expect(find.text('当前项目中找不到此会话。'), findsOneWidget);
    expect(node.openedSessions, ['a']);
    await t.tap(find.text('Open second', findRichText: true));
    await t.pumpAndSettle();
    expect(node.openedSessions, ['a', 'b']);
  });

  testWidgets('completion marks unread even when task alerts are disabled', (
    t,
  ) async {
    FlutterSecureStorage.setMockInitialValues({});
    final node = _Node(
      _catalog(
        sessions: [_session('event', 'Task', status: 'running', seq: 1)],
      ),
    );
    final store = _TabletStore()
      ..prefs = const WorkPreferences(taskAlerts: false);
    await t.pumpWidget(
      WorkMobileApp(
        preferenceStore: store,
        home: WorkspaceScreen(
          node: node,
          disconnect: (_) {},
          authorizationLost: () {},
        ),
      ),
    );
    await t.pumpAndSettle();
    node.data = _catalog(
      sessions: [
        _session(
          'event',
          'Task',
          seq: 2,
          latestSettlement: const {'outcome': 'completed', 'seq': 2},
        ),
      ],
    );
    await t.pump(const Duration(seconds: 5));
    await t.pumpAndSettle();
    expect(_statusIcon('未读'), findsOneWidget);
    expect(_statusIcon('已完成'), findsOneWidget);
    expect(find.byType(WorkNotice), findsNothing);
    node.snapshotCursor = 2;
    await t.tap(find.text('Task'));
    await t.pumpAndSettle();
    await t.tap(find.byTooltip('返回'));
    await t.pumpAndSettle();
    expect(_statusIcon('未读'), findsNothing);
  });

  testWidgets(
    'the open conversation marks completion unread until its row is tapped',
    (t) async {
      _setViewport(t, const Size(390, 820));
      final node = _Node(_catalog(sessions: [_session('a', 'Current work')]));
      await _show(t, node);
      await t.tap(find.text('Current work'));
      await t.pumpAndSettle();
      final toggle = find.byTooltip('打开会话侧栏');
      final row = find.descendant(
        of: _drawer,
        matching: find.widgetWithText(InkWell, 'Current work'),
      );
      final unread = find.descendant(of: row, matching: _statusIcon('未读'));
      final title = find.descendant(
        of: row,
        matching: find.text('Current work'),
      );
      node.emit('agent_start', 1);
      await t.pump();
      node.data = _catalog(
        sessions: [
          _session(
            'a',
            'Current work',
            seq: 2,
            latestSettlement: const {'outcome': 'completed', 'seq': 2},
          ),
        ],
      );
      node.snapshotCursor = 2;
      node.emit('agent_settled', 2, const {'outcome': 'completed'});
      await t.pumpAndSettle();
      await t.tap(toggle);
      await t.pumpAndSettle();
      expect(unread, findsOneWidget);
      expect(
        t
            .widget<Icon>(
              find.descendant(
                of: row,
                matching: find.byIcon(LucideIcons300.mail),
              ),
            )
            .color,
        Theme.of(t.element(title)).colorScheme.primary,
      );
      expect(find.byType(WorkNotice), findsNothing);
      await t.tap(row);
      await t.pumpAndSettle();
      await t.pump(const Duration(seconds: 30));
      await t.pumpAndSettle();
      await t.tap(toggle);
      await t.pumpAndSettle();
      expect(unread, findsNothing);
      expect(
        find.descendant(of: row, matching: _statusIcon('已完成')),
        findsOneWidget,
      );
      expect(node.openedSessions, ['a']);
    },
  );

  testWidgets('hiding a project changes only this device and can be undone', (
    tester,
  ) async {
    _setViewport(tester, const Size(720, 1000));
    FlutterSecureStorage.setMockInitialValues({});
    final node = _Node(
      _catalog(sessions: [_session('aa', 'Hidden work', project: 'alpha')]),
    );
    await _show(tester, node);
    await tester.tap(find.byTooltip('Alpha：项目操作'));
    await tester.pumpAndSettle();
    await _pickPanelAction(tester, '在本设备隐藏项目');
    expect(find.byKey(const ValueKey('project-alpha')), findsNothing);
    expect(find.text('Hidden work'), findsNothing);
    await tester.tap(find.text('本设备隐藏的项目'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('在本设备重新显示'));
    await tester.pumpAndSettle();
    expect(find.text('Hidden work'), findsOneWidget);
    expect(node.projectRemovals, isEmpty);
    expect(node.preferences, isEmpty);
  });

  testWidgets('opens connections from the sidebar or welcome input', (
    tester,
  ) async {
    _setViewport(tester, const Size(390, 820));
    var scans = 0;
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkHome(
          recentNodes: EmptyRecentNodes(),
          discover: () async {
            scans++;
            return [];
          },
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(scans, 1);
    expect(find.text('今天想做点什么？'), findsOneWidget);
    expect(find.text('了解项目'), findsOneWidget);
    final heading = tester.getRect(find.text('今天想做点什么？'));
    final logo = tester.getRect(
      find.image(const AssetImage('assets/rpi-gear.png')),
    );
    expect(heading.center.dx, closeTo(390 / 2, 1));
    expect(logo.center.dx, closeTo(heading.center.dx, 1));
    expect(logo.bottom, lessThan(heading.top));
    final shortcuts = ['了解项目', '审阅变更', '检查测试']
        .map(
          (label) => tester.getRect(find.widgetWithText(OutlinedButton, label)),
        )
        .toList();
    final rowCenter = (shortcuts.first.left + shortcuts.last.right) / 2;
    expect(rowCenter, closeTo(heading.center.dx, 1));
    final groupCenter = (logo.top + shortcuts.last.bottom) / 2;
    expect(groupCenter, inExclusiveRange(820 * 0.35, 820 * 0.48));
    expect(shortcuts.first.top, greaterThan(heading.bottom));
    for (var i = 1; i < shortcuts.length; i++) {
      expect(shortcuts[i].top, closeTo(shortcuts.first.top, 1));
      expect(shortcuts[i].left, greaterThan(shortcuts[i - 1].right));
    }
    final input = tester.getRect(
      find.byKey(const ValueKey('welcome-composer')),
    );
    expect(input.top, greaterThan(shortcuts.last.bottom));
    final frame = tester.getRect(find.byType(WorkComposerFrame));
    expect(frame.left, 12);
    expect(frame.right, 390 - 12);
    expect(
      input.bottom,
      lessThanOrEqualTo(tester.getTopLeft(find.byTooltip('添加附件')).dy),
    );
    expect(
      tester.getCenter(find.byTooltip('添加附件')).dy,
      tester.getCenter(find.byTooltip('发送消息')).dy,
    );
    expect(find.text('最近会话'), findsNothing);
    await _openDrawer(tester);
    expect(_drawerText('最近会话'), findsOneWidget);
    expect(_drawerText('项目'), findsOneWidget);
    await tester.tap(find.byTooltip('添加节点'));
    await tester.pumpAndSettle();
    expect(_drawer, findsNothing);
    expect(find.text('附近节点'), findsOneWidget);
    expect(find.text('打开相机'), findsOneWidget);
    expect(find.text('密码登录'), findsOneWidget);
    await tester.tap(find.byType(BackButton));
    await tester.pumpAndSettle();
    expect(_drawer, findsNothing);
    expect(find.text('附近节点'), findsNothing);
    final composer = find.byKey(const ValueKey('welcome-composer'));
    expect(tester.widget<TextField>(composer).readOnly, isTrue);
    await tester.tap(composer);
    await tester.pumpAndSettle();
    expect(find.text('附近节点'), findsOneWidget);
    expect(find.text('连接节点后即可开始对话。'), findsOneWidget);
    await tester.tap(find.byType(BackButton));
    await tester.pumpAndSettle();
    await tester.tap(find.text('了解项目'));
    await tester.pumpAndSettle();
    expect(find.text('附近节点'), findsOneWidget);
    await tester.tap(find.byType(BackButton));
    await tester.pumpAndSettle();
    expect(
      tester.widget<TextField>(composer).controller!.text,
      '梳理项目结构，列出主要入口和模块边界。',
    );
  });

  for (final (width, scale, mode, keyboard) in [
    (390.0, 1.0, Brightness.light, 0.0),
    (320.0, 2.0, Brightness.dark, 0.0),
    (360.0, 1.3, Brightness.light, 300.0),
    (568.0, 1.0, Brightness.dark, 610.0),
  ]) {
    testWidgets(
      'welcome and session share composer geometry at $width and ${scale}x',
      (t) async {
        _setViewport(t, Size(width, 820));
        t.platformDispatcher.textScaleFactorTestValue = scale;
        t.platformDispatcher.platformBrightnessTestValue = mode;
        addTearDown(t.platformDispatcher.clearTextScaleFactorTestValue);
        addTearDown(t.platformDispatcher.clearPlatformBrightnessTestValue);
        final node = _RuntimeNode(_catalog(sessions: []));
        final draft = TextEditingController();
        addTearDown(draft.dispose);
        await t.pumpWidget(
          WorkMobileApp(
            home: WorkspaceScreen(
              node: node,
              welcomeDraft: draft,
              disconnect: (_) {},
              authorizationLost: () {},
            ),
          ),
        );
        await t.pumpAndSettle();
        final frame = find.byType(WorkComposerFrame);
        final send = find.byTooltip('发送消息');
        final attach = find.byTooltip('添加附件');
        final editor = find.descendant(
          of: frame,
          matching: find.byType(TextField),
        );
        final bar = find.byType(AppBar);
        t.view.viewInsets = FakeViewPadding(bottom: keyboard);
        addTearDown(t.view.resetViewInsets);
        await t.pumpAndSettle();
        final unfocused = t.getRect(frame);
        await t.enterText(editor, 'Hi');
        await t.pumpAndSettle();
        expect(t.getRect(frame), unfocused);
        final layout = [bar, frame, editor, attach, send];
        final welcome = layout.map(t.getRect).toList();
        expect(t.getCenter(attach).dy, t.getCenter(send).dy);
        await t.tap(send);
        await t.pumpAndSettle();
        expect(find.byType(ConversationScreen), findsOneWidget);
        expect(layout.map(t.getRect).toList(), welcome);
        expect(t.takeException(), isNull);
      },
    );
  }

  testWidgets('welcome input stays above the keyboard with a multiline draft', (
    tester,
  ) async {
    _setViewport(tester, const Size(390, 820));
    final draft = TextEditingController(text: '第一行\n第二行');
    addTearDown(draft.dispose);
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkspaceScreen(
          node: _Node(_catalog()),
          welcomeDraft: draft,
          disconnect: (_) => fail('Unexpected disconnect'),
          authorizationLost: () => fail('Unexpected authorization loss'),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final input = find.byKey(const ValueKey('welcome-composer'));
    await tester.tap(input);
    tester.view.viewInsets = const FakeViewPadding(bottom: 300);
    addTearDown(tester.view.resetViewInsets);
    await tester.pumpAndSettle();
    expect(find.text('了解项目'), findsNothing);
    expect(input.hitTestable(), findsOneWidget);
    expect(find.byTooltip('发送消息').hitTestable(), findsOneWidget);
    expect(tester.getBottomRight(input).dy, lessThanOrEqualTo(520));
    expect(tester.widget<TextField>(input).focusNode!.hasFocus, isTrue);
    expect(draft.text, '第一行\n第二行');
    expect(tester.takeException(), isNull);
  });

  testWidgets('node menu copies only the address and opens the intended node', (
    tester,
  ) async {
    _setViewport(tester, const Size(1024, 768));
    final old = _RecentTestNode('old.example');
    final next = _RecentTestNode('next.example');
    final recent = _RecentTestNodes([old, next]);
    final copies = <String>[];
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') {
        copies.add((call.arguments as Map)['text'] as String);
      }
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkHome(recentNodes: recent, discover: () async => []),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('节点连接'));
    await tester.pumpAndSettle();
    final row = find.widgetWithText(WorkPanelAction, 'next.example');
    await tester.tap(
      row,
      buttons: kSecondaryMouseButton,
      kind: PointerDeviceKind.mouse,
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('复制节点地址'));
    await tester.pumpAndSettle();
    expect(copies, ['https://next.example']);
    expect(recent.remembered, isEmpty);
    await tester.longPress(row);
    await tester.pumpAndSettle();
    await tester.tap(find.text('重新连接'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 420));
    expect(_nodeStatus(tester, row), WorkNodeConnectionStatus.connecting);
    next.connection.complete();
    await tester.pumpAndSettle();
    expect(recent.remembered, [next]);
  });

  testWidgets('recent connections wait for verification before switching', (
    tester,
  ) async {
    _setViewport(tester, const Size(390, 820));
    final old = _RecentTestNode('old.example');
    final next = _RecentTestNode('next.example');
    final recent = _RecentTestNodes([old, next]);
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkHome(recentNodes: recent, discover: () async => []),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('old.example'), findsOneWidget);

    Future<void> openConnections() async {
      await tester.tap(find.byTooltip('节点连接'));
      await tester.pumpAndSettle();
    }

    final nextRow = find.widgetWithText(WorkPanelAction, 'next.example');
    final oldRow = find.widgetWithText(WorkPanelAction, 'old.example');
    final progress = find.descendant(
      of: nextRow,
      matching: find.byType(WorkReconnectIndicator),
    );
    await openConnections();
    expect(_nodeStatus(tester, oldRow), WorkNodeConnectionStatus.connected);
    expect(_nodeStatus(tester, nextRow), WorkNodeConnectionStatus.disconnected);
    await tester.tap(nextRow);
    await tester.pump();
    expect(_nodeStatus(tester, oldRow), WorkNodeConnectionStatus.connected);
    expect(_nodeStatus(tester, nextRow), WorkNodeConnectionStatus.connecting);
    expect(progress.hitTestable(), findsOneWidget);
    expect(
      find.descendant(of: nextRow, matching: find.text('正在连接电脑…')),
      findsOneWidget,
    );
    expect(
      find.descendant(
        of: progress,
        matching: find.byIcon(LucideIcons300.refreshCw),
      ),
      findsNothing,
    );
    expect(tester.widget<WorkPanelAction>(oldRow).onPressed, isNull);
    expect(next.catalogCalls, 0);
    expect(old.closes, 0);
    expect(recent.remembered, isEmpty);

    next.connection.completeError(
      const NodeException('The connection to the node failed.'),
    );
    await tester.pumpAndSettle();
    expect(find.text('连接失败。无法连接到节点。'), findsOneWidget);
    expect(_nodeStatus(tester, nextRow), WorkNodeConnectionStatus.disconnected);
    expect(_nodeStatus(tester, oldRow), WorkNodeConnectionStatus.connected);
    expect(next.closes, 1);
    expect(old.closes, 0);

    next.connection = Completer<void>();
    await tester.tap(nextRow);
    await tester.pump();
    expect(progress.hitTestable(), findsOneWidget);
    await tester.tap(find.byType(BackButton));
    await tester.pumpAndSettle();
    next.connection.complete();
    await tester.pumpAndSettle();
    expect(next.closes, 2);
    expect(find.text('old.example'), findsOneWidget);
    expect(recent.remembered, isEmpty);

    next.connection = Completer<void>();
    await openConnections();
    await tester.tap(nextRow);
    await tester.pump();
    expect(progress.hitTestable(), findsOneWidget);
    next.connection.complete();
    await tester.pumpAndSettle();
    expect(find.text('next.example'), findsOneWidget);
    expect(old.closes, 1);
    expect(next.closes, 2);
    expect(recent.remembered, [next]);

    next.connection = Completer<void>();
    await openConnections();
    expect(_nodeStatus(tester, oldRow), WorkNodeConnectionStatus.disconnected);
    expect(_nodeStatus(tester, nextRow), WorkNodeConnectionStatus.connected);
    await tester.tap(nextRow);
    await tester.pump();
    expect(progress.hitTestable(), findsOneWidget);
    expect(recent.opens, 4);
    next.connection.complete();
    await tester.pumpAndSettle();
    expect(find.text('next.example'), findsOneWidget);
    expect(recent.remembered, [next, next]);
    expect(next.closes, 2);
  });

  testWidgets('shows the cached session when its node login has expired', (
    tester,
  ) async {
    _setViewport(tester, const Size(390, 820));
    FlutterSecureStorage.setMockInitialValues({});
    final folder = Directory.systemTemp.createTempSync('rpi-workspace-ui.');
    addTearDown(() => folder.delete(recursive: true));
    const origin = 'https://workstation.example:13031';
    const nodeId = 'workstation-fixture';
    final key = sha256.convert(utf8.encode('$origin\n$nodeId'));
    final sessionKey = sha256.convert(utf8.encode('a'));
    final cache = '${folder.path}/node-history-v1';
    Directory('$cache/$key').createSync(recursive: true);
    File('$cache/connections.json').writeAsStringSync(
      jsonEncode({
        'nodes': [
          {'origin': origin, 'nodeId': nodeId},
        ],
      }),
    );
    File('$cache/$key/catalog.json').writeAsStringSync(
      jsonEncode({
        'syncedAt': DateTime(2026, 2, 12, 11, 35).millisecondsSinceEpoch,
        'projects': [
          {'id': 'alpha', 'name': 'Alpha', 'path': '/work/alpha'},
        ],
        'sessions': [
          {
            'sessionId': 'a',
            'title': 'Cached work',
            'projectId': 'alpha',
            'status': 'idle',
            'updatedAt': 0,
            'lastSeq': 1,
          },
        ],
      }),
    );
    File('$cache/$key/$sessionKey.snapshot.json').writeAsStringSync(
      jsonEncode({
        'syncedAt': DateTime(2026, 2, 12, 10, 12).millisecondsSinceEpoch,
        'sessionId': 'a',
        'status': 'idle',
        'lastSeq': 1,
        'messages': [
          {'role': 'assistant', 'content': 'Cached reply'},
        ],
        'events': [],
      }),
    );
    await tester.runAsync(() async {
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkHome(
            recentNodes: RecentNodes(directory: () async => folder),
            discover: () async => [],
          ),
        ),
      );
      await _waitForWidget(tester, find.text('Alpha'));
      expect(find.byType(WorkOfflineNotice), findsNothing);
      await _openDrawer(tester);
      final expired = _drawerText('登录已失效');
      await _waitForWidget(tester, expired.hitTestable());
      final address = Uri.parse(origin).authority;
      final nodeHeading = find.descendant(
        of: find.widgetWithText(TextButton, address),
        matching: _drawerText(address),
      );
      expect(
        tester.getTopLeft(expired).dy,
        greaterThan(tester.getBottomLeft(nodeHeading).dy),
      );
      expect(_drawerText('Cached work'), findsOneWidget);
      expect(find.textContaining(RegExp('上次同步 .*11:35')), findsOneWidget);
      expect(find.text('附近节点'), findsNothing);
      await tester.tap(find.text('Cached work'));
      await _waitForWidget(tester, find.text('Cached reply'));
    });
    expect(find.text('Cached reply'), findsOneWidget);
    expect(find.textContaining(RegExp('上次同步 .*10:12')), findsOneWidget);
    expect(find.byTooltip('登录已失效'), findsOneWidget);
    expect(
      find.widgetWithText(WorkOfflineNotice, '登录已失效').hitTestable(),
      findsOneWidget,
    );
  });

  testWidgets(
    'expired login stays with the node before its catalog is loaded',
    (tester) async {
      _setViewport(tester, const Size(390, 820));
      FlutterSecureStorage.setMockInitialValues({});
      final folder = Directory.systemTemp.createTempSync('rpi-workspace-ui.');
      addTearDown(() => folder.delete(recursive: true));
      final cache = Directory('${folder.path}/node-history-v1')..createSync();
      const address = 'workstation.example:13031';
      File('${cache.path}/connections.json').writeAsStringSync(
        jsonEncode({
          'nodes': [
            {'origin': 'https://$address', 'nodeId': 'workstation-fixture'},
          ],
        }),
      );
      await tester.runAsync(() async {
        await tester.pumpWidget(
          WorkMobileApp(
            home: WorkHome(
              recentNodes: RecentNodes(directory: () async => folder),
              discover: () async => [],
            ),
          ),
        );
        await _waitForWidget(
          tester,
          find.byWidgetPredicate(
            (widget) =>
                widget is WorkspaceScreen &&
                widget.node?.origin.authority == address,
          ),
        );
        await _openDrawer(tester);
        await _waitForWidget(tester, _drawerText('登录已失效').hitTestable());
        expect(_drawerText(address).hitTestable(), findsOneWidget);
        expect(_drawerText('节点离线'), findsNothing);
        await tester.tap(_drawerText('重新登录'));
        await tester.pumpAndSettle();
        expect(find.text('重新登录节点'), findsOneWidget);
        expect(find.byType(WorkOfflineNotice), findsNothing);
      });
    },
  );

  testWidgets('a node shows disconnected, connecting, and online on retry', (
    tester,
  ) async {
    _setViewport(tester, const Size(390, 820));
    final node = _Node(
      _catalog(sessions: [_session('a', 'Working session', status: 'running')]),
    );
    final draft = TextEditingController(text: '保留草稿');
    addTearDown(draft.dispose);
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkspaceScreen(
          node: node,
          welcomeDraft: draft,
          disconnect: (_) => fail('Unexpected disconnect'),
          authorizationLost: () => fail('Unexpected authorization loss'),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final notice = find.widgetWithText(WorkOfflineNotice, '连接已断开');
    final connections = find.byTooltip('节点连接');
    expect(
      _nodeStatus(tester, connections),
      WorkNodeConnectionStatus.connected,
    );
    node.nextCatalog = () async => throw const NodeException('节点暂时离线');
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    expect(
      _nodeStatus(tester, connections),
      WorkNodeConnectionStatus.disconnected,
    );
    expect(notice, findsNothing);
    await _openDrawer(tester);
    expect(_nodeStatus(tester, _drawer), WorkNodeConnectionStatus.disconnected);
    expect(
      find.descendant(of: _drawer, matching: notice).hitTestable(),
      findsOneWidget,
    );
    expect(_drawerText('Working session'), findsOneWidget);
    expect(
      find.descendant(of: _drawer, matching: find.byType(WorkRunningDot)),
      findsNothing,
    );
    final pending = Completer<WorkspaceCatalog>();
    node.nextCatalog = () => pending.future;
    await tester.tap(find.widgetWithText(TextButton, '重连'));
    await tester.pump();
    expect(_nodeStatus(tester, _drawer), WorkNodeConnectionStatus.connecting);
    expect(
      find.descendant(
        of: _drawer,
        matching: find.byType(WorkReconnectIndicator),
      ),
      findsOneWidget,
    );
    final refresh = find.descendant(
      of: _drawer,
      matching: find.byIcon(LucideIcons300.refreshCw),
    );
    expect(refresh, findsOneWidget);
    expect(
      find.ancestor(of: refresh, matching: find.byTooltip('刷新会话')),
      findsOneWidget,
    );
    expect(_drawerText('正在连接电脑…'), findsOneWidget);
    node.projectsLoaded!();
    await tester.pump();
    expect(_drawerText('正在更新会话列表…'), findsOneWidget);
    expect(_drawerText('正在连接电脑…'), findsNothing);
    pending.complete(node.data);
    await tester.pumpAndSettle();
    expect(_nodeStatus(tester, _drawer), WorkNodeConnectionStatus.connected);
    expect(notice, findsNothing);
    expect(draft.text, '保留草稿');
    expect(node.prompts, isEmpty);
  });

  testWidgets(
    'welcome reconnect shows only current progress and ignores quiet polling',
    (t) async {
      final draft = TextEditingController(text: '保留草稿');
      addTearDown(draft.dispose);
      final node = _Node(_catalog());
      node.recovery.networkChanged('wifi:1');
      await t.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            welcomeDraft: draft,
            disconnect: (_) {},
            authorizationLost: () {},
          ),
        ),
      );
      await t.pumpAndSettle();
      final connecting = find.text('正在连接电脑…');
      final sessions = find.text('正在更新会话列表…');
      final quiet = Completer<WorkspaceCatalog>();
      node.nextCatalog = () => quiet.future;
      await t.pump(const Duration(seconds: 5));
      final stale = node.projectsLoaded!;
      stale();
      await t.pump();
      expect(connecting, findsNothing);
      expect(sessions, findsNothing);
      final fresh = Completer<WorkspaceCatalog>();
      node.nextCatalog = () => fresh.future;
      node.recovery.networkChanged('mobile:2');
      await t.pump();
      expect(connecting.hitTestable(), findsOneWidget);
      stale();
      quiet.complete(node.data);
      await t.pump();
      expect(connecting, findsOneWidget);
      expect(sessions, findsNothing);
      node.projectsLoaded!();
      await t.pump();
      expect(sessions.hitTestable(), findsOneWidget);
      fresh.complete(node.data);
      await t.pumpAndSettle();
      expect(sessions, findsNothing);
      final resumed = Completer<WorkspaceCatalog>();
      node.nextCatalog = () => resumed.future;
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      t.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await t.pump();
      expect(connecting.hitTestable(), findsOneWidget);
      resumed.complete(node.data);
      await t.pumpAndSettle();
      expect(connecting, findsNothing);
      expect(find.text('WorkrPi'), findsOneWidget);
      expect(draft.text, '保留草稿');
      expect(node.prompts, isEmpty);
    },
  );

  testWidgets('the welcome dropdown switches sessions and keeps the draft', (
    tester,
  ) async {
    _setViewport(tester, const Size(390, 820));
    final node = _Node(
      _catalog(
        sessions: [
          _session('alpha-work', 'Alpha work'),
          _session('beta-work', 'Beta work', project: 'beta'),
        ],
      ),
    )..commands = {'prompt'};
    final draft = TextEditingController(text: 'Review the project');
    addTearDown(draft.dispose);
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkspaceScreen(
          node: node,
          welcomeDraft: draft,
          disconnect: (_) => fail('Unexpected disconnect'),
          authorizationLost: () => fail('Unexpected authorization loss'),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('/work/alpha'), findsNothing);
    expect(find.text('/work/beta'), findsNothing);
    await tester.tap(find.byTooltip('切换会话'));
    await tester.pumpAndSettle();
    final search = find.descendant(
      of: find.byType(WorkPanel),
      matching: find.byType(TextField),
    );
    expect(search.hitTestable(), findsOneWidget);
    expect(find.text('选择会话所属项目'), findsNothing);
    await tester.enterText(search, 'Beta');
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('switch-alpha-work')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('switch-beta-work')));
    await tester.pumpAndSettle();
    expect(node.openedSessions, ['beta-work']);
    expect(find.byType(ConversationScreen), findsOneWidget);
    expect(node.sessionProjects, isEmpty);
    expect(node.prompts, isEmpty);
    expect(draft.text, 'Review the project');

    await tester.tap(find.byTooltip('返回'));
    await tester.pumpAndSettle();
    expect(find.text('Beta'), findsOneWidget);
    expect(find.text('/work/beta'), findsNothing);
    await tester.tap(find.byTooltip('发送消息'));
    await tester.pumpAndSettle();
    expect(find.text('选择会话所属项目'), findsNothing);
    expect(node.sessionProjects, ['beta']);
    expect(node.prompts, [('new', 'Review the project')]);
  });

  Future<TextEditingController> showWelcomeSend(
    WidgetTester t,
    _Node node,
  ) async {
    _setViewport(t, const Size(360, 800));
    final draft = TextEditingController(text: 'First message');
    addTearDown(draft.dispose);
    await t.pumpWidget(
      WorkMobileApp(
        home: WorkspaceScreen(
          node: node,
          welcomeDraft: draft,
          draftStore: _Drafts(),
          disconnect: (_) => fail('Unexpected disconnect'),
          authorizationLost: () => fail('Unexpected authorization loss'),
        ),
      ),
    );
    await t.pumpAndSettle();
    return draft;
  }

  testWidgets(
    'welcome send bypasses a stalled catalog and prevents repeated creation',
    (t) async {
      final gate = Completer<void>();
      final node = _Node(_catalog())
        ..commands = {'prompt'}
        ..createGate = gate.future;
      final draft = await showWelcomeSend(t, node);
      final catalog = Completer<WorkspaceCatalog>();
      node.nextCatalog = () => catalog.future;
      await t.pump(const Duration(seconds: 5));
      expect(node.catalogCalls, 2);
      final send = find.byTooltip('发送消息');
      final attach = find.byTooltip('添加附件');
      final attachX = t.getCenter(attach).dx;
      await t.tap(send);
      await t.tap(send);
      await t.pump();
      await t.pump();
      expect(find.text('等待发送中'), findsOneWidget);
      expect(t.getCenter(attach).dx, attachX);
      expect(node.sessionProjects, ['alpha']);
      expect(draft.text, 'First message');
      expect(node.prompts, isEmpty);
      gate.complete();
      await t.pumpAndSettle();
      expect(node.prompts, [('new', 'First message')]);
      expect(find.byType(WorkDraftStatus), findsNothing);
      catalog.complete(node.data);
      await t.pumpAndSettle();
      expect(node.sessionProjects, ['alpha']);
    },
  );

  for (final uncertain in [false, true]) {
    testWidgets(
      'welcome creation failure keeps a retry control, uncertain=$uncertain',
      (t) async {
        final gate = Completer<void>();
        final node = _Node(_catalog())
          ..commands = {'prompt'}
          ..createGate = gate.future;
        final draft = await showWelcomeSend(t, node);
        await t.tap(find.byTooltip('发送消息'));
        await t.pump();
        await t.pump();
        gate.completeError(NodeException('failed', outcomeUnknown: uncertain));
        await t.pumpAndSettle();
        expect(draft.text, 'First message');
        expect(node.prompts, isEmpty);
        final retry = find.byTooltip('重新发送');
        expect(retry.hitTestable(), findsOneWidget);
        final alert = find.descendant(
          of: retry,
          matching: find.byIcon(LucideIcons300.circleAlert),
        );
        expect(
          t.widget<Icon>(alert).color,
          Theme.of(t.element(alert)).colorScheme.error,
        );
        node.createGate = null;
        await t.tap(alert);
        await t.pumpAndSettle();
        if (uncertain) {
          expect(node.sessionProjects, ['alpha']);
          await t.tap(find.text('返回核对'));
          await t.pumpAndSettle();
          expect(node.prompts, isEmpty);
          await t.tap(retry);
          await t.pumpAndSettle();
          await t.tap(find.text('仍然创建'));
          await t.pumpAndSettle();
        }
        expect(node.sessionProjects, ['alpha', 'alpha']);
        expect(node.prompts, [('new', 'First message')]);
        expect(retry, findsNothing);
      },
    );
  }

  testWidgets(
    'welcome waits for first sync and prompt acknowledgement in the created session',
    (t) async {
      final gate = Completer<void>();
      final node = _DelayedPromptNode(_catalog(), () {})
        ..commands = {'prompt'}
        ..snapshotGate = gate.future;
      await showWelcomeSend(t, node);
      await t.tap(find.byTooltip('发送消息'));
      await t.pump();
      await t.pump();
      expect(find.byType(ConversationScreen), findsOneWidget);
      expect(find.text('等待发送中'), findsOneWidget);
      expect(node.prompts, isEmpty);
      gate.complete();
      await t.pump();
      await t.pump();
      expect(find.text('发送中'), findsOneWidget);
      expect(find.text('First message'), findsOneWidget);
      expect(node.prompts, [('new', 'First message')]);
      node.receipt.complete();
      await t.pumpAndSettle();
      expect(find.byType(WorkDraftStatus), findsNothing);
    },
  );

  for (final interrupted in [false, true]) {
    testWidgets(
      interrupted
          ? 'a failed first sync keeps the welcome draft without sending on reconnect'
          : 'a welcome prompt creates one session and sends through its composer',
      (tester) async {
        _setViewport(tester, const Size(390, 820));
        final node = _Node(
          const WorkspaceCatalog(
            projects: [
              WorkProject(id: 'alpha', name: 'Alpha', path: '/work/alpha'),
            ],
            sessions: [],
          ),
        )..commands = {'prompt'};
        if (interrupted) {
          node.nextSnapshotError = const NodeException('The node is offline.');
        }
        final draft = TextEditingController();
        addTearDown(draft.dispose);
        await tester.pumpWidget(
          WorkMobileApp(
            home: WorkspaceScreen(
              node: node,
              welcomeDraft: draft,
              disconnect: (_) => fail('Unexpected disconnect'),
              authorizationLost: () => fail('Unexpected authorization loss'),
            ),
          ),
        );
        await tester.pumpAndSettle();
        final composer = find.byKey(const ValueKey('welcome-composer'));
        await tester.enterText(composer, 'First message');
        await tester.tap(find.byTooltip('发送消息'));
        await tester.pumpAndSettle();
        expect(node.sessionProjects, ['alpha']);
        if (interrupted) {
          await tester.pump(const Duration(seconds: 2));
          await tester.pumpAndSettle();
          expect(node.openedSessions, ['new']);
          expect(node.prompts, isEmpty);
          final field = tester.widget<TextField>(find.byType(TextField));
          expect(field.controller!.text, 'First message');
          await tester.tap(find.byTooltip('重新发送'));
          await tester.pumpAndSettle();
          expect(node.sessionProjects, ['alpha']);
          expect(node.prompts, [('new', 'First message')]);
          expect(find.byType(WorkDraftStatus), findsNothing);
        } else {
          expect(node.prompts, [('new', 'First message')]);
          final firstMessage = find.text('First message');
          expect(firstMessage, findsOneWidget);
          expect(tester.getTopLeft(firstMessage).dy, lessThan(160));
        }
      },
    );
  }

  testWidgets(
    'welcome search keeps a result reachable above a small keyboard',
    (t) async {
      _setViewport(t, const Size(320, 568));
      final node = _RuntimeNode(_catalog());
      final draft = TextEditingController();
      addTearDown(draft.dispose);
      await t.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            welcomeDraft: draft,
            disconnect: (_) {},
            authorizationLost: () {},
          ),
        ),
      );
      await t.pumpAndSettle();
      expect(node.providerReads, 0);
      await t.tap(find.byKey(const ValueKey('welcome-composer')));
      await t.pumpAndSettle();
      await t.tap(find.byTooltip('选择模型'));
      await t.pumpAndSettle();
      await t.enterText(find.byType(TextField).last, 'second');
      t.view.viewInsets = const FakeViewPadding(bottom: 248);
      addTearDown(t.view.resetViewInsets);
      await t.pumpAndSettle();
      final result = find.text('Second model');
      expect(result.hitTestable(), findsOneWidget);
      expect(t.getBottomRight(result).dy, lessThan(320));
      await t.tap(result);
      t.view.resetViewInsets();
      await t.pumpAndSettle();
      expect(find.text('低'), findsNothing);
      await t.tap(find.byTooltip('选择模型'));
      await t.pumpAndSettle();
      await t.tap(find.text('恢复默认'));
      await t.pumpAndSettle();
      expect(find.text('First model'), findsOneWidget);
      expect(node.providerReads, 1);
      expect(node.sessionProjects, isEmpty);
      expect(node.prompts, isEmpty);
      expect(t.takeException(), isNull);
    },
  );

  testWidgets(
    'picker previews Pi and connects only on explicit creation without sending',
    (t) async {
      _setViewport(t, const Size(390, 820));
      final node = _RuntimeNode(_catalog(sessions: []));
      final draft = TextEditingController(text: 'Do not send');
      addTearDown(draft.dispose);
      await t.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            welcomeDraft: draft,
            disconnect: (_) {},
            authorizationLost: () => fail('Unexpected authorization loss'),
          ),
        ),
      );
      await t.pumpAndSettle();
      await t.tap(find.byKey(const ValueKey('welcome-composer')));
      await t.pumpAndSettle();
      await t.tap(find.byTooltip('选择模型'));
      await t.pumpAndSettle();
      expect(find.byKey(const ValueKey('agent-tab-rpi')), findsOneWidget);
      await t.enterText(find.byKey(const ValueKey('agent-model-search')), 'pi');
      await t.pumpAndSettle();
      await t.tap(find.text('Pi').first);
      await t.pumpAndSettle();
      expect(node.sessionProjects, isEmpty);
      expect(draft.text, 'Do not send');
      expect(find.text('First model').hitTestable(), findsNothing);
      await t.tap(find.byKey(const ValueKey('new-agent-session')));
      await t.pumpAndSettle();
      expect(node.createdAgents, ['pi']);
      expect(
        find.byWidgetPredicate((w) => w is AgentIcon && w.id == 'pi'),
        findsOneWidget,
      );
      expect(find.text('Pi model'), findsOneWidget);
      expect(node.sessionProjects, ['alpha']);
      expect(node.prompts, isEmpty);
      expect(find.text('Do not send'), findsOneWidget);
      expect(t.takeException(), isNull);
    },
  );

  testWidgets(
    'welcome preview and cancellation create nothing until first send',
    (tester) async {
      _setViewport(tester, const Size(390, 820));
      final node = _RuntimeNode(_catalog(sessions: []));
      final draft = TextEditingController(text: 'Keep this draft');
      addTearDown(draft.dispose);
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            welcomeDraft: draft,
            disconnect: (_) => fail('Unexpected disconnect'),
            authorizationLost: () => fail('Unexpected authorization loss'),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final model = find.byTooltip('选择模型');
      final thinking = find.byTooltip('选择思考等级');
      final composer = find.byKey(const ValueKey('welcome-composer'));
      expect(model, findsNothing);
      expect(thinking, findsNothing);
      expect(find.text('WorkrPi'), findsOneWidget);
      expect(find.text('First model'), findsNothing);
      await tester.tap(composer);
      await tester.pumpAndSettle();
      expect(model.hitTestable(), findsOneWidget);
      expect(thinking.hitTestable(), findsOneWidget);
      expect(find.text('WorkrPi · Office Mac'), findsOneWidget);
      expect(find.text('First model'), findsOneWidget);
      expect(find.text('低'), findsOneWidget);
      expect(node.sessionProjects, isEmpty);

      await tester.tap(find.text('今天想做点什么？'));
      await tester.pumpAndSettle();
      expect(model, findsNothing);
      expect(thinking, findsNothing);
      expect(draft.text, 'Keep this draft');

      await tester.tap(composer);
      tester.view.viewInsets = const FakeViewPadding(bottom: 300);
      addTearDown(tester.view.resetViewInsets);
      await tester.pumpAndSettle();
      expect(model.hitTestable(), findsOneWidget);
      expect(thinking.hitTestable(), findsOneWidget);
      await tester.tap(model);
      tester.view.resetViewInsets();
      await tester.pumpAndSettle();
      expect(find.text('选择模型'), findsOneWidget);
      expect(node.sessionProjects, isEmpty);
      expect(node.openedSessions, isEmpty);
      expect(node.prompts, isEmpty);
      await tester.tap(find.byTooltip('关闭'));
      await tester.pumpAndSettle();
      expect(node.sessionProjects, isEmpty);
      expect(draft.text, 'Keep this draft');
      await tester.tap(model);
      await tester.pumpAndSettle();
      expect(find.text('fixture'), findsOneWidget);
      await tester.enterText(find.byType(TextField).last, 'second');
      await tester.pumpAndSettle();
      await tester.tap(find.text('Second model'));
      await tester.pumpAndSettle();
      expect(node.selectedModel.id, 'first');
      expect(find.text('Second model'), findsOneWidget);
      expect(node.sessionProjects, isEmpty);
      expect(find.text('Keep this draft'), findsOneWidget);
      expect(node.prompts, isEmpty);

      await tester.tap(thinking);
      await tester.pumpAndSettle();
      await tester.tap(find.text('高'));
      await tester.pumpAndSettle();
      final slider = find.byKey(const ValueKey('thinking-slider'));
      expect(tester.widget<Slider>(slider).value, 1);
      await tester.tapAt(const Offset(10, 10));
      await tester.pumpAndSettle();
      expect(slider, findsNothing);
      expect(node.selectedLevel, 'low');
      expect(node.openedSessions, isEmpty);
      expect(node.sessionProjects, isEmpty);
      expect(node.prompts, isEmpty);
      await tester.tap(find.byTooltip('发送消息'));
      await tester.pumpAndSettle();
      expect(node.sessionProjects, ['alpha']);
      expect(node.prompts, [('new', 'Keep this draft')]);
      expect(node.settingsAtPrompt, ('second', 'high'));
    },
  );

  testWidgets(
    'recent sessions and the directory tree share their expansion state',
    (tester) async {
      _setViewport(tester, const Size(380, 920));
      final node = _Node(
        _catalog(
          sessions: [
            for (var i = 1; i <= 7; i++)
              _session('session-$i', 'Session $i', updated: i),
            _session('beta-work', 'Beta work', project: 'beta'),
          ],
        ),
      );
      await _show(tester, node);
      final recent = find.text('最近会话');
      final server = find.text(node.origin.authority);
      final alpha = find.byKey(const ValueKey('project-alpha'));
      final oldest = find.byKey(const ValueKey('directory-session-1'));
      expect(find.text('Session 7'), findsOneWidget);
      expect(find.text('Session 1'), findsNothing);
      await tester.tap(recent);
      await tester.pumpAndSettle();
      expect(find.text('Session 7'), findsNothing);
      expect(
        tester.getTopLeft(recent).dy,
        lessThan(tester.getTopLeft(server).dy),
      );
      await tester.tap(server);
      await tester.pumpAndSettle();
      expect(alpha, findsNothing);
      await tester.tap(server);
      await tester.pumpAndSettle();
      await tester.tap(alpha);
      await tester.pumpAndSettle();
      await tester.scrollUntilVisible(
        oldest,
        140,
        scrollable: find.widgetWithText(Scrollable, '最近会话'),
      );
      expect(oldest.hitTestable(), findsOneWidget);
      await tester.tap(oldest);
      await tester.pumpAndSettle();
      expect(node.openedSessions, ['session-1']);
      await _openDrawer(tester);
      expect(_drawerText('最近会话'), findsOneWidget);
      expect(find.byKey(const ValueKey('session-7')), findsNothing);
      expect(find.byKey(const ValueKey('directory-session-7')), findsOneWidget);
      expect(_drawerText('设置').hitTestable(), findsOneWidget);
    },
  );

  testWidgets('tool messages default to grouped and restore the flat setting', (
    tester,
  ) async {
    const channel = MethodChannel('rpi_work/conversation_presentation');
    final messenger = tester.binding.defaultBinaryMessenger;
    bool? saved;
    messenger.setMockMethodCallHandler(channel, (call) async {
      switch (call.method) {
        case 'getAggregateActivity':
          return saved;
        case 'setAggregateActivity':
          saved = call.arguments as bool;
          return null;
        default:
          fail('Unexpected preference call: ${call.method}');
      }
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    var updates = 0;
    final node = _Node(_catalog(sessions: [_session('a', 'Tool session')]))
      ..messages = const [
        {
          'role': 'toolResult',
          'toolCallId': 'a',
          'toolName': 'read',
          'content': 'File content',
        },
        {
          'role': 'toolResult',
          'toolCallId': 'b',
          'toolName': 'edit',
          'content': 'Edit result',
        },
      ];
    final session = find.text('Tool session');
    final group = find.text('读取文件 1 次 · 编辑文件 1 次');
    final flat = find.text('平铺');
    final grouped = find.text('合并展示');
    Set<bool> selection() => tester
        .widget<SegmentedButton<bool>>(find.byType(SegmentedButton<bool>))
        .selected;
    await _mount(tester, node, showUpdates: () => updates++);
    await tester.pumpAndSettle();
    await tester.tap(session);
    await tester.pumpAndSettle();
    expect(group.hitTestable(), findsOneWidget);
    expect(find.text('read'), findsOneWidget);
    expect(saved, isNull);

    await _openDrawer(tester);
    await tester.tap(_drawerText('设置'));
    await tester.pumpAndSettle();
    expect(find.text('节点连接'), findsOneWidget);
    expect(find.text('回复朗读'), findsOneWidget);
    expect(find.text('工具消息展示'), findsOneWidget);
    await tester.tap(find.text('应用更新'));
    expect(updates, 1);
    expect(selection(), {true});
    await tester.ensureVisible(flat);
    await tester.tap(flat);
    await tester.pumpAndSettle();
    expect(saved, isFalse);
    expect(selection(), {false});
    await tester.tap(find.byType(BackButton));
    await tester.pumpAndSettle();
    expect(group, findsNothing);
    expect(find.text('read').hitTestable(), findsOneWidget);
    expect(find.text('edit').hitTestable(), findsOneWidget);

    await tester.pumpWidget(const SizedBox.shrink());
    await _show(tester, node);
    await tester.tap(find.text('设置'));
    await tester.pumpAndSettle();
    expect(selection(), {false});
    await tester.ensureVisible(grouped);
    await tester.tap(grouped);
    await tester.pumpAndSettle();
    expect(saved, isTrue);
    expect(selection(), {true});
  });

  testWidgets('language changes live and restores after app restart', (
    tester,
  ) async {
    _setViewport(tester, const Size(320, 640));
    final platform = tester.platformDispatcher;
    platform.textScaleFactorTestValue = 2;
    addTearDown(platform.clearTextScaleFactorTestValue);
    const channel = MethodChannel('rpi_work/language');
    final messenger = tester.binding.defaultBinaryMessenger;
    String? saved;
    messenger.setMockMethodCallHandler(channel, (call) async {
      switch (call.method) {
        case 'get':
          return saved;
        case 'set':
          saved = call.arguments as String;
          return null;
        default:
          fail('Unexpected language call: ${call.method}');
      }
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final node = _Node(_catalog(sessions: [_session('a', '原始会话标题')]))
      ..commands = {'prompt'};
    await _show(tester, node);
    await tester.tap(find.text('原始会话标题'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), '原始草稿');
    expect(find.byTooltip('显示历史消息导航').hitTestable(), findsOneWidget);
    await tester.tap(find.byTooltip('会话操作'));
    await tester.pumpAndSettle();
    expect(find.text('会话节点 ${node.origin.authority}'), findsOneWidget);
    expect(find.text('搜索消息'), findsOneWidget);
    expect(find.text('重新同步'), findsOneWidget);
    await tester.tap(find.text('设置'));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(AppBar, '设置'), findsOneWidget);
    expect(find.byType(WorkPanel), findsNothing);
    expect(find.byType(ConversationScreen), findsNothing);
    await tester.tap(find.text('语言'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('English'));
    await tester.pumpAndSettle();
    expect(saved, 'en');
    expect(find.text('Settings'), findsOneWidget);
    expect(find.text('Language'), findsOneWidget);
    expect(find.text('Tool message display'), findsOneWidget);
    final grouped = find.text('Grouped');
    final flat = find.text('Flat');
    await tester.ensureVisible(find.byType(SegmentedButton<bool>));
    await tester.pumpAndSettle();
    expect(grouped.hitTestable(), findsOneWidget);
    expect(flat.hitTestable(), findsOneWidget);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(find.byTooltip('Send message'), findsOneWidget);
    expect(find.text('原始草稿'), findsOneWidget);
    expect(node.openedSessions, ['a']);
    expect(tester.takeException(), isNull);

    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpWidget(const WorkMobileApp());
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Open session sidebar'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Settings'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Language'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('简体中文'));
    await tester.pumpAndSettle();
    expect(saved, 'zh');
    expect(find.text('语言'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('025 initial read shows progress until sessions arrive', (
    tester,
  ) async {
    final pending = Completer<WorkspaceCatalog>();
    final node = _Node(_catalog(sessions: [_session('a', 'First session')]))
      ..nextCatalog = () => pending.future;
    await _mount(tester, node);

    expect(
      _nodeStatus(tester, find.byType(WorkspaceScreen)),
      WorkNodeConnectionStatus.connecting,
    );
    final progress = find.byType(LinearProgressIndicator);
    expect(
      tester.widget<LinearProgressIndicator>(progress).semanticsLabel,
      '正在读取项目和会话',
    );
    expect(find.text('暂无会话。'), findsNothing);
    expect(find.text('First session'), findsNothing);
    pending.complete(node.data);
    await tester.pumpAndSettle();
    expect(progress, findsNothing);
    expect(find.text('First session'), findsOneWidget);
  });

  testWidgets(
    '026 initial failure offers retry and recovers from a pending read',
    (tester) async {
      final node = _Node(_catalog(sessions: [_session('a', 'Recovered')]))
        ..nextCatalog = () async => throw const NodeException('连接超时');
      await _show(tester, node);

      expect(find.textContaining('连接超时'), findsOneWidget);
      expect(find.text('暂无会话。'), findsNothing);
      expect(find.byType(LinearProgressIndicator), findsNothing);
      final pending = Completer<WorkspaceCatalog>();
      node.nextCatalog = () => pending.future;
      await tester.tap(find.widgetWithText(OutlinedButton, '重试'));
      await tester.pump();
      expect(find.byType(LinearProgressIndicator), findsOneWidget);
      expect(find.textContaining('连接超时'), findsNothing);
      pending.complete(node.data);
      await tester.pumpAndSettle();
      expect(find.text('Recovered'), findsOneWidget);
      expect(node.catalogCalls, 2);
    },
  );

  testWidgets('027 a node without projects can create a project', (
    tester,
  ) async {
    final node = _Node(const WorkspaceCatalog(projects: [], sessions: []));
    await _show(tester, node);

    expect(find.text('节点还没有项目。请先添加项目。'), findsOneWidget);
    expect(
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, '新建会话'))
          .onPressed,
      isNull,
    );
    await _navigationAction(tester, '添加项目');
    await tester.tap(find.text('新建项目'));
    await tester.pumpAndSettle();
    expect(find.text('选择保存位置'), findsOneWidget);
    await tester.tap(find.text('选择此位置'));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(TextField, '项目名称'), findsOneWidget);
  });

  testWidgets('028 an empty catalog with projects invites a first session', (
    tester,
  ) async {
    await _show(tester, _Node(_catalog()));

    expect(find.text('暂无会话。'), findsOneWidget);
    expect(find.text('没有符合条件的会话。'), findsNothing);
    expect(
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, '新建会话'))
          .onPressed,
      isNotNull,
    );
  });

  testWidgets('029 project filter uses paths to distinguish namesakes', (
    tester,
  ) async {
    await _show(
      tester,
      _Node(
        WorkspaceCatalog(
          projects: const [
            WorkProject(id: 'alpha', name: 'Shared', path: '/work/alpha'),
            WorkProject(id: 'beta', name: 'Shared', path: '/work/beta'),
          ],
          sessions: [
            _session('a', 'Alpha only'),
            _session('b', 'Beta only', project: 'beta'),
          ],
        ),
      ),
    );

    await _selectProject(tester, '/work/beta');
    expect(find.text('Alpha only'), findsNothing);
    expect(find.text('Beta only'), findsOneWidget);
    await _selectProject(tester, '全部项目');
    expect(find.text('Alpha only'), findsOneWidget);
  });

  testWidgets(
    '030 search trims whitespace, ignores case, and clears in place',
    (tester) async {
      await _show(
        tester,
        _Node(
          _catalog(
            sessions: [
              _session('a', 'Refactor Flutter'),
              _session('b', 'Release notes'),
            ],
          ),
        ),
      );

      await _search(tester, '  fLuTtEr  ');
      expect(find.text('Refactor Flutter'), findsOneWidget);
      expect(find.text('Release notes'), findsNothing);
      await tester.tap(find.byTooltip('清除搜索'));
      await tester.pumpAndSettle();
      expect(find.text('Release notes'), findsOneWidget);
      await _search(tester, '   ');
      expect(find.byTooltip('清除搜索'), findsOneWidget);
      expect(find.text('Release notes'), findsOneWidget);
    },
  );

  testWidgets('031 search matches project names within the selected scope', (
    tester,
  ) async {
    await _show(
      tester,
      _Node(
        _catalog(
          sessions: [
            _session('a', 'Code review'),
            _session('b', 'Beta release', project: 'beta'),
          ],
        ),
      ),
    );

    await _selectProject(tester, 'Alpha');
    await _search(tester, 'alpha');
    expect(find.text('Code review'), findsOneWidget);
    await _search(tester, 'beta');
    expect(find.text('没有符合条件的会话。'), findsOneWidget);
    expect(find.text('Beta release'), findsNothing);
  });

  testWidgets('032 clearing a no-match state resets the active filters', (
    tester,
  ) async {
    await _show(
      tester,
      _Node(
        _catalog(
          sessions: [
            _session('a', 'Current work'),
            _session('b', 'Old work', project: 'beta', archived: true),
          ],
        ),
      ),
    );

    await _selectProject(tester, 'Beta');
    await _selectProject(tester, '包含隐藏项目和归档会话');
    await _search(tester, 'unmatched');
    expect(find.text('没有符合条件的会话。'), findsOneWidget);
    await tester.tap(find.text('清除筛选'));
    await tester.pumpAndSettle();
    expect(find.text('Current work'), findsOneWidget);
    expect(find.text('Old work'), findsNothing);
    expect(
      tester.widget<TextField>(find.byType(TextField)).controller!.text,
      isEmpty,
    );
  });

  testWidgets(
    '033 archive visibility has a visible label and toggle semantics',
    (tester) async {
      final semantics = tester.ensureSemantics();
      try {
        await _show(
          tester,
          _Node(
            _catalog(
              sessions: [_session('a', 'Archived work', archived: true)],
            ),
          ),
        );

        await tester.tap(_projectFilter);
        await tester.pumpAndSettle();
        final control = find.bySemanticsLabel('包含隐藏项目和归档会话');
        expect(find.text('包含隐藏项目和归档会话').hitTestable(), findsOneWidget);
        expect(
          tester.getSemantics(control),
          isSemantics(hasSelectedState: true, isSelected: false),
        );
        expect(find.text('Archived work'), findsNothing);
        expect(find.text('暂无未归档会话。'), findsOneWidget);
        await tester.tap(find.text('包含隐藏项目和归档会话'));
        await tester.pumpAndSettle();
        expect(find.text('Archived work'), findsOneWidget);
        expect(_statusIcon('已归档'), findsOneWidget);
        await tester.tap(_projectFilter);
        await tester.pumpAndSettle();
        expect(
          tester.getSemantics(control),
          isSemantics(hasSelectedState: true, isSelected: true),
        );
        await tester.tap(find.text('包含隐藏项目和归档会话'));
        await tester.pumpAndSettle();
        expect(find.text('Archived work'), findsNothing);
      } finally {
        semantics.dispose();
      }
    },
  );

  testWidgets('active filter combines with projects and clears with search', (
    tester,
  ) async {
    final node = _Node(
      _catalog(
        sessions: [
          _session('a', 'Ready for input', status: 'waiting_for_input'),
          _session('b', 'Background job', project: 'beta', status: 'running'),
          _session('c', 'Finished work'),
        ],
      ),
    );
    await _show(tester, node);
    await _selectProject(tester, 'Alpha');
    await _selectProject(tester, '只看进行中');
    expect(find.text('Ready for input'), findsOneWidget);
    expect(_statusIcon('等待回答'), findsOneWidget);
    expect(find.text('Background job'), findsNothing);
    expect(find.text('Finished work'), findsNothing);
    await _search(tester, '无匹配');
    await tester.tap(find.text('清除筛选'));
    await tester.pumpAndSettle();
    expect(find.text('Background job'), findsOneWidget);
    expect(find.text('Finished work'), findsOneWidget);
  });

  testWidgets(
    'restored unconfirmed session asks before resending and cleans up after acceptance',
    (tester) async {
      final store = _Drafts();
      final key = draftKey('alpha', 'a');
      store.saved[key] = DraftSnapshot('等我确认', unconfirmed: true);
      final node = _Node(_catalog(sessions: [_session('a', 'First work')]))
        ..commands = {'prompt'};
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            draftStore: store,
            disconnect: (_) {},
            authorizationLost: () {},
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(_statusIcon('有草稿'), findsOneWidget);
      await tester.tap(find.text('First work'));
      await tester.pumpAndSettle();
      expect(find.text('等我确认'), findsOneWidget);
      expect(node.prompts, isEmpty);
      await tester.tap(find.byTooltip('发送消息'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('返回核对'));
      await tester.pumpAndSettle();
      expect(node.prompts, isEmpty);
      expect(store.saved[key]!.unconfirmed, isTrue);
      await tester.tap(find.byTooltip('发送消息'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('仍然发送'));
      await tester.pumpAndSettle();
      expect(node.prompts, [('a', '等我确认')]);
      expect(store.saved.containsKey(key), isFalse);
    },
  );

  testWidgets(
    'welcome paperclip works before focus and sends an attachment alone',
    (tester) async {
      _setViewport(tester, const Size(360, 700));
      final previous = FileSelectorPlatform.instance;
      FileSelectorPlatform.instance = _WelcomePicker();
      addTearDown(() => FileSelectorPlatform.instance = previous);
      final node = _Node(_catalog())..commands = {'prompt'};
      final draft = TextEditingController();
      addTearDown(draft.dispose);
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            welcomeDraft: draft,
            draftStore: _Drafts(),
            disconnect: (_) {},
            authorizationLost: () {},
          ),
        ),
      );
      await tester.pumpAndSettle();
      final attach = find.byTooltip('添加附件');
      expect(attach.hitTestable(), findsOneWidget);
      await tester.tap(attach);
      await tester.pumpAndSettle();
      expect(find.text('note.txt'), findsOneWidget);
      await tester.tap(find.text('note.txt'));
      await tester.pumpAndSettle();
      expect(find.widgetWithText(SelectableText, 'hello'), findsOneWidget);
      expect(node.sessionProjects, isEmpty);
      await tester.tap(find.byTooltip('关闭'));
      await tester.pumpAndSettle();
      expect(find.byType(WorkPanel), findsNothing);
      await tester.tap(find.byTooltip('移除 note.txt'));
      await tester.pumpAndSettle();
      expect(find.text('note.txt'), findsNothing);
      await tester.tap(find.byKey(const ValueKey('welcome-composer')));
      await tester.pumpAndSettle();
      await tester.tap(attach);
      await tester.pumpAndSettle();
      expect(node.sessionProjects, isEmpty);
      await tester.tap(find.byTooltip('发送消息'));
      await tester.pumpAndSettle();
      expect(node.prompts, [('new', '[附件：note.txt]\nhello')]);
    },
  );

  testWidgets('welcome restores and transfers image-only drafts on first send', (
    tester,
  ) async {
    const png =
        'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jD1sAAAAASUVORK5CYII=';
    final image = await tester.runAsync(
      () => DraftAttachment.fromBytes('pixel.png', base64Decode(png)),
    );
    final store = _Drafts();
    store.saved[draftKey('alpha', null)] = DraftSnapshot('', files: [image!]);
    final node = _ImageNode(_catalog())..commands = {'prompt'};
    final draft = TextEditingController();
    addTearDown(draft.dispose);
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkspaceScreen(
          node: node,
          welcomeDraft: draft,
          draftStore: store,
          disconnect: (_) {},
          authorizationLost: () {},
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('pixel.png'), findsOneWidget);
    await tester.tap(find.byTooltip('发送消息'));
    await tester.pumpAndSettle();
    expect(node.images.single['data'], png);
    expect(node.prompts, isEmpty);
    expect(store.saved, isEmpty);
  });

  testWidgets('welcome drafts follow their own project and flush on pause', (
    tester,
  ) async {
    _setViewport(tester, const Size(390, 820));
    final store = _Drafts();
    store.saved[draftKey('alpha', null)] = DraftSnapshot('Alpha draft');
    store.saved[draftKey('beta', null)] = DraftSnapshot('Beta draft');
    final node = _Node(
      _catalog(sessions: [_session('b', 'Beta work', project: 'beta')]),
    )..commands = {'prompt'};
    final draft = TextEditingController();
    addTearDown(draft.dispose);
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkspaceScreen(
          node: node,
          draftStore: store,
          welcomeDraft: draft,
          disconnect: (_) {},
          authorizationLost: () {},
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(draft.text, 'Alpha draft');
    await tester.enterText(
      find.byKey(const ValueKey('welcome-composer')),
      'Updated',
    );
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    await tester.pump();
    expect(store.saved[draftKey('alpha', null)]!.text, 'Updated');
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('切换会话'));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('switch-b')));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('返回'));
    await tester.pumpAndSettle();
    expect(draft.text, 'Beta draft');
    expect(node.prompts, isEmpty);
    await tester.tap(find.byTooltip('发送消息'));
    await tester.pumpAndSettle();
    expect(node.prompts, [('new', 'Beta draft')]);
    expect(store.saved[draftKey('alpha', null)]!.text, 'Updated');
    expect(store.saved.containsKey(draftKey('beta', null)), isFalse);
    expect(store.saved.containsKey(draftKey('beta', 'new')), isFalse);
  });

  testWidgets(
    'checkpoint precedes delivery and a late receipt keeps the newer edit',
    (tester) async {
      final store = _Drafts();
      final key = draftKey('alpha', 'a');
      final node = _DelayedPromptNode(
        _catalog(sessions: [_session('a', 'First work')]),
        () {
          expect(store.saved[key]?.text, '第一条');
          expect(store.saved[key]?.unconfirmed, isTrue);
        },
      )..commands = {'prompt'};
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            draftStore: store,
            disconnect: (_) {},
            authorizationLost: () {},
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('First work'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), '第一条');
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('发送消息'));
      await tester.pump();
      expect(node.prompts, [('a', '第一条')]);
      await tester.enterText(find.byType(TextField), '下一条');
      node.receipt.complete();
      await tester.pumpAndSettle();
      expect(store.saved[key]?.text, '下一条');
      expect(store.saved[key]?.unconfirmed, isFalse);
      expect(find.text('下一条'), findsOneWidget);
    },
  );

  testWidgets('draft indicator follows edits across list and switcher', (
    tester,
  ) async {
    final node = _Node(
      _catalog(
        sessions: [_session('a', 'First work'), _session('b', 'Second work')],
      ),
    )..commands = {'prompt'};
    await _show(tester, node);
    await tester.tap(find.text('First work'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), '稍后发送');
    await tester.tap(find.byTooltip('返回'));
    await tester.pumpAndSettle();
    expect(_statusIcon('有草稿'), findsOneWidget);
    await tester.tap(find.text('Second work'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('切换会话'));
    await tester.pumpAndSettle();
    expect(_statusIcon('有草稿'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('switch-a')));
    await tester.pumpAndSettle();
    expect(find.text('稍后发送'), findsOneWidget);
    await tester.enterText(find.byType(TextField), '');
    await tester.tap(find.byTooltip('返回'));
    await tester.pumpAndSettle();
    expect(_statusIcon('有草稿'), findsNothing);
  });

  testWidgets(
    'sidebar local actions work offline with mouse, touch, and keyboard',
    (tester) async {
      FlutterSecureStorage.setMockInitialValues({});
      _setViewport(tester, const Size(720, 1000));
      final node = _Node(
        _catalog(sessions: [_session('a', 'Task', status: 'running')]),
      );
      await _show(tester, node);
      final row = find.byKey(const ValueKey('a'));
      await tester.tap(
        row,
        buttons: kSecondaryMouseButton,
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(find.byType(WorkPanel), findsNothing);
      await tester.tap(find.text('标记为未读'));
      await tester.pumpAndSettle();
      expect(_statusIcon('未读'), findsOneWidget);
      expect(_statusIcon('运行中'), findsOneWidget);

      node.nextCatalog = () async => throw const NodeException('节点暂时离线');
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      expect(_statusIcon('运行中'), findsNothing);
      await tester.longPress(row);
      await tester.pumpAndSettle();
      expect(_menuEnabled(tester, '重命名'), isFalse);
      await _pickPanelAction(tester, '更换图标');
      await _pickPanelAction(tester, '星标');
      final overflow = find.byTooltip('Alpha · Task：会话操作');
      final icon = find.descendant(
        of: overflow,
        matching: find.byIcon(LucideIcons300.star),
      );
      expect(icon, findsOneWidget);
      Focus.of(tester.element(icon)).requestFocus();
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(_menuEnabled(tester, '查看会话状态'), isTrue);
      await _pickPanelAction(tester, '标记为已读');
      expect(_statusIcon('未读'), findsNothing);
      expect(node.capabilityReads, 0);
      expect(node.openedSessions, isEmpty);
    },
  );

  testWidgets(
    'sidebar project rename and removal follow node routes and recheck activity',
    (tester) async {
      _setViewport(tester, const Size(720, 1000));
      final node = _Node(_catalog())..actions = {};
      await _show(tester, node);
      final project = find.byKey(const ValueKey('project-beta'));
      await tester.tap(
        project,
        buttons: kSecondaryMouseButton,
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(find.byType(WorkPanel), findsNothing);
      await tester.tap(find.text('重命名项目'));
      await tester.pumpAndSettle();
      final field = find.widgetWithText(TextField, '项目名称');
      expect(tester.widget<TextField>(field).controller!.text, 'Beta');
      await tester.enterText(field, '  New beta  ');
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(node.projectRenames, [('beta', 'New beta')]);

      await tester.longPress(project);
      await tester.pumpAndSettle();
      await _pickPanelAction(tester, '从节点移除项目');
      expect(find.text('从节点移除项目？'), findsOneWidget);
      expect(find.text('节点 · workstation.example:13031'), findsOneWidget);
      expect(find.text('项目 · New beta'), findsOneWidget);
      expect(find.textContaining('所有设备都将看不到这个项目'), findsOneWidget);
      expect(find.textContaining('项目目录、文件和会话历史都会保留'), findsOneWidget);
      expect(find.textContaining('重新添加同一目录可恢复访问'), findsOneWidget);
      node.data = WorkspaceCatalog(
        projects: node.data.projects,
        sessions: [
          _session('b', 'Busy', project: 'beta', activity: 'awaitingApproval'),
        ],
      );
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, '确认移除'));
      await tester.pumpAndSettle();
      expect(node.projectRemovals, isEmpty);
      await tester.tap(find.byTooltip('New beta：项目操作'));
      await tester.pumpAndSettle();
      expect(_menuEnabled(tester, '从节点移除项目'), isFalse);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Alpha：项目操作'));
      await tester.pumpAndSettle();
      await _pickPanelAction(tester, '从节点移除项目');
      await tester.tap(find.widgetWithText(FilledButton, '确认移除'));
      await tester.pumpAndSettle();
      expect(node.projectRemovals, ['alpha']);
      expect(node.capabilityReads, 0);
      expect(project, findsOneWidget);
    },
  );

  testWidgets('session deletion can be cancelled on a narrow screen at 2x', (
    tester,
  ) async {
    _setViewport(tester, const Size(320, 568));
    final platform = tester.platformDispatcher;
    platform.textScaleFactorTestValue = 2;
    addTearDown(platform.clearTextScaleFactorTestValue);
    const title = '持续检查移动视口下的会话列表与会话操作';
    final node = _Node(_catalog(sessions: [_session('a', title)]));
    await _show(tester, node);
    await _navigationAction(tester, 'Alpha · $title：会话操作');
    await _pickPanelAction(tester, '永久删除会话');
    expect(find.text('会话 · $title'), findsOneWidget);
    expect(
      find.widgetWithText(FilledButton, '永久删除').hitTestable(),
      findsOneWidget,
    );
    await tester.tap(find.text('取消').hitTestable());
    await tester.pumpAndSettle();
    expect(find.byType(AlertDialog), findsNothing);
    expect(node.deletions, isEmpty);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'sidebar deletion requires confirmation and the same idle session scope',
    (tester) async {
      _setViewport(tester, const Size(720, 1000));
      final node = _Node(_catalog(sessions: [_session('a', 'Task')]))
        ..actions = {};
      await _show(tester, node);
      Future<void> open(String project) =>
          _navigationAction(tester, '$project · Task：会话操作');
      await open('Alpha');
      await _pickPanelAction(tester, '永久删除会话');
      expect(find.text('永久删除会话？'), findsOneWidget);
      expect(find.text('节点 · workstation.example:13031'), findsOneWidget);
      expect(find.text('项目 · Alpha'), findsOneWidget);
      expect(find.text('会话 · Task'), findsOneWidget);
      expect(find.textContaining('所有设备都将无法访问。此操作无法撤销'), findsOneWidget);
      await tester.tap(find.text('取消'));
      await tester.pumpAndSettle();
      expect(node.deletions, isEmpty);
      await open('Alpha');
      await _pickPanelAction(tester, '永久删除会话');
      node.data = _catalog(
        sessions: [
          _session(
            'a',
            'Task',
            project: 'beta',
            latestSettlement: {'pendingResume': true},
          ),
        ],
      );
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, '永久删除'));
      await tester.pumpAndSettle();
      expect(node.deletions, isEmpty);
      await open('Beta');
      expect(_menuEnabled(tester, '永久删除会话'), isFalse);
      expect(_menuEnabled(tester, '打开会话以恢复运行'), isTrue);
      expect(find.text('停止运行'), findsNothing);
      await _pickPanelAction(tester, '查看会话状态');
      expect(find.text('待恢复'), findsOneWidget);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      node.data = _catalog(
        sessions: [_session('a', 'Task', project: 'beta', status: 'ready')],
      );
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      await open('Beta');
      await _pickPanelAction(tester, '永久删除会话');
      await tester.tap(find.widgetWithText(FilledButton, '永久删除'));
      await tester.pumpAndSettle();
      expect(node.deletions, isEmpty);
      expect(find.text('节点不支持此操作。'), findsOneWidget);
      node.actions = {'session_organization'};
      await open('Beta');
      await _pickPanelAction(tester, '永久删除会话');
      await tester.tap(find.widgetWithText(FilledButton, '永久删除'));
      await tester.pumpAndSettle();
      expect(node.deletions, [('a', 'beta')]);
      expect(find.text('Task'), findsNothing);
    },
  );

  testWidgets(
    'sidebar stop checks fresh scope and command, approval uses pending dialogs',
    (tester) async {
      _setViewport(tester, const Size(720, 1000));
      final task = _session('a', 'Task', activity: 'awaitingApproval');
      final node = _Node(_catalog(sessions: [task]))
        ..dialogs = [
          {
            'requestId': 'q',
            'ui': {
              'method': 'confirm',
              'title': 'Decision',
              'message': 'Allow change?',
            },
          },
        ];
      await _show(tester, node);
      Future<void> pick(String action) async {
        await _navigationAction(tester, 'Alpha · Task：会话操作');
        await _pickPanelAction(tester, action);
      }

      await pick('查看审批');
      expect(find.text('Allow change?'), findsOneWidget);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      await pick('停止运行');
      expect(node.aborts, isEmpty);
      node.commands = {'abort'};
      node.freshSession = _session(
        'a',
        'Task',
        project: 'beta',
        status: 'running',
      );
      await pick('停止运行');
      expect(node.aborts, isEmpty);
      node.freshSession = _session('a', 'Task', status: 'stopping');
      await pick('停止运行');
      expect(node.aborts, isEmpty);
      node.freshSession = task;
      await pick('停止运行');
      expect(node.aborts, ['a']);
    },
  );

  testWidgets(
    'sidebar capability timeout releases the action and allows a retry',
    (tester) async {
      final node = _Node(_catalog(sessions: [_session('a', 'Task')]))
        ..capabilityGate = Completer<Set<String>>();
      await _show(tester, node);
      const menu = 'Alpha · Task：会话操作';
      await _navigationAction(tester, menu);
      expect(node.capabilityReads, 0);
      await tester.tap(find.text('置顶').hitTestable());
      await tester.pump();
      await tester.pump(const Duration(seconds: 11));
      await tester.pumpAndSettle();
      expect(find.text('节点响应超时。'), findsOneWidget);
      expect(node.preferences, isEmpty);
      node.capabilityGate!.complete({'session_metadata'});
      node.capabilityGate = null;
      node.actions = {};
      await _sessionAction(tester, menu, '置顶');
      expect(node.preferences, isEmpty);
      node.actions = {'session_metadata'};
      await _sessionAction(tester, menu, '置顶');
      expect(node.preferences, [(id: 'a', pinned: true, archived: null)]);
    },
  );

  testWidgets('034 archive updates only the chosen session and hides its row', (
    tester,
  ) async {
    final node = _Node(
      _catalog(sessions: [_session('a', 'Review'), _session('b', 'Wrap up')]),
    );
    await _show(tester, node);

    await _sessionAction(tester, 'Alpha · Review：会话操作', '归档会话（所有设备）');
    expect(node.preferences, [(id: 'a', pinned: null, archived: true)]);
    expect(find.text('Review'), findsNothing);
    expect(find.text('Wrap up'), findsOneWidget);
  });

  testWidgets(
    '035 restoring an archived session returns it to the default list',
    (tester) async {
      final node = _Node(
        _catalog(sessions: [_session('a', 'Old work', archived: true)]),
      );
      await _show(tester, node);
      await _selectProject(tester, '包含隐藏项目和归档会话');

      await _sessionAction(tester, 'Alpha · Old work：会话操作', '恢复会话（所有设备）');
      expect(node.preferences, [(id: 'a', pinned: null, archived: false)]);
      await _selectProject(tester, '包含隐藏项目和归档会话');
      expect(find.text('Old work'), findsOneWidget);
      expect(_statusIcon('已归档'), findsNothing);
    },
  );

  testWidgets('sidebar reorders sessions replaced in the same catalog list', (
    tester,
  ) async {
    final sessions = [
      _session('a', 'Alpha old', updated: 1),
      _session('b', 'Alpha recent', updated: 5),
    ];
    await _show(tester, _Node(_catalog(sessions: sessions)));
    expect(find.text('Alpha old'), findsOneWidget);
    sessions[0] = _session('a', 'Alpha updated', updated: 8);
    await _search(tester, 'alpha');
    expect(find.text('Alpha old'), findsNothing);
    expect(
      tester.getTopLeft(find.text('Alpha updated')).dy,
      lessThan(tester.getTopLeft(find.text('Alpha recent')).dy),
    );
  });

  testWidgets('036 pinned section precedes recents sorted newest first', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    try {
      await _show(
        tester,
        _Node(
          _catalog(
            sessions: [
              _session('a', 'Older', updated: 1),
              _session('b', 'Pinned work', pinned: true),
              _session('c', 'Newer', updated: 5),
            ],
          ),
        ),
      );

      final order = ['最近会话', '置顶', 'Pinned work', 'Newer', 'Older'];
      final positions = [
        for (final title in order) tester.getTopLeft(find.text(title)).dy,
      ];
      expect(positions, orderedEquals([...positions]..sort()));
      expect(find.bySemanticsLabel('已置顶'), findsOneWidget);
    } finally {
      semantics.dispose();
    }
  });

  testWidgets('recent sessions use last send time and show explicit issues', (
    tester,
  ) async {
    _setViewport(tester, const Size(800, 900));
    await _show(
      tester,
      _Node(
        _catalog(
          sessions: [
            _session(
              'pin-active',
              'Older pin',
              pinned: true,
              status: 'running',
            ),
            _session('pin-new', 'Newer pin', pinned: true, updated: 20),
            _session(
              'resume',
              'Resume',
              updated: 10,
              sent: 10,
              pendingResume: true,
            ),
            _session(
              'failed',
              'Interrupted',
              updated: 9,
              error: 'Connection lost',
            ),
            _session('offline', 'Offline', updated: 8, status: 'offline'),
            _session(
              'running',
              'Running',
              updated: 100,
              sent: 7,
              status: 'running',
            ),
            _session(
              'waiting',
              'Waiting',
              activity: 'awaitingApproval',
              latestSettlement: const {
                'outcome': 'failed',
                'pendingResume': true,
              },
              error: 'Previous failure',
            ),
          ],
        ),
      ),
    );

    final positions = [
      for (final title in [
        'Newer pin',
        'Older pin',
        'Resume',
        'Interrupted',
        'Offline',
        'Running',
        'Waiting',
      ])
        tester.getTopLeft(find.text(title)).dy,
    ];
    expect(positions, orderedEquals([...positions]..sort()));
    expect(_statusIcon('等待回答'), findsOneWidget);
    expect(_statusIcon('待恢复'), findsOneWidget);
    expect(_statusIcon('已中断'), findsOneWidget);
    expect(_statusIcon('离线'), findsOneWidget);
  });

  testWidgets(
    'task alerts stay above a focused composer and leave send tappable',
    (tester) async {
      _setViewport(tester, const Size(390, 720));
      tester.view.padding = const FakeViewPadding(top: 36);
      tester.view.viewPadding = tester.view.padding;
      addTearDown(tester.view.resetPadding);
      addTearDown(tester.view.resetViewPadding);
      addTearDown(tester.view.resetViewInsets);
      final current = _session('current', 'Current work');
      final node = _Node(
        _catalog(
          sessions: [
            current,
            _session('other', 'Other work', status: 'running', seq: 1),
          ],
        ),
      )..commands = {'prompt'};
      await _show(tester, node);
      await tester.tap(find.text('Current work'));
      await tester.pumpAndSettle();
      final input = find.byType(TextField);
      await tester.enterText(input, '保留草稿');
      tester.view.viewInsets = const FakeViewPadding(bottom: 320);
      await tester.pumpAndSettle();
      final before = tester.getRect(input);
      node.data = _catalog(
        sessions: [
          current,
          _session(
            'other',
            'Other work',
            seq: 2,
            latestSettlement: const {'outcome': 'completed', 'seq': 2},
          ),
        ],
      );
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      final notice = find.byType(WorkNotice);
      final message = find.text('会话已完成 · Other work');
      expect(tester.getRect(message).top, greaterThanOrEqualTo(36));
      expect(tester.getRect(notice).bottom, lessThan(before.top));
      expect(tester.getRect(input), before);
      expect(input.hitTestable(), findsOneWidget);
      expect(find.byTooltip('发送消息').hitTestable(), findsOneWidget);
      expect(tester.widget<TextField>(input).focusNode!.hasFocus, isTrue);
      await tester.tap(find.byTooltip('关闭通知'));
      await tester.pumpAndSettle();
      expect(notice, findsNothing);
      expect(tester.widget<TextField>(input).focusNode!.hasFocus, isTrue);
      expect(find.text('保留草稿'), findsOneWidget);
    },
  );

  testWidgets('foreground settlements notify once and open the other session', (
    tester,
  ) async {
    final current = _session('current', 'Current work');
    final active = _session(
      'active',
      'Background work',
      status: 'running',
      seq: 3,
    );
    final old = _session('old', 'Old work', seq: 10);
    final previous = _session(
      'previous',
      'Earlier work',
      seq: 12,
      latestSettlement: const {'outcome': 'failed', 'seq': 12},
    );
    final node = _Node(_catalog(sessions: [current, active, old, previous]));
    await _show(tester, node);
    expect(find.byType(WorkNotice), findsNothing);
    await tester.tap(find.text('Current work'));
    await tester.pumpAndSettle();

    final delayed = _session(
      'old',
      'Old work',
      seq: 11,
      latestSettlement: const {'outcome': 'failed', 'seq': 9},
    );
    final completed = _session(
      'active',
      'Background work',
      seq: 4,
      latestSettlement: const {'outcome': 'completed', 'seq': 4},
    );
    node.data = _catalog(sessions: [current, completed, delayed, previous]);
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    expect(find.text('会话已完成 · Background work'), findsOneWidget);
    expect(node.openedSessions, ['current']);
    node.snapshotCursor = 4;
    await tester.tap(find.text('打开会话'));
    await tester.pumpAndSettle();
    expect(node.openedSessions, ['current', 'active']);
    expect(find.text('Background work'), findsOneWidget);

    final failed = _session(
      'current',
      'Current work',
      seq: 1,
      latestSettlement: const {'outcome': 'failed', 'runId': 'failed-run'},
    );
    node.data = _catalog(sessions: [failed, completed, delayed, previous]);
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    expect(find.text('会话执行失败 · Current work'), findsOneWidget);
    final sameFailure = _session(
      'current',
      'Current work',
      seq: 2,
      latestSettlement: failed.latestSettlement,
    );
    node.data = _catalog(sessions: [sameFailure, completed, delayed, previous]);
    await tester.pump(const Duration(seconds: 13));
    await tester.pumpAndSettle();
    expect(find.byType(WorkNotice), findsNothing);

    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    node.data = _catalog(
      sessions: [
        _session(
          'current',
          'Current work',
          seq: 3,
          latestSettlement: const {'outcome': 'completed', 'seq': 3},
        ),
        completed,
        delayed,
        previous,
      ],
    );
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(find.byType(WorkNotice), findsNothing);
  });

  testWidgets('session rows show location, local time, and the last preview', (
    tester,
  ) async {
    final now = DateTime.now();
    final today = DateTime(now.year, now.month, now.day, 11, 42);
    final yesterday = DateTime(now.year, now.month, now.day - 1, 10, 18);
    final node =
        _Node(
            _catalog(
              sessions: [
                _session('a', 'Release', updated: today.millisecondsSinceEpoch),
                _session(
                  'b',
                  'Review',
                  updated: yesterday.millisecondsSinceEpoch,
                ),
              ],
            ),
          )
          ..messages = const [
            {'role': 'user', 'content': '整理发布说明\n更多内容'},
          ];
    await _show(tester, node);
    expect(find.text('11:42'), findsOneWidget);
    expect(find.text('昨天'), findsOneWidget);
    await tester.tap(find.text('Release'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('返回'));
    await tester.pumpAndSettle();
    final release = find.byKey(const ValueKey('a'));
    final title = find.descendant(of: release, matching: find.text('Release'));
    for (final label in ['Alpha', node.origin.authority]) {
      final metadata = find.descendant(of: release, matching: find.text(label));
      final text = tester.widget<Text>(metadata);
      expect(text.maxLines, 1);
      expect(
        text.style!.fontSize,
        lessThan(tester.widget<Text>(title).style!.fontSize!),
      );
      expect(
        tester.getTopLeft(metadata).dy,
        greaterThan(tester.getTopLeft(title).dy),
      );
    }
    expect(
      find.descendant(of: release, matching: find.text('整理发布说明')),
      findsOneWidget,
    );
    final row = find
        .ancestor(of: release, matching: find.byType(Semantics))
        .first;
    expect(tester.widget<Semantics>(row).properties.selected, isTrue);
  });

  testWidgets('037 pin and unpin move a session between sections', (
    tester,
  ) async {
    final node = _Node(_catalog(sessions: [_session('a', 'Focus work')]));
    await _show(tester, node);

    await _sessionAction(tester, 'Alpha · Focus work：会话操作', '置顶');
    expect(find.text('置顶'), findsOneWidget);
    expect(find.text('最近会话'), findsOneWidget);
    await _sessionAction(tester, 'Alpha · Focus work：会话操作', '取消置顶');
    expect(find.text('最近会话'), findsOneWidget);
    expect(node.preferences, [
      (id: 'a', pinned: true, archived: null),
      (id: 'a', pinned: false, archived: null),
    ]);
  });

  testWidgets('038 menu names disambiguate duplicate titles for rename', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    try {
      final node = _Node(
        _catalog(
          sessions: [
            _session('a', 'Daily'),
            _session('b', 'Daily', project: 'beta'),
          ],
        ),
      );
      await _show(tester, node);
      const betaMenu = 'Beta · Daily：会话操作';
      expect(find.byTooltip('Alpha · Daily：会话操作'), findsOneWidget);
      expect(
        find.semantics.byPredicate((node) => node.tooltip == betaMenu),
        findsOne,
      );

      await _sessionAction(tester, betaMenu, '重命名');
      final input = find.widgetWithText(TextField, '会话名称');
      expect(tester.widget<TextField>(input).controller!.text, 'Daily');
      await tester.enterText(input, '  Beta daily  ');
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(node.renames, [('b', 'Beta daily')]);
      expect(find.text('Daily'), findsOneWidget);
      expect(find.text('Beta daily'), findsOneWidget);
    } finally {
      semantics.dispose();
    }
  });

  testWidgets(
    'add existing computer folder after navigating and confirming its alias',
    (tester) async {
      final node = _Node(const WorkspaceCatalog(projects: [], sessions: []));
      await _show(tester, node);
      await _navigationAction(tester, '添加项目');
      await tester.tap(find.text('添加已有目录'));
      await tester.pumpAndSettle();
      expect(node.folderReads, ['']);
      await tester.tap(find.text('上一级'));
      await tester.pumpAndSettle();
      expect(node.folderReads.last, '/work');
      await tester.tap(find.text('中文 #1'));
      await tester.pumpAndSettle();
      expect(node.folderReads.last, '/work/中文 #1');
      expect(find.text('没有子目录'), findsOneWidget);
      await tester.tap(find.text('使用此目录'));
      await tester.pumpAndSettle();
      expect(node.registered, isEmpty);
      final input = find.widgetWithText(TextField, '项目名称');
      expect(tester.widget<TextField>(input).controller!.text, '中文 #1');
      expect(find.text('/work/中文 #1'), findsOneWidget);
      await tester.enterText(input, '  Alias  ');
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(node.registered, [('Alias', '/work/中文 #1')]);
      expect(node.createdProjects, isEmpty);
      expect(find.byTooltip('筛选会话'), findsOneWidget);
      expect(find.byKey(const ValueKey('project-remote')), findsOneWidget);
    },
  );

  testWidgets(
    'folder picker prevents stale selection, recovers from errors and supports Windows paths',
    (tester) async {
      final node = _Node(_catalog());
      await _show(tester, node);
      await _navigationAction(tester, '添加项目');
      await tester.tap(find.text('添加已有目录'));
      await tester.pumpAndSettle();
      final input = find.widgetWithText(TextField, '电脑上的目录路径');
      final use = find.widgetWithText(FilledButton, '使用此目录');
      await tester.enterText(input, '/missing');
      await tester.pump();
      expect(tester.widget<FilledButton>(use).onPressed, isNull);
      await _navigationAction(tester, '前往目录');
      expect(find.textContaining('无法读取此目录'), findsOneWidget);
      expect(tester.widget<FilledButton>(use).onPressed, isNull);
      await tester.tap(find.text('重试'));
      await tester.pumpAndSettle();
      expect(node.folderReads, ['', '/missing', '/missing']);
      await tester.enterText(input, r'\\?\D:\work');
      await _navigationAction(tester, '前往目录');
      await tester.tap(find.text('上一级'));
      await tester.pumpAndSettle();
      expect(node.folderReads.last, r'\\?\D:\');
      await tester.tap(find.text('默认目录'));
      await tester.pumpAndSettle();
      expect(node.folderReads.last, '');
      await tester.tap(find.text('取消'));
      await tester.pumpAndSettle();
      expect(node.registered, isEmpty);
      expect(node.createdProjects, isEmpty);
    },
  );

  testWidgets('dismissing a pending directory read cannot register a project', (
    tester,
  ) async {
    final gate = Completer<ProjectFolders>();
    final node = _Node(_catalog())..folderGate = gate;
    await _show(tester, node);
    await _navigationAction(tester, '添加项目');
    await tester.tap(find.text('添加已有目录'));
    await tester.pumpAndSettle();
    expect(find.text('正在读取电脑目录…'), findsOneWidget);
    await tester.tap(find.text('取消'));
    await tester.pumpAndSettle();
    gate.complete((path: '/work', folders: <ProjectFolder>[], canCreate: null));
    await tester.pumpAndSettle();
    expect(node.registered, isEmpty);
    expect(find.text('使用此目录'), findsNothing);
  });

  testWidgets(
    'phone drawer adds a computer folder without clearing the welcome draft',
    (tester) async {
      _setViewport(tester, const Size(360, 700));
      final node = _Node(const WorkspaceCatalog(projects: [], sessions: []));
      final draft = TextEditingController(text: '保留草稿');
      addTearDown(draft.dispose);
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            welcomeDraft: draft,
            disconnect: (_) => fail('Unexpected disconnect'),
            authorizationLost: () => fail('Unexpected authorization loss'),
          ),
        ),
      );
      await tester.pumpAndSettle();
      await _openDrawer(tester);
      await _navigationAction(tester, '添加项目');
      await _pickPanelAction(tester, '添加已有目录');
      await tester.enterText(
        find.widgetWithText(TextField, '电脑上的目录路径'),
        '/work/app',
      );
      await tester.testTextInput.receiveAction(TextInputAction.go);
      await tester.pumpAndSettle();
      await tester.tap(find.text('使用此目录'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(node.registered, [('app', '/work/app')]);
      expect(draft.text, '保留草稿');
      expect(find.text('已选择项目「app」'), findsOneWidget);
      await _navigationAction(tester, '关闭通知');
      await _openDrawer(tester);
      expect(_drawerText('app'), findsWidgets);
    },
  );

  testWidgets(
    'folder authorization loss closes the picker without registering',
    (tester) async {
      final gate = Completer<ProjectFolders>();
      final node = _Node(_catalog())..folderGate = gate;
      var lost = 0;
      await _mount(tester, node, authorizationLost: () => lost++);
      await tester.pumpAndSettle();
      await _navigationAction(tester, '添加项目');
      await _pickPanelAction(tester, '添加已有目录');
      gate.completeError(const NodeException('Sign-in expired.', status: 401));
      await tester.pumpAndSettle();
      expect(lost, 1);
      expect(node.registered, isEmpty);
      expect(find.text('使用此目录'), findsNothing);
    },
  );

  testWidgets(
    'creation previews the actual path, remembers the parent only on success and isolates nodes',
    (tester) async {
      final node = _Node(_catalog());
      await _show(tester, node);
      await _navigationAction(tester, '添加项目');
      await _pickPanelAction(tester, '新建项目');
      await tester.tap(find.text('上一级'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('选择此位置'));
      await tester.pumpAndSettle();
      final input = find.widgetWithText(TextField, '项目名称');
      await tester.enterText(input, '../escape');
      await tester.pump();
      expect(
        tester
            .widget<FilledButton>(find.widgetWithText(FilledButton, '保存'))
            .onPressed,
        isNull,
      );
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(node.createdParents, isEmpty);
      await tester.enterText(input, '  中文 #2  ');
      await tester.pump();
      expect(find.text('/work/中文 #2'), findsOneWidget);
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(node.createdParents, ['/work']);
      expect(node.createdProjects, ['中文 #2']);
      for (final id in ['other', node.nodeId]) {
        await tester.pumpWidget(const SizedBox.shrink());
        final next = _Node(_catalog(), nodeId: id);
        await _show(tester, next);
        await _navigationAction(tester, '添加项目');
        await _pickPanelAction(tester, '添加已有目录');
        expect(next.folderReads, [id == 'other' ? '' : '/work']);
      }
    },
  );

  testWidgets(
    'adding an existing folder remembers its parent and cancelled creation keeps it',
    (tester) async {
      final node = _Node(_catalog());
      await _show(tester, node);
      await _navigationAction(tester, '添加项目');
      await _pickPanelAction(tester, '添加已有目录');
      await tester.tap(find.text('使用此目录'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      await _navigationAction(tester, '关闭通知');
      await _navigationAction(tester, '添加项目');
      await _pickPanelAction(tester, '新建项目');
      expect(node.folderReads.last, '/work');
      await tester.enterText(
        find.widgetWithText(TextField, '电脑上的目录路径'),
        r'\\?\D:\',
      );
      await _navigationAction(tester, '前往目录');
      await tester.tap(find.text('选择此位置'));
      await tester.pumpAndSettle();
      await tester.enterText(find.widgetWithText(TextField, '项目名称'), 'Example');
      await tester.pump();
      expect(find.text(r'\\?\D:\Example'), findsOneWidget);
      await tester.tap(find.text('取消'));
      await tester.pumpAndSettle();
      await _navigationAction(tester, '添加项目');
      await _pickPanelAction(tester, '新建项目');
      expect(node.folderReads.last, '/work');
      expect(node.createdProjects, isEmpty);
    },
  );

  testWidgets(
    'unsupported and forbidden parents never submit a default project',
    (tester) async {
      _setViewport(tester, const Size(360, 700));
      final node = _Node(_catalog())..canCreate = null;
      await _show(tester, node);
      await _openDrawer(tester);
      await tester.tap(
        find.descendant(of: _drawer, matching: find.byTooltip('添加项目')),
      );
      await tester.pumpAndSettle();
      await _pickPanelAction(tester, '新建项目');
      final choose = find.widgetWithText(FilledButton, '选择此位置');
      expect(find.textContaining('请更新电脑端'), findsOneWidget);
      expect(tester.widget<FilledButton>(choose).onPressed, isNull);
      node.canCreate = false;
      await tester.tap(find.text('上一级'));
      await tester.pumpAndSettle();
      expect(find.textContaining('电脑未允许'), findsOneWidget);
      expect(tester.widget<FilledButton>(choose).onPressed, isNull);
      expect(node.createdParents, isEmpty);
    },
  );

  testWidgets(
    '039 creating a project keeps other projects and sessions visible',
    (tester) async {
      final node = _Node(_catalog(sessions: [_session('a', 'Existing work')]));
      await _show(tester, node);

      await _beginProject(tester, '  Gamma  ');
      await tester.pumpAndSettle();
      expect(node.createdProjects, ['Gamma']);
      expect(find.byTooltip('筛选会话'), findsOneWidget);
      expect(find.text('Existing work'), findsOneWidget);
      for (final id in ['alpha', 'beta', 'gamma']) {
        expect(find.byKey(ValueKey('project-$id')), findsOneWidget);
      }
      expect(find.text('此目录暂无会话。'), findsOneWidget);
      expect(node.catalogCalls, 2);
    },
  );

  testWidgets(
    '040 project picker paths disambiguate new-session destinations',
    (tester) async {
      final node = _Node(
        const WorkspaceCatalog(
          projects: [
            WorkProject(id: 'one', name: 'Shared', path: '/work/first'),
            WorkProject(id: 'two', name: 'Shared', path: '/work/second'),
          ],
          sessions: [],
        ),
      );
      await _show(tester, node);

      await tester.tap(find.text('新建会话'));
      await tester.pumpAndSettle();
      expect(find.text('选择会话所属项目'), findsOneWidget);
      expect(node.sessionProjects, isEmpty);
      await tester.tap(find.text('/work/second'));
      await tester.pumpAndSettle();
      expect(node.sessionProjects, ['two']);
      expect(node.openedSessions, ['new']);
      expect(find.byType(ConversationScreen), findsOneWidget);
      await tester.tap(find.byTooltip('返回'));
      await tester.pumpAndSettle();
      expect(find.text('New conversation'), findsOneWidget);
    },
  );

  testWidgets(
    'switching A to B and back retains the live and settled footer clock',
    (t) async {
      final node = _TimingNode(
        _catalog(
          sessions: [_session('a', 'First work'), _session('b', 'Second work')],
        ),
      );
      await _show(t, node);
      await t.tap(find.text('First work'));
      await t.pumpAndSettle();
      Future<void> switchTo(String id) async {
        await t.tap(find.byTooltip('切换会话'));
        await t.pumpAndSettle();
        await t.tap(find.byKey(ValueKey('switch-$id')));
        await t.pumpAndSettle();
      }

      Finder clock(String prefix) => find.byWidgetPredicate(
        (w) => w is Tooltip && w.message?.startsWith(prefix) == true,
      );
      node.emit('agent_start', 1, {'runId': 'first'});
      await t.pumpAndSettle();
      expect(clock('本轮耗时（本机观测）'), findsOneWidget);
      node.aStatus = 'running';
      node.seq = 1;
      await switchTo('b');
      expect(clock('暂无本轮计时记录'), findsOneWidget);
      await switchTo('a');
      expect(clock('本轮耗时（本机观测）'), findsOneWidget);
      node.emit('message_end', 2, {'message': _TimingNode.answer});
      node.emit('agent_settled', 3, {'runId': 'first', 'outcome': 'completed'});
      await t.pumpAndSettle();
      final finished = clock('最近一轮耗时（本机观测）');
      expect(finished, findsOneWidget);
      final local = t.widget<Tooltip>(finished).message!;
      node.aStatus = 'idle';
      node.seq = 3;
      await switchTo('b');
      expect(clock('暂无本轮计时记录'), findsOneWidget);
      await switchTo('a');
      expect(find.byTooltip(local), findsOneWidget);
      await switchTo('b');
      node.recorded = const Duration(seconds: 73);
      await switchTo('a');
      expect(find.byTooltip('最近一轮耗时（节点记录） · 1:13'), findsOneWidget);
      final reads = node.reads;
      await switchTo('b');
      await switchTo('a');
      expect(find.byTooltip('最近一轮耗时（节点记录） · 1:13'), findsOneWidget);
      expect(node.reads, reads);
    },
  );

  testWidgets(
    'switching conversations keeps the list state and marks the current session',
    (tester) async {
      final semantics = tester.ensureSemantics();
      try {
        final node = _Node(
          _catalog(
            sessions: [
              _session('a', 'First work'),
              _session(
                'b',
                'Second work',
                project: 'beta',
                status: 'awaiting_input',
              ),
            ],
          ),
        );
        await _show(tester, node);
        await tester.tap(find.text('First work'));
        await tester.pumpAndSettle();
        expect(node.openedSessions, ['a']);
        node.emit('agent_start', 1);
        await tester.pumpAndSettle();

        await tester.tap(find.byTooltip('切换会话'));
        await tester.pumpAndSettle();
        expect(find.byType(WorkPanel), findsOneWidget);
        final first = find.byKey(const ValueKey('switch-a'));
        expect(
          find.descendant(of: first, matching: find.byType(WorkRunningDot)),
          findsOneWidget,
        );
        expect(
          find.descendant(
            of: first,
            matching: find.byIcon(LucideIcons300.check),
          ),
          findsOneWidget,
        );
        final second = find.byKey(const ValueKey('switch-b'));
        expect(second, findsOneWidget);
        expect(find.widgetWithText(TextButton, 'Second work'), findsOneWidget);
        for (final (row, project) in [(first, 'Alpha'), (second, 'Beta')]) {
          for (final label in [project, node.origin.authority]) {
            final metadata = find.descendant(
              of: row,
              matching: find.text(label),
            );
            expect(tester.widget<Text>(metadata).maxLines, 1);
          }
        }
        expect(
          tester.getSemantics(
            find.descendant(
              of: find.byType(WorkPanel),
              matching: find.bySemanticsLabel(RegExp('First work')),
            ),
          ),
          isSemantics(hasSelectedState: true, isSelected: true),
        );

        final panelSearch = find.descendant(
          of: find.byType(WorkPanel),
          matching: find.byType(TextField),
        );
        addTearDown(tester.view.resetViewInsets);
        await tester.enterText(panelSearch, '无匹配');
        tester.view.viewInsets = const FakeViewPadding(bottom: 280);
        await tester.pumpAndSettle();
        expect(find.text('没有符合条件的会话。'), findsOneWidget);
        await tester.enterText(panelSearch, '  seConD ');
        await tester.pumpAndSettle();
        expect(second.hitTestable(), findsOneWidget);
        await tester.enterText(panelSearch, 'second workx');
        await tester.pumpAndSettle();
        expect(second, findsNothing);
        await tester.enterText(panelSearch, ' second work ');
        await tester.pumpAndSettle();
        expect(second, findsOneWidget);
        await tester.enterText(panelSearch, '');
        await tester.pumpAndSettle();
        expect(first, findsOneWidget);
        expect(second, findsOneWidget);
        await tester.enterText(panelSearch, 'betA');
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('switch-a')), findsNothing);
        expect(_statusIcon('等待回答'), findsOneWidget);
        expect(
          tester.getBottomRight(second).dy,
          lessThanOrEqualTo(
            (tester.view.physicalSize.height - 280) /
                tester.view.devicePixelRatio,
          ),
        );

        await tester.tap(second);
        tester.view.resetViewInsets();
        await tester.pumpAndSettle();
        expect(find.byType(WorkPanel), findsNothing);
        expect(node.openedSessions, ['a', 'b']);
        expect(find.text('Second work'), findsOneWidget);
        expect(find.text('First work'), findsNothing);
      } finally {
        semantics.dispose();
      }
    },
  );

  testWidgets(
    'tablet keeps session navigation beside the active conversation',
    (tester) async {
      _setViewport(tester, const Size(744, 1133));
      addTearDown(tester.view.resetViewInsets);
      final draft = TextEditingController();
      addTearDown(draft.dispose);
      final node = _Node(
        _catalog(
          sessions: [_session('a', 'First work'), _session('b', 'Second work')],
        ),
      )..commands = {'prompt'};
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkspaceScreen(
            node: node,
            welcomeDraft: draft,
            disconnect: (_) => fail('Unexpected disconnect'),
            authorizationLost: () => fail('Unexpected authorization loss'),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final sidebar = find.byKey(const ValueKey('session-sidebar'));
      final first = find.descendant(
        of: sidebar,
        matching: find.text('First work'),
      );
      final second = find.descendant(
        of: sidebar,
        matching: find.text('Second work'),
      );
      final conversation = find.byType(ConversationScreen);
      final composer = find.descendant(
        of: conversation,
        matching: find.byWidgetPredicate(
          (widget) =>
              widget is TextField && widget.decoration?.hintText == '输入消息',
        ),
      );
      expect(first.hitTestable(), findsOneWidget);
      await tester.tap(first);
      await tester.pumpAndSettle();
      expect(second.hitTestable(), findsOneWidget);
      expect(
        tester.getRect(composer).left,
        greaterThan(tester.getRect(sidebar).right),
      );
      expect(find.byTooltip('打开会话侧栏'), findsNothing);
      await tester.enterText(composer, '保留平板草稿');

      await tester.tap(second);
      await tester.pumpAndSettle();
      await tester.tap(first);
      await tester.pumpAndSettle();
      expect(find.text('保留平板草稿'), findsOneWidget);

      tester.view.physicalSize = const Size(1133, 744);
      tester.view.viewInsets = const FakeViewPadding(bottom: 320);
      await tester.pumpAndSettle();
      expect(sidebar, findsOneWidget);
      final send = find.byTooltip('发送消息');
      expect(send.hitTestable(), findsOneWidget);
      expect(tester.getRect(send).bottom, lessThanOrEqualTo(424));
      expect(find.text('保留平板草稿'), findsOneWidget);
      expect(node.openedSessions, ['a', 'b', 'a']);

      tester.view.resetViewInsets();
      await tester.tap(find.byTooltip('全屏阅读'));
      await tester.pumpAndSettle();
      expect(sidebar, findsNothing);
      expect(composer, findsNothing);
      await tester.tap(find.byTooltip('退出全屏阅读'));
      await tester.pumpAndSettle();
      expect(sidebar, findsOneWidget);
      expect(find.text('保留平板草稿'), findsOneWidget);

      tester.view.physicalSize = const Size(520, 744);
      await tester.pumpAndSettle();
      expect(sidebar, findsNothing);
      await _openDrawer(tester);
      expect(_drawerText('Second work'), findsOneWidget);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(find.text('保留平板草稿'), findsOneWidget);
      expect(node.openedSessions, ['a', 'b', 'a']);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('workspace drawer groups and searches the session catalog', (
    tester,
  ) async {
    final node = _Node(
      _catalog(
        sessions: [
          _session('older', 'Older work', updated: 1),
          _session(
            'archived',
            'Archived work',
            project: 'beta',
            archived: true,
          ),
          _session('pinned', 'Pinned work', pinned: true),
          _session('newer', 'Newer work', updated: 2, status: 'starting'),
          _session(
            'review',
            'Needs review',
            status: 'running',
            activity: 'awaitingApproval',
          ),
        ],
      ),
    );
    await _show(tester, node);
    await _openDrawer(tester);

    final labels = ['最近会话', '置顶', 'Pinned work', 'Newer work', 'Older work'];
    final offsets = [
      for (final label in labels) tester.getTopLeft(_drawerText(label)).dy,
    ];
    expect(offsets, orderedEquals([...offsets]..sort()));
    final pinned = find.descendant(
      of: _drawer,
      matching: find.byKey(const ValueKey('pinned')),
    );
    for (final label in ['Alpha', node.origin.authority]) {
      expect(
        find.descendant(of: pinned, matching: find.text(label)),
        findsOneWidget,
      );
    }
    expect(
      find.descendant(of: _drawer, matching: _statusIcon('启动中')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: _drawer, matching: _statusIcon('等待回答')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: _drawer, matching: _statusIcon('已归档')),
      findsNothing,
    );
    await _selectProject(tester, '包含隐藏项目和归档会话');

    final search = find.descendant(
      of: _drawer,
      matching: find.byType(TextField),
    );
    await tester.enterText(search, '  BeTA ');
    await tester.pumpAndSettle();
    expect(_drawerText('Pinned work'), findsNothing);
    expect(_drawerText('Archived work').hitTestable(), findsOneWidget);
    expect(
      find.descendant(of: _drawer, matching: _statusIcon('已归档')),
      findsOneWidget,
    );
    await tester.tap(_drawerText('Archived work'));
    await tester.pumpAndSettle();
    expect(_drawer, findsNothing);
    expect(node.openedSessions, ['archived']);
    expect(find.byType(ConversationScreen), findsOneWidget);
  });

  testWidgets('conversation drawer preserves the workspace and system back', (
    tester,
  ) async {
    final node = _Node(
      _catalog(
        sessions: [
          _session('a', 'First work'),
          _session('b', 'Second work', project: 'beta'),
        ],
      ),
    )..commands = {'prompt'};
    await _show(tester, node);
    await _selectProject(tester, 'Alpha');
    await tester.tap(find.text('First work'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), '保留这条草稿');
    await tester.tap(find.byTooltip('全屏阅读'));
    await tester.pumpAndSettle();
    expect(find.byType(TextField), findsNothing);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(find.byType(ConversationScreen), findsOneWidget);
    expect(find.text('保留这条草稿'), findsOneWidget);
    await _openDrawer(tester);

    expect(
      find.descendant(of: _drawer, matching: _statusIcon('有草稿')),
      findsOneWidget,
    );
    expect(
      tester.getSemantics(
        find.descendant(
          of: _drawer,
          matching: find.bySemanticsLabel(RegExp('First work')),
        ),
      ),
      isSemantics(hasSelectedState: true, isSelected: true),
    );
    expect(_drawerText('Second work'), findsNothing);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(_drawer, findsNothing);
    expect(find.text('保留这条草稿'), findsOneWidget);
    expect(find.byType(ConversationScreen), findsOneWidget);

    await _openDrawer(tester);
    await tester.tap(_drawerText('设置'));
    await tester.pumpAndSettle();
    expect(_drawer, findsNothing);
    expect(find.widgetWithText(AppBar, '设置'), findsOneWidget);
    expect(find.text('节点连接'), findsOneWidget);
    expect(find.text('回复朗读'), findsOneWidget);
    expect(find.text('工具消息展示'), findsOneWidget);
    await tester.tap(find.byType(BackButton));
    await tester.pumpAndSettle();

    await tester.tap(find.byTooltip('返回'));
    await tester.pumpAndSettle();
    expect(find.byType(ConversationScreen), findsNothing);
    expect(find.byTooltip('筛选会话 · Alpha'), findsOneWidget);
    expect(_statusIcon('有草稿'), findsOneWidget);
    expect(find.text('Second work'), findsNothing);
  });

  testWidgets('drawer shows the live status of the open conversation', (
    tester,
  ) async {
    final node = _Node(
      _catalog(sessions: [_session('a', 'First work', status: 'starting')]),
    );
    await _show(tester, node);
    await tester.tap(find.text('First work'));
    await tester.pumpAndSettle();
    await _openDrawer(tester);
    expect(
      find.descendant(of: _drawer, matching: _statusIcon('启动中')),
      findsNothing,
    );

    final title = _drawerText('First work');
    final row = find.descendant(
      of: _drawer,
      matching: find.byKey(const ValueKey('a')),
    );
    final height = tester.getSize(row).height;
    node.emit('agent_start', 1);
    await tester.pumpAndSettle();
    final running = find.descendant(of: _drawer, matching: _statusIcon('运行中'));
    expect(running, findsOneWidget);
    expect(
      find.descendant(of: _drawer, matching: find.byTooltip('运行中')),
      findsOneWidget,
    );
    expect(
      tester.getTopLeft(running).dx,
      greaterThanOrEqualTo(tester.getTopRight(title).dx),
    );
    expect(tester.getCenter(running).dy, tester.getCenter(title).dy);
    expect(tester.getSize(row).height, height);

    node.emit('agent_settled', 2, {'outcome': 'failed'});
    await tester.pumpAndSettle();
    expect(running, findsNothing);
    final interrupted = find.descendant(
      of: _drawer,
      matching: _statusIcon('已中断'),
    );
    expect(interrupted, findsOneWidget);
    expect(
      tester.widget<Icon>(interrupted).color,
      Theme.of(tester.element(interrupted)).colorScheme.error,
    );

    node.emit('agent_start', 3);
    node.emit('agent_settled', 4, {'outcome': 'completed'});
    await tester.pumpAndSettle();
    expect(running, findsNothing);
    expect(interrupted, findsNothing);
    expect(
      find.descendant(of: _drawer, matching: _statusIcon('空闲')),
      findsNothing,
    );
  });

  testWidgets('the compact conversation menu shows live tool details', (
    tester,
  ) async {
    _setViewport(tester, const Size(360, 720));
    final node = _Node(_catalog(sessions: [_session('a', 'Tool session')]));
    await _show(tester, node);
    await tester.tap(find.text('Tool session'));
    await tester.pumpAndSettle();
    // The running tool keeps spinning while the menu and panel animate.
    Future<void> pumpTransition() async {
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      await tester.pump();
    }

    node.emit('tool_execution_start', 1, {
      'toolCallId': 'tool-1',
      'toolName': 'read',
      'args': {'path': 'README.md'},
    });
    await pumpTransition();
    await tester.tap(find.byTooltip('会话操作'));
    await pumpTransition();
    await tester.tap(find.text('工具记录'));
    await pumpTransition();
    final panel = find.byType(WorkPanel);
    Finder inside(String label) =>
        find.descendant(of: panel, matching: find.text(label));
    Finder status(String label) =>
        find.descendant(of: panel, matching: find.byTooltip(label));
    await tester.tap(inside('read'));
    await pumpTransition();
    expect(inside('工具参数'), findsOneWidget);
    expect(status('运行中'), findsOneWidget);
    expect(inside('运行中'), findsNothing);
    node.emit('tool_execution_end', 2, {
      'toolCallId': 'tool-1',
      'isError': true,
      'error': 'File unavailable',
    });
    await tester.pumpAndSettle();
    expect(inside('工具错误'), findsOneWidget);
    expect(status('运行中'), findsNothing);
    expect(status('失败'), findsOneWidget);
    expect(inside('失败'), findsNothing);
    expect(inside('README.md'), findsOneWidget);
    expect(
      find.descendant(of: panel, matching: find.textContaining('本机观测')),
      findsOneWidget,
    );
  });

  testWidgets('drawer search remains usable above the keyboard', (
    tester,
  ) async {
    _setViewport(tester, const Size(320, 568));
    final platform = tester.platformDispatcher;
    platform.textScaleFactorTestValue = 2;
    addTearDown(platform.clearTextScaleFactorTestValue);
    addTearDown(tester.view.resetViewInsets);
    await _show(
      tester,
      _Node(_catalog(sessions: [_session('a', 'Focus work')])),
    );
    await _openDrawer(tester);
    await tester.enterText(
      find.descendant(of: _drawer, matching: find.byType(TextField)),
      'focus',
    );
    tester.view.viewInsets = const FakeViewPadding(bottom: 290);
    await tester.pumpAndSettle();
    expect(_drawerText('Focus work').hitTestable(), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    '041 new session uses the selected project without another picker',
    (tester) async {
      final node = _Node(_catalog());
      await _show(tester, node);
      await _selectProject(tester, 'Beta');

      await tester.tap(find.text('新建会话'));
      await tester.pumpAndSettle();
      expect(find.text('选择会话所属项目'), findsNothing);
      expect(node.sessionProjects, ['beta']);
      expect(find.byType(ConversationScreen), findsOneWidget);
    },
  );

  testWidgets(
    '042 stale and resumed catalog reads cannot overwrite a mutation',
    (tester) async {
      final old = _catalog(sessions: [_session('a', 'Existing work')]);
      final node = _Node(old);
      await _show(tester, node);
      final stale = Completer<WorkspaceCatalog>();
      final creating = Completer<void>();
      node.nextCatalog = () => stale.future;
      node.projectGate = creating.future;
      await tester.pump(const Duration(seconds: 5));
      expect(node.catalogCalls, 2);

      await _beginProject(tester, 'Gamma');
      await tester.pump();
      // Finish the dialog exit while the indeterminate progress bar animates.
      await tester.pump(const Duration(milliseconds: 200));
      expect(find.byType(WorkDialog), findsNothing);
      expect(node.createdProjects, ['Gamma']);
      expect(find.byType(LinearProgressIndicator), findsOneWidget);
      stale.complete(const WorkspaceCatalog(projects: [], sessions: []));
      await tester.pump();
      expect(find.text('Existing work'), findsOneWidget);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
      expect(node.catalogCalls, 2);

      final newProject = find.byKey(const ValueKey('project-gamma'));
      final fresh = Completer<WorkspaceCatalog>();
      node.nextCatalog = () => fresh.future;
      creating.complete();
      await tester.pump();
      expect(newProject, findsOneWidget);
      expect(find.text('Existing work'), findsOneWidget);
      expect(node.catalogCalls, 3);
      fresh.complete(node.data);
      await tester.pumpAndSettle();
      expect(newProject, findsOneWidget);
      expect(find.text('Existing work'), findsOneWidget);
      expect(find.byType(LinearProgressIndicator), findsNothing);
    },
  );

  testWidgets(
    'idle catalogs slow down and a stale read cannot overwrite a new LAN',
    (t) async {
      final node = _Node(_catalog(sessions: [_session('a', 'Before')]));
      node.recovery.networkChanged('wifi:1');
      await _show(t, node);
      for (var i = 0; i < 3; i++) {
        await t.pump(const Duration(seconds: 5));
      }
      expect(node.catalogCalls, 4);
      await t.pump(const Duration(seconds: 10));
      expect(node.catalogCalls, 4);
      final stale = Completer<WorkspaceCatalog>();
      node.nextCatalog = () => stale.future;
      await t.pump(const Duration(seconds: 5));
      expect(node.catalogCalls, 5);
      node.recovery.networkChanged('offline');
      await t.pump(const Duration(minutes: 5));
      expect(node.catalogCalls, 5);
      final old = node.data;
      node.data = _catalog(sessions: [_session('b', 'After')]);
      node.recovery.networkChanged('wifi:2');
      node.recovery.networkChanged('wifi:2');
      await t.pump();
      stale.complete(old);
      await t.pump();
      expect(node.catalogCalls, 6);
      expect(find.text('After'), findsOneWidget);
      expect(find.text('Before'), findsNothing);
    },
  );

  testWidgets('043 failed background refresh retains the list and recovers', (
    tester,
  ) async {
    final node = _Node(_catalog(sessions: [_session('a', 'Cached session')]));
    await _show(tester, node);
    node.nextCatalog = () async => throw const NodeException('节点暂时离线');
    await tester.pump(const Duration(seconds: 5));
    await tester.pump();

    expect(find.textContaining('节点暂时离线'), findsOneWidget);
    expect(find.textContaining('显示上次读取的结果'), findsOneWidget);
    expect(find.text('Cached session'), findsOneWidget);
    node.data = _catalog(sessions: [_session('b', 'Current session')]);
    await _navigationAction(tester, '刷新会话');
    expect(find.textContaining('节点暂时离线'), findsNothing);
    expect(find.text('Cached session'), findsNothing);
    expect(find.text('Current session'), findsOneWidget);
  });

  testWidgets(
    '044 narrow viewport at 2x keeps long labels and controls usable',
    (tester) async {
      _setViewport(tester, const Size(320, 568));
      final platform = tester.platformDispatcher;
      platform.textScaleFactorTestValue = 2;
      addTearDown(platform.clearTextScaleFactorTestValue);
      const name = '多语言协作与移动工作空间体验改进项目';
      const title = '持续检查移动视口下的会话列表与会话操作';
      await _show(
        tester,
        _Node(
          WorkspaceCatalog(
            projects: const [
              WorkProject(id: 'alpha', name: name, path: '/work/alpha'),
            ],
            sessions: [_session('a', title, status: 'running')],
          ),
        ),
      );

      await _selectProject(tester, name);
      expect(_statusIcon('运行中'), findsOneWidget);
      final menu = find.byTooltip('$name · $title：会话操作');
      final leading = find.descendant(
        of: menu,
        matching: find.byIcon(LucideIcons300.messageCircle),
      );
      expect(tester.widget<Icon>(leading).size, 14);
      final background = find.descendant(of: menu, matching: find.byType(Ink));
      expect(tester.getSize(background), const Size.square(26));
      for (final control in [
        find.widgetWithText(FilledButton, '新建会话'),
        find.byType(TextField),
        _projectFilter,
        find.widgetWithText(TextButton, '设置'),
        menu,
      ]) {
        expect(control, findsOneWidget);
        await tester.ensureVisible(control);
        await tester.pumpAndSettle();
        expect(control.hitTestable(), findsOneWidget);
        expect(tester.getSize(control).shortestSide, greaterThanOrEqualTo(44));
      }
      await tester.tap(menu);
      await tester.pumpAndSettle();
      expect(find.byType(WorkPanel), findsOneWidget);
      expect(find.text('重命名').hitTestable(), findsOneWidget);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('045 the running dot breathes and stays legible in both themes', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    try {
      final platform = tester.platformDispatcher;
      platform.platformBrightnessTestValue = Brightness.light;
      addTearDown(platform.clearPlatformBrightnessTestValue);
      await _show(
        tester,
        _Node(
          _catalog(sessions: [_session('a', 'Active task', status: 'running')]),
        ),
      );

      for (final brightness in Brightness.values) {
        platform.platformBrightnessTestValue = brightness;
        await tester.pumpAndSettle();
        final status = find.byType(WorkRunningDot);
        final dot = find.descendant(
          of: status,
          matching: find.byType(DecoratedBox),
        );
        Color color() =>
            (tester.widget<DecoratedBox>(dot).decoration as BoxDecoration)
                .color!;
        final theme = Theme.of(tester.element(status));
        final surface = theme.colorScheme.surface;
        final initial = color();
        expect(tester.getSize(dot), const Size.square(9));
        expect(find.bySemanticsLabel(RegExp('运行中')), findsOneWidget);
        expect(find.textContaining('运行中'), findsNothing);
        expect(find.byTooltip('运行中'), findsNothing);
        expect(theme.brightness, brightness);
        expect(theme.colorScheme, workTheme(brightness).colorScheme);
        await tester.pump(const Duration(milliseconds: 850));
        await tester.pump(const Duration(milliseconds: 325));
        final halfway = color();
        await tester.pump(const Duration(milliseconds: 325));
        expect(halfway, isNot(initial));
        expect(halfway, isNot(color()));
        for (final shade in [initial, halfway, color()]) {
          expect(shade.g, greaterThan(shade.r));
          expect(shade.g, greaterThan(shade.b));
          expect(_contrast(shade, surface), greaterThanOrEqualTo(3));
        }
      }
      platform.accessibilityFeaturesTestValue = const FakeAccessibilityFeatures(
        disableAnimations: true,
      );
      addTearDown(platform.clearAccessibilityFeaturesTestValue);
      await tester.pumpAndSettle();
      final dot = find.descendant(
        of: find.byType(WorkRunningDot),
        matching: find.byType(DecoratedBox),
      );
      final decoration = tester.widget<DecoratedBox>(dot).decoration;
      await tester.pump(const Duration(seconds: 2));
      expect(tester.widget<DecoratedBox>(dot).decoration, decoration);
    } finally {
      semantics.dispose();
    }
  });

  testWidgets(
    '046 expired authorization follows the node disconnect callback',
    (tester) async {
      final node = _Node(_catalog())
        ..nextCatalog = () async =>
            throw const NodeException('授权已过期', status: 401);
      var expired = 0;
      await _mount(tester, node, authorizationLost: () => expired++);
      await tester.pump();

      expect(expired, 1);
      expect(find.textContaining('无法刷新项目和会话'), findsNothing);
      expect(find.text('节点还没有项目。请先添加项目。'), findsNothing);
    },
  );
}

const _projects = [
  WorkProject(id: 'alpha', name: 'Alpha', path: '/work/alpha'),
  WorkProject(id: 'beta', name: 'Beta', path: '/work/beta'),
];

WorkspaceCatalog _catalog({List<SessionSummary> sessions = const []}) =>
    WorkspaceCatalog(projects: _projects, sessions: sessions);

SessionSummary _session(
  String id,
  String title, {
  String project = 'alpha',
  String status = 'idle',
  String? activity,
  int updated = 0,
  int? sent,
  int seq = 0,
  bool pinned = false,
  bool archived = false,
  Json? latestSettlement,
  bool pendingResume = false,
  String? error,
}) => SessionSummary(
  id: id,
  title: title,
  projectId: project,
  status: status,
  activity: activity,
  updatedAt: updated,
  lastUserMessageAt: sent,
  lastSeq: seq,
  pinned: pinned,
  archived: archived,
  latestSettlement: latestSettlement,
  pendingResume: pendingResume,
  error: error,
);

void _setViewport(WidgetTester tester, Size size) {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = size;
  addTearDown(tester.view.resetDevicePixelRatio);
  addTearDown(tester.view.resetPhysicalSize);
}

Future<void> _mount(
  WidgetTester tester,
  _Node node, {
  VoidCallback? authorizationLost,
  VoidCallback? showUpdates,
}) => tester.pumpWidget(
  WorkMobileApp(
    home: WorkspaceScreen(
      node: node,
      disconnect: (_) => fail('Unexpected disconnect'),
      showUpdates: showUpdates,
      authorizationLost:
          authorizationLost ?? () => fail('Unexpected authorization loss'),
    ),
  ),
);

Future<void> _show(WidgetTester tester, _Node node) async {
  await _mount(tester, node);
  await tester.pumpAndSettle();
}

final _projectFilter = find.byKey(const ValueKey('project-filter'));
final _drawer = find.byType(Drawer);

WorkNodeConnectionStatus _nodeStatus(WidgetTester tester, Finder container) =>
    tester
        .widget<WorkNodeConnectionIndicator>(
          find.descendant(
            of: container,
            matching: find.byType(WorkNodeConnectionIndicator),
          ),
        )
        .status;

Finder _statusIcon(String label) => label == '运行中'
    ? find.byType(WorkRunningDot)
    : find.byWidgetPredicate(
        (widget) => widget is Icon && widget.semanticLabel == label,
      );

Finder _drawerText(String text) =>
    find.descendant(of: _drawer, matching: find.text(text));

Future<void> _openDrawer(WidgetTester tester) async {
  await tester.tap(find.byTooltip('打开会话侧栏'));
  await tester.pumpAndSettle();
  expect(_drawer, findsOneWidget);
}

Future<void> _selectProject(WidgetTester tester, String name) async {
  await tester.tap(_projectFilter.hitTestable());
  await tester.pumpAndSettle();
  expect(find.byType(WorkPanel), findsOneWidget);
  await tester.tap(find.text(name).hitTestable().last);
  await tester.pumpAndSettle();
}

Future<void> _search(WidgetTester tester, String query) async {
  await tester.enterText(find.byType(TextField), query);
  await tester.pumpAndSettle();
}

bool _menuEnabled(WidgetTester tester, String label) =>
    tester
        .widget<WorkPanelAction>(find.widgetWithText(WorkPanelAction, label))
        .onPressed !=
    null;

Future<void> _pickPanelAction(WidgetTester tester, String label) async {
  final item = find.widgetWithText(WorkPanelAction, label);
  await tester.ensureVisible(item);
  await tester.tap(item);
  await tester.pumpAndSettle();
}

Future<void> _sessionAction(
  WidgetTester tester,
  String menu,
  String action,
) async {
  await tester.tap(find.byTooltip(menu));
  await tester.pumpAndSettle();
  await tester.tap(find.text(action).hitTestable().last);
  await tester.pumpAndSettle();
}

Future<void> _navigationAction(WidgetTester tester, String action) async {
  final button = find.byTooltip(action);
  await tester.ensureVisible(button);
  await tester.tap(button);
  await tester.pumpAndSettle();
}

Future<void> _beginProject(WidgetTester tester, String name) async {
  await _navigationAction(tester, '添加项目');
  await tester.tap(find.text('新建项目'));
  await tester.pumpAndSettle();
  await tester.tap(find.text('选择此位置'));
  await tester.pumpAndSettle();
  await tester.enterText(find.widgetWithText(TextField, '项目名称'), name);
  await tester.pump();
  await tester.tap(find.text('保存'));
}

double _contrast(Color foreground, Color background) {
  final light = foreground.computeLuminance() + 0.05;
  final dark = background.computeLuminance() + 0.05;
  return light > dark ? light / dark : dark / light;
}

class _RecentTestEntry extends Fake implements RecentNode {
  @override
  bool get usesPairing => true;
  @override
  String? get bindingProblem => null;
  @override
  bool get hasSavedBinding => false;
  _RecentTestEntry(String host) : origin = Uri.https(host);
  @override
  final Uri origin;
  @override
  String get nodeId => origin.host;
  @override
  String get key => nodeId;
}

class _RecentTestNode extends _Node {
  _RecentTestNode(String host)
    : recentNode = _RecentTestEntry(host),
      super(
        WorkspaceCatalog(
          projects: [WorkProject(id: host, name: host, path: '/work/$host')],
          sessions: const [],
        ),
      );
  @override
  final RecentNode recentNode;
  Completer<void> connection = Completer<void>();
  int closes = 0;
  @override
  Future<void> checkConnection() => connection.future;
  @override
  void close() => closes++;
}

class _RecentTestNodes extends Fake implements RecentNodes {
  _RecentTestNodes(this.nodes);
  final List<_RecentTestNode> nodes;
  int opens = 0;
  final remembered = <WorkNode>[];
  @override
  Future<List<RecentNode>> load() async => [
    for (final node in nodes) node.recentNode,
  ];
  @override
  WorkNode open(RecentNode entry) {
    opens++;
    return nodes.singleWhere((node) => node.recentNode == entry);
  }

  @override
  Future<void> remember(WorkNode node) async => remembered.add(node);
}

class _Node extends Fake implements WorkNode {
  @override
  Future<List<AgentBackend>> agentBackends() async => const [
    AgentBackend.rpi,
    AgentBackend('pi', 'Pi', true),
  ];

  @override
  bool get keepsHistory => false;

  @override
  final origin = Uri.parse('https://workstation.example:13031');

  @override
  final String nodeId;
  @override
  String? get deviceName => 'Office Mac';
  @override
  Future<RuntimeCatalog> runtimeCatalog() async => const RuntimeCatalog();

  _Node(this.data, {this.nodeId = 'workstation-fixture'});

  WorkspaceCatalog data;
  Set<String> actions = {'session_metadata', 'session_organization', 'fork'};
  int capabilityReads = 0;
  Completer<Set<String>>? capabilityGate;
  SessionSummary? freshSession;
  List<Json> dialogs = const [];
  final deletions = <(String, String?)>[];
  final projectRenames = <(String, String)>[];
  final projectRemovals = <String>[];
  final aborts = <String>[];
  @override
  Future<void> abort(String id) async => aborts.add(id);
  @override
  Future<void> deleteSession(String id, {required String? projectId}) async {
    deletions.add((id, projectId));
    data = WorkspaceCatalog(
      projects: data.projects,
      sessions: data.sessions.where((s) => s.id != id).toList(),
    );
  }

  @override
  Future<WorkProject> renameProject(String id, String name) async {
    projectRenames.add((id, name));
    final project = data.projects.singleWhere((p) => p.id == id);
    final renamed = WorkProject(id: id, name: name, path: project.path);
    data = WorkspaceCatalog(
      projects: [for (final p in data.projects) p.id == id ? renamed : p],
      sessions: data.sessions,
    );
    return renamed;
  }

  @override
  Future<void> removeProject(String id) async {
    projectRemovals.add(id);
    data = WorkspaceCatalog(
      projects: data.projects.where((p) => p.id != id).toList(),
      sessions: data.sessions,
    );
  }

  @override
  Future<Set<String>> sessionManagementCapabilities() async {
    capabilityReads++;
    return await capabilityGate?.future ?? actions;
  }

  Future<WorkspaceCatalog> Function()? nextCatalog;
  VoidCallback? projectsLoaded;
  Future<void>? projectGate;
  NodeException? nextSnapshotError;
  Future<void>? createGate;
  Future<void>? snapshotGate;
  int catalogCalls = 0;
  final registered = <(String, String)>[];
  final folderReads = <String>[];
  Completer<ProjectFolders>? folderGate;

  bool? canCreate = true;
  @override
  Future<ProjectFolders> projectFolders(String path) async {
    folderReads.add(path);
    if (folderGate case final gate?) return gate.future;
    if (path == '/missing') throw const NodeException('Missing', status: 404);
    return (
      path: path.isEmpty ? '/work/managed' : path,
      canCreate: canCreate,
      folders: [if (path == '/work') (name: '中文 #1', path: '/work/中文 #1')],
    );
  }

  @override
  Future<WorkProject> registerProject(
    String name,
    String path, {
    required bool Function() isCurrent,
  }) async {
    expect(isCurrent(), isTrue);
    registered.add((name, path));
    final project = WorkProject(id: 'remote', name: name, path: path);
    data = WorkspaceCatalog(
      projects: [...data.projects, project],
      sessions: data.sessions,
    );
    return project;
  }

  final createdProjects = <String>[];
  final sessionProjects = <String>[];
  final openedSessions = <String>[];
  final prompts = <(String, String)>[];

  final renames = <(String, String)>[];
  final preferences = <({String id, bool? pinned, bool? archived})>[];

  @override
  Future<WorkspaceCatalog> catalog({void Function()? onProjectsLoaded}) async {
    projectsLoaded = onProjectsLoaded;
    catalogCalls++;
    final next = nextCatalog;
    nextCatalog = null;
    return next == null ? data : next();
  }

  final createdParents = <String>[];
  @override
  Future<WorkProject> createProjectIn(
    String name,
    String parent, {
    required bool Function() isCurrent,
  }) async {
    expect(isCurrent(), isTrue);
    createdParents.add(parent);
    createdProjects.add(name);
    await projectGate;
    final project = WorkProject(id: 'gamma', name: name, path: '/work/gamma');
    data = WorkspaceCatalog(
      projects: [...data.projects, project],
      sessions: data.sessions,
    );
    return project;
  }

  @override
  Future<String> createSession(String projectId) async {
    sessionProjects.add(projectId);
    if (createGate != null) await createGate;
    final session = _session('new', 'New conversation', project: projectId);
    data = WorkspaceCatalog(
      projects: data.projects,
      sessions: [...data.sessions, session],
    );
    return session.id;
  }

  @override
  Future<SessionSummary> getSession(String id) async =>
      freshSession ?? data.sessions.singleWhere((session) => session.id == id);

  @override
  Future<SessionSummary> openSession(String id) {
    openedSessions.add(id);
    return getSession(id);
  }

  @override
  Future<void> renameSession(String id, String title) async {
    renames.add((id, title));
    _edit(id, title: title);
  }

  @override
  Future<void> setSessionPreferences(
    String id, {
    bool? pinned,
    bool? archived,
  }) async {
    preferences.add((id: id, pinned: pinned, archived: archived));
    _edit(id, pinned: pinned, archived: archived);
  }

  void _edit(String id, {String? title, bool? pinned, bool? archived}) {
    data = WorkspaceCatalog(
      projects: data.projects,
      sessions: [
        for (final session in data.sessions)
          if (session.id == id)
            SessionSummary(
              id: id,
              title: title ?? session.title,
              projectId: session.projectId,
              status: session.status,
              activity: session.activity,
              updatedAt: session.updatedAt,
              lastSeq: session.lastSeq,
              latestSettlement: session.latestSettlement,
              pendingResume: session.pendingResume,
              error: session.error,
              pinned: pinned ?? session.pinned,
              archived: archived ?? session.archived,
            )
          else
            session,
      ],
    );
  }

  Set<String> commands = {};

  @override
  Future<SessionAccess> access(String id) async => SessionAccess(
    commands: commands,
    snapshotLimit: false,
    dialogReply: false,
  );

  int snapshotCursor = 0;

  @override
  Future<SessionSnapshot> snapshot(String id, {int? limit}) async {
    if (snapshotGate != null) await snapshotGate;
    if (nextSnapshotError case final error?) {
      nextSnapshotError = null;
      throw error;
    }
    return SessionSnapshot(
      sessionId: id,
      status: 'idle',
      lastSeq: snapshotCursor,
      messages: messages,
      events: const [],
      pendingDialogs: dialogs,
      hasMore: false,
    );
  }

  @override
  Future<void> prompt(String id, String text) async => prompts.add((id, text));

  List<Json> messages = const [];
  final _stream = StreamController<WireEvent>.broadcast();

  void emit(String type, int seq, [Json data = const {}]) =>
      _stream.add(WireEvent(type: type, seq: seq, data: data));

  @override
  Stream<WireEvent> events(
    String id, {
    required int afterSeq,
    void Function()? onSubscribed,
  }) {
    if (onSubscribed != null) scheduleMicrotask(onSubscribed);
    return _stream.stream;
  }
}

class _TimingNode extends _Node {
  _TimingNode(super.data);
  static const answer = {
    'role': 'assistant',
    'entryId': 'answer',
    'content': 'done',
  };
  String aStatus = 'idle';
  int seq = 0;
  Duration? recorded;
  int reads = 0;
  @override
  Future<Duration?> runTiming(String id, String entry) async {
    expect((id, entry), ('a', 'answer'));
    reads++;
    return recorded;
  }

  @override
  Future<SessionSnapshot> snapshot(String id, {int? limit}) async =>
      SessionSnapshot(
        sessionId: id,
        status: id == 'a' ? aStatus : 'idle',
        lastSeq: id == 'a' ? seq : 0,
        messages: [if (id == 'a' && seq == 3) answer],
        events: const [],
        pendingDialogs: const [],
        hasMore: false,
        latestSettlement: id == 'a' && seq == 3
            ? const {'outcome': 'completed', 'runId': 'first'}
            : null,
      );
}

class _RuntimeNode extends _Node {
  _RuntimeNode(super.data) {
    commands = {
      'prompt',
      'get_state',
      'get_available_models',
      'set_model',
      'get_available_thinking_levels',
      'set_thinking_level',
    };
  }

  final createdAgents = <String>[];
  @override
  Future<SessionAccess> access(String id) async => SessionAccess(
    commands: commands,
    snapshotLimit: false,
    dialogReply: false,
    protocol: createdAgents.isEmpty ? 'rpi' : 'acp',
  );
  @override
  Future<String> createAgentSession(String projectId, String backend) async {
    createdAgents.add(backend);
    commands = {'prompt', 'abort'};
    return createSession(projectId);
  }

  int providerReads = 0;
  @override
  Future<RuntimeCatalog> runtimeCatalog() async {
    providerReads++;
    return RuntimeCatalog(
      models: [selectedModel, secondModel],
      model: const ('fixture', 'first'),
      thinking: 'low',
      levels: const {
        ('fixture', 'first'): ['low'],
        ('fixture', 'second'): ['low', 'high'],
      },
    );
  }

  final secondModel = _TestModel('second', 'Second model');
  RuntimeModel selectedModel = _TestModel('first', 'First model');
  String selectedLevel = 'low';
  (String, String)? settingsAtPrompt;

  @override
  Future<RuntimeConfiguration> runtimeConfiguration(String id) async =>
      createdAgents.isEmpty
      ? _TestConfiguration(commands)
      : _TestAcpConfiguration(commands);
  @override
  Future<String> sessionBackend(String id) async => createdAgents.last;

  @override
  Future<RuntimeSummary> runtimeSummary(String id) async =>
      _TestRuntimeSummary(selectedModel, selectedLevel);

  @override
  Future<List<RuntimeModel>> runtimeModels(String id) async => [
    selectedModel,
    if (selectedModel != secondModel) secondModel,
  ];

  @override
  Future<List<String>> runtimeThinkingLevels(String id) async => [
    'low',
    'high',
  ];

  @override
  Future<void> setRuntimeModel(
    String id,
    RuntimeModel model, {
    bool rememberDefault = false,
  }) async {
    expect(rememberDefault, isTrue);
    selectedModel = model;
  }

  @override
  Future<void> setRuntimeThinking(
    String id,
    String level, {
    bool rememberDefault = false,
  }) async {
    expect(rememberDefault, isTrue);
    selectedLevel = level;
  }

  @override
  Future<void> prompt(String id, String text) async {
    settingsAtPrompt = (selectedModel.id, selectedLevel);
    await super.prompt(id, text);
  }
}

class _TestAcpConfiguration extends _TestConfiguration {
  _TestAcpConfiguration(super.commands);
  @override
  String get protocol => 'acp';
  @override
  List<RuntimeOption> get options => [_TestAcpOption()];
}

class _TestAcpOption extends Fake implements RuntimeOption {
  @override
  String get id => 'private-model';
  @override
  String get category => 'model';
  @override
  String get currentValue => 'opaque-model';
  @override
  List<RuntimeOptionChoice> get choices => [_TestAcpModel()];
}

class _TestAcpModel extends Fake implements RuntimeOptionChoice {
  @override
  String get value => 'opaque-model';
  @override
  String get label => 'Pi model';
}

class _TestModel extends Fake implements RuntimeModel {
  @override
  int? get contextWindow => null;
  _TestModel(this.id, this.name);

  @override
  final String id;
  @override
  final String name;
  @override
  String get provider => 'fixture';
}

class _TestConfiguration extends Fake implements RuntimeConfiguration {
  _TestConfiguration(this.commands);

  @override
  final Set<String> commands;
  @override
  String get protocol => 'rpi';
}

class _TestRuntimeSummary extends Fake implements RuntimeSummary {
  _TestRuntimeSummary(this.model, this.thinkingLevel);

  final RuntimeModel model;
  @override
  final String thinkingLevel;
  @override
  String get modelId => model.id;
  @override
  String get provider => model.provider;
  @override
  String get modelLabel => model.name;
  @override
  bool get busy => false;
  @override
  Json get stats => const {};
  @override
  Json get context => const {};
}

Future<void> _waitForWidget(WidgetTester tester, Finder finder) async {
  for (var attempt = 0; attempt < 50; attempt++) {
    await tester.pump(const Duration(milliseconds: 20));
    if (finder.evaluate().isNotEmpty) return;
    await Future<void>.delayed(const Duration(milliseconds: 20));
  }
  expect(finder, findsOneWidget);
}

class _Drafts extends Fake implements DraftStore {
  final saved = <String, DraftSnapshot>{};
  @override
  Future<Set<String>> keys() async => saved.keys.toSet();
  @override
  DraftWriter open(
    String? project,
    String? session, {
    required VoidCallback onError,
  }) => _Writer(saved, draftKey(project, session));
}

class _Writer extends Fake implements DraftWriter {
  _Writer(this.saved, this.key);
  final Map<String, DraftSnapshot> saved;
  final String key;
  DraftSnapshot? edited;
  @override
  Future<DraftSnapshot> restore() async => saved[key] ?? DraftSnapshot('');
  @override
  void update(DraftSnapshot next) {
    edited = next;
  }

  @override
  Future<bool> flush() async {
    final draft = edited;
    if (draft != null) {
      if (draft.empty) {
        saved.remove(key);
      } else {
        saved[key] = draft;
      }
    }
    return true;
  }
}

class _DelayedPromptNode extends _Node {
  _DelayedPromptNode(super.data, this.beforePrompt);
  final VoidCallback beforePrompt;
  final receipt = Completer<void>();
  @override
  Future<void> prompt(String id, String text) async {
    beforePrompt();
    prompts.add((id, text));
    await receipt.future;
  }
}

class _WelcomePicker extends FileSelectorPlatform {
  @override
  Future<List<XFile>> openFiles({
    List<XTypeGroup>? acceptedTypeGroups,
    String? initialDirectory,
    String? confirmButtonText,
  }) async => [XFile.fromData(utf8.encode('hello'), path: 'note.txt')];
}

class _ImageNode extends _Node {
  _ImageNode(super.data);
  final images = <Json>[];
  @override
  Future<SessionAccess> access(String id) async => SessionAccess(
    commands: commands,
    snapshotLimit: false,
    dialogReply: false,
    imagePrompts: true,
  );
  @override
  Future<void> promptWithImages(
    String id,
    String text,
    List<Json> files,
  ) async {
    expect(id, 'new');
    expect(text, isEmpty);
    images.addAll(files);
  }
}
