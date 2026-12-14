import 'dart:ui' as ui;

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/agent_model_picker.dart';

void main() {
  for (final (size, brightness) in [
    (20.0, Brightness.light),
    (23.0, Brightness.dark),
  ]) {
    testWidgets('Pi matches the desktop mark at $size in $brightness', (
      tester,
    ) async {
      final key = GlobalKey();
      await tester.pumpWidget(
        MaterialApp(
          theme: ThemeData(brightness: brightness),
          home: Center(
            child: RepaintBoundary(
              key: key,
              child: AgentIcon('pi', size: size),
            ),
          ),
        ),
      );
      final boundary =
          key.currentContext!.findRenderObject()! as RenderRepaintBoundary;
      final image = boundary.toImageSync(pixelRatio: 2);
      addTearDown(image.dispose);
      final pixels = await tester.runAsync(
        () => image.toByteData(format: ui.ImageByteFormat.rawRgba),
      );
      // Sample the four rows of the mark plus its transparent outer margin.
      const colors = {
        'R': 0xf09082ff,
        'B': 0x4d9abfff,
        'Y': 0xf1be58ff,
        '.': 0,
      };
      const rows = ['RRR.', 'B.R.', 'BB.Y', 'B..Y'];
      expect(pixels!.getUint32(0), 0);
      for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
          final px = (image.width * (x + 1) / 5).floor();
          final py = (image.height * (y + 1) / 5).floor();
          expect(
            pixels.getUint32(4 * (py * image.width + px)),
            colors[rows[y][x]],
            reason: 'cell ($x, $y)',
          );
        }
      }
    });
  }
}
