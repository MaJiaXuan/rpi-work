import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:cryptography/cryptography.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/work_node.dart';

import 'support/node_network.dart';
import 'support/node_tls.dart';

const _id = 'studio-test';
final _channel = '0b' * 32;
final _stableChannel = '1b' * 32;
final _ticket = 'cd' * 32;
final _hash = sha256
    .convert(utf8.encode('mobile-tls:$_id'))
    .toString()
    .substring(0, 16);

List<int> _bytes(String text) => [
  for (var i = 0; i < text.length; i += 2)
    int.parse(text.substring(i, i + 2), radix: 16),
];

class _Fixture {
  _Fixture(this.node, this.bridge, this.address);
  final NodeTls node;
  final HttpServer bridge;
  final Uri address;
  final paths = <String>[];
  final joinedChannels = <String>[];
  bool invitePending = true;
  bool invitedDeviceExists = true;
  bool denyInventory = false;
  bool redeemRedirect = false;
  bool reuseInvitationChannel = false;
  final connections = <WebSocket>{};
  var joins = 0;
  var renewals = 0;
  var revoked = false;
  var paused = false;
  var rejectNext = false;
  var uncertainWrite = false;
  var wrongDevice = false;
  var wrongNode = false;
  var redirect = false;
  var redirected = false;
  String? publicKey;
  String? deviceId;
  String get cookie =>
      'rpi_work_desktop_$_hash=${(renewals + 1).toRadixString(16).padLeft(64, '0')}';
  String get challenge => (renewals + 20).toRadixString(16).padLeft(64, '0');

  static Future<_Fixture> start({bool direct = false}) async {
    final node = await NodeTls.start();
    final bridge = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    final unused = await ServerSocket.bind(node.address.host, 0);
    final address = direct
        ? node.address
        : node.address.replace(port: unused.port);
    await unused.close();
    final fixture = _Fixture(node, bridge, address);
    node.server.listen(fixture.handle);
    bridge.listen(fixture.forward);
    addTearDown(() async {
      for (final ws in fixture.connections.toList()) {
        ws.close().ignore();
      }
      await bridge.close(force: true);
      await node.server.close(force: true);
    });
    return fixture;
  }

  Json get payload => {
    'type': 'rpi-work-node-auth',
    'v': 5,
    'allowRelay': true,
    'address': '$address',
    'nodeId': _id,
    'ticket': _ticket,
    'certSha256': node.certSha256,
    'expiresAt': DateTime.now().millisecondsSinceEpoch ~/ 1000 + 120,
    'bridge': {
      'url': 'ws://127.0.0.1:${bridge.port}/join/test?mode=one',
      'channel': _channel,
    },
  };
  Json get invitationBridge => payload['bridge'] as Json;
  Json get stableBridge => {
    ...invitationBridge,
    'channel': reuseInvitationChannel ? _channel : _stableChannel,
  };

  String invitationLink({int? expiresAt, Json? change}) {
    final data = {...payload, ...?change}..remove('allowRelay');
    data.addAll({'v': 1, 'type': 'workrpi-invitation', 'expiresAt': expiresAt});
    return '${PairingCode.invitationPrefix}${base64Url.encode(utf8.encode(jsonEncode(data))).replaceAll('=', '')}';
  }

  Future<WorkNode> connectInvitation({Json? change}) async {
    final paired = await WorkNode.connect(
      PairingCode.parse(invitationLink(change: change)),
    );
    addTearDown(paired.close);
    return paired;
  }

  Future<WorkNode> connect([Json? change]) async {
    final paired = await WorkNode.connect(
      PairingCode.parse(jsonEncode({...payload, ...?change})),
    );
    addTearDown(paired.close);
    return paired;
  }

  Future<void> forward(HttpRequest request) async {
    if (request.uri.path == '/redirected') redirected = true;
    if (redirect) {
      await request.response.redirect(Uri.parse('/redirected'));
      return;
    }
    expect(request.uri.toString(), '/join/test?mode=one');
    expect(request.headers['Sec-WebSocket-Extensions'], isNull);
    expect(request.headers['cookie'], isNull);
    final ws = await WebSocketTransformer.upgrade(
      request,
      compression: CompressionOptions.compressionOff,
    );
    connections.add(ws);
    final tcp = await Socket.connect(node.address.host, node.address.port);
    var joined = false;
    try {
      await for (final frame in ws) {
        if (!joined) {
          expect(frame, isIn(['join $_channel', 'join $_stableChannel']));
          joinedChannels.add((frame as String).substring('join '.length));
          joined = true;
          joins++;
          ws.add('ready');
          tcp.listen(
            ws.add,
            onDone: () => ws.close().ignore(),
            onError: (Object _) => ws.close().ignore(),
          );
        } else {
          expect(frame, isA<List<int>>());
          tcp.add(frame as List<int>);
        }
      }
    } on IOException {
      // A failed TLS handshake tears down both ends of the tunnel.
    } finally {
      connections.remove(ws);
      tcp.destroy();
    }
  }

  Future<void> handle(HttpRequest request) async {
    expect(request.headers.value('host'), address.authority);
    final path = request.uri.path.substring('/api/v1/'.length);
    paths.add(path);
    final response = request.response;
    final raw = await utf8.decoder.bind(request).join();
    final body = raw.isEmpty ? <String, dynamic>{} : jsonDecode(raw) as Json;
    final sent = request.headers.value('cookie');
    Json data = {};
    if (path == 'health') {
      expect(sent, isNull);
      data = {'sharingEnabled': true, 'nodeId': wrongNode ? 'other' : _id};
    } else if (path == 'auth/invitations') {
      expect(sent, cookie);
      if (denyInventory) {
        response.statusCode = 403;
      } else if (request.method == 'POST') {
        expect(body, {'inviteSeconds': null, 'accessSeconds': 3600});
        data = {
          'id': 'invite-1',
          'link': invitationLink(),
          'inviteExpiresAt': null,
        };
      } else {
        expect(request.method, 'GET');
        data = {
          'accessExpiresAt': 2000000000,
          'invitations': [
            if (invitePending)
              {
                'id': 'invite-1',
                'inviteExpiresAt': null,
                'accessSeconds': 3600,
              },
          ],
          'devices': [
            if (invitedDeviceExists)
              {
                'id': 'device-1',
                'deviceName': 'Phone',
                'expiresAt': 1999999999,
              },
          ],
        };
      }
    } else if (path == 'auth/invitations/invite-1' ||
        path == 'auth/invited-devices/device-1') {
      expect(sent, cookie);
      expect(request.method, 'DELETE');
      if (path == 'auth/invitations/invite-1') {
        invitePending = false;
      } else {
        invitedDeviceExists = false;
      }
    } else if (path.startsWith('auth/')) {
      expect(request.method, 'POST');
      expect(sent, isNull);
      if (path == 'auth/device/challenge') {
        expect(body, {'deviceId': deviceId});
        if (paused) response.statusCode = 403;
        if (revoked) response.statusCode = 401;
        data = {'challenge': challenge};
      } else {
        final invitation = path == 'auth/invitations/redeem';
        if (invitation && redeemRedirect) {
          await response.redirect(Uri.parse('/api/v1/auth/qr/redeem'));
          return;
        }
        if (path == 'auth/qr/redeem' || invitation) {
          publicKey = body['deviceKey'] as String;
          expect(publicKey, matches(RegExp(r'^[0-9a-f]{64}$')));
          expect(body, {
            'ticket': _ticket,
            'deviceKey': publicKey,
            'easyTier': false,
          });
          deviceId = sha256.convert(_bytes(publicKey!)).toString();
        } else {
          expect(path, 'auth/device/renew');
          final signature = body['signature'] as String;
          expect(signature, matches(RegExp(r'^[0-9a-f]{128}$')));
          expect(body, {
            'challenge': challenge,
            'deviceId': deviceId,
            'signature': signature,
            'easyTier': false,
          });
          final verified = await Ed25519().verify(
            utf8.encode('workrpi-device-v1\n$_id\n$deviceId\n$challenge\n0'),
            signature: Signature(
              _bytes(signature),
              publicKey: SimplePublicKey(
                _bytes(publicKey!),
                type: KeyPairType.ed25519,
              ),
            ),
          );
          expect(verified, isTrue);
          renewals++;
        }
        response.headers.add(
          'Set-Cookie',
          '$cookie; Secure; HttpOnly; Path=/; Max-Age=600',
        );
        data = {
          'authenticated': true,
          'deviceId': wrongDevice ? 'ef' * 32 : deviceId,
          if (invitation) 'bridge': stableBridge,
        };
      }
    } else {
      if (path == 'projects' && uncertainWrite) {
        response.statusCode = 503;
      } else if (sent != cookie || rejectNext) {
        response.statusCode = 401;
        rejectNext = false;
      }
      data = {
        'authenticated': true,
        'supportedActions': ['read'],
      };
    }
    response.write(jsonEncode(data));
    await response.close();
  }
}

void main() {
  test(
    'invitation payload validates its wire format, route and expiration',
    () async {
      final fixture = await _Fixture.start();
      final now = DateTime.utc(2026);
      final expiresAt = now.add(const Duration(days: 90));
      final code = PairingCode.parse(
        fixture.invitationLink(
          expiresAt: expiresAt.millisecondsSinceEpoch ~/ 1000,
        ),
        now: now,
      );
      expect(code.isInvitation, isTrue);
      expect(code.bindsDevice, isTrue);
      expect(code.expiresAt, expiresAt);
      expect(PairingCode.parse(fixture.invitationLink()).expiresAt, isNull);
      expect(
        () => PairingCode.parse('${fixture.invitationLink()}='),
        throwsFormatException,
      );
      expect(
        () => PairingCode.parse(fixture.invitationLink(expiresAt: 1)),
        throwsA(isA<ExpiredPairingCode>()),
      );
      for (final change in [
        {'address': 'http://studio.example'},
        {'certSha256': 'invalid'},
        {
          'bridge': {
            ...fixture.invitationBridge,
            'url': 'wss://user@bridge.example/',
          },
        },
      ]) {
        expect(
          () => PairingCode.parse(fixture.invitationLink(change: change)),
          throwsFormatException,
        );
      }
    },
  );

  test('invitation redemption switches routes and persists only the stable device channel', () async {
    final fixture = await _Fixture.start();
    final node = await fixture.connectInvitation();
    expect(fixture.paths, ['health', 'auth/invitations/redeem', 'auth']);
    expect(fixture.joinedChannels.first, _channel);
    expect(fixture.joinedChannels.last, _stableChannel);
    final dir = await Directory.systemTemp.createTemp();
    addTearDown(() => dir.delete(recursive: true));
    FlutterSecureStorage.setMockInitialValues({});
    const storage = FlutterSecureStorage();
    final store = RecentNodes(directory: () async => dir);
    await store.remember(node);
    node.close();
    final entry = (await store.load()).single;
    final record = (await storage.read(key: 'work-node-${entry.key}'))!;
    expect(record, isNot(contains(_channel)));
    expect(record, isNot(contains(_ticket)));
    final device = (jsonDecode(record) as Json)['device'] as Json;
    expect(device['delegated'], isTrue);
    expect(device['bridge'], fixture.stableBridge);
    fixture.joinedChannels.clear();
    final restored = store.open(entry);
    addTearDown(restored.close);
    await restored.checkConnection();
    expect(fixture.renewals, 1);
    expect(fixture.joinedChannels, isNotEmpty);
    expect(fixture.joinedChannels, everyElement(_stableChannel));
  });

  test(
    'invitation redemption rejects a redirect and an unchanged channel',
    () async {
      final fixture = await _Fixture.start();
      fixture.redeemRedirect = true;
      await expectLater(
        fixture.connectInvitation(),
        throwsA(isA<NodeException>()),
      );
      expect(fixture.paths, ['health', 'auth/invitations/redeem']);
      fixture.redeemRedirect = false;
      fixture.reuseInvitationChannel = true;
      await expectLater(
        fixture.connectInvitation(),
        throwsA(isA<NodeException>()),
      );
      expect(fixture.paths.last, 'auth/invitations/redeem');
    },
  );

  test(
    'paired device creates, lists and revokes invitations and issued devices',
    () async {
      final fixture = await _Fixture.start(direct: true);
      final node = await fixture.connect();
      final created = await node.createInvitation(
        inviteSeconds: null,
        accessSeconds: 3600,
      );
      expect(created.link, fixture.invitationLink());
      final inventory = await node.listInvitations();
      expect(inventory.accessExpiresAt?.millisecondsSinceEpoch, 2000000000000);
      expect(inventory.invitations.single.accessSeconds, 3600);
      expect(inventory.devices.single.deviceName, 'Phone');
      await node.revokeInvitation(created.id);
      await node.revokeInvitedDevice(inventory.devices.single.id);
      final refreshed = await node.listInvitations();
      expect(refreshed.invitations, isEmpty);
      expect(refreshed.devices, isEmpty);
      fixture.denyInventory = true;
      await expectLater(
        node.listInvitations(),
        throwsA(
          isA<NodeException>().having((error) => error.status, 'status', 403),
        ),
      );
      expect(node.needsAuthorization, isFalse);
    },
  );

  test('v5 enforces bridge URL, channel, relay and payload shape', () async {
    final fixture = await _Fixture.start();
    final bridge = {'url': 'wss://example.org/path', 'channel': _channel};
    final data = {...fixture.payload, 'bridge': bridge};
    expect(PairingCode.parse(jsonEncode(data)).bindsDevice, isTrue);
    for (final patch in [
      {'v': 4},
      {'allowRelay': false},
      {'extra': 'x'},
      {'bridge': null},
      {
        'bridge': {...bridge, 'channel': _channel.toUpperCase()},
      },
      {
        'bridge': {...bridge, 'extra': 'x'},
      },
      for (final url in [
        'ws://example.org/',
        'ws://localhost/',
        'https://example.org/',
        'wss://a@host/',
        'wss://host:0/',
        'wss://host/#x',
      ])
        {
          'bridge': {...bridge, 'url': url},
        },
    ]) {
      expect(
        () => PairingCode.parse(jsonEncode({...data, ...patch})),
        throwsFormatException,
      );
    }
  });

  test('bridge without native support pairs, persists, renews once and forgets revoked device', () async {
    final fixture = await _Fixture.start();
    final node = await fixture.connect();
    expect(node.lastConnectionRoute, 'bridge');
    expect(fixture.paths, ['health', 'auth/qr/redeem', 'auth']);
    expect(node.fullBindingId, fixture.deviceId);
    final dir = await Directory.systemTemp.createTemp();
    addTearDown(() => dir.delete(recursive: true));
    FlutterSecureStorage.setMockInitialValues({});
    const storage = FlutterSecureStorage();
    final store = RecentNodes(directory: () async => dir);
    await store.remember(node);
    node.close();
    final entry = (await store.load()).single;
    expect(entry.hasSavedBinding, isTrue);
    final index = await File('${dir.path}/node-history-v1/connections.json')
        .readAsString();
    for (final field in ['seed', 'deviceId', 'channel', 'bridge', 'token']) {
      expect(index, isNot(contains(field)));
    }
    final key = 'work-node-${entry.key}';
    final data = jsonDecode((await storage.read(key: key))!) as Json;
    expect(
      (data['device'] as Json)['seed'],
      matches(RegExp(r'^[0-9a-f]{64}$')),
    );
    expect((data['device'] as Json)['bridge'], fixture.payload['bridge']);
    final restored = store.open(entry);
    addTearDown(restored.close);
    await Future.wait([restored.checkConnection(), restored.checkConnection()]);
    expect(fixture.renewals, 1);
    expect(fixture.joins, greaterThanOrEqualTo(2));
    fixture.rejectNext = true;
    expect(await restored.sessionManagementCapabilities(), {'read'});
    expect(fixture.renewals, 2);
    fixture.rejectNext = true;
    await expectLater(
      restored.createProject('test'),
      throwsA(
        isA<NodeException>().having(
          (e) => e.authorizationLost,
          'authorization lost',
          false,
        ),
      ),
    );
    expect(fixture.paths.where((path) => path == 'projects'), hasLength(1));
    fixture.uncertainWrite = true;
    await expectLater(
      restored.createProject('test'),
      throwsA(
        isA<NodeException>().having(
          (e) => e.outcomeUnknown,
          'uncertain write',
          true,
        ),
      ),
    );
    expect(fixture.paths.where((path) => path == 'projects'), hasLength(2));
    expect(fixture.renewals, 3);
    final record = jsonDecode((await storage.read(key: key))!) as Json;
    expect(record['token'], fixture.cookie.split('=').last);
    restored.close();
    await storage.write(
      key: key,
      value: jsonEncode({...record, 'expiresAt': 1}),
    );
    final expired = store.open(entry);
    addTearDown(expired.close);
    await expired.checkConnection();
    expect(fixture.renewals, 4);
    fixture.paused = true;
    fixture.rejectNext = true;
    await expectLater(
      expired.checkConnection(),
      throwsA(isA<NodeException>().having((e) => e.status, 'paused', 403)),
    );
    expect(await storage.containsKey(key: key), isTrue);
    fixture.paused = false;
    await expired.checkConnection();
    expect(fixture.renewals, 5);
    fixture.revoked = true;
    fixture.rejectNext = true;
    await expectLater(
      expired.checkConnection(),
      throwsA(
        isA<NodeException>().having(
          (e) => e.authorizationLost,
          'revoked',
          true,
        ),
      ),
    );
    expect(expired.needsAuthorization, isTrue);
    expect(await storage.containsKey(key: key), isFalse);
    final count = fixture.paths.length;
    await expectLater(expired.checkConnection(), throwsA(isA<NodeException>()));
    expect(fixture.paths, hasLength(count));
  });

  test(
    'no ticket on pin or node mismatch, no login on substituted device ID',
    () async {
      final fixture = await _Fixture.start();
      await expectLater(
        fixture.connect({'certSha256': '01' * 32}),
        throwsA(isA<NodeCertificateException>()),
      );
      expect(fixture.paths, isEmpty);
      fixture.wrongNode = true;
      await expectLater(fixture.connect(), throwsA(isA<NodeException>()));
      expect(fixture.paths, ['health']);
      fixture.wrongNode = false;
      fixture.wrongDevice = true;
      await expectLater(fixture.connect(), throwsA(isA<NodeException>()));
      expect(fixture.paths.last, 'auth/qr/redeem');
    },
  );

  test('bridge redirects are never followed', () async {
    final fixture = await _Fixture.start();
    fixture.redirect = true;
    await expectLater(fixture.connect(), throwsA(isA<NodeException>()));
    expect(fixture.redirected, isFalse);
    expect(fixture.paths, isEmpty);
  });

  test('direct wins without contacting bridge', () async {
    final fixture = await _Fixture.start(direct: true);
    final node = await fixture.connect();
    expect(node.lastConnectionRoute, 'direct');
    expect(fixture.joins, 0);
  });

  test('vendor native scheduler can select bridge without EasyTier', () async {
    await loadNodeNetwork();
    final fixture = await _Fixture.start();
    final node = await fixture.connect();
    expect(node.lastConnectionRoute, 'bridge');
    expect(fixture.joins, greaterThanOrEqualTo(1));
  });
}
