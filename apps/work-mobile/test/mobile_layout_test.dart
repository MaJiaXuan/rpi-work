import 'dart:async';
import 'dart:ui';

// ignore: deprecated_member_use
import 'package:flutter/material.dart'
    show FilledButton, InputBorder, OutlinedButton, TextField, Theme, ValueKey;
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/main.dart';
import 'package:work_mobile/src/conversation/conversation.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_controls.dart';

import 'support/empty_recent_nodes.dart';

void main() {
  for (final brightness in Brightness.values) {
    for (final size in [
      const Size(320, 568),
      const Size(390, 844),
      const Size(568, 320),
      const Size(744, 1133),
      const Size(1280, 800),
    ]) {
      for (final scale in [1.0, 2.0]) {
        testWidgets('pairing actions fit $size at ${scale}x in $brightness', (
          tester,
        ) async {
          tester.view.devicePixelRatio = 1;
          tester.view.physicalSize = size;
          final platform = tester.platformDispatcher;
          platform.platformBrightnessTestValue = brightness;
          platform.textScaleFactorTestValue = scale;
          addTearDown(tester.view.resetPhysicalSize);
          addTearDown(tester.view.resetDevicePixelRatio);
          addTearDown(platform.clearPlatformBrightnessTestValue);
          addTearDown(platform.clearTextScaleFactorTestValue);
          await tester.pumpWidget(
            WorkMobileApp(
              home: WorkHome(
                recentNodes: EmptyRecentNodes(),
                discover: () async => [],
              ),
            ),
          );
          await tester.pumpAndSettle();
          final composer = find.byKey(const ValueKey('welcome-composer'));
          expect(composer.hitTestable(), findsOneWidget);
          await tester.tap(find.byTooltip('节点连接'));
          await tester.pumpAndSettle();
          final camera = find.text('打开相机');
          final gallery = find.text('从相册选取');
          for (final label in [camera, gallery]) {
            final button = find.ancestor(
              of: label,
              matching: find.byWidgetPredicate(
                (widget) => widget is FilledButton || widget is OutlinedButton,
              ),
            );
            await tester.ensureVisible(button);
            await tester.pumpAndSettle();
            expect(label.hitTestable(), findsOneWidget);
            expect(
              tester.getSize(button).shortestSide,
              greaterThanOrEqualTo(44),
            );
            if (scale == 1) {
              expect(tester.getRect(button).bottom, lessThan(size.height));
            }
          }
          final theme = Theme.of(tester.element(camera));
          final dark = brightness == Brightness.dark;
          expect(
            theme.scaffoldBackgroundColor,
            Color(dark ? 0xff212121 : 0xffffffff),
          );
          expect(
            theme.appBarTheme.backgroundColor,
            Color(dark ? 0xff191919 : 0xfff0f0f0),
          );
          expect(tester.takeException(), isNull);
        });
      }
    }
  }

  testWidgets(
    'tablet separates node discovery and centers login above the keyboard',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1024, 768);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetViewInsets);
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkHome(
            recentNodes: EmptyRecentNodes(),
            discover: () async => [],
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('节点连接'));
      await tester.pumpAndSettle();
      final recent = tester.getRect(find.text('最近连接'));
      final camera = tester.getRect(find.text('打开相机'));
      expect(camera.left, greaterThan(recent.right));

      await tester.tap(find.text('用户名和密码登录'));
      await tester.pumpAndSettle();
      final panel = find.byType(WorkPanel);
      expect(tester.getRect(panel).center, const Offset(512, 384));
      tester.view.viewInsets = const FakeViewPadding(bottom: 320);
      await tester.pumpAndSettle();
      expect(tester.getRect(panel).bottom, lessThanOrEqualTo(448));
      expect(find.byTooltip('关闭').hitTestable(), findsOneWidget);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'the composer is usable with a keyboard and an idle realtime subscription',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(320, 568);
      tester.view.viewInsets = const FakeViewPadding(bottom: 248);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetViewInsets);
      final node = _IdleNode();
      final submission = SessionSubmission()..changeDraft('Draft to send');
      await tester.pumpWidget(
        WorkMobileApp(
          home: ConversationScreen(
            node: node,
            session: _IdleNode.session,
            submission: submission,
            close: () {},
            authorizationLost: () => fail('Unexpected logout'),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.byTooltip('已连接'), findsOneWidget);
      final input = tester.widget<TextField>(find.byType(TextField));
      expect(input.decoration?.enabledBorder, InputBorder.none);
      expect(input.decoration?.focusedBorder, InputBorder.none);
      final send = find.byTooltip('发送消息');
      expect(send.hitTestable(), findsOneWidget);
      await tester.tap(send);
      await tester.pumpAndSettle();
      expect(node.submitted, 'Draft to send');
      expect(submission.draft, isEmpty);
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const WorkMobileApp());
      unawaited(node.stream.close());
      await tester.pump();
    },
  );
}

class _IdleNode extends Fake implements WorkNode {
  @override
  bool get keepsHistory => false;

  @override
  final origin = Uri.parse('https://workstation.example:13031');

  @override
  final nodeId = 'workstation-fixture';

  static const session = SessionSummary(
    id: 'session',
    title: 'Mobile chat',
    status: 'idle',
    updatedAt: 0,
    lastSeq: 7,
    pinned: false,
    archived: false,
  );
  final stream = StreamController<WireEvent>.broadcast();
  String? submitted;

  @override
  Future<SessionSummary> getSession(String id) async => session;

  @override
  Future<SessionSummary> openSession(String id) async => session;

  @override
  Future<SessionAccess> access(String id) async => const SessionAccess(
    commands: {'prompt'},
    snapshotLimit: false,
    dialogReply: false,
  );

  @override
  Future<SessionSnapshot> snapshot(String id, {int? limit}) async =>
      const SessionSnapshot(
        sessionId: 'session',
        status: 'idle',
        lastSeq: 7,
        messages: [
          {'role': 'assistant', 'content': 'Saved message'},
        ],
        events: [],
        pendingDialogs: [],
        hasMore: false,
      );

  @override
  Stream<WireEvent> events(
    String id, {
    required int afterSeq,
    void Function()? onSubscribed,
  }) {
    if (onSubscribed != null) scheduleMicrotask(onSubscribed);
    return stream.stream;
  }

  @override
  Future<void> prompt(String id, String text) async {
    submitted = text;
  }
}
