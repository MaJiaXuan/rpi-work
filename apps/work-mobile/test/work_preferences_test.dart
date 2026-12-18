import 'dart:async';
import 'dart:convert';
import 'dart:io';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/main.dart';
import 'package:work_mobile/src/node/relay_access.dart';
import 'package:work_mobile/src/work_preferences.dart';
import 'package:work_mobile/src/work_settings.dart';
import 'package:work_mobile/src/work_theme.dart';

import 'support/empty_recent_nodes.dart';

void main() {
  test(
    'device preferences round-trip and recover individual invalid fields',
    () async {
      final folder = await Directory.systemTemp.createTemp(
        'work-preferences-test.',
      );
      addTearDown(() => folder.delete(recursive: true));
      WorkPreferenceStore open() =>
          WorkPreferenceStore(directory: () async => folder);
      expect(await open().load(), same(const WorkPreferences()));
      await open().save(
        const WorkPreferences(
          themeMode: ThemeMode.dark,
          messageWidth: 960,
          messageFontSize: 20,
          messageLineHeight: 1.9,
          showContextUsage: false,
          showCodeLineNumbers: false,
          taskAlerts: false,
          enterToSend: true,
          projectOrder: 'recent',
          themeScheme: 'sand',
          accentColor: 'green',
          showMessageTime: true,
          readingLayout: true,
          userAvatar: 'person',
          assistantAvatar: 'sparkles',
          wrapCode: true,
          codeFontSize: 18,
          recentLimit: 20,
          sidebarWidth: 320,
          sidebarCollapsed: true,
          restoreLastSession: true,
          completionAlerts: false,
          failureAlerts: false,
          approvalAlerts: false,
          notificationSound: false,
          notificationVibration: false,
        ),
      );
      final restored = await open().load();
      expect(restored.themeMode, ThemeMode.dark);
      expect(restored.messageWidth, 960);
      expect(restored.messageFontSize, 20);
      expect(restored.messageLineHeight, 1.9);
      expect(restored.showContextUsage, isFalse);
      expect(restored.showCodeLineNumbers, isFalse);
      expect(restored.taskAlerts, isFalse);
      expect(restored.enterToSend, isTrue);
      expect(restored.projectOrder, 'recent');
      expect(restored.themeScheme, 'sand');
      expect(restored.accentColor, 'green');
      expect(restored.showMessageTime, true);
      expect(restored.readingLayout, true);
      expect(restored.userAvatar, 'person');
      expect(restored.assistantAvatar, 'sparkles');
      expect(restored.wrapCode, true);
      expect(restored.codeFontSize, 18);
      expect(restored.recentLimit, 20);
      expect(restored.sidebarWidth, 320);
      expect(restored.sidebarCollapsed, true);
      expect(restored.restoreLastSession, true);
      expect(restored.completionAlerts, false);
      expect(restored.failureAlerts, false);
      expect(restored.approvalAlerts, false);
      expect(restored.notificationSound, false);
      expect(restored.notificationVibration, false);
      final file = File('${folder.path}/work-preferences.json');
      await file.writeAsString(
        jsonEncode({
          'messageFontSize': -1,
          'themeMode': 'other',
          'projectOrder': 'name',
          'taskAlerts': null,
          'themeScheme': 'invalid',
          'accentColor': 'invalid',
          'showMessageTime': 'invalid',
          'readingLayout': 'invalid',
          'userAvatar': 'invalid',
          'assistantAvatar': 'invalid',
          'wrapCode': 'invalid',
          'codeFontSize': 'invalid',
          'recentLimit': 'invalid',
          'sidebarWidth': 'invalid',
          'sidebarCollapsed': 'invalid',
          'restoreLastSession': 'invalid',
          'completionAlerts': 'invalid',
          'failureAlerts': 'invalid',
          'approvalAlerts': 'invalid',
          'notificationSound': 'invalid',
          'notificationVibration': 'invalid',
        }),
      );
      final partial = await open().load();
      expect(partial.messageFontSize, 16);
      expect(partial.themeMode, ThemeMode.system);
      expect(partial.taskAlerts, isTrue);
      expect(partial.projectOrder, 'name');
      const defaults = WorkPreferences();
      expect(partial.themeScheme, defaults.themeScheme);
      expect(partial.accentColor, defaults.accentColor);
      expect(partial.showMessageTime, defaults.showMessageTime);
      expect(partial.readingLayout, defaults.readingLayout);
      expect(partial.userAvatar, defaults.userAvatar);
      expect(partial.assistantAvatar, defaults.assistantAvatar);
      expect(partial.wrapCode, defaults.wrapCode);
      expect(partial.codeFontSize, defaults.codeFontSize);
      expect(partial.recentLimit, defaults.recentLimit);
      expect(partial.sidebarWidth, defaults.sidebarWidth);
      expect(partial.sidebarCollapsed, defaults.sidebarCollapsed);
      expect(partial.restoreLastSession, defaults.restoreLastSession);
      expect(partial.completionAlerts, defaults.completionAlerts);
      expect(partial.failureAlerts, defaults.failureAlerts);
      expect(partial.approvalAlerts, defaults.approvalAlerts);
      expect(partial.notificationSound, defaults.notificationSound);
      expect(partial.notificationVibration, defaults.notificationVibration);
      await file.writeAsString('{');
      expect(await open().load(), same(const WorkPreferences()));
    },
  );

  testWidgets(
    'pushed settings update the preview, theme and subscribed routes',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(320, 640);
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final store = _MemoryStore();
      await tester.pumpWidget(
        WorkMobileApp(preferenceStore: store, home: const _SettingsLauncher()),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('default'));
      await tester.pumpAndSettle();
      Future<void> tap(String label) async {
        final finder = find.text(label);
        await tester.ensureVisible(finder);
        await tester.pumpAndSettle();
        await tester.tap(finder);
        await tester.pumpAndSettle();
      }

      await tap('主题');
      await tap('深色');
      expect(
        tester.widget<MaterialApp>(find.byType(MaterialApp)).themeMode,
        ThemeMode.dark,
      );
      await tap('聊天字号');
      await tap('20');
      await tap('聊天行距');
      await tap('紧凑');
      final preview = tester.widget<Text>(find.textContaining('消息预览'));
      expect(preview.style!.fontSize, 20);
      expect(preview.style!.height, 1.4);
      await tap('聊天宽度');
      await tap('较宽');
      await tap('显示上下文用量');
      await tap('显示代码行号');
      await tap('任务与审批提醒');
      await tap('按 Enter 发送');
      await tap('键盘快捷键');
      expect(find.text('Shift + Enter'), findsOneWidget);
      for (final key in ['K', 'N', 'B']) {
        expect(find.text('Ctrl/Cmd + $key'), findsOneWidget);
      }
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      await tap('项目排序');
      await tap('最近使用');
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(find.text('recent'), findsOneWidget);
      expect(store.saved.messageWidth, 960);
      expect(store.saved.showContextUsage, isFalse);
      expect(store.saved.showCodeLineNumbers, isFalse);
      expect(store.saved.taskAlerts, isFalse);
      expect(store.saved.enterToSend, isTrue);
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpWidget(
        WorkMobileApp(preferenceStore: store, home: const _SettingsLauncher()),
      );
      await tester.pumpAndSettle();
      expect(find.text('recent'), findsOneWidget);
      expect(
        tester.widget<MaterialApp>(find.byType(MaterialApp)).themeMode,
        ThemeMode.dark,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('settings saves and clears an obscured signaling key', (
    tester,
  ) async {
    FlutterSecureStorage.setMockInitialValues({});
    await tester.pumpWidget(
      WorkMobileApp(
        preferenceStore: _MemoryStore(),
        home: const _SettingsLauncher(),
      ),
    );
    await tester.tap(find.text('default'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), '信令');
    await tester.pumpAndSettle();

    Future<void> open() async {
      await tester.tap(find.text('配置配对桥域名和接入密钥'));
      await tester.pumpAndSettle();
    }

    await open();
    final endpoint = find.widgetWithText(TextFormField, '域名或 WSS 地址');
    final key = find.widgetWithText(TextFormField, '接入密钥（可选）');
    expect(
      tester
          .widget<EditableText>(
            find.descendant(of: key, matching: find.byType(EditableText)),
          )
          .obscureText,
      isTrue,
    );
    await tester.enterText(endpoint, 'bridge.example.net');
    await tester.enterText(key, 'invalid');
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(find.text('密钥须为 64 位小写十六进制字符。'), findsOneWidget);
    await tester.enterText(key, '1' * 64);
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    const store = SignalingServerStore();
    expect((await store.load())?.endpoint.host, 'bridge.example.net');
    await open();
    await tester.tap(find.text('使用节点提供的地址'));
    await tester.pumpAndSettle();
    expect(await store.load(), isNull);
  });

  testWidgets('search filters controls and live colors update both themes', (
    tester,
  ) async {
    final store = _MemoryStore();
    await tester.pumpWidget(
      WorkMobileApp(preferenceStore: store, home: const _SettingsLauncher()),
    );
    await tester.tap(find.text('default'));
    await tester.pumpAndSettle();
    Future<void> search(String query) async {
      await tester.enterText(find.byType(TextField), query);
      await tester.pumpAndSettle();
    }

    Future<void> tap(String title) async {
      await tester.tap(find.text(title));
      await tester.pumpAndSettle();
    }

    await search('  海洋  ');
    expect(find.text('项目排序'), findsNothing);
    await tap('配色方案');
    await tap('海洋');
    await search('强调');
    await tap('强调色');
    await tap('紫色');
    expect(store.saved.themeScheme, 'ocean');
    expect(store.saved.accentColor, 'purple');
    final app = tester.widget<MaterialApp>(find.byType(MaterialApp));
    for (final theme in [app.theme!, app.darkTheme!]) {
      final brightness = theme.brightness;
      final original = workTheme(brightness);
      final ocean = workTheme(brightness, themeScheme: 'ocean');
      expect(
        theme.scaffoldBackgroundColor,
        isNot(original.scaffoldBackgroundColor),
      );
      expect(theme.scaffoldBackgroundColor, ocean.scaffoldBackgroundColor);
      expect(theme.colorScheme.primary, isNot(ocean.colorScheme.primary));
    }
    await search('声音');
    await tap('通知声音');
    expect(store.saved.notificationSound, isFalse);
    await search('关于');
    expect(find.text('更新日志'), findsOneWidget);
    expect(find.text('WorkrPi'), findsOneWidget);
    await search('xyz');
    expect(find.text('没有匹配的设置'), findsOneWidget);
    await tester.tap(find.byTooltip('清除搜索'));
    await tester.pumpAndSettle();
    expect(find.text('项目排序'), findsOneWidget);
  });

  testWidgets(
    'settings opens the offline store and bundled changelog in the app',
    (tester) async {
      const channel = MethodChannel('plugins.flutter.io/url_launcher');
      final messenger = tester.binding.defaultBinaryMessenger;
      String? opened;
      messenger.setMockMethodCallHandler(channel, (call) async {
        opened = call.arguments['url'] as String;
        return false;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await tester.pumpWidget(
        WorkMobileApp(
          preferenceStore: _MemoryStore(),
          home: const _SettingsLauncher(),
        ),
      );
      await tester.tap(find.text('default'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('离线存储'));
      await tester.pumpAndSettle();
      expect(find.text('暂无最近连接'), findsOneWidget);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      await tester.ensureVisible(find.text('更新日志'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('更新日志'));
      await tester.pumpAndSettle();
      expect(opened, isNull);
      expect(
        find.textContaining('WorkrPi v', findRichText: true),
        findsOneWidget,
      );
      final history = find.text('历史版本');
      await tester.ensureVisible(history);
      await tester.tap(history);
      await tester.pumpAndSettle();
      expect(opened, 'https://github.com/pi-rust/rpi-work/releases');
    },
  );

  testWidgets('tablet settings place appearance beside general', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1024, 768);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    await tester.pumpWidget(
      WorkMobileApp(
        preferenceStore: _MemoryStore(),
        home: const _SettingsLauncher(),
      ),
    );
    await tester.tap(find.text('default'));
    await tester.pumpAndSettle();
    final general = tester.getTopLeft(find.text('通用'));
    final appearance = tester.getTopLeft(find.text('外观'));
    expect(appearance.dy, general.dy);
    expect(appearance.dx, greaterThan(general.dx + 300));
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'early edits merge with restored values and writes stay ordered',
    (tester) async {
      final loaded = Completer<WorkPreferences>();
      final firstWrite = Completer<void>();
      final store = _MemoryStore(
        loaded: loaded.future,
        firstWrite: firstWrite.future,
      );
      await tester.pumpWidget(
        WorkMobileApp(preferenceStore: store, home: const _SettingsLauncher()),
      );
      final context = tester.element(find.byType(_SettingsLauncher));
      final update = WorkPreferencesScope.maybeOf(context)!.update!;
      final first = update((p) => p.copyWith(projectOrder: 'name'));
      final second = update((p) => p.copyWith(enterToSend: true));
      loaded.complete(const WorkPreferences(themeMode: ThemeMode.dark));
      await tester.pump();
      expect(WorkPreferences.of(context).enterToSend, isTrue);
      expect(store.writes, 1);
      firstWrite.complete();
      expect(await first, isTrue);
      expect(await second, isTrue);
      expect(store.saved.projectOrder, 'name');
      expect(store.saved.enterToSend, isTrue);
      expect(store.saved.themeMode, ThemeMode.dark);
    },
  );
}

class _SettingsLauncher extends StatelessWidget {
  const _SettingsLauncher();
  @override
  Widget build(BuildContext context) => Scaffold(
    body: TextButton(
      onPressed: () =>
          showWorkSettings(context, recentStore: EmptyRecentNodes()),
      child: Text(WorkPreferences.of(context).projectOrder),
    ),
  );
}

class _MemoryStore extends WorkPreferenceStore {
  _MemoryStore({this.loaded, this.firstWrite});
  final Future<WorkPreferences>? loaded;
  final Future<void>? firstWrite;
  WorkPreferences saved = const WorkPreferences();
  int writes = 0;
  @override
  Future<WorkPreferences> load() async => await loaded ?? saved;
  @override
  Future<void> save(WorkPreferences value) async {
    if (++writes == 1) await firstWrite;
    saved = value;
  }
}
