import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:rpi_node/rpi_node.dart';
import 'package:work_mobile/src/node/easytier_link.dart';
import 'package:work_mobile/src/node/work_node.dart';

import 'support/node_network.dart';

const _ticket =
    'abababababababababababababababababababababababababababababababab';
// Version 2 envelope using the Rust QR algorithm and nonce bytes 00 through 0b.
const _sealed = <String, Object>{
  'v': 2,
  'type': 'rpi-work-qr',
  'n': 'AAECAwQFBgcICQoL',
  'd':
      'a1CAo2g23V_L5sQNB_gFzREIasWJXFBnWGO_f3ru9d70CvskhGVnaKVfj9TW1J77'
      '4BdZjYPZmCTsSWaTRFHDY_3QY1VXo1qaUQn5N_tKRF6slJgmvHAooeYVfneaOGDa'
      'RCxG0r4yTRpr5p-8ZF_hZcIBWUun87RCOXiQf-'
      'o5aU5rD9W8JoRzZhxi8zXrjsU6AutWWldvNy3PJiAsk79FeGL6QE0kY130Aj8WB2'
      '2gBt1Lox2Kmllz0Z_ZMaVMpXl8K6_5a7wY4sCj2uXuGKEZgEjBjmAhPnyLX_5t0W'
      '7qhIhNwTuHcApvATSMTE_C_6m7V5n7u5ouvMvv9ClTtn3P3Yz4C4Q5uQ',
  'm': 'wJPHDkK5zZGr_7rytHDp4w',
};

const _pin = '1212121212121212121212121212121212121212121212121212121212121212';

final _now = DateTime.fromMillisecondsSinceEpoch(1000000, isUtc: true);

String _plaintext({
  String address = 'https://10.1.2.3:13031/',
  int version = 2,
  Object? certSha256 = _pin,
  int expiresAt = 1120,
}) => jsonEncode({
  'v': version,
  'type': 'rpi-work-node-auth',
  'address': address,
  'ticket': _ticket,
  'expiresAt': expiresAt,
  'nodeId': 'node-a',
  'certSha256': ?certSha256,
});

void main() {
  setUpAll(loadNodeNetwork);
  test('wrapped and unwrapped v2 codes parse to the same pairing', () {
    for (final text in [jsonEncode(_sealed), _plaintext()]) {
      final code = PairingCode.parse(text, now: _now);
      expect(code.origin, Uri.parse('https://10.1.2.3:13031'));
      expect(code.nodeId, 'node-a');
      expect(code.expiresAt, _now.add(const Duration(seconds: 120)));
    }
  });

  test('legacy EasyTier QR still parses for a direct connection', () {
    final direct = jsonDecode(_plaintext()) as Map<String, dynamic>;
    final code = PairingCode.parse(
      jsonEncode({
        ...direct,
        'v': 3,
        'easyTier': {'network': 'work-${'a' * 32}', 'secret': 'b' * 64},
      }),
      now: _now,
    );
    expect(code.origin, Uri.parse('https://10.1.2.3:13031'));
    expect(code.nodeId, 'node-a');
  });

  test(
    'v4 advertises relay enrollment without placing a credential in the QR',
    () {
      final direct = jsonDecode(_plaintext()) as Map<String, dynamic>;
      final qr = {...direct, 'v': 4, 'allowRelay': true};
      final code = PairingCode.parse(jsonEncode(qr), now: _now);
      expect(code.offersRemoteDiscovery, isTrue);
      expect(
        PairingCode.parse(jsonEncode(direct), now: _now).offersRemoteDiscovery,
        isFalse,
      );
      expect(code.nodeId, 'node-a');
      expect(
        () => PairingCode.parse(
          jsonEncode({...qr, 'allowRelay': false}),
          now: _now,
        ),
        throwsFormatException,
      );
      expect(
        () => PairingCode.parse(jsonEncode({...qr, 'easyTier': {}}), now: _now),
        throwsFormatException,
      );
    },
  );

  test(
    'rpi-node resolves a private directory without Work-specific identifiers',
    () {
      expect(NodeNetwork.current, isNotNull);
      final binding = DeviceBinding(
        id: 'device-A',
        network: 'private-mesh',
        credential: '${'A' * 43}=',
        port: 9443,
        routes: [(mode: 'p2p', url: Uri.parse('wss://one.example'))],
      );
      final link = EasyTierLink(binding);
      addTearDown(link.close);
      expect(link.routes().single.name, 'p2p-1');
      final old = binding.storedRoutes;
      final next = [
        {'url': 'tcp://two.example:1234', 'mode': 'relay'},
      ];
      expect(
        binding.refreshRoutes({'id': 'device-B', 'routes': next}),
        isFalse,
      );
      expect(binding.storedRoutes, old);
      expect(binding.refreshRoutes({'id': 'device-A', 'routes': next}), isTrue);
      expect(link.routes().single.name, 'relay-1');
      expect(binding.network, 'private-mesh');
      expect(binding.port, 9443);
      binding.report('revoked');
      expect(link.routes(), isEmpty);
      expect(
        binding.refreshRoutes({'id': 'device-A', 'routes': next}),
        isFalse,
      );
    },
  );

  test('roaming permits only the bound desktop App TLS endpoint', () {
    final profile = EasyTierProfile.parse({
      'network': 'work-${'a' * 32}',
      'credential': '${'A' * 43}=',
      'id': '00000000-0000-0000-0000-000000000000',
      'port': 18093,
      'relay': 'tcp://relay.test:11010',
    });
    final config = NodeNetwork.current!.localForward(45201, profile.port);
    expect(config, contains('bind_addr = "127.0.0.1:45201"'));
    expect(config, contains('dst_addr = "10.201.17.2:18093"'));
    expect(config, isNot(contains(profile.credential)));
    final chains = config.split('[[acl.acl_v1.chains]]').skip(1).toList();
    expect(chains, hasLength(3));
    for (final type in [1, 2, 3]) {
      final chain = chains.singleWhere((c) => c.contains('chain_type = $type'));
      expect(chain, contains('enabled = true\ndefault_action = 2'));
      final rules = chain.split('[[acl.acl_v1.chains.rules]]').skip(1);
      if (type != 2) {
        expect(rules, isEmpty);
        continue;
      }
      expect(rules.single, contains('protocol = 1'));
      expect(rules.single, contains('destination_ips = ["10.201.17.2/32"]'));
      expect(rules.single, contains('ports = ["18093"]'));
      expect(rules.single, contains('action = 1\nenabled = true'));
    }
  });

  test(
    'EasyTier profiles accept WSS and preserve legacy TCP and UDP relays',
    () {
      final profile = {
        'network': 'work-${'a' * 32}',
        'credential': '${'A' * 43}=',
        'id': '00000000-0000-0000-0000-000000000000',
        'port': 13033,
      };
      final staged = {
        ...profile,
        'relay': 'wss://rpi-net.bigfisharc.cn',
        'privatePeer': 'tcp://private.test:11010',
        'officialRelay': 'wss://relay.test',
        'expiresAt': DateTime.now().millisecondsSinceEpoch ~/ 1000 + 120,
      };
      final parsed = EasyTierProfile.parse(staged);
      expect(parsed.toJson(), staged);
      final link = EasyTierLink(parsed);
      expect(link.routes().map((route) => route.name), [
        'p2p-1',
        'p2p-2',
        'relay-3',
      ]);
      parsed.report('offline');
      expect(parsed.bindingProblem, isNull);
      parsed.report('revoked');
      expect(link.routes(), isEmpty);
      expect(EasyTierProfile.parse(parsed.toJson()).bindingProblem, 'revoked');
      final closed = EasyTierLink(EasyTierProfile.parse(staged))..close();
      expect(closed.routes(), isEmpty);
      final expired = EasyTierProfile.parse({...staged, 'expiresAt': 1});
      expect(expired.bindingProblem, 'expired');
      expect(EasyTierLink(expired).routes(), isEmpty);
      expect(
        () =>
            EasyTierProfile.parse({...staged, 'privatePeer': staged['relay']}),
        throwsFormatException,
      );
      expect(
        () => EasyTierProfile.parse({
          ...staged,
          'officialRelay': 'https://bad.test',
        }),
        throwsFormatException,
      );
      for (final relay in [
        'wss://rpi-net.bigfisharc.cn',
        'wss://relay.example:8443/easytier',
        'tcp://relay.example:11010',
        'udp://[2001:db8::1]:11010',
      ]) {
        final json = {...profile, 'relay': relay};
        expect(EasyTierProfile.parse(json).toJson(), json);
      }
      for (final relay in [
        'ws://relay.example',
        'wss://user@relay.example',
        'wss://relay.example:0',
        'wss://relay.example?token=x',
        'tcp://relay.example',
        'udp://relay.example:11010/extra',
      ]) {
        expect(
          () => EasyTierProfile.parse({...profile, 'relay': relay}),
          throwsFormatException,
          reason: relay,
        );
      }
    },
  );

  test(
    'explicit modes survive endpoint changes and invalid updates are ignored',
    () {
      final profile = EasyTierProfile.parse({
        'network': 'work-${'a' * 32}',
        'credential': '${'A' * 43}=',
        'id': '00000000-0000-0000-0000-000000000000',
        'port': 13033,
        'relay': 'wss://old.example',
      });
      final link = EasyTierLink(profile);
      final routes = [
        {'mode': 'p2p', 'url': 'wss://new.example'},
        {'mode': 'relay', 'url': 'wss://rpi-net.bigfisharc.cn'},
        {'mode': 'auto', 'url': 'tcp://backup.example:1234'},
        {'mode': 'p2p', 'url': 'udp://more.example:5678'},
      ];
      expect(
        profile.refreshRoutes({'id': profile.id, 'routes': routes}),
        isTrue,
      );
      expect(link.routes().map((r) => r.name), [
        'p2p-1',
        'relay-2',
        'auto-3',
        'p2p-4',
      ]);
      final stored = profile.toJson();
      expect(stored['relay'], 'wss://new.example');
      expect(EasyTierProfile.parse(stored).sameRoutes(profile), isTrue);
      for (final update in [
        {'id': 'wrong', 'routes': routes.reversed.toList()},
        {
          'id': profile.id,
          'routes': [routes.first, routes.first],
        },
        {'id': profile.id, 'routes': []},
        {
          'id': profile.id,
          'routes': [
            {'mode': 'p2p', 'url': 'https://invalid'},
          ],
        },
        {
          'id': profile.id,
          'routes': [
            {'mode': 'unknown', 'url': 'wss://invalid'},
          ],
        },
      ]) {
        expect(profile.refreshRoutes(update), isFalse);
        expect(profile.toJson(), stored);
      }
      profile.report('revoked');
      expect(
        profile.refreshRoutes({
          'id': profile.id,
          'routes': routes.reversed.toList(),
        }),
        isFalse,
      );
    },
  );

  test('rejects tampered envelope and redacts malformed credential input', () {
    for (final text in [
      jsonEncode({
        ..._sealed,
        'm': 'A${(_sealed['m'] as String).substring(1)}',
      }),
      jsonEncode({..._sealed, 'd': 'invalid='}),
      '${_plaintext()}$_ticket',
    ]) {
      expect(
        () => PairingCode.parse(text, now: _now),
        throwsA(
          isA<FormatException>().having(
            (error) => error.toString(),
            'redacted error',
            'FormatException: Invalid WorkrPi authorization code.',
          ),
        ),
      );
    }
  });

  test('rejects v1 and requires an exact lowercase SHA-256 fingerprint', () {
    for (final text in [
      _plaintext(version: 1, certSha256: null),
      _plaintext(version: 1),
      _plaintext(certSha256: null),
      _plaintext(certSha256: 'AB' * 32),
      _plaintext(certSha256: 'ab' * 31),
      _plaintext(certSha256: '${'ab' * 32} '),
      _plaintext(certSha256: 'gz' * 32),
      _plaintext(certSha256: 123),
    ]) {
      expect(() => PairingCode.parse(text, now: _now), throwsFormatException);
    }
  });

  test('rejects expired codes and unsafe node addresses', () {
    expect(
      () => PairingCode.parse(_plaintext(expiresAt: 1000), now: _now),
      throwsFormatException,
    );
    expect(
      () => PairingCode.parse(_plaintext(expiresAt: 1181), now: _now),
      throwsFormatException,
    );
    for (final address in [
      'http://10.1.2.3:13031',
      'https://localhost:13031',
      'https://127.0.0.1:13031',
      'https://[::ffff:127.0.0.1]:13031',
      'https://node.test@other.test',
      'https://node.test/path',
      'https://node.test/?ticket=$_ticket',
    ]) {
      expect(
        () => PairingCode.parse(_plaintext(address: address), now: _now),
        throwsFormatException,
      );
    }
  });
}
