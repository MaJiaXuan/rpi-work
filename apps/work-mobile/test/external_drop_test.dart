import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/draft_attachment.dart';
import 'package:work_mobile/src/conversation/external_drop.dart';

void main() {
  testWidgets('only active, hit-tested drops reach the draft parser', (
    tester,
  ) async {
    const channel = MethodChannel('rpi_work/external_drop');
    final messenger = tester.binding.defaultBinaryMessenger;
    int? target;
    messenger.setMockMethodCallHandler(channel, (call) async {
      target = call.arguments as int?;
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final accepted = <DraftAttachment>[];
    final rejected = <FormatException>[];
    Future<void> show(int session, {bool enabled = true}) => tester.pumpWidget(
      Center(
        child: ExternalAttachmentDrop(
          key: ValueKey(session),
          enabled: enabled,
          onDrop: (read) async {
            try {
              accepted.addAll(await read());
            } on FormatException catch (error) {
              rejected.add(error);
            }
          },
          child: const SizedBox.square(dimension: 100),
        ),
      ),
    );
    Future<void> drop(
      int token, {
      double x = 400.0,
      int size = 1,
      int count = 1,
    }) async {
      final payload = channel.codec.encodeMethodCall(
        MethodCall('drop', {
          'token': token,
          'x': x,
          'y': 300.0,
          'items': List.filled(count, {
            'name': 'path/a.txt',
            'bytes': Uint8List(size)..fillRange(0, size, 65),
          }),
        }),
      );
      await messenger.handlePlatformMessage(channel.name, payload, null);
    }

    await show(1);
    final old = target!;
    await show(2);
    await drop(old);
    await drop(target!, x: 0);
    expect(accepted, isEmpty);
    await drop(target!);
    expect(accepted.single.name, 'a.txt');
    expect(accepted.single.text, 'A');
    await drop(target!, size: 32769);
    await drop(target!, count: 9);
    expect(rejected, hasLength(2));
    await show(2, enabled: false);
    expect(target, isNull);
    await show(2);
    expect(target, isNot(old));
  });
}
