import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rpi_node/rpi_node.dart';

import 'support/node_network.dart';

class _LiveHttp extends HttpOverrides {}

void main() {
  setUpAll(loadNodeNetwork);
  test(
    'a stalled LAN handshake races the forward without duplicating POST',
    () async {
      final pem = File('test/support/node_test_cert.pem').readAsLinesSync();
      final pin = sha256
          .convert(
            base64Decode(pem.where((line) => !line.startsWith('-----')).join()),
          )
          .toString();
      final address = InternetAddress.loopbackIPv4;
      final direct = await ServerSocket.bind(address, 0);
      final context = SecurityContext()
        ..useCertificateChain('test/support/node_test_cert.pem')
        ..usePrivateKey('test/support/node_test_key.pem');
      final relay = await HttpServer.bindSecure(address, 0, context);
      addTearDown(direct.close);
      addTearDown(() => relay.close(force: true));
      final closed = Completer<void>();
      var directAttempts = 0;
      direct.listen((socket) {
        directAttempts++;
        addTearDown(socket.destroy);
        socket.listen(
          (_) {},
          onDone: () {
            if (!closed.isCompleted) closed.complete();
          },
        );
      });
      final requests = <String>[];
      relay.listen((request) async {
        requests.add(await utf8.decoder.bind(request).join());
        request.response
          ..persistentConnection = false
          ..write('ok');
        await request.response.close();
      });
      final origin = Uri.parse('https://127.0.0.1:${direct.port}');
      await HttpOverrides.runWithHttpOverrides(() async {
        final winners = <String>[];
        final client = pinnedNodeClient(
          origin,
          pin,
          directTimeout: const Duration(seconds: 10),
          stagger: const Duration(milliseconds: 100),
          relayPort: () async => relay.port,
          onConnected: winners.add,
        );
        addTearDown(() => client.close(force: true));
        for (final body in ['first', 'second']) {
          final request = await client
              .postUrl(origin)
              .timeout(const Duration(seconds: 3));
          request.write(body);
          final response = await request.close();
          expect(await utf8.decoder.bind(response).join(), 'ok');
        }
        await closed.future.timeout(const Duration(seconds: 2));
        expect(winners, ['easytier', 'easytier']);
        expect(requests, ['first', 'second']);
        expect(directAttempts, 1);
      }, _LiveHttp());
    },
  );

  test(
    'a fast LAN never starts roaming and cancels a pending fallback',
    () async {
      final pem = File('test/support/node_test_cert.pem').readAsLinesSync();
      final pin = sha256
          .convert(
            base64Decode(pem.where((line) => !line.startsWith('-----')).join()),
          )
          .toString();
      final context = SecurityContext()
        ..useCertificateChain('test/support/node_test_cert.pem')
        ..usePrivateKey('test/support/node_test_key.pem');
      final lan = await HttpServer.bindSecure(
        InternetAddress.loopbackIPv4,
        0,
        context,
      );
      addTearDown(() => lan.close(force: true));
      lan.listen((request) => request.response.close());
      final origin = Uri.parse('https://127.0.0.1:${lan.port}');
      await HttpOverrides.runWithHttpOverrides(() async {
        final winners = <String>[];
        var opened = 0;
        var discarded = 0;
        final pending = Completer<int?>();
        for (final preferForward in [false, true]) {
          final client = pinnedNodeClient(
            origin,
            pin,
            preferForward: () => preferForward,
            routes: () => [
              ForwardRoute(
                'p2p-1',
                () {
                  opened++;
                  return pending.future;
                },
                discard: () {
                  discarded++;
                },
              ),
            ],
            onConnected: winners.add,
          );
          final response = await (await client.getUrl(origin)).close();
          await response.drain<void>();
          client.close(force: true);
          expect(opened, preferForward ? 1 : 0);
        }
        pending.complete(lan.port);
        await Future<void>.delayed(Duration.zero);
        expect(winners, ['direct', 'direct']);
        expect(discarded, 1);
      }, _LiveHttp());
    },
  );

  test('changing networks aborts all stalled handshakes immediately', () async {
    final lan = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(lan.close);
    final origin = Uri.parse('https://127.0.0.1:${lan.port}');
    final waiting = Completer<void>();
    var count = 0;
    lan.listen((socket) {
      addTearDown(socket.destroy);
      socket.listen((_) {
        if (++count == 2) waiting.complete();
      });
    });
    await HttpOverrides.runWithHttpOverrides(() async {
      final group = NodeDialGroup();
      final client = pinnedNodeClient(origin, '0' * 64, group: group);
      addTearDown(() => client.close(force: true));
      final results = [
        for (var i = 0; i < 2; i++)
          expectLater(client.getUrl(origin), throwsA(isA<SocketException>())),
      ];
      await waiting.future.timeout(const Duration(seconds: 3));
      group.close();
      await Future.wait(results).timeout(const Duration(seconds: 2));
      await expectLater(client.getUrl(origin), throwsA(isA<SocketException>()));
    }, _LiveHttp());
  });

  test(
    'keeps the HTTP authority when falling back to the local forward',
    () async {
      final context = SecurityContext()
        ..useCertificateChain('test/support/node_test_cert.pem')
        ..usePrivateKey('test/support/node_test_key.pem');
      final relay = await HttpServer.bindSecure(
        InternetAddress.loopbackIPv4,
        0,
        context,
      );
      addTearDown(() => relay.close(force: true));
      relay.listen((request) async {
        request.response.write(request.headers.value(HttpHeaders.hostHeader));
        await request.response.close();
      });
      final sample = await SecureSocket.connect(
        InternetAddress.loopbackIPv4,
        relay.port,
        onBadCertificate: (_) => true,
      );
      final pin = sha256.convert(sample.peerCertificate!.der).toString();
      sample.destroy();

      final reservation = await ServerSocket.bind(
        InternetAddress.loopbackIPv4,
        0,
      );
      final address = Uri.parse('https://127.0.0.1:${reservation.port}');
      await reservation.close();
      var relayCalls = 0;
      Future<int> useRelay() async {
        relayCalls++;
        return relay.port;
      }

      await HttpOverrides.runWithHttpOverrides(() async {
        Future<String> request(HttpClient client, Uri uri) async {
          try {
            final response = await (await client.getUrl(uri)).close();
            return await response.transform(utf8.decoder).join();
          } finally {
            client.close(force: true);
          }
        }

        expect(
          await request(
            pinnedNodeClient(address, pin, relayPort: useRelay),
            address,
          ),
          address.authority,
        );
        expect(relayCalls, 1);
        // Use real pinned TLS on the winning forward. No request is sent via
        // the two unreachable signalling paths before the final fallback.
        for (var winner = 0; winner <= 3; winner++) {
          final calls = <int>[];
          final released = <int>[];
          final verified = <String>[];
          final staged = pinnedNodeClient(
            address,
            pin,
            routes: () => [
              for (var i = 0; i < 3; i++)
                ForwardRoute('stage-$i', () async {
                  calls.add(i);
                  if (i == winner) return relay.port;
                  throw const SocketException('unavailable');
                }, discard: () => released.add(i)),
            ],
            onConnected: verified.add,
          );
          if (winner == 3) {
            await expectLater(
              request(staged, address),
              throwsA(isA<SocketException>()),
            );
            expect(verified, isEmpty);
          } else {
            expect(await request(staged, address), address.authority);
            expect(verified, ['stage-$winner']);
          }
          expect(calls, [for (var i = 0; i <= winner && i < 3; i++) i]);
          expect(released, [for (var i = 0; i < winner; i++) i]);
        }
        final early = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
        addTearDown(early.close);
        early.listen((socket) => socket.listen((_) => socket.destroy()));
        final opened = <String>[];
        HttpClient staged(String fingerprint, int firstPort) =>
            pinnedNodeClient(
              address,
              fingerprint,
              relayTimeout: const Duration(seconds: 2),
              routes: () => [
                ForwardRoute('first', () async {
                  opened.add('first');
                  return firstPort;
                }),
                ForwardRoute('fallback', () async {
                  opened.add('fallback');
                  return relay.port;
                }),
              ],
            );
        expect(
          await request(staged(pin, early.port), address),
          address.authority,
        );
        expect(opened, ['first', 'fallback']);
        opened.clear();
        await expectLater(
          request(staged('0' * 64, relay.port), address),
          throwsA(isA<HandshakeException>()),
        );
        expect(opened, ['first']);
        final direct = address.replace(port: relay.port);
        expect(
          await request(
            pinnedNodeClient(direct, pin, relayPort: useRelay),
            direct,
          ),
          direct.authority,
        );
        expect(relayCalls, 1);
        await expectLater(
          request(
            pinnedNodeClient(direct, '0' * 64, relayPort: useRelay),
            direct,
          ),
          throwsA(isA<HandshakeException>()),
        );
        expect(relayCalls, 1);
      }, _LiveHttp());
    },
  );

  test(
    'serializes reconnects and forgets a replaced endpoint with the same label',
    () async {
      final server = await HttpServer.bindSecure(
        InternetAddress.loopbackIPv4,
        0,
        SecurityContext()
          ..useCertificateChain('test/support/node_test_cert.pem')
          ..usePrivateKey('test/support/node_test_key.pem'),
      );
      addTearDown(() => server.close(force: true));
      server.listen((request) => request.response.close());
      final pem = File('test/support/node_test_cert.pem').readAsLinesSync();
      final pin = sha256
          .convert(
            base64Decode(pem.where((line) => !line.startsWith('-----')).join()),
          )
          .toString();
      final unused = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
      final origin = Uri.parse('https://127.0.0.1:${unused.port}');
      await unused.close();
      await HttpOverrides.runWithHttpOverrides(() async {
        final attempts = <String>[];
        var inFlight = 0;
        var replacement = false;
        final client = pinnedNodeClient(
          origin,
          pin,
          routes: () => [
            ForwardRoute('p2p-1', () async {
              attempts.add('first');
              return replacement ? server.port : null;
            }),
            ForwardRoute('relay-2', () async {
              attempts.add('second');
              expect(++inFlight, 1);
              await Future<void>.delayed(const Duration(milliseconds: 20));
              inFlight--;
              return server.port;
            }, identity: replacement ? 'new' : 'old'),
          ],
        );
        addTearDown(() => client.close(force: true));
        Future<void> read() async {
          final request = await client.getUrl(origin);
          request.persistentConnection = false;
          await (await request.close()).drain<void>();
        }

        await Future.wait([read(), read()]);
        expect(attempts, ['first', 'second', 'second']);
        replacement = true;
        await read();
        expect(attempts.last, 'first');
      }, _LiveHttp());
    },
  );

  test(
    'retries a stalled relay handshake without restarting the tunnel',
    () async {
      final context = SecurityContext()
        ..useCertificateChain('test/support/node_test_cert.pem')
        ..usePrivateKey('test/support/node_test_key.pem');
      final pem = File('test/support/node_test_cert.pem').readAsLinesSync();
      final pin = sha256
          .convert(
            base64Decode(pem.where((line) => !line.startsWith('-----')).join()),
          )
          .toString();
      final forward = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
      final port = forward.port;
      addTearDown(forward.close);
      final waiting = forward.first.then((stalled) async {
        addTearDown(stalled.destroy);
        await forward.close();
        final ready = await HttpServer.bindSecure(
          InternetAddress.loopbackIPv4,
          port,
          context,
        );
        addTearDown(() => ready.close(force: true));
        ready.listen((request) {
          request.response.write('connected');
          request.response.close();
        });
      });
      final reservation = await ServerSocket.bind(
        InternetAddress.loopbackIPv4,
        0,
      );
      final origin = Uri.parse('https://127.0.0.1:${reservation.port}');
      await reservation.close();
      var starts = 0;
      await HttpOverrides.runWithHttpOverrides(() async {
        final client = pinnedNodeClient(
          origin,
          pin,
          relayPort: () async {
            starts++;
            return port;
          },
        );
        try {
          final request = await client.getUrl(origin);
          final response = await request.close();
          expect(await utf8.decoder.bind(response).join(), 'connected');
          expect(starts, 1);
        } finally {
          client.close(force: true);
        }
      }, _LiveHttp());
      await waiting;
    },
  );
}
