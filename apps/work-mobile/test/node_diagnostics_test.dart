import 'dart:async';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/connect.dart';
import 'package:work_mobile/src/work_controls.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/node_diagnostics.dart';

class _Entry extends Fake implements RecentNode {
  @override
  bool get usesPairing => true;
  @override
  final String? bindingProblem;
  @override
  bool get hasSavedBinding => nodeId == 'alpha';
  _Entry(this.nodeId, {this.bindingProblem});
  @override
  final String nodeId;
  @override
  String get key => nodeId;
  @override
  Uri get origin => Uri.https('$nodeId.example');
}

class _Node extends Fake implements WorkNode {
  @override
  String get nodeId => 'alpha';
  @override
  Uri get origin => Uri.parse('https://alpha.example/path?private-query');
  @override
  String? lastConnectionRoute;
  @override
  String get serviceVersion => '0.1.0';
  @override
  String get serviceProtocol => 'rpi';
  @override
  String get bindingId => '0ac1def2';
  @override
  String? get fullBindingId => bindingId;
  @override
  String? get bindingProblem => null;
  @override
  bool get bindingSaved => true;
  final check = Completer<void>();
  int checks = 0;
  @override
  Future<void> checkConnection() async {
    if (++checks == 1) await check.future;
  }
}

void main() {
  testWidgets(
    'confirmed expiry and revocation have different recovery labels',
    (tester) async {
      await tester.pumpWidget(
        MaterialApp(
          home: ConnectScreen(
            connect: (_, _) async {},
            recent: [
              _Entry('alpha', bindingProblem: 'revoked'),
              _Entry('beta', bindingProblem: 'expired'),
            ],
            openRecent: (_, _) async {},
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('已撤销外网访问'), findsOneWidget);
      expect(find.textContaining('绑定已过期'), findsOneWidget);
    },
  );

  testWidgets(
    'recent credentials and sign-in recovery stay scoped to the selected node',
    (tester) async {
      var attempts = 0;
      await tester.pumpWidget(
        MaterialApp(
          home: ConnectScreen(
            connect: (_, _) async {},
            recent: [_Entry('alpha'), _Entry('beta')],
            openRecent: (_, _) async {
              if (++attempts == 1) {
                throw const NodeException('expired', status: 401);
              }
            },
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('外网发现 · 已保存绑定凭据'), findsOneWidget);
      expect(find.text('仅直连'), findsOneWidget);
      await tester.tap(find.text('alpha.example'));
      await tester.pumpAndSettle();
      expect(find.textContaining('登录已失效'), findsOneWidget);
      expect(find.text('重新扫码'), findsOneWidget);
      await tester.tap(find.text('重试'));
      await tester.pumpAndSettle();
      expect(attempts, 2);
      expect(find.text('重新扫码'), findsNothing);
    },
  );
  testWidgets(
    'forgetting one saved node blocks stale taps and keeps other rows usable',
    (tester) async {
      final first = _Entry('alpha');
      final second = _Entry('beta');
      final removed = <RecentNode>[];
      final opened = <RecentNode>[];
      final gate = Completer<void>();
      await tester.pumpWidget(
        MaterialApp(
          home: ConnectScreen(
            connect: (_, _) async {},
            recent: [first, second],
            openRecent: (entry, _) async => opened.add(entry),
            forgetRecent: (entry) async {
              removed.add(entry);
              await gate.future;
            },
          ),
        ),
      );
      await tester.pumpAndSettle();
      final row = find.widgetWithText(WorkPanelAction, 'beta.example');
      final stale = tester.widget<WorkPanelAction>(row).onPressed!;
      await tester.longPress(row);
      await tester.pumpAndSettle();
      expect(find.text('连接诊断'), findsNothing);
      await tester.tap(find.text('忘记节点'));
      await tester.pumpAndSettle();
      expect(removed, isEmpty);
      await tester.tap(find.text('忘记'));
      await tester.pumpAndSettle();
      expect(removed, [second]);
      stale();
      gate.complete();
      await tester.pumpAndSettle();
      expect(row, findsNothing);
      stale();
      await tester.tap(find.text('alpha.example'));
      await tester.pumpAndSettle();
      expect(opened, [first]);
    },
  );

  testWidgets(
    'diagnostics separates route from credentials and redacts failed checks',
    (tester) async {
      const channel = MethodChannel('rpi_work/app_info');
      final messenger = tester.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (call) async => '1.2.3');
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final node = _Node();
      await tester.pumpWidget(
        MaterialApp(
          home: Builder(
            builder: (context) => Scaffold(
              body: TextButton(
                onPressed: () => showNodeDiagnostics(context, node),
                child: const Text('open'),
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.text('open'));
      await tester.pumpAndSettle();
      expect(find.text('https://alpha.example'), findsOneWidget);
      expect(find.text('alpha'), findsOneWidget);
      expect(find.text('1.2.3'), findsOneWidget);
      expect(find.text('未知'), findsOneWidget);
      expect(find.text('0ac1def2'), findsOneWidget);
      expect(find.text('正在检查…'), findsOneWidget);
      node.check.completeError(Exception('private-error'));
      await tester.pumpAndSettle();
      expect(find.text('连接检查失败'), findsOneWidget);
      expect(find.textContaining('private-'), findsNothing);
      for (final pair in [('direct', '直连'), ('easytier', 'EasyTier')]) {
        node.lastConnectionRoute = pair.$1;
        final refresh = find.byTooltip('重新检查');
        await tester.ensureVisible(refresh);
        await tester.pumpAndSettle();
        await tester.tap(refresh);
        await tester.pumpAndSettle();
        expect(find.text(pair.$2), findsOneWidget);
        expect(find.text('rpi'), findsOneWidget);
        expect(find.text('0.1.0'), findsOneWidget);
        expect(find.textContaining(RegExp(r'连接成功 · \d+ 毫秒')), findsOneWidget);
      }
    },
  );
}
