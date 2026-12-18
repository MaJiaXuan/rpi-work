import 'dart:convert';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/easytier_link.dart';
import 'package:work_mobile/src/node/relay_access.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('custom signaling server uses its own key and exact WSS endpoint', () {
    final access = SignalingServer.parse('bridge.example.net:8443', '0' * 64);
    expect(
      access.endpoint.toString(),
      'wss://bridge.example.net:8443/workrpi/v1/bridge',
    );
    expect(
      access.authorization(access.endpoint),
      'Bearer 3b51a67d0c131e8be4f2f2050ce39fd8a73f267d3517a0885f9ee0d19a8ba82c',
    );
    for (final other in [
      access.endpoint.replace(host: 'rpi-net.bigfisharc.cn'),
      access.endpoint.replace(port: 443),
      access.endpoint.replace(path: '/another'),
      access.endpoint.replace(query: 'other=1'),
    ]) {
      expect(access.authorization(other), isNull);
    }
    final anonymous = SignalingServer.parse(
      'wss://bridge.example.net/pair',
      '',
    );
    expect(anonymous.endpoint.path, '/pair');
    expect(anonymous.authorization(anonymous.endpoint), isNull);
    for (final invalid in [
      'ws://bridge.example.net',
      'https://bridge.example.net',
      'wss://@bridge.example.net',
      'wss://bridge.example.net/pair?secret=1',
      'wss://bridge.example.net/pair#fragment',
      'bridge.example.net:0',
      'bridge.example.net:65536',
      'bridge.example.net /pair',
    ]) {
      expect(SignalingServer.parseEndpoint(invalid), isNull, reason: invalid);
    }
  });

  test(
    'system secure storage keeps the endpoint and key together and clears both',
    () async {
      FlutterSecureStorage.setMockInitialValues({});
      const store = SignalingServerStore();
      expect(await store.load(), isNull);
      await store.save(SignalingServer.parse('bridge.example.net', '1' * 64));
      final saved = (await const SignalingServerStore().load())!;
      expect(saved.endpoint.host, 'bridge.example.net');
      expect(saved.accessKey, '1' * 64);
      await store.save(null);
      expect(await store.load(), isNull);
    },
  );

  test('dial credentials never enter stored routes or binding updates', () {
    const root = 'wss://rpi-net.bigfisharc.cn';
    final profile = EasyTierProfile.parse({
      'network': 'work-${'a' * 32}',
      'credential': '${'A' * 43}=',
      'id': '00000000-0000-0000-0000-000000000000',
      'port': 13033,
      'relay': root,
      'routes': [
        {'url': root, 'mode': 'p2p'},
      ],
    });
    final dial = RelayAccess.packaged.dialPeer(Uri.parse(root));
    expect(profile.routes.single.url, dial);
    expect(profile.discover().single.url, dial);
    expect(profile.toJson()['relay'], root);
    expect(jsonEncode(profile.toJson()), isNot(contains('/workrpi/v1/data/')));
    profile.report('revoked');
    expect(profile.discover(), isEmpty);
    expect(profile.routes, isEmpty);
  });

  test('managed edge tokens match the Rust and deployment formats', () {
    final access = RelayAccess('0' * 64);
    final root = Uri.parse('wss://rpi-net.bigfisharc.cn');
    final bridge = root.replace(path: '/workrpi/v1/bridge');
    expect(
      access.authorization(bridge),
      'Bearer 3b51a67d0c131e8be4f2f2050ce39fd8a73f267d3517a0885f9ee0d19a8ba82c',
    );
    expect(
      access.dialPeer(root).path,
      '/workrpi/v1/data/6417325bb538ae3a863cad94f8a54de8f0261e7f2079409dff1a258ffb875a10',
    );
    expect(const RelayAccess('').authorization(bridge), isNull);
    for (final other in [
      bridge.replace(host: 'rpi-net.bigfisharc.cn.example.org'),
      bridge.replace(port: 8443),
      bridge.replace(scheme: 'ws'),
      bridge.replace(path: '/other'),
      bridge.replace(query: 'a=1'),
    ]) {
      expect(access.authorization(other), isNull);
      expect(access.dialPeer(other), other);
    }
  });
}
