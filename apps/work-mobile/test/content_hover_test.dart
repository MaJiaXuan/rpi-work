import 'dart:convert';
import 'dart:io';

import 'package:flutter/gestures.dart';
import 'package:work_mobile/src/conversation/transcript.dart';

import 'package:crypto/crypto.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/project_browser.dart';

import 'package:work_mobile/src/work_language.dart';

import 'content_actions_test.dart' show captureCopies, message, showContent;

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
      'files' => {
        'path': '',
        'entries': [
          for (final name in ['a.txt', 'b.txt'])
            {'path': name, 'name': name, 'kind': 'file', 'size': 1},
        ],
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

Future<void> hoverAndClick(
  WidgetTester t,
  Finder target,
  String label, {
  bool alwaysVisible = false,
}) async {
  final button = find.byTooltip(label);
  expect(button, alwaysVisible ? findsOneWidget : findsNothing);
  final bounds = t.getRect(target);
  final mouse = await t.createGesture(kind: PointerDeviceKind.mouse);
  await mouse.addPointer(location: Offset.zero);
  await mouse.moveTo(bounds.center);
  await t.pumpAndSettle();
  expect(t.getRect(target), bounds);
  expect(button.hitTestable(), findsOneWidget);
  expect(
    t.getSemantics(button),
    isSemantics(
      hasFocusAction: true,
      isButton: true,
      hasTapAction: true,
      isEnabled: true,
      hasEnabledState: true,
      isFocusable: true,
      tooltip: label,
    ),
  );
  final point = t.getCenter(button);
  await mouse.moveTo(point);
  await t.pump();
  await mouse.down(point);
  await mouse.up();
  await t.pump();
  await mouse.removePointer();
  await t.pumpAndSettle();
  expect(button, alwaysVisible ? findsOneWidget : findsNothing);
  expect(t.getRect(target), bounds);
}

void main() {
  testWidgets(
    'mouse uses the always-visible copy action without duplicate buttons',
    (t) async {
      final copies = captureCopies(t);
      await showContent(
        t,
        ChatMessageTile(message: message({'role': 'user', 'content': 'hello'})),
      );
      await hoverAndClick(
        t,
        find.byType(SelectableText),
        'Copy message',
        alwaysVisible: true,
      );
      expect(copies, ['hello']);
      expect(find.byIcon(Icons.more_horiz), findsNothing);
    },
  );

  testWidgets('reply hover quotes the original Markdown', (t) async {
    final quotes = <String>[];
    await showContent(
      t,
      ChatMessageTile(
        message: message({'role': 'assistant', 'content': '**a**\nb'}),
        onQuoteInComposer: quotes.add,
      ),
    );
    await hoverAndClick(
      t,
      find.byType(SelectionArea).first,
      'Quote in composer',
      alwaysVisible: true,
    );
    expect(quotes, ['> **a**\n> b\n\n']);
  });

  testWidgets('file hover copies only the pointed row without opening it', (
    t,
  ) async {
    final node = (await t.runAsync(_browserNode))!;
    final copies = captureCopies(t);
    await t.runAsync(() async {
      await t.pumpWidget(
        WorkLanguageScope(
          language: WorkLanguage.english,
          select: (_) async => true,
          child: MaterialApp(
            home: Scaffold(
              body: ProjectBrowserPane(
                node: node,
                projectId: 'one',
                authorizationLost: () => fail('authorization lost'),
              ),
            ),
          ),
        ),
      );
      for (var i = 0; i < 150 && find.text('b.txt').evaluate().isEmpty; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 10));
        await t.pump();
      }
    });
    await hoverAndClick(t, find.text('b.txt'), 'Copy relative path');
    expect(copies, ['b.txt']);
    expect(find.byTooltip('b.txt').hitTestable(), findsOneWidget);
  });
}
