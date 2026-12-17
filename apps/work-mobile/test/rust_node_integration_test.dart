import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';

import 'support/node_tls.dart';

void main() {
  final fixturePath = Platform.environment['WORK_MOBILE_NODE_FIXTURE'];
  final rpcPath = Platform.environment['WORK_MOBILE_RPC_FIXTURE'];
  test(
    'first scan, renewal and revocation through the Rust bridge without LAN access',
    skip: fixturePath == null || rpcPath == null
        ? 'Set WORK_MOBILE_NODE_FIXTURE and WORK_MOBILE_RPC_FIXTURE.'
        : false,
    () async {
      final server = await Process.start(
        fixturePath!,
        [rpcPath!, '--web-proxy', '--mobile-tls'],
        environment: {
          'WORK_FIXTURE_PAIR_BRIDGE': '1',
          'RPI_WORK_MOBILE_PROJECT_CREATE_ROOT': '',
        },
      );
      server.stderr.drain<void>();
      final replies = StreamIterator(
        server.stdout.transform(utf8.decoder).transform(const LineSplitter()),
      );
      addTearDown(() async {
        server.stdin.writeln('{"op":"shutdown"}');
        await server.stdin.close();
        await replies.cancel();
        await server.exitCode.timeout(
          const Duration(seconds: 5),
          onTimeout: () {
            server.kill();
            return server.exitCode;
          },
        );
      });
      expect(await replies.moveNext(), isTrue);
      final ready = jsonDecode(replies.current) as Json;
      final code = PairingCode.parse(
        jsonEncode({
          'v': 5,
          'type': 'rpi-work-node-auth',
          'address': 'https://workrpi.invalid:13033',
          'nodeId': ready['nodeId'],
          'ticket': ready['tlsTicket'],
          'expiresAt': ready['tlsExpiresAt'],
          'certSha256': ready['certSha256'],
          'allowRelay': true,
          'bridge': ready['bridge'],
        }),
      );
      final node = await WorkNode.connect(code);
      addTearDown(node.close);
      expect(node.lastConnectionRoute, 'bridge');
      final id = node.fullBindingId!;
      final dir = await Directory.systemTemp.createTemp();
      addTearDown(() => dir.delete(recursive: true));
      FlutterSecureStorage.setMockInitialValues({});
      final store = RecentNodes(directory: () async => dir);
      await store.remember(node);
      node.close();
      final restored = store.open((await store.load()).single);
      addTearDown(restored.close);
      await restored.checkConnection();
      expect((await restored.catalog()).projects.single.id, ready['projectId']);
      final defaultParent = await restored.projectFolders('');
      expect(defaultParent.canCreate, isTrue);
      final other = await dir.resolveSymbolicLinks();
      expect((await restored.projectFolders(other)).canCreate, isFalse);
      await expectLater(
        restored.createProjectIn('Denied', other, isCurrent: () => true),
        throwsA(isA<NodeException>().having((e) => e.status, 'status', 400)),
      );
      expect(await Directory('$other/Denied').exists(), isFalse);
      server.stdin.writeln(jsonEncode({'op': 'revoke', 'deviceId': id}));
      expect(await replies.moveNext(), isTrue);
      expect(jsonDecode(replies.current)['result'], isEmpty);
      await expectLater(
        restored.createProjectIn(
          'Revoked',
          defaultParent.path,
          isCurrent: () => true,
        ),
        throwsA(isA<NodeException>().having((e) => e.status, 'status', 401)),
      );
      expect(
        await Directory('${defaultParent.path}/Revoked').exists(),
        isFalse,
      );
      await expectLater(
        restored.checkConnection(),
        throwsA(isA<NodeException>().having((e) => e.status, 'status', 401)),
      );
      expect((await store.load()).single.hasSavedBinding, isFalse);
    },
  );
  test(
    'pairs, reads saved history, and receives a settled reply from the Rust node',
    skip: fixturePath == null || rpcPath == null
        ? 'Set WORK_MOBILE_NODE_FIXTURE and WORK_MOBILE_RPC_FIXTURE.'
        : false,
    () async {
      final allowed = await Directory.systemTemp.createTemp();
      addTearDown(() => allowed.delete(recursive: true));
      final bindIp = await localPairingAddress();
      final server = await Process.start(
        fixturePath!,
        [rpcPath!, '--web-proxy', '--mobile-tls'],
        environment: {
          'WORK_FIXTURE_TLS_HOST': bindIp.address,
          'RPI_WORK_MOBILE_PROJECT_CREATE_ROOT': allowed.path,
        },
      );
      server.stderr.drain<void>();
      addTearDown(() async {
        server.stdin.writeln('{"op":"shutdown"}');
        await server.stdin.close();
        await server.exitCode.timeout(
          const Duration(seconds: 10),
          onTimeout: () {
            server.kill();
            return server.exitCode;
          },
        );
      });
      final ready = jsonDecode(
        await server.stdout
            .transform(utf8.decoder)
            .transform(const LineSplitter())
            .first
            .timeout(const Duration(seconds: 10)),
      ) as Json;
      expect(ready['tlsUrl'], isA<String>(), reason: 'Fixture HTTPS origin');
      final tlsUrl = Uri.parse(ready['tlsUrl'] as String);
      expect(tlsUrl.host, bindIp.address);
      expect(ready['certSha256'], matches(r'^[0-9a-f]{64}$'));
      final nodeId = ready['nodeId'] as String;
      final id = ready['sessionId'] as String;

      final node = await WorkNode.connect(
        PairingCode.parse(
          jsonEncode({
            'v': 2,
            'type': 'rpi-work-node-auth',
            'address': tlsUrl.toString(),
            'nodeId': nodeId,
            'ticket': ready['tlsTicket'],
            'expiresAt': ready['tlsExpiresAt'],
            'certSha256': ready['certSha256'],
          }),
        ),
      );
      try {
        expect(node.nodeId, nodeId);
        var projectReads = 0;
        final catalog = await node.catalog(
          onProjectsLoaded: () => projectReads++,
        );
        expect(projectReads, 1);
        expect(catalog.projects.single.id, ready['projectId']);
        expect(catalog.sessions.single.id, id);
        await node.projectDirectory(catalog.projects.single.id, '');
        final root = await node.projectFolders(
          Directory(catalog.projects.single.path).parent.path,
        );
        final folder = await Directory('${root.path}/中文 #1 & +').create();
        final nested = (await node.projectFolders(root.path)).folders
            .singleWhere((f) => f.name == '中文 #1 & +');
        final listing = await node.projectFolders(nested.path);
        expect(listing.path, await folder.resolveSymbolicLinks());
        await expectLater(
          node.registerProject(
            'Cancelled',
            listing.path,
            isCurrent: () => false,
          ),
          throwsA(isA<NodeException>()),
        );
        expect((await node.catalog()).projects, hasLength(1));
        final added = await node.registerProject(
          'Mobile alias',
          listing.path,
          isCurrent: () => true,
        );
        expect(added.path, listing.path);
        expect(added.name, 'Mobile alias');
        final duplicate = await node.registerProject(
          'Different name',
          listing.path,
          isCurrent: () => true,
        );
        expect(duplicate.id, added.id);
        expect(duplicate.name, added.name);
        expect((await node.catalog()).projects, hasLength(2));
        await node.removeProject(added.id);
        expect(await folder.exists(), isTrue);
        final initial = await node.projectFolders('');
        expect(initial.path, await allowed.resolveSymbolicLinks());
        expect(initial.canCreate, isTrue);
        final parent = await Directory('${initial.path}/team').create();
        final child = Directory('${parent.path}/Project #1');
        Future<WorkProject> create(bool current) => node.createProjectIn(
          'Project #1',
          parent.path,
          isCurrent: () => current,
        );
        await expectLater(create(false), throwsA(isA<NodeException>()));
        expect(await child.exists(), isFalse);
        final selected = await create(true);
        expect(selected.path, await child.resolveSymbolicLinks());
        await expectLater(
          create(true),
          throwsA(isA<NodeException>().having((e) => e.status, 'status', 409)),
        );
        expect(await Directory('${root.path}/Project #1').exists(), isFalse);
        await node.removeProject(selected.id);
        expect(await child.exists(), isTrue);
        final project = await node.createProject('Flutter mobile test');
        expect(
          (await node.catalog()).projects.map((item) => item.id),
          contains(project.id),
        );
        expect(
          await node.sessionManagementCapabilities(),
          contains('session_metadata'),
        );
        expect(
          (await node.renameProject(project.id, 'Renamed project')).name,
          'Renamed project',
        );
        await node.removeProject(project.id);
        expect(
          (await node.catalog()).projects.map((entry) => entry.id),
          isNot(contains(project.id)),
        );
        await node.renameSession(id, 'Mobile integration');
        await node.setSessionPreferences(id, pinned: true);
        final opened = await node.openSession(id);
        expect(opened.title, 'Mobile integration');
        expect(opened.pinned, true);
        final access = await node.access(id);
        expect(
          access.commands,
          containsAll(['prompt', 'get_queue', 'get_state']),
        );
        final configuration = await node.runtimeConfiguration(id);
        expect(configuration.protocol, 'rpi');
        expect(configuration.commands, contains('get_available_models'));
        expect((await node.runtimeSummary(id)).busy, isFalse);
        expect(await node.runtimeModels(id), isEmpty);
        expect(await node.runtimeThinkingLevels(id), isEmpty);
        expect(await node.getQueue(id), isEmpty);
        expect(access.imagePrompts, isTrue);
        final snapshot = await node.snapshot(
          id,
          limit: access.snapshotLimit ? 80 : null,
        );
        expect(snapshot.sessionId, id);
        final transcript = Transcript.fromSnapshot(snapshot);
        final live = StreamIterator(
          node.events(id, afterSeq: snapshot.lastSeq),
        );
        try {
          expect(await live.moveNext(), true);
          expect(live.current.type, 'ready');
          await node.promptWithImages(id, 'Flutter integration test', [
            {
              'type': 'image',
              'mimeType': 'image/png',
              'data': 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jD1sAAAAASUVORK5CYII=',
            },
          ]);
          while (await live.moveNext().timeout(const Duration(seconds: 10))) {
            final event = live.current;
            transcript.apply(event);
            if (event.type == 'agent_settled') break;
          }
          expect(
            transcript.messages.map((message) => message.text),
            contains('fixture reply'),
          );
          expect(transcript.running, false);
          expect(transcript.settlementCount, 1);
        } finally {
          await live.cancel();
        }
        final subscribed = Completer<void>();
        final retained = node
            .events(
              id,
              afterSeq: transcript.cursor,
              onSubscribed: subscribed.complete,
            )
            .listen((_) {});
        try {
          await subscribed.future.timeout(const Duration(seconds: 5));
          expect(await node.recovery.conversationLatency(id), isA<Duration>());
          node.recovery
            ..liveActivity(id, running: false)
            ..suspend();
          // Keep reading protocol control frames during standby.
          expect(node.recovery.livePaused, isTrue);
          node.recovery.resume();
          final probe = node.recovery.probeLive(id)!;
          await node.access(id);
          expect(await probe, isTrue);
          expect(node.recovery.takeStandbyEvents(id), isNotNull);
        } finally {
          node.recovery.liveActivity(id, running: false, viewing: false);
          await retained.cancel();
        }
        final epoch = node.recovery.ownerEpoch;
        expect(epoch, isNotNull);
        node.recovery.networkChanged('offline');
        await expectLater(node.catalog(), throwsA(isA<TransportFailure>()));
        // Explicitly recover when the OS misses an online callback.
        expect(node.recovery.manual(), isTrue);
        await node.checkConnection();
        expect((await node.catalog()).sessions.any((s) => s.id == id), isTrue);
        node.recovery.verified();
        expect(node.recovery.recoveries, 1);
        node.recovery.networkChanged('offline');
        node.recovery.networkChanged('wifi:local');
        await node.checkConnection();
        final reopened = Transcript.fromSnapshot(await node.snapshot(id));
        expect(reopened.cursor, transcript.cursor);
        final replay = Transcript.fromSnapshot(snapshot);
        await for (final event
            in node
                .events(id, afterSeq: snapshot.lastSeq)
                .timeout(const Duration(seconds: 10))) {
          replay.apply(event);
          if (event.type == 'agent_settled') break;
        }
        expect(node.recovery.ownerEpoch, epoch);
        expect(
          replay.messages.map((message) => message.text),
          contains('fixture reply'),
        );
        expect(replay.cursor, transcript.cursor);
        // The protocol fixture seeds a legacy registry entry without a
        // writable native transcript. A failed deletion must leave it visible.
        await expectLater(
          node.deleteSession(id, projectId: catalog.projects.single.id),
          throwsA(isA<NodeException>().having((e) => e.status, 'status', 503)),
        );
        expect(
          (await node.catalog()).sessions.map((entry) => entry.id),
          contains(id),
        );
      } finally {
        await node.logout();
      }
    },
  );
}
