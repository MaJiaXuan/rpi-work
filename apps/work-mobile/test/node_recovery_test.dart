import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/work_node.dart';

void main() {
  testWidgets(
    'an offline hint permits one manual attempt without starting a poll',
    (t) async {
      final link = NodeRecovery();
      final events = <LinkEvent>[];
      link.listen(events.add);
      link.networkChanged('offline');
      link.manual();
      expect(link.available, isTrue);
      expect(events, [LinkEvent.offline, LinkEvent.retry]);
      link.fail(const TransportFailure('offline', LinkFailure.network));
      await t.pump(const Duration(minutes: 5));
      expect(link.offline, isTrue);
      expect(link.attempts, 1);
      link.manual();
      link.verified();
      expect(link.recoveries, 1);
      expect(link.available, isTrue);
      link.networkChanged('offline');
      expect(link.offline, isTrue);
      link.suspend();
      link.manual();
      expect(link.attempts, 2);
      link.remove(events.add);
    },
  );

  testWidgets(
    'an open conversation never waits a minute after repeated failures',
    (t) async {
      final link = NodeRecovery();
      final events = <LinkEvent>[];
      link.listen(events.add);
      link.networkChanged('wifi:1');
      link.liveActivity('active', running: true);
      for (var i = 1; i <= 12; i++) {
        link.fail(null);
        await t.pump(const Duration(seconds: 8));
        expect(link.attempts, i);
      }
      link.manual();
      link.verified(live: true);
      link.remove(events.add);
    },
  );

  testWidgets('a manual retry resets the prolonged outage delay', (t) async {
    final link = NodeRecovery();
    final events = <LinkEvent>[];
    link.listen(events.add);
    for (var i = 0; i < 12; i++) {
      link.fail(null);
      await t.pump(const Duration(minutes: 1));
    }
    link.fail(null);
    link.manual();
    link.fail(null);
    await t.pump(const Duration(milliseconds: 500));
    expect(link.attempts, 14);
    link.remove(events.add);
  });

  testWidgets(
    'a restored route supersedes an offline probe without duplicate wakeups',
    (t) async {
      final link = NodeRecovery();
      final events = <LinkEvent>[];
      link.listen(events.add);
      link.networkChanged('offline');
      link.manual();
      final stale = link.revision;
      link.networkChanged('wifi:2');
      link.networkChanged('wifi:2');
      expect(link.revision, greaterThan(stale));
      expect(link.attempts, 2);
      link.verified();
      expect(link.wifi, isTrue);
      expect(link.recoveries, 1);
      expect(events.last, LinkEvent.verified);
      link.remove(events.add);
    },
  );

  testWidgets(
    'offline retries never bypass expired sign-in or a rejected pin',
    (t) async {
      final link = NodeRecovery();
      final events = <LinkEvent>[];
      link.listen(events.add);
      link.networkChanged('offline');
      link.manual();
      link.fail(const NodeCertificateException('pin rejected'));
      link.networkChanged('wifi:restored');
      await t.pump(const Duration(minutes: 3));
      expect(link.blocked, LinkFailure.certificate);
      expect(link.attempts, 1);
      link.manual();
      link.fail(const NodeException('expired', status: 401));
      link.networkChanged('offline');
      expect(link.manual(), isFalse);
      link.networkChanged('mobile:3');
      expect(link.blocked, LinkFailure.authorization);
      expect(link.attempts, 2);
      link.remove(events.add);
    },
  );

  testWidgets('validation wakes a waiting retry only on the same path', (
    t,
  ) async {
    final link = NodeRecovery();
    final events = <LinkEvent>[];
    link.listen(events.add);
    link.networkChanged('wifi:1');
    link.networkChanged('validated:wifi:1');
    expect(events, isEmpty);
    link.fail(null);
    link.networkChanged('validated:wifi:old');
    expect(link.waiting, isTrue);
    link.networkChanged('validated:wifi:1');
    link.networkChanged('validated:wifi:1');
    expect(events, [LinkEvent.lost, LinkEvent.retry]);
    expect(link.recovering, isTrue);
    expect(link.wifi, isTrue);
    link.verified();
    final revision = link.revision;
    link.networkChanged('validated:wifi:1');
    await t.pump(const Duration(minutes: 1));
    expect(link.attempts, 1);
    expect(link.revision, revision);
    link.remove(events.add);
  });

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
        15000,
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
