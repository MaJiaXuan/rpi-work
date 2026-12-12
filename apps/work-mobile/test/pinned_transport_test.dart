import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/pinned_transport.dart';

class _LiveHttp extends HttpOverrides {}

void main() {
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
