import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/work_node.dart';

void main() {
  testWidgets('one shared retry clock, no polling offline, LAN wakes once', (
    t,
  ) async {
    final recovery = NodeRecovery();
    final catalog = <LinkEvent>[];
    final conversation = <LinkEvent>[];
    recovery.listen(catalog.add);
    recovery.listen(conversation.add);
    recovery.networkChanged('mobile:1');
    recovery.fail(null);
    recovery.fail(const TransportFailure('timeout', LinkFailure.timeout));
    expect(catalog, [LinkEvent.lost]);
    await t.pump(const Duration(milliseconds: 350));
    expect(recovery.attempts, 0);
    recovery.networkChanged('offline');
    await t.pump(const Duration(hours: 1));
    expect(recovery.attempts, 0);
    expect(recovery.available, isFalse);
    recovery.networkChanged('wifi:2');
    recovery.networkChanged('wifi:2');
    expect(recovery.attempts, 1);
    expect(recovery.available, isTrue);
    recovery.liveActivity('example', running: true);
    recovery.verified();
    expect(recovery.recovering, isTrue);
    recovery.verified(live: true);
    expect(recovery.recoveries, 1);
    expect(conversation, [
      LinkEvent.lost,
      LinkEvent.offline,
      LinkEvent.retry,
      LinkEvent.verified,
    ]);
    expect(conversation, catalog);
    recovery.remove(catalog.add);
    recovery.remove(conversation.add);
  });

  testWidgets(
    'jitter backs off, network change bypasses it, suspension cancels work',
    (t) async {
      final link = NodeRecovery();
      final events = <LinkEvent>[];
      link.listen(events.add);
      link.networkChanged('wifi:1');
      for (final delay in [
        500,
        1000,
        2000,
        4000,
        8000,
        15000,
        15000,
        15000,
        15000,
        15000,
        60000,
      ]) {
        link.fail(null);
        await t.pump(Duration(milliseconds: delay * 4 ~/ 5));
        expect(link.waiting, isTrue);
        await t.pump(Duration(milliseconds: delay ~/ 5));
        expect(link.waiting, isFalse);
      }
      link.fail(null);
      link.networkChanged('mobile:2');
      expect(link.attempts, 12);
      link.fail(null);
      link.suspend();
      link.networkChanged('wifi:3');
      await t.pump(const Duration(minutes: 10));
      expect(link.attempts, 12);
      link.resume();
      link.verified();
      link.liveActivity('example', running: true);
      expect(link.heartbeat.inSeconds, 5);
      link.liveActivity('example', running: false);
      expect(link.heartbeat.inSeconds, 10);
      await t.pump(const Duration(seconds: 45));
      expect(link.heartbeat.inSeconds, 20);
      link.remove(events.add);
    },
  );

  testWidgets('switching network cannot bypass failed pin or expired login', (
    t,
  ) async {
    for (final error in [
      const NodeCertificateException('private'),
      const NodeException('private', status: 401),
    ]) {
      final link = NodeRecovery();
      final events = <LinkEvent>[];
      link.listen(events.add);
      link.networkChanged('wifi:1');
      link.fail(error);
      link.networkChanged('mobile:2');
      await t.pump(const Duration(minutes: 3));
      expect(events, [LinkEvent.blocked]);
      expect(
        link.blocked,
        error.authorizationLost
            ? LinkFailure.authorization
            : LinkFailure.certificate,
      );
      link.remove(events.add);
    }
  });
}
