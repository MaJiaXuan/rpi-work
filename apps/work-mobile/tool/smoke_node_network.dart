// Run from tools/review/smoke-easytier.py. Credentials travel only over stdin.
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

import 'package:rpi_node_network/rpi_node_network.dart';
import 'package:work_mobile/src/node/easytier_link.dart';

Future<void> main(List<String> args) async {
  NodeNetwork.initialize(
    DynamicLibrary.open(args.first),
    sdk: DynamicLibrary.open(args.last),
  );
  final input = jsonDecode(await stdin.transform(utf8.decoder).join());
  final link = EasyTierLink(EasyTierProfile.parse(input['binding']));
  final origin = Uri.parse(input['origin'] as String);
  final selected = <String>[];
  final client = pinnedNodeClient(
    origin,
    input['pin'] as String,
    routes: link.routes,
    onConnected: selected.add,
  )..findProxy = (_) => 'DIRECT';
  final headers = {'X-RPI-Web': '1', 'Cookie': input['cookie'] as String};
  try {
    final request = await client.getUrl(origin.resolve('/api/v1/transports'));
    headers.forEach(request.headers.set);
    request.persistentConnection = false;
    final response = await request.close();
    if (response.statusCode != 200) {
      throw StateError('HTTPS failed with HTTP ${response.statusCode}');
    }
    final transport = jsonDecode(await utf8.decoder.bind(response).join());
    final uri = origin
        .resolve(transport['path'] as String)
        .replace(scheme: 'wss');
    final socket = await WebSocket.connect(
      uri.toString(),
      protocols: [transport['subprotocol'] as String],
      headers: headers,
      customClient: client,
    );
    try {
      final hello = jsonDecode(
        await socket.first.timeout(const Duration(seconds: 5)) as String,
      );
      if (hello['type'] != 'hello' ||
          selected.length != 2 ||
          selected.any((route) => route != input['expected'])) {
        throw StateError('Unexpected connection or protocol');
      }
    } finally {
      await socket.close();
    }
  } finally {
    client.close(force: true);
    link.close();
  }
}
