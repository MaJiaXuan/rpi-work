import 'dart:io';
import 'dart:typed_data';

// Temporary file shares use literal private IPv4 addresses. Never resolve a
// name, follow a redirect, or send a node credential to the image server.
Uri? lanImageUri(String? source) {
  if (source == null ||
      source.length > 2048 ||
      !RegExp(r'^https?://[0-9.]+:[0-9]+/').hasMatch(source) ||
      source.contains(RegExp(r'[\\\s\x00-\x1f\x7f]'))) {
    return null;
  }
  final uri = Uri.tryParse(source);
  if (uri == null ||
      uri.hasFragment ||
      uri.port < 1024 ||
      uri.port > 65535 ||
      !RegExp(
        r'\.(png|jpe?g|gif|webp|bmp)$',
        caseSensitive: false,
      ).hasMatch(uri.path)) {
    return null;
  }
  final ip = InternetAddress.tryParse(uri.host);
  if (ip == null ||
      ip.type != InternetAddressType.IPv4 ||
      ip.address != uri.host) {
    return null;
  }
  final bytes = ip.rawAddress;
  final private =
      bytes[0] == 10 ||
      (bytes[0] == 172 && bytes[1] >= 16 && bytes[1] <= 31) ||
      (bytes[0] == 192 && bytes[1] == 168);
  return private ? uri : null;
}

Future<Uint8List> loadLanImage(String source) async {
  final uri = lanImageUri(source);
  if (uri == null) throw const FormatException();
  const maxBytes = 8 * 1024 * 1024;
  const types = {
    'image/png',
    'image/jpeg',
    'image/webp',
    'image/gif',
    'image/bmp',
  };
  final client = HttpClient()
    ..connectionTimeout = const Duration(seconds: 5)
    ..findProxy = (_) => 'DIRECT';
  Future<Uint8List> read() async {
    final request = await client.getUrl(uri);
    request.followRedirects = false;
    request.headers.set(HttpHeaders.acceptHeader, types.join(', '));
    final response = await request.close();
    if (response.statusCode != HttpStatus.ok ||
        !types.contains(response.headers.contentType?.mimeType) ||
        response.contentLength > maxBytes) {
      throw const FormatException();
    }
    final data = BytesBuilder(copy: false);
    await for (final chunk in response) {
      if (chunk.length > maxBytes - data.length) throw const FormatException();
      data.add(chunk);
    }
    return data.takeBytes();
  }

  try {
    return await read().timeout(const Duration(seconds: 12));
  } finally {
    client.close(force: true);
  }
}
