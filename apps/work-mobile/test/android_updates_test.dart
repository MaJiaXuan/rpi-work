import 'dart:async';

// Use the same framework Material widgets as the app.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/main.dart';
import 'package:work_mobile/src/android_updates.dart';

const _channel = MethodChannel('rpi_work/android_updates');

void main() {
  testWidgets(
    'download progress survives reopening and resets on source fallback',
    (tester) async {
      final bridge = _UpdateBridge()..pending = Completer<void>();
      await _openPanel(tester, bridge);
      await tester.tap(find.text('检查更新'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('下载更新'));
      await tester.pump();
      expect(find.textContaining('正在准备下载'), findsOneWidget);
      await bridge.progress(tester, 'downloading', 1);
      expect(find.textContaining('25%'), findsOneWidget);
      expect(find.textContaining('1.0 / 4.0 MB'), findsOneWidget);
      expect(
        tester
            .widget<LinearProgressIndicator>(
              find.byType(LinearProgressIndicator),
            )
            .value,
        0.25,
      );
      await tester.tapAt(const Offset(10, 10));
      await tester.pumpAndSettle();
      await bridge.progress(tester, 'downloading', 2);
      await tester.tap(find.text('打开更新设置'));
      await tester.pumpAndSettle();
      expect(find.textContaining('50%'), findsOneWidget);
      await bridge.progress(tester, 'retrying', 0);
      expect(find.textContaining('其他下载地址'), findsOneWidget);
      expect(find.textContaining('50%'), findsNothing);
      await bridge.progress(tester, 'downloading', 0);
      expect(find.textContaining('0.0 / 4.0 MB'), findsOneWidget);
      await bridge.progress(tester, 'downloading', 4);
      expect(find.textContaining('100%'), findsOneWidget);
      expect(find.text('安装更新'), findsNothing);
      await bridge.progress(tester, 'verifying', 4);
      expect(find.text('正在校验安装包…'), findsOneWidget);
      expect(find.text('安装更新'), findsNothing);
      bridge.pending!.complete();
      await tester.pumpAndSettle();
      expect(find.text('安装更新'), findsOneWidget);
      expect(find.byType(LinearProgressIndicator), findsNothing);
    },
  );

  testWidgets(
    'automatic progress clears on failure and ignores stale events on retry',
    (tester) async {
      final bridge = _UpdateBridge()
        ..pending = Completer<void>()
        ..failDownload = true;
      await _openPanel(tester, bridge);
      await tester.tap(find.text('自动更新'));
      await tester.pump();
      await bridge.progress(tester, 'downloading', 3);
      expect(find.textContaining('75%'), findsOneWidget);
      final first = bridge.request;
      bridge.pending!.complete();
      await tester.pumpAndSettle();
      expect(find.text('签名不匹配。'), findsOneWidget);
      expect(find.textContaining('75%'), findsNothing);
      bridge
        ..pending = Completer<void>()
        ..failDownload = false;
      await tester.tap(find.text('下载更新'));
      await tester.pump();
      await bridge.progress(tester, 'downloading', 1);
      await bridge.progress(tester, 'downloading', 5);
      await bridge.progress(tester, 'verifying', 4, previous: first);
      expect(find.textContaining('25%'), findsOneWidget);
      bridge.pending!.complete();
      await tester.pumpAndSettle();
      expect(find.text('安装更新'), findsOneWidget);
      expect(bridge.notifications, 0);
    },
  );

  testWidgets(
    'enabling updates downloads automatically and installation remains explicit',
    (tester) async {
      final bridge = _UpdateBridge();
      await _openPanel(tester, bridge);
      expect(bridge.calls, ['settings']);
      expect(find.text('当前版本 0.1.23'), findsOneWidget);

      await tester.tap(find.text('自动更新'));
      await tester.pumpAndSettle();
      expect(bridge.automatic, isTrue);
      expect(bridge.calls, ['settings', 'setAutomatic', 'check', 'download']);
      expect(bridge.notifications, 1);
      expect(find.textContaining('0.1.27 已校验'), findsOneWidget);

      await tester.tap(find.text('安装更新'));
      await tester.pumpAndSettle();
      expect(bridge.calls.last, 'install');
      expect(find.textContaining('在系统设置中允许 WorkrPi 安装应用'), findsOneWidget);
      bridge.needsPermission = false;
      await tester.tap(find.text('安装更新'));
      await tester.pumpAndSettle();
      expect(bridge.calls.where((method) => method == 'install').length, 2);
      expect(find.textContaining('在系统设置中允许 WorkrPi 安装应用'), findsNothing);
    },
  );

  testWidgets(
    'manual check handles a missing Android release and permits retry',
    (tester) async {
      final bridge = _UpdateBridge()..status = 'unpublished';
      await _openPanel(tester, bridge);
      await tester.tap(find.text('检查更新'));
      await tester.pumpAndSettle();
      expect(find.textContaining('尚未提供正式 Android 更新包'), findsOneWidget);
      expect(find.text('下载更新'), findsNothing);

      bridge.status = 'available';
      await tester.tap(find.text('检查更新'));
      await tester.pumpAndSettle();
      expect(bridge.calls, ['settings', 'check', 'check']);
      expect(find.text('发现新版本 0.1.27。'), findsOneWidget);
      bridge.failDownload = true;
      await tester.tap(find.text('下载更新'));
      await tester.pumpAndSettle();
      expect(find.text('签名不匹配。'), findsOneWidget);
      expect(find.text('安装更新'), findsNothing);

      bridge.failDownload = false;
      await tester.tap(find.text('下载更新'));
      await tester.pumpAndSettle();
      expect(find.text('安装更新'), findsOneWidget);
      expect(bridge.notifications, 0);
    },
  );

  testWidgets(
    'updates show bundled notes and new release notes before download',
    (tester) async {
      final bridge = _UpdateBridge()
        ..notes = '## New release\n\n- Update summary';
      await _openPanel(tester, bridge);
      await tester.tap(find.text('更新日志'));
      await tester.pumpAndSettle();
      expect(
        find.textContaining('WorkrPi v', findRichText: true),
        findsOneWidget,
      );
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(find.text('查看新版说明'), findsNothing);
      await tester.tap(find.text('检查更新'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('查看新版说明'));
      await tester.pumpAndSettle();
      expect(find.text('更新日志 · 0.1.27'), findsOneWidget);
      expect(find.text('Update summary', findRichText: true), findsOneWidget);
      expect(bridge.calls, ['settings', 'check']);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      bridge.status = 'current';
      await tester.tap(find.text('检查更新'));
      await tester.pumpAndSettle();
      expect(find.text('查看新版说明'), findsNothing);
    },
  );

  testWidgets('a saved opt-in starts checks and downloads at launch', (
    tester,
  ) async {
    final bridge = _UpdateBridge()..automatic = true;
    await _openPanel(tester, bridge);
    expect(bridge.calls, ['settings', 'check', 'download']);
    expect(find.text('安装更新'), findsOneWidget);
    expect(bridge.notifications, 1);
  });
}

Future<void> _openPanel(WidgetTester tester, _UpdateBridge bridge) async {
  tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
  final messenger = tester.binding.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(_channel, bridge.handle);
  final updates = AndroidUpdates(
    onAutomaticallyPrepared: () => bridge.notifications++,
  );
  addTearDown(() async {
    await tester.pumpWidget(const SizedBox.shrink());
    updates.dispose();
    messenger.setMockMethodCallHandler(_channel, null);
  });
  await tester.pumpWidget(
    WorkMobileApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () => updates.showPanel(context),
            child: const Text('打开更新设置'),
          ),
        ),
      ),
    ),
  );
  updates.start();
  await tester.pumpAndSettle();
  await tester.tap(find.text('打开更新设置'));
  await tester.pumpAndSettle();
}

class _UpdateBridge {
  final calls = <String>[];
  bool automatic = false;
  bool failDownload = false;
  bool needsPermission = true;
  String status = 'available';
  String? notes;
  int notifications = 0;
  Completer<void>? pending;
  late int request;

  Future<void> progress(
    WidgetTester tester,
    String stage,
    int megabytes, {
    int? previous,
  }) async {
    await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
      _channel.name,
      _channel.codec.encodeMethodCall(
        MethodCall('downloadProgress', {
          'request': previous ?? request,
          'stage': stage,
          'received': megabytes * 1000000,
          'total': 4 * 1000000,
        }),
      ),
      null,
    );
    await tester.pump();
  }

  Future<Object?> handle(MethodCall call) async {
    calls.add(call.method);
    switch (call.method) {
      case 'settings':
        return {'automatic': automatic, 'supported': true, 'version': '0.1.23'};
      case 'setAutomatic':
        automatic = call.arguments as bool;
        return null;
      case 'check':
        return {
          'status': status,
          if (status == 'available') 'version': '0.1.27',
          if (status == 'available') 'notes': ?notes,
        };
      case 'download':
        request = call.arguments as int;
        await pending?.future;
        if (failDownload) {
          throw PlatformException(code: 'update', message: '签名不匹配。');
        }
        return null;
      case 'install':
        return needsPermission ? 'permission' : 'installer';
      default:
        throw MissingPluginException(call.method);
    }
  }
}
