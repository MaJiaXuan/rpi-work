import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rpi_node/rpi_node.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/project_browser.dart';

import 'support/node_network.dart';
import 'support/node_tls.dart';

const _nodeId = 'node-fixture';
const _sessionId = 'session-fixture';
const _protocol = 'rpi-work.realtime.v1';
const _capabilities = <String, Object>{
  'jsonText': true,
  'binary': false,
  'commandQueries': true,
  'maxMessageBytes': 2 * 1024 * 1024,
  'maxEventsPerFrame': 256,
};
final _ticket = 'ab' * 32;
final _token = 'cd' * 32;
final _nodeHash = sha256
    .convert(utf8.encode('mobile-tls:$_nodeId'))
    .toString()
    .substring(0, 16);
final _cookie = 'rpi_work_desktop_$_nodeHash=$_token';

Json _cachedSummary(String id) => {
  'sessionId': id,
  'title': 'Session $id',
  'status': 'idle',
  'updatedAt': id == _sessionId ? 2 : 1,
  'lastSeq': 1,
};

Json? _cacheReply(Uri uri, String _) => switch (uri.pathSegments.last) {
  'projects' => {'projects': []},
  'sessions' => {
    'sessions': [_cachedSummary(_sessionId), _cachedSummary('other')],
  },
  'snapshot' => {
    'sessionId': uri.pathSegments[uri.pathSegments.length - 2],
    'lastSeq': 1,
    'messages': [
      {'role': 'user', 'content': 'saved'},
    ],
  },
  _sessionId => {..._cachedSummary(_sessionId), 'ok': true},
  _ => null,
};

final _testBinding = {
  'relay': 'tcp://relay.invalid:1234',
  'network': "work-${'a' * 32}",
  'credential': 'A' * 43 + '=',
  'id': '12345678-aaaa-aaaa-aaaa-111111111111',
  'port': 13033,
};

class _RetryStorage extends Fake implements FlutterSecureStorage {
  final storage = const FlutterSecureStorage();
  bool fail = false;

  @override
  dynamic noSuchMethod(Invocation invocation) {
    if (invocation.memberName == #read) {
      return storage.read(key: invocation.namedArguments[#key] as String);
    }
    if (invocation.memberName == #write) {
      if (fail) return Future<void>.error(Exception('storage locked'));
      return storage.write(
        key: invocation.namedArguments[#key] as String,
        value: invocation.namedArguments[#value] as String,
      );
    }
    return super.noSuchMethod(invocation);
  }
}

class _CannotSave extends Fake implements FlutterSecureStorage {
  bool called = false;
  @override
  dynamic noSuchMethod(Invocation i) {
    if (i.memberName == #read) {
      return Future<String?>.error(Exception('keychain unavailable'));
    }
    if (i.memberName == #write) {
      called = true;
      return Future<void>.error(Exception('fixture storage unavailable'));
    }
    return super.noSuchMethod(i);
  }
}

void main() {
  setUpAll(loadNodeNetwork);
  test(
    'reads model window and pages timings for the requested reply only',
    () async {
      final fixture = await _Fixture.start(
        reply: (uri, body) {
          if (uri.path.endsWith('/commands')) {
            return {
              'type': 'response',
              'command': 'get_available_models',
              'success': true,
              'data': {
                'models': [
                  {'id': 'm', 'provider': 'p', 'contextWindow': 128000},
                ],
              },
            };
          }
          final query = jsonDecode(body) as Json;
          final done = query['cursor'] == 'next';
          return {
            'scannedBytes': done ? 20 : 10,
            'totalBytes': 20,
            'complete': done,
            'cursor': done ? null : 'next',
            'timings': [
              if (done) {'finalEntryId': 'reply', 'elapsedMs': 1234},
            ],
          };
        },
      );
      final node = await fixture.connect();
      expect((await node.runtimeModels('new')).single.contextWindow, 128000);
      expect(
        await node.runTiming('new', 'reply'),
        const Duration(milliseconds: 1234),
      );
      final request = fixture.requests.last;
      expect(request.path, '/api/v1/sessions/new/run-timings/query');
      expect(request.method, 'POST');
      expect(jsonDecode(request.body), {
        'entryIds': ['reply'],
        'cursor': 'next',
      });
      await expectLater(
        node.runTiming('new', 'other'),
        throwsA(isA<NodeException>()),
      );
    },
  );

  test(
    'agent discovery, creation and readback keep ACP scoped to its backend',
    () async {
      String binding = 'pi';
      final bodies = <Json>[];
      final fixture = await _Fixture.start(
        reply: (uri, body) {
          switch (uri.path) {
            case '/api/v1/sessions/$_sessionId/access':
              return {
                'descriptor': {
                  'identity': {'protocol': 'acp'},
                },
                'supportedCommands': ['prompt', 'abort'],
                'snapshotLimit': false,
                'dialogReply': false,
              };
            case '/api/v1/agent-backends':
              return {
                'backends': [
                  {'id': 'pi', 'name': 'Pi', 'available': true},
                ],
              };
            case '/api/v1/sessions':
              bodies.add(jsonDecode(body) as Json);
              return {'sessionId': _sessionId};
            case '/api/v1/sessions/$_sessionId/agent-binding':
              return {'backend': binding};
            case '/api/v1/sessions/$_sessionId/configuration':
              if (body.isNotEmpty) {
                bodies.add(jsonDecode(body) as Json);
                return {'accepted': true};
              }
              return {
                'protocol': 'acp',
                'supportedCommands': <String>[],
                'configOptions': [
                  {
                    'type': 'select',
                    'id': 'private-id',
                    'category': 'model',
                    'currentValue': 'group/one',
                    'options': [
                      {
                        'group': 'g',
                        'options': [
                          {'name': 'One', 'value': 'group/one'},
                        ],
                      },
                    ],
                  },
                ],
              };
          }
          return null;
        },
      );
      final node = await fixture.connect();
      expect((await node.agentBackends()).single.id, 'pi');
      expect((await node.access(_sessionId)).protocol, 'acp');
      expect(await node.createAgentSession('p', 'pi'), _sessionId);
      expect(bodies.single, {'projectId': 'p', 'backend': 'pi'});
      final option = (await node.runtimeConfiguration(_sessionId))
          .options
          .single;
      expect(option.category, 'model');
      await node.setRuntimeOption(
        _sessionId,
        option.id,
        option.choices.single.value,
      );
      expect(bodies.last, {'configId': 'private-id', 'value': 'group/one'});
      binding = 'rpi';
      await expectLater(
        node.createAgentSession('p', 'pi'),
        throwsA(
          isA<NodeException>().having(
            (e) => e.outcomeUnknown,
            'readback',
            true,
          ),
        ),
      );
      expect(bodies.length, 3);
    },
  );

  test(
    'legacy nodes only offer RPI and keep the original creation body',
    () async {
      final fixture = await _Fixture.start(
        reply: (uri, body) {
          if (uri.path == '/api/v1/sessions') {
            expect(jsonDecode(body), {'projectId': 'p'});
            return {'sessionId': _sessionId};
          }
          return null;
        },
      );
      final node = await fixture.connect();
      expect((await node.agentBackends()).single.id, 'rpi');
      expect(await node.createSession('p'), _sessionId);
    },
  );
  test(
    'welcome lists configured providers and reads levels without a session',
    () async {
      final fixture = await _Fixture.start(
        reply: (uri, body) {
          if (uri.path.endsWith('/commands')) {
            return {
              'type': 'response',
              'command': (jsonDecode(body) as Json)['type'],
              'success': true,
              'data': <String, Object?>{},
            };
          }
          if (uri.path != '/api/v1/providers') return null;
          return {
            'modelCapabilities': true,
            'defaults': {
              'provider': 'first',
              'model': 'shared',
              'thinkingLevel': 'high',
            },
            'providers': [
              {
                'id': 'first',
                'definition': {
                  'models': [
                    {
                      'id': 'shared',
                      'name': 'First',
                      'supportedThinkingLevels': ['low', 'high'],
                    },
                    {'id': 'chat', 'reasoning': false},
                  ],
                },
              },
              {'id': 'second', 'storedCredential': 'apiKey'},
            ],
            'availableModels': [
              {'id': 'shared', 'provider': 'second'},
              {'id': 'hidden', 'provider': 'other'},
            ],
          };
        },
      );
      final node = await fixture.connect();
      final options = await node.runtimeCatalog();
      expect(options.model, ('first', 'shared'));
      expect(options.thinking, 'high');
      expect(options.models.map((m) => m.name), ['First', 'chat', 'shared']);
      expect(options.levels[('first', 'shared')], ['low', 'high']);
      expect(options.levels[('first', 'chat')], isEmpty);
      expect(options.levels[('second', 'shared')], isNull);
      final request = fixture.requests.skip(3).single;
      expect(request.method, 'GET');
      expect(request.path, '/api/v1/providers');
      expect(request.query, 'modelCapabilities=1');
      await node.setRuntimeModel(
        'new',
        options.models.first,
        rememberDefault: true,
      );
      await node.setRuntimeThinking('new', 'high', rememberDefault: true);
      await node.setRuntimeThinking('new', 'low');
      final changes = fixture.requests
          .skip(4)
          .map((r) => jsonDecode(r.body) as Json)
          .toList();
      expect(changes.first, {
        'type': 'set_model',
        'modelId': 'shared',
        'provider': 'first',
        'rememberDefault': true,
      });
      expect(changes[1], {
        'type': 'set_thinking_level',
        'level': 'high',
        'rememberDefault': true,
      });
      expect(changes[2].containsKey('rememberDefault'), isFalse);
    },
  );

  test("failed secure write does not report a saved binding", () async {
    final dir = await Directory.systemTemp.createTemp();
    addTearDown(() => dir.delete(recursive: true));
    final storage = _CannotSave();
    final store = RecentNodes(directory: () async => dir, credentials: storage);
    final fixture = await _Fixture.start();
    final node = await fixture.connect();
    final other = await Directory.systemTemp.createTemp();
    addTearDown(() => other.delete(recursive: true));
    FlutterSecureStorage.setMockInitialValues({});
    const working = FlutterSecureStorage();
    final previous = RecentNodes(
      directory: () async => other,
      credentials: working,
    );
    await previous.remember(await fixture.connect());
    final entry = (await previous.load()).single;
    final key = 'work-node-${entry.key}';
    final data = jsonDecode((await working.read(key: key))!) as Json;
    await working.write(
      key: key,
      value: jsonEncode({...data, 'easyTier': _testBinding}),
    );
    final authorized = previous.open(entry);
    addTearDown(authorized.close);
    await authorized.checkConnection();
    node.renewFrom(authorized);
    expect(node.bindingId, '12345678');
    await store.remember(node);
    expect(storage.called, isTrue);
    final locked = RecentNodes(
      directory: () async => other,
      credentials: storage,
    );
    expect((await locked.load()).single.hasSavedBinding, isNull);
    expect(node.bindingSaved, isFalse);
    expect(await store.load(), isEmpty);
  });
  test('a verified reconnect moves a saved binding to a new domain without reissuing it', () async {
    final dir = await Directory.systemTemp.createTemp();
    addTearDown(() => dir.delete(recursive: true));
    FlutterSecureStorage.setMockInitialValues({});
    final storage = _RetryStorage();
    final store = RecentNodes(directory: () async => dir, credentials: storage);
    final fixture = await _Fixture.start();
    await store.remember(await fixture.connect());
    final entry = (await store.load()).single;
    final key = 'work-node-${entry.key}';
    final initial = jsonDecode((await storage.read(key: key))!) as Json;
    await storage.write(
      key: key,
      value: jsonEncode({...initial, 'easyTier': _testBinding}),
    );
    final restored = store.open(entry);
    addTearDown(restored.close);
    final routes = [
      {'mode': 'p2p', 'url': 'wss://renamed.example/path'},
    ];
    fixture.bindingRoutes = {'id': _testBinding['id'], 'routes': routes};
    storage.fail = true;
    await restored.checkConnection();
    expect(restored.bindingSaved, isFalse);
    storage.fail = false;
    await restored.checkConnection();
    expect(restored.bindingSaved, isTrue);
    expect(fixture.checkedBinding, _testBinding['id']);
    final saved = jsonDecode((await storage.read(key: key))!) as Json;
    expect(saved, {
      ...initial,
      'easyTier': {
        ..._testBinding,
        'relay': routes.first['url'],
        'routes': routes,
      },
    });
    final reopened = store.open(entry);
    addTearDown(reopened.close);
    fixture.bindingRoutes = {
      'id': 'other',
      'routes': [
        {'mode': 'relay', 'url': 'wss://wrong.example'},
      ],
    };
    await reopened.checkConnection();
    expect(reopened.fullBindingId, _testBinding['id']);
    expect(jsonDecode((await storage.read(key: key))!), saved);
  });

  test(
    "ordinary QR renewal keeps a previously restored device binding",
    () async {
      final dir = await Directory.systemTemp.createTemp();
      addTearDown(() => dir.delete(recursive: true));
      FlutterSecureStorage.setMockInitialValues({});
      const storage = FlutterSecureStorage();
      final store = RecentNodes(
        directory: () async => dir,
        credentials: storage,
      );
      final fixture = await _Fixture.start();
      final node = await fixture.connect();
      await store.remember(node);
      final entry = (await store.load()).single;
      final key = 'work-node-${entry.key}';
      final record = jsonDecode((await storage.read(key: key))!) as Json;
      record['easyTier'] = _testBinding;
      await storage.write(key: key, value: jsonEncode(record));
      final restored = store.open(entry);
      addTearDown(restored.close);
      await restored.checkConnection();
      expect(restored.hasRemoteCredential, isTrue);
      final normal = await fixture.connect();
      restored.renewFrom(normal);
      expect(restored.hasRemoteCredential, isTrue);
      await store.remember(restored);
      final saved = jsonDecode((await storage.read(key: key))!) as Json;
      expect(saved.containsKey('easyTier'), isTrue);
      expect((await store.load()).single.hasSavedBinding, isTrue);
      final cold = await fixture.connect();
      await store.remember(cold);
      expect(cold.bindingSaved, isTrue);
      expect(cold.bindingId, '12345678');
      final catalog = await File('${dir.path}/node-history-v1/connections.json')
          .readAsString();
      expect(catalog, isNot(contains('easyTier')));
    },
  );
  test(
    'route reports a verified EasyTier forward only after TLS succeeds',
    () async {
      final fixture = await _Fixture.start();
      final relay = await HttpServer.bindSecure(
        InternetAddress.loopbackIPv4,
        0,
        SecurityContext()
          ..useCertificateChain('test/support/node_test_cert.pem')
          ..usePrivateKey('test/support/node_test_key.pem'),
      );
      addTearDown(() => relay.close(force: true));
      relay.listen((request) => request.response.close());
      final unused = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
      final origin = Uri.parse('https://127.0.0.1:${unused.port}');
      await unused.close();
      final routes = <String>[];
      for (final valid in [false, true]) {
        final client = pinnedNodeClient(
          origin,
          valid ? fixture.tls.certSha256 : '0' * 64,
          relayPort: () async {
            expect(routes, isEmpty);
            return relay.port;
          },
          onConnected: routes.add,
        );
        try {
          final request = client.getUrl(origin);
          if (valid) {
            await (await (await request).close()).drain<void>();
            expect(routes, ['easytier']);
          } else {
            await expectLater(request, throwsA(isA<HandshakeException>()));
            expect(routes, isEmpty);
          }
        } finally {
          client.close(force: true);
        }
      }
    },
  );

  test('clear waits behind a snapshot already writing to disk', () async {
    final folder = await Directory.systemTemp.createTemp('workrpi-writing.');
    addTearDown(() => folder.delete(recursive: true));
    FlutterSecureStorage.setMockInitialValues({});
    final started = Completer<void>();
    final release = Completer<void>();
    var hold = false;
    final store = RecentNodes(
      directory: () async {
        if (hold) {
          hold = false;
          started.complete();
          await release.future;
        }
        return folder;
      },
    );
    final node = await (await _Fixture.start(reply: _cacheReply)).connect();
    await store.remember(node);
    hold = true;
    await node.snapshot(_sessionId);
    await started.future.timeout(const Duration(seconds: 5));
    final clearing = store.clearOfflineStorage(node.recentNode);
    release.complete();
    await clearing;
    expect((await store.inspectOfflineStorage(node.recentNode)).bytes, 0);
  });

  for (final action in ['delete', 'clear', 'forget']) {
    test(
      '$action blocks stale catalog, direct and prefetch writes for one node',
      () async {
        final folder = await Directory.systemTemp.createTemp(
          'workrpi-offline.',
        );
        addTearDown(() => folder.delete(recursive: true));
        FlutterSecureStorage.setMockInitialValues({});
        const credentials = FlutterSecureStorage();
        final store = RecentNodes(directory: () async => folder);
        final release = Completer<void>();
        final held = Completer<void>();
        var holding = false;
        var count = 0;
        final fixture = await _Fixture.start(
          reply: (uri, body) async {
            if (holding &&
                (uri.path.endsWith('/sessions') ||
                    uri.path.endsWith('/$_sessionId/snapshot'))) {
              if (++count == 3) held.complete();
              await release.future;
            }
            return _cacheReply(uri, body);
          },
        );
        final node = await fixture.connect();
        expect(node.lastConnectionRoute, 'direct');
        expect(node.hasRemoteCredential, isFalse);
        final other = await (await _Fixture.start(reply: _cacheReply))
            .connect();
        await store.remember(other);
        final otherCatalog = await other.catalog();
        await other.cacheRecentSessions(otherCatalog);
        expect(
          (await other.cachedCatalog())!.syncedAt?.millisecondsSinceEpoch,
          otherCatalog.syncedAt!.millisecondsSinceEpoch,
        );
        expect((await other.cachedSnapshot(_sessionId))!.syncedAt, isNotNull);
        await store.remember(node);
        final entry = node.recentNode;
        final second = store.open(entry);
        addTearDown(second.close);
        expect(second.lastConnectionRoute, isNull);
        final catalog = await node.catalog();
        await node.snapshot(_sessionId);
        await node.snapshot('other');
        final before = await store.inspectOfflineStorage(entry);
        expect(before.catalogBytes, greaterThan(0));
        expect(before.bytes, greaterThan(before.catalogBytes!));
        expect(
          before.snapshots.map((s) => s.title),
          unorderedEquals(['Session $_sessionId', 'Session other']),
        );
        if (action == 'delete') {
          await expectLater(
            node.deleteSession(_sessionId, projectId: 'changed'),
            throwsA(isA<NodeException>()),
          );
          expect(await node.cachedSnapshot(_sessionId), isNotNull);
          expect((await node.cachedCatalog())!.sessions, hasLength(2));
        }
        holding = true;
        final direct = second.snapshot(_sessionId);
        final late = node.catalog();
        final warming = node.cacheRecentSessions(catalog);
        try {
          await held.future.timeout(const Duration(seconds: 5));
          await node.cacheRecentSessions(catalog);
          switch (action) {
            case 'delete':
              await node.deleteSession(_sessionId, projectId: null);
            case 'clear':
              await store.clearOfflineStorage(entry);
            case 'forget':
              await store.forget(entry);
          }
        } finally {
          release.complete();
        }
        await direct;
        await warming;
        await node.cacheRecentSessions(await late);
        final after = await store.inspectOfflineStorage(entry);
        expect(await node.cachedSnapshot(_sessionId), isNull);
        if (action == 'delete') {
          expect(after.snapshots.single.title, 'Session other');
          expect((await node.cachedCatalog())!.sessions.single.id, 'other');
          expect(await node.cachedSnapshot('other'), isNotNull);
        } else {
          expect(after.bytes, 0);
          expect(await node.cachedCatalog(), isNull);
        }
        if (action == 'forget') await store.remember(node);
        expect(
          await credentials.containsKey(key: 'work-node-${entry.key}'),
          action != 'forget',
        );
        expect((await store.load()).map((e) => e.key), [
          if (action != 'forget') entry.key,
          other.recentNode.key,
        ]);
        expect(
          await credentials.containsKey(
            key: 'work-node-${other.recentNode.key}',
          ),
          isTrue,
        );
        expect(await other.cachedSnapshot(_sessionId), isNotNull);
        expect((await other.cachedCatalog())!.sessions, hasLength(2));
        if (action == 'clear') {
          await node.cacheRecentSessions(await node.catalog());
          expect(await node.cachedSnapshot(_sessionId), isNotNull);
        }
      },
    );
  }

  test('offline cache follows a native host whose cursor has reset', () async {
    final folder = await Directory.systemTemp.createTemp('rpi-mobile-cache.');
    addTearDown(() => folder.delete(recursive: true));
    FlutterSecureStorage.setMockInitialValues({});
    var sequence = 40;
    var updatedAt = 100;
    var message = 'before restart';
    var status = 'ready';
    Completer<void>? heldSnapshot;
    final receivedHeldSnapshot = Completer<void>();
    final fixture = await _Fixture.start(
      reply: (uri, _) async {
        final payload = {
          'sessionId': uri.pathSegments[uri.pathSegments.length - 2],
          'lastSeq': sequence,
          'messages': [
            {'role': 'user', 'content': message},
          ],
        };
        if (uri.pathSegments.last == 'snapshot' && heldSnapshot != null) {
          final hold = heldSnapshot!;
          heldSnapshot = null;
          receivedHeldSnapshot.complete();
          await hold.future;
        }
        return switch (uri.pathSegments.last) {
          'projects' => {'projects': const []},
          'sessions' => {
            'sessions': [
              {
                'sessionId': _sessionId,
                'title': 'Recent work',
                'status': status,
                'updatedAt': updatedAt,
                'lastSeq': sequence,
              },
            ],
          },
          'snapshot' => payload,
          _ => null,
        };
      },
    );
    final node = await fixture.connect();
    await RecentNodes(directory: () async => folder).remember(node);

    Future<void> prefetchAndCheck() async {
      await node.cacheRecentSessions(await node.catalog());
      for (var tries = 0; tries < 100; tries++) {
        final cached = await node.cachedSnapshot(_sessionId);
        if (cached?.messages.single['content'] == message) {
          expect(cached!.lastSeq, sequence);
          return;
        }
        await Future<void>.delayed(const Duration(milliseconds: 10));
      }
      fail('Offline cache still has a previous host snapshot');
    }

    await prefetchAndCheck();
    sequence = 1;
    updatedAt++;
    message = 'after restart';
    await prefetchAndCheck();
    updatedAt++;
    message = 'another host with the same cursor';
    await prefetchAndCheck();

    final snapshots = fixture.requests
        .where((request) => request.path.endsWith('/snapshot'))
        .length;
    await node.cacheRecentSessions(await node.catalog());
    expect(
      fixture.requests.where((request) => request.path.endsWith('/snapshot')),
      hasLength(snapshots),
    );

    status = 'offline';
    sequence = 0;
    await node.cacheRecentSessions(await node.catalog());
    expect(
      fixture.requests.where((request) => request.path.endsWith('/snapshot')),
      hasLength(snapshots),
    );

    final release = Completer<void>();
    heldSnapshot = release;
    final delayed = node.snapshot(_sessionId);
    await receivedHeldSnapshot.future.timeout(const Duration(seconds: 5));
    message = 'latest direct snapshot';
    try {
      await node.snapshot(_sessionId);
    } finally {
      release.complete();
    }
    await delayed;

    // This write follows all prior cache writes in the same queue.
    const barrier = 'cache-write-barrier';
    await node.snapshot(barrier);
    for (var tries = 0; tries < 100; tries++) {
      if (await node.cachedSnapshot(barrier) != null) break;
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
    expect(await node.cachedSnapshot(barrier) != null, true);
    expect(
      (await node.cachedSnapshot(_sessionId))?.messages.single['content'],
      message,
    );
  });

  test(
    'cache warming keeps the newest catalog received during a download',
    () async {
      final folder = await Directory.systemTemp.createTemp(
        'rpi-mobile-prefetch.',
      );
      addTearDown(() => folder.delete(recursive: true));
      FlutterSecureStorage.setMockInitialValues({});
      var sequence = 1;
      final firstRequest = Completer<void>();
      final release = Completer<void>();
      final fixture = await _Fixture.start(
        reply: (uri, _) async {
          if (uri.pathSegments.last == 'snapshot') {
            final current = sequence;
            if (!firstRequest.isCompleted) {
              firstRequest.complete();
              await release.future;
            }
            return {
              'sessionId': _sessionId,
              'lastSeq': current,
              'messages': [
                {'role': 'user', 'content': 'message $current'},
              ],
            };
          }
          return switch (uri.pathSegments.last) {
            'projects' => {'projects': const []},
            'sessions' => {
              'sessions': [
                {
                  'sessionId': _sessionId,
                  'title': 'Recent work',
                  'status': 'idle',
                  'updatedAt': sequence,
                  'lastSeq': sequence,
                },
              ],
            },
            _ => null,
          };
        },
      );
      final node = await fixture.connect();
      await RecentNodes(directory: () async => folder).remember(node);
      final first = node.cacheRecentSessions(await node.catalog());
      try {
        await firstRequest.future.timeout(const Duration(seconds: 5));
        sequence = 2;
        await node.cacheRecentSessions(await node.catalog());
        sequence = 3;
        await node.cacheRecentSessions(await node.catalog());
      } finally {
        release.complete();
      }
      await first;
      final downloads = fixture.requests
          .where((request) => request.path.endsWith('/snapshot'))
          .length;
      expect(downloads, 2);
      final cached = await node.cachedSnapshot(_sessionId);
      expect(cached?.lastSeq, 3);
      expect(cached?.messages.single['content'], 'message 3');
    },
  );

  test('recent nodes keep history across outages and verify identity before resuming', () async {
    final folder = await Directory.systemTemp.createTemp(
      'rpi-mobile-node-test.',
    );
    addTearDown(() => folder.delete(recursive: true));
    FlutterSecureStorage.setMockInitialValues({});
    var sequence = 1;
    final fixture = await _Fixture.start(
      reply: (uri, _) => switch (uri.pathSegments.last) {
        'projects' => {'projects': const []},
        'sessions' => {
          'sessions': [
            {
              'sessionId': _sessionId,
              'title': 'Recent work',
              'status': 'idle',
              'updatedAt': sequence,
              'lastSeq': sequence,
            },
          ],
        },
        'snapshot' => {
          'sessionId': _sessionId,
          'lastSeq': sequence,
          'messages': [
            {'role': 'user', 'content': 'message $sequence'},
          ],
        },
        _ => null,
      },
    );
    final node = await fixture.connect();
    final store = RecentNodes(directory: () async => folder);
    await store.remember(node);
    final catalog = await node.catalog();
    await node.cacheRecentSessions(catalog);
    expect(
      fixture.requests.where((request) => request.path.endsWith('/snapshot')),
      hasLength(1),
    );
    for (
      var tries = 0;
      tries < 100 && await node.cachedSnapshot(_sessionId) == null;
      tries++
    ) {
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
    node.close();

    final restarted = RecentNodes(directory: () async => folder);
    final entries = await restarted.load();
    expect(entries.single.nodeId, _nodeId);
    final restored = restarted.open(entries.single);
    addTearDown(restored.close);
    expect(
      (await restored.cachedCatalog())?.sessions.single.title,
      'Recent work',
    );
    expect(
      (await restored.cachedSnapshot(_sessionId))?.messages.single['content'],
      'message 1',
    );

    fixture.available = false;
    final offlineStart = fixture.requests.length;
    await expectLater(
      restored.prompt(_sessionId, 'pending text'),
      throwsA(isA<NodeException>()),
    );
    expect(fixture.requests.skip(offlineStart).map((request) => request.path), [
      '/api/v1/health',
    ]);
    fixture.available = true;
    fixture.healthNodeId = 'replacement-node';
    final replacedStart = fixture.requests.length;
    await expectLater(restored.catalog(), throwsA(isA<NodeException>()));
    expect(
      fixture.requests.skip(replacedStart).map((request) => request.cookie),
      [null],
    );
    expect((await restored.cachedSnapshot(_sessionId))?.lastSeq, 1);

    fixture.healthNodeId = _nodeId;
    sequence = 2;
    final updatedCatalog = await restored.catalog();
    expect(updatedCatalog.sessions.single.lastSeq, 2);
    expect(
      (await restored.snapshot(_sessionId)).messages.single['content'],
      'message 2',
    );
    expect(
      fixture.requests.where((request) => request.path.endsWith('/commands')),
      isEmpty,
    );
    expect(fixture.requests.last.cookie, _cookie);

    await restored.cacheRecentSessions(updatedCatalog);
    expect((await restored.cachedSnapshot(_sessionId))?.lastSeq, 2);
  });

  test(
    'checking a recent connection verifies identity and authorization again',
    () async {
      final fixture = await _Fixture.start();
      final node = await fixture.connect();
      final steps = <NodeVerificationStep>[];
      node.recovery.listenVerification(steps.add);
      final start = fixture.requests.length;
      await node.checkConnection();
      expect(steps, [
        NodeVerificationStep.connecting,
        NodeVerificationStep.checkingIdentity,
        NodeVerificationStep.checkingLogin,
      ]);
      steps.clear();
      expect(fixture.requests.skip(start).map((request) => request.path), [
        '/api/v1/health',
        '/api/v1/auth',
      ]);
      fixture.healthNodeId = 'replacement-node';
      final replaced = fixture.requests.length;
      await expectLater(node.checkConnection(), throwsA(isA<NodeException>()));
      expect(steps, [
        NodeVerificationStep.connecting,
        NodeVerificationStep.checkingIdentity,
      ]);
      node.recovery.removeVerification(steps.add);
      expect(
        fixture.requests
            .skip(replaced)
            .map((request) => (request.path, request.cookie)),
        [('/api/v1/health', null)],
      );
    },
  );

  test('project links resolve paths and line anchors within the project', () {
    expect(projectFileLink('./docs/Setup%20Guide.md#L18'), (
      path: 'docs/Setup Guide.md',
      line: 18,
    ));
    for (final link in [
      'https://example.org/README.md',
      '/README.md',
      '../README.md',
      'docs/%2e%2e/README.md',
      'docs/a%2Fb',
      '.git/config',
      'docs/.env.local',
      'README.md?raw=true',
    ]) {
      expect(projectFileLink(link), isNull, reason: link);
    }
  });

  test(
    'uses authenticated paths for project previews and staged differences',
    () async {
      final fixture = await _Fixture.start(
        reply: (uri, _) {
          final path = uri.queryParameters['path'];
          return switch (uri.pathSegments.last) {
            'files' => {
              'path': path,
              'entries': [
                {
                  'name': 'Setup Guide.md',
                  'path': 'docs/Setup Guide.md',
                  'kind': 'file',
                  'size': 0,
                },
              ],
              'pagination': {'complete': true},
            },
            'file' => {'path': path, 'content': ''},
            'diff' => {'path': path, 'staged': true, 'patch': '+guide'},
            _ => null,
          };
        },
      );
      final node = await fixture.connect();
      final listing = await node.projectDirectory('project', 'docs');
      expect(listing.entries.single.path, 'docs/Setup Guide.md');
      final file = listing.entries.single.path;
      expect(await node.projectFile('project', file), isEmpty);
      expect(await node.projectDiff('project', file, staged: true), '+guide');
      expect(
        fixture.requests
            .skip(3)
            .every((r) => r.cookie == _cookie && r.marker == '1'),
        isTrue,
      );
      expect(Uri.splitQueryString(fixture.requests.last.query), {
        'path': file,
        'staged': 'true',
      });
    },
  );

  test('posts UTF-8 reply text and reads authenticated MP3 bytes', () async {
    const audio = [0xff, 0xf3, 0x64, 0xc4];
    const voice = 'en-US-AriaNeural';
    const text = '朗读回复。';
    final fixture = await _Fixture.start();
    fixture.speechAudio = audio;
    final node = await fixture.connect();
    expect(await node.synthesizeReply(text, voice), audio);
    final request = fixture.requests.last;
    expect(request.path, '/api/v1/tts');
    expect(request.method, 'POST');
    expect(request.contentType, 'application/json');
    expect(request.cookie, _cookie);
    expect(request.marker, '1');
    expect(jsonDecode(request.body), {'text': text, 'voice': voice});
  });

  test('registers App guidance and answers tools on the client', () async {
    var supported = true;
    var readyForTool = false;
    final completed = Completer<Json>();
    final contextCompleted = Completer<Json>();
    final commands = <Json>[];
    final fixture = await _Fixture.start(
      reply: (uri, body) {
        if (uri.pathSegments.last == 'access') {
          return {
            'supportedCommands': ['prompt', 'queue_message'],
            'snapshotLimit': true,
            'dialogReply': false,
            if (supported) 'promptContent': {'clientProfileVersion': 1},
          };
        }
        if (uri.pathSegments.last == _sessionId) {
          return {
            'sessionId': _sessionId,
            'projectId': 'project-fixture',
            'status': 'running',
            'updatedAt': 1,
            'lastSeq': 1,
          };
        }
        if (uri.pathSegments.last != 'commands') return null;
        final command = jsonDecode(body) as Json;
        commands.add(command);
        final kind = command['type'];
        if (kind == 'complete_client_tool') {
          final target = command['requestId'] == 'call-1'
              ? completed
              : contextCompleted;
          if (!target.isCompleted) target.complete(command);
        }
        return {
          'type': 'response',
          'command': kind,
          'success': true,
          'data': {
            'accepted': true,
            'registered': true,
            if (kind == 'poll_client_tool' &&
                readyForTool &&
                !completed.isCompleted)
              'request': {
                'requestId': 'call-1',
                'toolName': 'app-docs',
                'arguments': {'language': 'zh-CN'},
              },
            if (kind == 'poll_client_tool' &&
                completed.isCompleted &&
                !contextCompleted.isCompleted)
              'request': {
                'requestId': 'call-2',
                'toolName': 'app-tools',
                'arguments': {'action': 'context'},
              },
          },
        };
      },
    );
    final node = await fixture.connect();
    await node.access(_sessionId);
    node.setAppToolPresence(_sessionId, true);
    await node.prompt(_sessionId, 'hello');
    final registration = commands.singleWhere(
      (c) => c['type'] == 'register_client_profile',
    );
    expect(registration['appendSystemPrompt'], contains('WorkrPi App'));
    expect((registration['tools'] as List).map((tool) => tool['name']), [
      'app-docs',
      'app-tools',
    ]);
    const picture = {'type': 'image', 'mimeType': 'image/png', 'data': 'AA=='};
    await node.promptWithImages(_sessionId, '', [picture]);
    await node.enqueueMessage(_sessionId, 'follow-up');
    for (final command in commands.where(
      (c) => ['prompt', 'queue_message'].contains(c['type']),
    )) {
      expect(command['clientProfile'], registration['clientProfile']);
      expect(command.containsKey('appendSystemPrompt'), isFalse);
      expect(command.containsKey('replyContext'), isFalse);
    }
    expect(
      commands.where((c) => c['type'] == 'register_client_profile'),
      hasLength(1),
    );
    readyForTool = true;
    final result = await completed.future.timeout(const Duration(seconds: 6));
    expect(result['requestId'], 'call-1');
    expect(result['result'].toString(), contains('返回上一级'));
    final contextResult = await contextCompleted.future.timeout(
      const Duration(seconds: 6),
    );
    expect(contextResult['result'].toString(), contains('project-fixture'));
    expect(contextResult['result'].toString(), contains('markdownPreview'));
    supported = false;
    await node.access(_sessionId);
    await node.prompt(_sessionId, 'legacy');
    expect(commands.lastWhere((c) => c['type'] == 'prompt'), {
      'type': 'prompt',
      'message': 'legacy',
    });
  });

  test(
    'supports queue mutation and distinguishes resume skip and rejection',
    () async {
      var rejectResume = false;
      final fixture = await _Fixture.start(
        reply: (uri, body) {
          if (uri.pathSegments.last != 'commands') return null;
          final input = jsonDecode(body) as Json;
          final command = input['type'];
          return {
            'type': 'response',
            'command': command,
            'success': true,
            'data': switch (command) {
              'get_queue' => {
                'count': 1,
                'items': [
                  {'entryId': 'q1', 'queue': 'followUp', 'text': 'next'},
                ],
              },
              'queue_message' => {'accepted': true, 'entryId': 'q2'},
              'cancel_queued' => {
                'entryId': input['entryId'],
                'outcome': 'alreadyconsumed',
              },
              'resume_pending' =>
                rejectResume ? {'accepted': false} : {'resumed': false},
              _ => throw StateError('unexpected command'),
            },
          };
        },
      );
      final node = await fixture.connect();
      final item = (await node.getQueue(_sessionId)).single;
      expect(item.isPending, isTrue);
      expect(await node.enqueueMessage(_sessionId, 'next'), isTrue);
      expect(
        await node.cancelQueued(_sessionId, item.entryId),
        QueueCancellation.alreadyConsumed,
      );
      expect(await node.resumePending(_sessionId), isFalse);
      rejectResume = true;
      await expectLater(
        node.resumePending(_sessionId),
        throwsA(isA<NodeException>()),
      );
      expect(fixture.requests.skip(3).map((r) => jsonDecode(r.body)), [
        {'type': 'get_queue', 'includeCompleted': false},
        {'type': 'queue_message', 'message': 'next', 'deliverAs': 'followUp'},
        {'type': 'cancel_queued', 'entryId': 'q1'},
        {'type': 'resume_pending'},
        {'type': 'resume_pending'},
      ]);
    },
  );

  test(
    'checks health identity and sharing before posting the pairing ticket',
    () async {
      final fixture = await _Fixture.start();
      await fixture.connect();
      expect(
        fixture.requests.map((request) => '${request.method} ${request.path}'),
        [
          'GET /api/v1/health',
          'POST /api/v1/auth/qr/redeem',
          'GET /api/v1/auth',
        ],
      );
      final [health, redeem, auth] = fixture.requests;
      expect(health.cookie, isNull);
      expect(health.body, isEmpty);
      expect(redeem.cookie, isNull);
      expect(redeem.marker, '1');
      expect(redeem.contentType, 'application/json');
      expect(jsonDecode(redeem.body), {'ticket': _ticket});
      expect(auth.cookie, _cookie);
    },
  );

  test('a wrong pin fails the TLS handshake before any HTTP request', () async {
    final fixture = await _Fixture.start();
    final pin = fixture.tls.certSha256;
    final wrongPin = '${pin.startsWith('0') ? '1' : '0'}${pin.substring(1)}';
    await expectLater(
      fixture.connect(pin: wrongPin),
      throwsA(
        isA<NodeException>().having(
          (error) => error.message,
          'message',
          contains('certificate could not be verified'),
        ),
      ),
    );
    expect(fixture.requests, isEmpty);
    await fixture.connect();
    expect(fixture.requests.first.path, '/api/v1/health');
  });

  test(
    'manual sign-in rejects HTTP and the untrusted pairing certificate',
    () async {
      final fixture = await _Fixture.start();
      for (final scheme in ['http', 'https']) {
        await expectLater(
          WorkNode.login(
            fixture.tls.address.replace(scheme: scheme).toString(),
            'work',
            'fixture',
          ),
          throwsA(isA<NodeException>()),
        );
        expect(fixture.requests, isEmpty);
      }
    },
  );

  test('a rejected TLS probe offers the actual fingerprint without sending credentials', () async {
    final fixture = await _Fixture.start();
    final address = fixture.tls.address.toString();
    await expectLater(
      WorkNode.login(address, 'work', 'fixture'),
      throwsA(
        isA<NodeCertificateException>().having(
          (e) => e.offeredFingerprint,
          'offered fingerprint',
          fixture.tls.certSha256,
        ),
      ),
    );
    expect(fixture.requests, isEmpty);
    await expectLater(
      WorkNode.login(address, 'work', 'fixture', certificatePin: '0' * 64),
      throwsA(
        isA<NodeCertificateException>().having(
          (e) => e.offeredFingerprint,
          'no replacement offered',
          isNull,
        ),
      ),
    );
    expect(fixture.requests, isEmpty);
  });

  test('pinned login checks identity and persists the login method', () async {
    final fixture = await _Fixture.start(verificationCode: '043218');
    final folder = await Directory.systemTemp.createTemp(
      'workrpi-pinned-login.',
    );
    addTearDown(() => folder.delete(recursive: true));
    FlutterSecureStorage.setMockInitialValues({});
    final recent = RecentNodes(directory: () async => folder);

    Future<WorkNode> login({
      String? pin,
      String nodeId = _nodeId,
      String? code,
    }) => WorkNode.login(
      '${fixture.tls.address}',
      'work',
      'fixture',
      certificatePin: pin ?? fixture.tls.certSha256,
      expectedNodeId: nodeId,
      verificationCode: code,
    );

    await expectLater(
      login(pin: '0' * 64),
      throwsA(isA<NodeCertificateException>()),
    );
    expect(fixture.requests, isEmpty);
    await expectLater(
      login(nodeId: 'other-node'),
      throwsA(isA<NodeException>()),
    );
    expect(fixture.requests.single.method, 'GET');
    expect(fixture.requests.single.path, '/api/v1/health');
    expect(fixture.requests.single.body, isEmpty);
    await expectLater(
      login(),
      throwsA(
        isA<NodeException>().having((error) => error.status, 'status', 428),
      ),
    );
    final node = await login(code: '043218');
    addTearDown(node.close);
    expect(node.usesPairing, isFalse);
    expect(node.usesAppTls, isTrue);
    await recent.remember(node);
    final entries = await recent.load();
    final remembered = await WorkNode.login(
      fixture.tls.address.toString(),
      'work',
      'fixture',
      recent: entries,
      verificationCode: '043218',
    );
    addTearDown(remembered.close);
    expect(remembered.usesAppTls, isTrue);
    final requestCount = fixture.requests.length;
    await expectLater(
      WorkNode.login(
        fixture.tls.address.toString(),
        'work',
        'fixture',
        recent: entries,
        expectedNodeId: 'wrong-node',
      ),
      throwsA(isA<NodeException>()),
    );
    await expectLater(
      WorkNode.login(
        fixture.tls.address.toString(),
        'work',
        'fixture',
        recent: entries,
        certificatePin: '0' * 64,
      ),
      throwsA(isA<NodeCertificateException>()),
    );
    expect(fixture.requests.length, requestCount);
    final restored = recent.open(entries.single);
    addTearDown(restored.close);
    await restored.checkConnection();
    expect(restored.usesPairing, isFalse);
    final signedInAgain = await restored.signInAgain(
      'work',
      'fixture',
      verificationCode: '043218',
    );
    addTearDown(signedInAgain.close);
    restored.renewFrom(signedInAgain);
    expect(restored.usesAppTls, isTrue);
  });

  test(
    'rejects a mismatched health response before sending any credentials',
    () async {
      final fixture = await _Fixture.start(healthNodeId: 'different-node');
      await expectLater(fixture.connect(), throwsA(isA<NodeException>()));
      expect(fixture.requests.single.path, '/api/v1/health');
      expect(fixture.requests.single.cookie, isNull);
      expect(fixture.requests.single.body, isEmpty);
    },
  );

  test('brief suspension reuses the pinned live transport and drains missed events', () async {
    final fixture = await _Fixture.start(reply: _cacheReply);
    final node = await fixture.connect();
    final link = node.recovery
      ..networkChanged('wifi:1')
      ..liveActivity(_sessionId, running: true);
    final subscribed = Completer<void>();
    final events = <WireEvent>[];
    final live = node
        .events(_sessionId, afterSeq: 1, onSubscribed: subscribed.complete)
        .listen(events.add);
    try {
      await subscribed.future.timeout(const Duration(seconds: 5));
      final start = fixture.requests.length;
      for (final seq in [2, 3]) {
        link.suspend();
        expect(link.available, isFalse);
        expect(link.livePaused, isTrue);
        _sendEvents(fixture.sockets.single, fixture.subscription!, [
          _event('agent_start', seq: seq),
        ]);
        expect(events.length, seq - 2);
        link.resume();
        expect(link.probeLive('other'), isNull);
        final probe = link.probeLive(_sessionId)!;
        expect(link.probeLive(_sessionId), isNull);
        expect(await probe, isTrue);
        expect(events.length, seq - 2);
        expect(link.takeStandbyEvents('other'), isNull);
        events.addAll(link.takeStandbyEvents(_sessionId)!);
        expect(link.takeStandbyEvents(_sessionId), isNull);
        expect(events.last.seq, seq);
      }
      expect(fixture.requests, hasLength(start));
      expect(fixture.sockets, hasLength(1));
      link.suspend();
      link.networkChanged('mobile:2');
      link.resume();
      expect(link.probeLive(_sessionId), isNull);
      expect(link.livePaused, isFalse);
    } finally {
      await live.cancel();
    }
  });

  test('server control pings stay live but hidden events wait for foreground verification', () async {
    final fixture = await _Fixture.start();
    final node = await fixture.connect();
    final link = node.recovery..liveActivity(_sessionId, running: false);
    final subscribed = Completer<void>();
    final events = <WireEvent>[];
    final live = node
        .events(_sessionId, afterSeq: 1, onSubscribed: subscribed.complete)
        .listen(events.add);
    try {
      await subscribed.future.timeout(const Duration(seconds: 5));
      final socket = fixture.sockets.single;
      socket.pingInterval = const Duration(milliseconds: 450);
      link.suspend();
      _sendEvents(socket, fixture.subscription!, [
        _event('agent_start', seq: 2),
      ]);
      await Future<void>.delayed(const Duration(milliseconds: 1400));
      expect(socket.readyState, WebSocket.open);
      expect(events, isEmpty);
      link.resume();
      expect(link.takeStandbyEvents(_sessionId), isNull);
      final probe = link.probeLive(_sessionId)!;
      expect(link.takeStandbyEvents(_sessionId), isNull);
      expect(await probe, isTrue);
      expect(link.takeStandbyEvents(_sessionId)!.single.seq, 2);
      _sendEvents(socket, fixture.subscription!, [
        _event('agent_settled', seq: 3),
      ]);
      for (var i = 0; i < 50 && events.isEmpty; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 20));
      }
      expect(events.single.seq, 3);
      expect(fixture.sockets, hasLength(1));
    } finally {
      await live.cancel();
    }
  });

  test('excess standby events are discarded for cursor replay without resetting the node', () async {
    final fixture = await _Fixture.start(reply: _cacheReply);
    final node = await fixture.connect();
    final link = node.recovery..liveActivity(_sessionId, running: true);
    final subscribed = Completer<void>();
    final failed = Completer<Object>();
    final live = node
        .events(_sessionId, afterSeq: 0, onSubscribed: subscribed.complete)
        .listen(
          (_) => fail('hidden event escaped'),
          onError: failed.complete,
          cancelOnError: true,
        );
    try {
      await subscribed.future.timeout(const Duration(seconds: 5));
      link.suspend();
      final revision = link.revision;
      for (var page = 0; page < 5; page++) {
        _sendEvents(fixture.sockets.single, fixture.subscription!, [
          for (var i = 1; i <= 256; i++)
            _event('message_update', seq: page * 256 + i),
        ]);
      }
      expect(
        await failed.future.timeout(const Duration(seconds: 5)),
        isA<TransportFailure>(),
      );
      await fixture.socketClosed.future.timeout(const Duration(seconds: 5));
      link.resume();
      expect(link.revision, revision);
      expect(link.probeLive(_sessionId), isNull);
      expect(link.takeStandbyEvents(_sessionId), isNull);
      expect((await node.getSession(_sessionId)).id, _sessionId);
    } finally {
      await live.cancel();
    }
  });

  test(
    'measures the subscribed node round trip without replaying messages',
    () async {
      final fixture = await _Fixture.start();
      final node = await fixture.connect();
      final subscribed = Completer<void>();
      final events = <WireEvent>[];
      final live = node
          .events(_sessionId, afterSeq: 1, onSubscribed: subscribed.complete)
          .listen(events.add);
      try {
        await subscribed.future.timeout(const Duration(seconds: 5));
        expect(
          await node.recovery.conversationLatency('other-session'),
          isNull,
        );
        fixture.latencyDelay = const Duration(milliseconds: 120);
        final samples = await Future.wait([
          node.recovery.conversationLatency(_sessionId),
          node.recovery.conversationLatency(_sessionId),
        ]);
        expect(samples.first!.inMilliseconds, greaterThanOrEqualTo(100));
        expect(samples.last, samples.first);
        expect(fixture.latencyPings, 1);
        expect(events, isEmpty);
        expect(fixture.sockets, hasLength(1));
      } finally {
        await live.cancel();
      }
      expect(await node.recovery.conversationLatency(_sessionId), isNull);
    },
  );

  test('a socket with no matching resume pong cannot enable sends', () async {
    final fixture = await _Fixture.start()
      ..ignoreProbe = true;
    final node = await fixture.connect();
    final link = node.recovery..liveActivity(_sessionId, running: false);
    final subscribed = Completer<void>();
    final live = node
        .events(_sessionId, afterSeq: 1, onSubscribed: subscribed.complete)
        .listen((_) {});
    try {
      await subscribed.future.timeout(const Duration(seconds: 5));
      link.suspend();
      link.resume();
      final probe = link.probeLive(_sessionId)!;
      expect(await probe, isFalse);
      expect(link.takeStandbyEvents(_sessionId), isNull);
    } finally {
      await live.cancel();
    }
  });

  test(
    'uses authenticated discovery and subscribes from the snapshot cursor',
    () async {
      final fixture = await _Fixture.start(
        onSubscribe: (socket, request) {
          _sendEvents(socket, request, [
            _event('ready'),
            _event('agent_start', seq: 7),
            _event('message_update', seq: 8),
            _event('message_end', seq: 9),
          ]);
        },
      );
      final node = await fixture.connect();
      final result = await node
          .events(_sessionId, afterSeq: 7)
          .take(3)
          .toList();
      expect(result.map((event) => (event.type, event.seq)), [
        ('ready', null),
        ('message_update', 8),
        ('message_end', 9),
      ]);
      expect(result.last.data, {'type': 'message_end'});
      final [discovery, upgrade] = fixture.requests.skip(3).toList();
      expect(discovery.path, '/api/v1/transports');
      expect(discovery.cookie, _cookie);
      expect(upgrade.path, '/api/v1/realtime');
      expect(upgrade.query, isEmpty);
      expect(upgrade.cookie, _cookie);
      expect(upgrade.protocol, _protocol);
      expect(fixture.subscription, {
        'type': 'subscribe',
        'version': 1,
        'requestId': isA<String>(),
        'sessionId': _sessionId,
        'subscriptionId': isA<String>(),
        'afterSeq': 7,
      });
      await fixture.socketClosed.future.timeout(const Duration(seconds: 3));
    },
  );

  test(
    'rejects discovery for another node before attempting the upgrade',
    () async {
      final fixture = await _Fixture.start(discoveryNodeId: 'different-node');
      final node = await fixture.connect();
      await expectLater(
        node.events(_sessionId, afterSeq: 7),
        emitsError(isA<NodeException>()),
      );
      expect(fixture.requests.last.path, '/api/v1/transports');
    },
  );

  test(
    'requires the owner epoch in hello to match authenticated discovery',
    () async {
      final fixture = await _Fixture.start(helloEpoch: 'changed-epoch');
      final node = await fixture.connect();
      await expectLater(
        node.events(_sessionId, afterSeq: 7),
        emitsInOrder([emitsError(isA<NodeException>()), emitsDone]),
      );
      expect(fixture.requests.last.path, '/api/v1/realtime');
      expect(fixture.subscription, isNull);
    },
  );

  for (final path in ['auth/qr/redeem', 'transports', 'realtime']) {
    test('refuses /$path redirects with credentials', () async {
      final fixture = await _Fixture.start(redirectPath: '/api/v1/$path');
      final Matcher redirect = isA<NodeException>().having(
        (error) => error.status,
        'status',
        307,
      );
      if (path == 'auth/qr/redeem') {
        await expectLater(fixture.connect(), throwsA(redirect));
      } else {
        final node = await fixture.connect();
        await expectLater(
          node.events(_sessionId, afterSeq: 7),
          emitsError(redirect),
        );
      }
      expect(fixture.requests.last.path, '/api/v1/$path');
      expect(
        fixture.requests.where((request) => request.path == '/redirect-target'),
        isEmpty,
      );
    });
  }

  for (final resync in [
    _event('resync_required'),
    _event('message_end', seq: 9),
  ]) {
    test(
      '${resync['event_type']} requests a fresh snapshot and ends the stream',
      () async {
        final fixture = await _Fixture.start(
          onSubscribe: (socket, request) {
            _sendEvents(socket, request, [resync]);
            _sendEvents(socket, request, [_event('message_update', seq: 8)]);
          },
        );
        final node = await fixture.connect();
        await expectLater(
          node.events(_sessionId, afterSeq: 7),
          emitsInOrder([
            emitsError(
              isA<NodeException>().having(
                (error) => error.message,
                'message',
                contains('fresh session snapshot'),
              ),
            ),
            emitsDone,
          ]),
        );
        await fixture.socketClosed.future.timeout(const Duration(seconds: 3));
      },
    );
  }

  test(
    'an unexpected socket close fails the stream without exposing its reason',
    () async {
      final fixture = await _Fixture.start(
        onSubscribe: (socket, _) {
          unawaited(socket.close(WebSocketStatus.goingAway, _token));
        },
      );
      final node = await fixture.connect();
      await expectLater(
        node.events(_sessionId, afterSeq: 7),
        emitsInOrder([
          emitsError(
            isA<NodeException>().having(
              (error) => error.toString(),
              'message',
              'The live connection to the node ended.',
            ),
          ),
          emitsDone,
        ]),
      );
    },
  );
}

Map<String, Object?> _event(String type, {int? seq}) => {
  'id': seq?.toString(),
  'seq': seq,
  'event_type': type,
  'data': {'type': type},
};

void _sendEvents(WebSocket socket, Json request, List<Json> events) {
  socket.add(
    jsonEncode({
      'type': 'events',
      'version': 1,
      'sessionId': request['sessionId'],
      'subscriptionId': request['subscriptionId'],
      'events': events,
    }),
  );
}

class _Fixture {
  Json? bindingRoutes;
  String? checkedBinding;

  _Fixture(
    this.tls,
    this.healthNodeId,
    this.discoveryNodeId,
    this.helloEpoch,
    this.redirectPath,
    this.onSubscribe,
    this.reply,
    this.verificationCode,
  );

  static Future<_Fixture> start({
    String healthNodeId = _nodeId,
    String discoveryNodeId = _nodeId,
    String helloEpoch = 'node-epoch',
    String? redirectPath,
    void Function(WebSocket, Json)? onSubscribe,
    FutureOr<Json?> Function(Uri, String)? reply,
    String? verificationCode,
  }) async {
    final tls = await NodeTls.start();
    final server = tls.server;
    final fixture = _Fixture(
      tls,
      healthNodeId,
      discoveryNodeId,
      helloEpoch,
      redirectPath,
      onSubscribe,
      reply,
      verificationCode,
    );
    server.listen(fixture.handle);
    addTearDown(() async {
      for (final socket in fixture.sockets) {
        unawaited(socket.close());
      }
      await server.close(force: true);
    });
    return fixture;
  }

  final NodeTls tls;
  String healthNodeId;
  bool available = true;
  final String discoveryNodeId;
  final String helloEpoch;
  final String? redirectPath;
  final void Function(WebSocket, Json)? onSubscribe;
  final FutureOr<Json?> Function(Uri, String)? reply;
  final String? verificationCode;
  final requests =
      <
        ({
          String method,
          String path,
          String query,
          String? cookie,
          String? marker,
          String? contentType,
          String? protocol,
          String body,
        })
      >[];
  final sockets = <WebSocket>[];
  final socketClosed = Completer<void>();
  bool ignoreProbe = false;
  Duration latencyDelay = Duration.zero;
  int latencyPings = 0;
  Json? subscription;
  List<int>? speechAudio;

  Future<WorkNode> connect({String? pin}) async {
    final node = await WorkNode.connect(
      tls.code(_nodeId, ticket: _ticket, pin: pin),
    );
    addTearDown(node.close);
    return node;
  }

  Future<void> handle(HttpRequest request) async {
    final path = request.uri.path;
    requests.add((
      method: request.method,
      path: path,
      query: request.uri.query,
      cookie: request.headers.value(HttpHeaders.cookieHeader),
      marker: request.headers.value('x-rpi-web'),
      contentType: request.headers.contentType?.mimeType,
      protocol: request.headers.value('sec-websocket-protocol'),
      body: await utf8.decoder.bind(request).join(),
    ));
    final response = request.response;
    if (!available) {
      response.statusCode = HttpStatus.serviceUnavailable;
      await response.close();
      return;
    }
    if (path == redirectPath) {
      response.statusCode = HttpStatus.temporaryRedirect;
      response.headers.set(HttpHeaders.locationHeader, '/redirect-target');
      await response.close();
      return;
    }
    if (path == '/api/v1/tts' && speechAudio != null) {
      response.headers.contentType = ContentType('audio', 'mpeg');
      response.add(speechAudio!);
      await response.close();
      return;
    }
    if (path == '/api/v1/realtime') {
      final socket = await WebSocketTransformer.upgrade(
        request,
        protocolSelector: (protocols) =>
            protocols.contains(_protocol) ? _protocol : null,
      );
      sockets.add(socket);
      socket.add(
        jsonEncode({
          'type': 'hello',
          'version': 1,
          'hello': {
            'version': 1,
            'nodeId': _nodeId,
            'ownerEpoch': helloEpoch,
            'connectionId': 'node-connection',
            'capabilities': _capabilities,
          },
        }),
      );
      socket.listen((message) async {
        final frame = jsonDecode(message as String) as Json;
        if (frame['type'] == 'ping') {
          if (ignoreProbe) return;
          if ((frame['requestId'] as String).startsWith('latency-')) {
            latencyPings++;
            await Future<void>.delayed(latencyDelay);
            if (socket.readyState != WebSocket.open) return;
          }
          socket.add(
            jsonEncode({
              'type': 'pong',
              'version': 1,
              'requestId': frame['requestId'],
            }),
          );
          return;
        }
        subscription = frame;
        socket.add(
          jsonEncode({
            'type': 'subscribed',
            'version': 1,
            'requestId': frame['requestId'],
            'sessionId': frame['sessionId'],
            'subscriptionId': frame['subscriptionId'],
          }),
        );
        onSubscribe?.call(socket, frame);
      }, onDone: () => socketClosed.complete());
      return;
    }
    if (path == '/api/v1/auth' && request.method == 'GET') {
      checkedBinding = request.headers.value('x-work-binding-id');
    }
    final signingIn = path == '/api/v1/auth' && request.method == 'POST';
    if (signingIn &&
        verificationCode != null &&
        (jsonDecode(requests.last.body) as Json)['verificationCode'] !=
            verificationCode) {
      response.statusCode = HttpStatus.preconditionRequired;
      await response.close();
      return;
    }
    if (signingIn || path == '/api/v1/auth/qr/redeem') {
      response.headers.add(
        HttpHeaders.setCookieHeader,
        '$_cookie; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=600',
      );
    }
    final payload = switch (path) {
      '/api/v1/health' => {'sharingEnabled': true, 'nodeId': healthNodeId},
      '/api/v1/transports' => {
        'version': 1,
        'nodeId': discoveryNodeId,
        'ownerEpoch': 'node-epoch',
        'path': '/api/v1/realtime',
        'subprotocol': _protocol,
        'capabilities': _capabilities,
      },
      '/api/v1/auth' || '/api/v1/auth/qr/redeem' => {
        'authenticated': true,
        'bindingRoutes': ?bindingRoutes,
      },
      _ => await reply?.call(request.uri, requests.last.body),
    };
    if (payload == null) response.statusCode = HttpStatus.notFound;
    response.headers.contentType = ContentType.json;
    response.write(jsonEncode(payload));
    await response.close();
  }
}
