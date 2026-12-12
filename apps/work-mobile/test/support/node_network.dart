import 'dart:ffi';
import 'dart:io';

import 'package:rpi_node/rpi_node.dart';

/// Use the actual mobile ABI for host tests. Cargo serializes parallel builds.
Future<void> loadNodeNetwork() async {
  const target = 'build/rpi-node';
  final result = await Process.run('cargo', [
    'build',
    '--locked',
    '--manifest-path',
    'vendor/Cargo.toml',
    '--no-default-features',
    '--features',
    'mobile',
    '--target-dir',
    target,
  ]);
  if (result.exitCode != 0) throw StateError(result.stderr.toString());
  final file = Platform.isMacOS
      ? 'librpi_node.dylib'
      : Platform.isWindows
      ? 'rpi_node.dll'
      : 'librpi_node.so';
  NodeNetwork.initialize(
    DynamicLibrary.open(File('$target/debug/$file').absolute.path),
  );
}
