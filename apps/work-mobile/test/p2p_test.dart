import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:rpi_node/rpi_node.dart';
import 'package:work_mobile/src/node/p2p.dart';
import 'package:work_mobile/src/node/work_node.dart';

class _Connection extends Fake implements HttpConnectionInfo {
  _Connection(this.remotePort, {this.loopback = true});
  @override
  final int remotePort;
  final bool loopback;
  @override
  InternetAddress get remoteAddress =>
      loopback ? InternetAddress.loopbackIPv4 : InternetAddress('192.0.2.1');
}

void main() {
  testWidgets('a missed P2P pong does not stop probes or accept a duplicate', (
    t,
  ) async {
    final probes = <String>[];
    final heartbeat = P2pHeartbeat(probes.add);
    heartbeat.updateInterval(const Duration(seconds: 5));
    await t.pump(const Duration(seconds: 5));
    expect(probes, isEmpty);
    heartbeat.start(const Duration(seconds: 5));
    await t.pump(const Duration(seconds: 15));
    expect(probes, ['ping-1', 'ping-2', 'ping-3']);
    expect(heartbeat.accept('ping-4'), isFalse);
    expect(heartbeat.accept('ping-1'), isTrue);
    expect(heartbeat.accept('ping-1'), isFalse);
    heartbeat.updateInterval(const Duration(seconds: 20));
    await t.pump(const Duration(seconds: 21));
    expect(probes.length, 5);
    heartbeat.pause();
    await t.pump(const Duration(seconds: 20));
    expect(probes.length, 5);
    expect(heartbeat.accept('ping-4'), isTrue);
    heartbeat.stop();
    await t.pump(const Duration(minutes: 1));
    expect(probes.length, 5);
    expect(heartbeat.accept('ping-5'), isFalse);
  });

  testWidgets(
    'only a response on the selected P2P forward renews the 30 second window',
    (t) async {
      final path = P2pPath();
      var discarded = 0;
      final routes = [
        ForwardRoute(
          'p2p-1',
          () async => 8080,
          identity: 'one',
          discard: () => discarded++,
        ),
        ForwardRoute('relay-2', () async => 8081, identity: 'two'),
      ];
      final p2p = path.routes(routes).first;
      await p2p.open();
      expect(path.responsive, isFalse);
      expect(path.responder(_Connection(8081)), isNull);
      expect(path.responder(_Connection(8080, loopback: false)), isNull);
      final reply = path.responder(_Connection(8080))!;
      reply();
      await t.pump(const Duration(seconds: 29));
      expect(path.routes(routes).single.identity, 'one');
      path.routes(routes).single.discard!();
      expect(discarded, 0);
      reply();
      await t.pump(const Duration(seconds: 29));
      expect(path.responsive, isTrue);
      await t.pump(const Duration(seconds: 1));
      expect(path.routes(routes), hasLength(2));
      p2p.discard!();
      expect(discarded, 1);
      reply();
      expect(path.responsive, isFalse);
      await path.routes(routes).last.open();
      expect(path.responder(_Connection(8081)), isNull);
    },
  );

  testWidgets('P2P retries preserve the forward but hard failures revoke it', (
    t,
  ) async {
    const read = TransportFailure('timeout', LinkFailure.timeout);
    for (final failure in [
      'offline',
      'certificate',
      'authorization',
      'suspend',
      'removed',
    ]) {
      final link = NodeRecovery();
      final path = link.p2p;
      final route = ForwardRoute('p2p-1', () async => 8080, identity: 'one');
      await path.routes([route]).single.open();
      final reply = path.responder(_Connection(8080))!;
      reply();
      expect(link.tolerateReadFailure(read), isTrue);
      expect(
        link.tolerateReadFailure(
          const TransportFailure(
            'write',
            LinkFailure.network,
            outcomeUnknown: true,
          ),
        ),
        isFalse,
      );
      expect(
        link.tolerateReadFailure(
          const TransportFailure('gap', LinkFailure.protocol),
        ),
        isFalse,
      );
      link.fail(null);
      expect(link.waiting, isTrue);
      expect(path.responsive, isTrue);
      switch (failure) {
        case 'offline':
          link.networkChanged('offline');
        case 'certificate':
          link.fail(const NodeCertificateException('certificate'));
        case 'authorization':
          link.fail(const NodeException('expired', status: 401));
        case 'suspend':
          link.suspend();
        case 'removed':
          path.routes([]);
      }
      reply();
      expect(path.responsive, isFalse);
      link.suspend();
    }
  });
}
