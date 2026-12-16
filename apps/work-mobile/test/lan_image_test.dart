import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/lan_image.dart';

void main() {
  test('only literal private IPv4 image shares on high ports are offered', () {
    for (final host in ['192.168.3.136', '10.100.100.9', '172.16.0.1']) {
      final url = 'http://$host:18794/qr.png';
      expect(lanImageUri(url)?.toString(), url);
    }
    for (final url in [
      'http://192.168.1.1:80/qr.png',
      'https://10.0.0.1/qr.png',
      'http://127.0.0.1:18794/qr.png',
      'http://169.254.169.254:8080/qr.png',
      'http://192.168.3.136:18794@evil.example/qr.png',
      'http://192.168.3.136:18794/qr.svg',
      'http://172.32.0.1:8080/qr.png',
      'http://192.168.3.136:98765/qr.png',
      'file:///tmp/qr.png',
      'http://localhost:8080/qr.png',
      'https://example.org/qr.png',
    ]) {
      expect(lanImageUri(url), isNull, reason: url);
    }
  });

  test('LAN requests do not forward credentials or follow redirects and reject non-images', () async {
    final addresses = await NetworkInterface.list(
      type: InternetAddressType.IPv4,
    );
    final ip = addresses
        .expand((i) => i.addresses)
        .where((a) => lanImageUri('http://${a.address}:8080/qr.png') != null)
        .firstOrNull;
    if (ip == null) {
      markTestSkipped('No private IPv4 interface');
      return;
    }
    final server = await HttpServer.bind(ip, 0);
    addTearDown(() => server.close(force: true));
    final root = 'http://${ip.address}:${server.port}';
    final paths = <String>[];
    final png = base64Decode(
      'iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAD0lEQVR4nGNgKFgARXAWADwUBmGgX1RPAAAAAElFTkSuQmCC',
    );
    server.listen((request) async {
      paths.add(request.uri.path);
      expect(request.headers['cookie'], isNull);
      expect(request.headers['authorization'], isNull);
      expect(request.headers['x-rpi-web'], isNull);
      final response = request.response;
      if (request.uri.path == '/redirect.png') {
        response.statusCode = HttpStatus.found;
        response.headers.set(HttpHeaders.locationHeader, '$root/qr.png');
      } else if (request.uri.path == '/qr.png') {
        response.headers.contentType = ContentType('image', 'png');
        response.add(png);
      } else {
        response.headers.contentType = ContentType.html;
        response.write('not a picture');
      }
      await response.close();
    });
    await expectLater(
      loadLanImage('$root/redirect.png'),
      throwsFormatException,
    );
    await expectLater(loadLanImage('$root/text.png'), throwsFormatException);
    expect(await loadLanImage('$root/qr.png'), png);
    expect(paths, ['/redirect.png', '/text.png', '/qr.png']);
  });
}
