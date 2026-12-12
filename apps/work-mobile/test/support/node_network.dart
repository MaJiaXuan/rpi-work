import 'dart:ffi';
import 'dart:io';

import 'package:rpi_node_network/rpi_node_network.dart';

/// Use the actual mobile ABI for host tests. Cargo serializes parallel builds.
Future<void> loadNodeNetwork() async {
  const target = 'build/node-network';
  final result = await Process.run('cargo', [
    'build',
    '--locked',
    '--manifest-path',
    'vendor/Cargo.toml',
    '--features',
    'mobile',
    '--target-dir',
    target,
  ]);
  if (result.exitCode != 0) throw StateError(result.stderr.toString());
  final file = Platform.isMacOS
      ? 'librpi_node_network.dylib'
      : Platform.isWindows
      ? 'rpi_node_network.dll'
      : 'librpi_node_network.so';
  NodeNetwork.initialize(
    DynamicLibrary.open(File('$target/debug/$file').absolute.path),
  );
}
