import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/node_resource_configuration.dart';

import 'support/node_tls.dart';

const _id = 'management-test';
typedef _Reply = (int, Object?);
typedef _Handler = FutureOr<_Reply> Function(
  String method,
  String path,
  Json body,
);

Future<WorkNode> _connect(_Handler handler) async {
  final tls = await NodeTls.start();
  final hash = sha256
      .convert(utf8.encode('mobile-tls:$_id'))
      .toString()
      .substring(0, 16);
  final cookie = 'rpi_work_desktop_$hash=${'ab' * 32}';
  tls.server.listen((request) async {
    final path = request.uri.path;
    final text = await utf8.decoder.bind(request).join();
    final response = request.response;
    final _Reply reply;
    if (path == '/api/v1/health') {
      reply = (200, {'nodeId': _id, 'sharingEnabled': true});
    } else if (path == '/api/v1/auth/qr/redeem') {
      response.headers.add(
        HttpHeaders.setCookieHeader,
        '$cookie; Path=/; Secure; HttpOnly',
      );
      reply = (200, {'authenticated': true});
    } else if (request.headers.value(HttpHeaders.cookieHeader) != cookie ||
        request.headers.value('x-rpi-web') != '1') {
      reply = (401, {});
    } else if (path == '/api/v1/auth') {
      reply = (200, {'authenticated': true});
    } else {
      reply = await handler(
        request.method,
        path,
        text.isEmpty ? {} : jsonDecode(text) as Json,
      );
    }
    response.statusCode = reply.$1;
    response.headers.contentType = ContentType.json;
    response.write(jsonEncode(reply.$2));
    await response.close();
  });
  addTearDown(() => tls.server.close(force: true));
  final node = await tls.connect(_id);
  addTearDown(node.close);
  return node;
}

Json _summary() => {
  'sessionId': 's',
  'projectId': 'p',
  'status': 'idle',
  'updatedAt': 3,
  'lastSeq': 0,
};
Json _entry(String kind, String ref, {bool intact = true}) => {
  'name': ref,
  'scope': 'project',
  'reference': ref,
  'kind': kind,
  'facts': {
    'version': '1.0',
    'installed': true,
    'ownership': 'resource',
    'recordedDigest': 'digest',
    'observed': {'sha256': intact ? 'digest' : 'other'},
    'selectable': {
      if (kind == 'package')
        'main_package': <String, Object?>{}
      else
        '${kind}s': [ref],
    },
  },
};
Json _catalog() => {
  'resources': [
    _entry('package', 'pkg'),
    _entry('package', 'alt'),
    _entry('skill', 'skill'),
    _entry('extension', 'bad', intact: false),
  ],
};
Json _base() => {
  'mainPackage': 'pkg',
  'packageInstructions': ['KEEP'],
  'skills': <String>[],
  'extensions': <String>[],
  'tools': {
    'mode': 'only',
    'names': ['read'],
  },
  'supplementaryInstructions': 'keep\nexactly',
};
Json _desired(Json target) {
  Json ref(Object? r) => {'reference': r, 'identity': r};
  return {
    ...target,
    'mainPackage': ref(target['mainPackage']),
    'skills': (target['skills'] as List).map(ref).toList(),
    'extensions': (target['extensions'] as List).map(ref).toList(),
  };
}

void main() {
  test(
    'selection equality includes policy, order, duplicates and exact text',
    () {
      const empty = NodeResourceSelection.empty;
      final a = empty.edit(
        packageInstructions: ['a', 'b'],
        toolNames: ['x', 'y'],
        supplementaryInstructions: 'é ',
      );
      expect(
        a.sameAs(
          a.edit(packageInstructions: ['a', 'b'], toolNames: ['x', 'y']),
        ),
        isTrue,
      );
      expect(a.sameAs(a.edit(packageInstructions: ['b', 'a'])), isFalse);
      expect(a.sameAs(a.edit(toolNames: ['y', 'x'])), isFalse);
      expect(a.sameAs(a.edit(toolNames: ['x', 'y', 'y'])), isFalse);
      expect(a.sameAs(a.edit(supplementaryInstructions: 'é')), isFalse);
      expect(empty.sameAs(empty.edit(toolMode: 'none')), isFalse);
      for (final kind in ResourceKind.values) {
        expect(a.sameAs(a.choose(kind, 'item', empty)), isFalse);
      }
    },
  );

  test('instruction limit is in UTF-8 bytes including surrogate pairs', () {
    for (final value in [
      'a' * 65536,
      'a' * 65537,
      '好' * 21845,
      '好' * 21846,
      '😀' * 16384,
      '😀' * 16385,
      '\ud800' * 21846,
    ]) {
      final draft = NodeResourceSelection.empty.edit(
        supplementaryInstructions: value,
      );
      expect(draft.instructionsTooLong, utf8.encode(value).length > 65536);
    }
  });

  for (final (description, failedSave, conflict) in [
    ('failed refresh retains edits through a conflict', false, true),
    ('failed save recovery permits only an exact retry', true, false),
    ('a conflicting revision retires the unconfirmed operation ID', true, true),
  ]) {
    testWidgets(description, (tester) async {
      await tester.binding.setSurfaceSize(const Size(800, 1400));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.runAsync(() async {
        var offline = false;
        var revision = 4;
        var target = _base();
        final writes = <Json>[];
        final node = await _connect((method, path, body) {
          if (offline) return (503, {});
          if (path.endsWith('native-resources')) return (200, _catalog());
          if (method == 'GET') {
            return (200, {'revision': revision, 'selection': target});
          }
          writes.add(body);
          if (failedSave && writes.length == 1) {
            offline = true;
            return (503, {});
          }
          target = body['target'] as Json;
          revision++;
          return (
            200,
            {
              'operationId': body['operationId'],
              'expectedRevision': revision - 1,
              'resultRevision': revision,
              'status': 'applied',
            },
          );
        });
        await tester.pumpWidget(
          MaterialApp(
            home: Builder(
              builder: (context) => TextButton(
                onPressed: () => showNodeResourceConfiguration(
                  context,
                  node,
                  projectId: 'p',
                ),
                child: const Text('open'),
              ),
            ),
          ),
        );
        Future<void> tapAndWait(Finder finder) async {
          await tester.tap(finder);
          await tester.pump();
          for (var i = 0; i < 150; i++) {
            await Future<void>.delayed(const Duration(milliseconds: 10));
            await tester.pump(const Duration(milliseconds: 50));
            if (find.byType(LinearProgressIndicator).evaluate().isEmpty) {
              break;
            }
          }
          await tester.pumpAndSettle();
        }

        final reload = find.byIcon(Icons.refresh);
        final save = find.byType(FilledButton);
        final field = find.byType(TextField);
        void checkDraft({required bool writable}) {
          expect(
            tester.widget<TextField>(field).controller!.text,
            'draft\ntext',
          );
          expect(
            tester
                .widget<CheckboxListTile>(
                  find.widgetWithText(CheckboxListTile, 'alt'),
                )
                .value,
            isTrue,
          );
          expect(tester.widget<FilledButton>(save).onPressed != null, writable);
        }

        await tapAndWait(find.text('open'));
        await tester.tap(find.text('alt'));
        await tester.pump();
        await tester.enterText(field, 'draft\ntext');
        await tester.pump();
        checkDraft(writable: true);
        offline = !failedSave;
        await tapAndWait(failedSave ? save : reload);
        expect(find.textContaining('配置可能已过期'), findsOneWidget);
        checkDraft(writable: false);
        offline = false;
        await tapAndWait(reload);
        checkDraft(writable: true);
        if (failedSave) {
          expect(find.text('重试保存'), findsOneWidget);
          expect(tester.widget<TextField>(field).enabled, isFalse);
        }
        if (conflict) {
          revision++;
          target = {...target, 'supplementaryInstructions': 'remote'};
          await tapAndWait(reload);
          checkDraft(writable: false);
          await tapAndWait(reload);
          checkDraft(writable: false);
          await tapAndWait(find.text('保留草稿'));
          checkDraft(writable: true);
        }
        await tapAndWait(save);
        expect(field, findsNothing);
        expect(writes, hasLength(failedSave ? 2 : 1));
        if (failedSave && conflict) {
          expect(
            writes.last['operationId'],
            isNot(writes.first['operationId']),
          );
        } else if (failedSave) {
          expect(writes.last, writes.first);
        }
        expect(writes.last['expectedRevision'], conflict ? 5 : 4);
        expect(target['supplementaryInstructions'], 'draft\ntext');
        expect(target['mainPackage'], 'alt');
      });
    });
  }

  test(
    'resource changes respect reported tools, package paths and UTF-8 limits',
    () async {
      final node = await _connect((method, path, body) {
        if (path.endsWith('/sessions/s')) return (200, _summary());
        if (path.endsWith('/native-resources')) {
          final pkg = _entry('package', 'pkg');
          (pkg['facts'] as Json)['selectable'] = {
            'main_package': {
              'instructions': ['GUIDE.md', '../outside.md'],
            },
          };
          return (
            200,
            {
              'resources': [pkg],
            },
          );
        }
        return (
          200,
          {
            'readiness': 'verified',
            'operations': [],
            'actual': {
              'registeredTools': ['read', 'find'],
            },
            'configuration': {'revision': 3, 'desired': _desired(_base())},
          },
        );
      });
      final config = await node.resourceConfiguration('p', sessionId: 's');
      final saved = config.saved!;
      expect(config.instructionOptions('pkg'), ['GUIDE.md']);
      expect(config.isAvailable(ResourceKind.package, 'pkg'), isTrue);
      expect(config.isAvailable(ResourceKind.skill, 'pkg'), isFalse);
      expect(config.isAvailable(ResourceKind.package, 'missing'), isFalse);
      expect(
        config.canApply(
          saved.edit(toolNames: ['find'], packageInstructions: ['GUIDE.md']),
        ),
        isTrue,
      );
      expect(
        config.canApply(saved.edit(toolNames: ['not-registered'])),
        isFalse,
      );
      expect(config.canApply(saved.edit(toolNames: [])), isFalse);
      expect(config.canApply(saved.edit(toolMode: 'none')), isTrue);
      expect(
        config.canApply(saved.edit(packageInstructions: ['../outside.md'])),
        isFalse,
      );
      expect(
        config.canApply(saved.edit(supplementaryInstructions: '好' * 22000)),
        isFalse,
      );
      expect(
        config.canApply(saved.edit(supplementaryInstructions: '你好')),
        isTrue,
      );
    },
  );

  test(
    'capabilities and project mutations use node routes and validate receipts',
    () async {
      var wrong = false;
      final calls = <String>[];
      final node = await _connect((method, path, body) {
        calls.add('$method $path');
        if (path.endsWith('capabilities')) {
          return (
            200,
            {
              'supportedActions': ['session_metadata', 'fork'],
            },
          );
        }
        if (path.endsWith('rename')) {
          return (
            200,
            {
              'project': {
                'id': wrong ? 'x' : 'p',
                'name': body['name'],
                'path': '/p',
              },
            },
          );
        }
        return (200, {'ok': !wrong});
      });
      expect(await node.sessionManagementCapabilities(), {
        'session_metadata',
        'fork',
      });
      expect(
        (await node.renameProject('p', '  My project  ')).name,
        'My project',
      );
      await node.removeProject('p');
      expect(calls, [
        'GET /api/v1/capabilities',
        'POST /api/v1/projects/p/rename',
        'DELETE /api/v1/projects/p',
      ]);
      wrong = true;
      await expectLater(
        node.renameProject('p', 'Test'),
        throwsA(isA<NodeException>()),
      );
      await expectLater(node.removeProject('p'), throwsA(isA<NodeException>()));
      expect(() => node.removeProject('..'), throwsA(isA<NodeException>()));
    },
  );

  test(
    'delete checks the live record and reconciles a lost reply with one GET',
    () async {
      final calls = <String>[];
      final session = _summary();
      var removed = false;
      final node = await _connect((method, path, body) {
        calls.add('$method $path');
        if (method == 'DELETE') {
          removed = true;
          return (503, {});
        }
        return removed ? (404, {}) : (200, session);
      });
      for (final change in [
        {'activity': 'running'},
        {'activity': 'awaitingApproval'},
        {'status': 'running', 'activity': 'inactive'},
        {
          'latestSettlement': {'pendingResume': true},
        },
        {'activity': 'unknown'},
        {'pendingResume': true},
        {'projectId': 'other'},
      ]) {
        session
          ..clear()
          ..addAll(_summary())
          ..addAll(change);
        await expectLater(
          node.deleteSession('s', projectId: 'p'),
          throwsA(isA<NodeException>()),
        );
      }
      expect(calls.every((c) => c == 'GET /api/v1/sessions/s'), true);
      calls.clear();
      session
        ..clear()
        ..addAll(_summary());
      await node.deleteSession('s', projectId: 'p');
      expect(calls, [
        'GET /api/v1/sessions/s',
        'DELETE /api/v1/sessions/s',
        'GET /api/v1/sessions/s',
      ]);
    },
  );

  test(
    'share link pins the granted sharing read and uses only active Web origin',
    () async {
      var enabled = true, granted = true, localOnly = false;
      var source = 'bundled';
      Json? public;
      var address = 'http://web.example:13032/';
      final digest = 'ce' * 32;
      final calls = <Json>[];
      final node = await _connect((method, path, body) {
        if (method == 'GET' && path.endsWith('/components')) {
          return (
            200,
            [
              {
                'enabled': true,
                'source': source,
                'sha256': digest,
                'grants': [if (granted) 'node.sharing.read'],
                'manifest': {
                  'id': 'rpi-http',
                  'actions': {
                    'status': {
                      'capability': 'node.sharing.read',
                      'localOnly': localOnly,
                    },
                  },
                },
              },
            ],
          );
        }
        if (method == 'POST' && path.endsWith('/components/rpi-http/call')) {
          calls.add(body);
          return (
            200,
            {
              'nodeId': _id,
              'appUrl': 'https://app.example',
              'webPublicUrl': public,
              'web': {'enabled': enabled, 'listening': true, 'url': address},
            },
          );
        }
        return (404, {});
      });
      final link = await node.sessionWebLink('s&+');
      expect(link!.origin, 'http://web.example:13032');
      expect(link.queryParameters, {'session': 's&+'});
      expect(calls.single, {
        'action': 'status',
        'arguments': {},
        'expectedSha256': digest,
      });
      public = {
        'configured': 'https://configured.example:8443',
        'restartRequired': false,
      };
      expect(
        (await node.sessionWebLink('s'))!.origin,
        'https://configured.example:8443',
      );
      address = 'http://127.0.0.1:13032';
      expect(
        (await node.sessionWebLink('s'))!.origin,
        'https://configured.example:8443',
      );
      address = 'http://web.example:13032/';
      public['restartRequired'] = true;
      expect(
        (await node.sessionWebLink('s'))!.origin,
        'http://web.example:13032',
      );
      public = {
        'configured': 'https://configured.example/?auth=unsafe',
        'restartRequired': false,
      };
      await expectLater(
        node.sessionWebLink('s'),
        throwsA(isA<NodeException>()),
      );
      public = null;
      enabled = false;
      expect(await node.sessionWebLink('s'), isNull);
      enabled = true;
      for (final unsafe in [
        'https://web.example/?token=value',
        'https://user@web.example/',
        'http://127.0.0.1/',
        'http://[::ffff:127.0.0.1]/',
        'https://web.example/path',
        'https://web.example/#secret',
        'https://0x7f000001/',
        'https://web.example/\n',
        'https://web.example:0/',
      ]) {
        address = unsafe;
        await expectLater(
          node.sessionWebLink('s'),
          throwsA(isA<NodeException>()),
        );
      }
      final count = calls.length;
      granted = false;
      expect(await node.sessionWebLink('s'), isNull);
      granted = true;
      localOnly = true;
      expect(await node.sessionWebLink('s'), isNull);
      localOnly = false;
      source = 'installed';
      expect(await node.sessionWebLink('s'), isNull);
      expect(calls.length, count);
    },
  );

  test(
    'project draft preserves tool policy, instruction identity and revision',
    () async {
      var revision = 12;
      Json? selection = _base();
      final writes = <Json>[];
      final node = await _connect((method, path, body) {
        if (path.endsWith('/projects/p/native-resources')) {
          return (200, _catalog());
        }
        if (!path.endsWith('/projects/p/native-resource-config')) {
          return (404, {});
        }
        if (method == 'GET') {
          return (200, {'revision': revision, 'selection': selection});
        }
        writes.add(body);
        selection = (body['target'] as Json)['mainPackage'] == ''
            ? null
            : body['target'] as Json;
        revision++;
        return (
          200,
          {
            'status': 'applied',
            'operationId': body['operationId'],
            'expectedRevision': revision - 1,
            'resultRevision': revision,
          },
        );
      });
      final config = await node.resourceConfiguration('p');
      final saved = config.saved!;
      expect(config.resources.first.version, '1.0');
      expect(config.canApply(saved), false);
      expect(
        config.canApply(saved.choose(ResourceKind.extension, 'bad', saved)),
        false,
      );
      final alt = saved.choose(ResourceKind.package, 'alt', saved);
      expect(alt.packageInstructions, isEmpty);
      expect(
        alt.choose(ResourceKind.package, 'pkg', saved).packageInstructions,
        ['KEEP'],
      );
      final draft = saved.choose(ResourceKind.skill, 'skill', saved);
      await expectLater(
        node.applyResourceConfiguration(config, draft, isCurrent: () => false),
        throwsA(isA<NodeException>()),
      );
      expect(writes, isEmpty);
      await node.applyResourceConfiguration(config, draft);
      expect(writes.single['expectedRevision'], 12);
      expect(writes.single['target'], {
        ..._base(),
        'skills': ['skill'],
      });
      final latest = await node.resourceConfiguration('p');
      await node.applyResourceConfiguration(
        latest,
        NodeResourceSelection.empty,
      );
      expect(selection, isNull);
    },
  );

  test(
    'a matching project selection cannot confirm a different receipt',
    () async {
      var revision = 4;
      Json target = _base();
      final node = await _connect((method, path, body) {
        if (path.endsWith('native-resources')) return (200, _catalog());
        if (method == 'GET') {
          return (200, {'revision': revision, 'selection': target});
        }
        target = body['target'] as Json;
        revision++;
        return (
          200,
          {
            'operationId': 'another-operation',
            'expectedRevision': 4,
            'resultRevision': 5,
            'status': 'applied',
          },
        );
      });
      final config = await node.resourceConfiguration('p');
      final draft = config.saved!.choose(
        ResourceKind.skill,
        'skill',
        config.saved!,
      );
      await expectLater(
        node.applyResourceConfiguration(config, draft),
        throwsA(
          isA<NodeException>().having(
            (e) => e.outcomeUnknown,
            'unconfirmed',
            true,
          ),
        ),
      );
      expect(
        (await node.resourceConfiguration('p')).saved!.sameAs(draft),
        isTrue,
      );
    },
  );

  test(
    'retry after a lost reply reuses the complete project request',
    () async {
      var revision = 4;
      Json target = _base();
      final writes = <Json>[];
      final node = await _connect((method, path, body) {
        if (path.endsWith('native-resources')) return (200, _catalog());
        if (method == 'GET') {
          return (200, {'revision': revision, 'selection': target});
        }
        writes.add(body);
        if (writes.length == 1) return (503, {});
        target = body['target'] as Json;
        revision++;
        return (
          200,
          {
            'operationId': body['operationId'],
            'expectedRevision': 4,
            'resultRevision': 5,
            'status': 'applied',
          },
        );
      });
      final config = await node.resourceConfiguration('p');
      final draft = config.saved!.choose(
        ResourceKind.skill,
        'skill',
        config.saved!,
      );
      await expectLater(
        node.applyResourceConfiguration(config, draft),
        throwsA(
          isA<NodeException>().having(
            (e) => e.outcomeUnknown,
            'unconfirmed',
            true,
          ),
        ),
      );
      final latest = await node.resourceConfiguration('p');
      expect(latest.unconfirmed!.sameAs(draft), isTrue);
      await node.applyResourceConfiguration(latest, latest.unconfirmed!);
      expect(writes[0], writes[1]);
    },
  );

  test('session save validates current activity and confirms only the same operation', () async {
    var active = false, applying = false, unreadable = false;
    var revision = 2;
    Json desired = _desired(_base());
    final writes = <Json>[];
    final operations = <Json>[
      {'status': 'blocked', 'operationId': 'previous', 'expectedRevision': 2},
    ];
    final node = await _connect((method, path, body) {
      if (path.endsWith('/sessions/s')) {
        return (
          200,
          {..._summary(), 'activity': active ? 'running' : 'inactive'},
        );
      }
      if (path.endsWith('/projects/p/native-resources')) {
        return (200, _catalog());
      }
      if (!path.endsWith('/sessions/s/resources')) return (404, {});
      if (method == 'GET') {
        return (
          200,
          {
            'readiness': applying ? 'applying' : 'blocked',
            'operations': operations,
            'configuration': {
              'revision': revision,
              'desired': {
                ...desired,
                if (unreadable) 'supplementaryInstructions': null,
              },
            },
          },
        );
      }
      writes.add(body);
      desired = _desired(body['target'] as Json);
      revision++;
      final receipt = {
        'status': 'applied',
        'operationId': body['operationId'],
        'expectedRevision': revision - 1,
        'resultRevision': revision,
      };
      operations.add({...receipt, 'operationId': 'another-operation'});
      return (200, receipt);
    });
    applying = true;
    expect(
      (await node.resourceConfiguration('p', sessionId: 's')).applying,
      true,
    );
    applying = false;
    unreadable = true;
    expect(
      (await node.resourceConfiguration('p', sessionId: 's')).saved,
      isNull,
    );
    unreadable = false;
    final config = await node.resourceConfiguration('p', sessionId: 's');
    final draft = config.saved!.choose(
      ResourceKind.package,
      'alt',
      config.saved!,
    );
    active = true;
    await expectLater(
      node.applyResourceConfiguration(config, draft),
      throwsA(isA<NodeException>()),
    );
    expect(writes, isEmpty);
    active = false;
    await expectLater(
      node.applyResourceConfiguration(config, draft),
      throwsA(
        isA<NodeException>().having(
          (e) => e.outcomeUnknown,
          'unconfirmed',
          true,
        ),
      ),
    );
    expect(writes.single['expectedRevision'], 2);
    expect(writes.single['supersedesOperationId'], 'previous');
  });
}
