import 'dart:convert';
import 'dart:math' as math;
import 'dart:typed_data' show BytesBuilder;
import 'dart:ui' as ui;

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../work_language.dart';

const _channel = MethodChannel('rpi_work/clipboard_attachments');
const _invalidFile = DraftAttachmentException(
  '仅支持 PNG、JPEG 图片及 UTF-8 文本文件。',
  'Only PNG and JPEG images and UTF-8 text files are supported.',
);
const _maxAttachments = 8;
const _maxTextBytes = 32768;
// The node's contentBlocks v1 transport limits apply only to the sent copy.
const _wireImageBytes = 1024 * 1024;
const _wireTotalBytes = 2 * _wireImageBytes;
const _wireImageSide = 2000;

class DraftAttachmentException extends FormatException {
  const DraftAttachmentException(super.message, this.englishMessage);

  final String englishMessage;
}

class DraftAttachment {
  DraftAttachment._(
    this.name,
    this.bytes,
    this._englishName, {
    this.mime,
    this._imageSide = 0,
    this.text,
  });

  final int _imageSide;
  final String name;
  final Uint8List bytes;
  final String? mime;
  final String? text;
  final String _englishName;

  String get englishName => _englishName;

  String displayName({BuildContext? context}) =>
      context?.tr(name, _englishName) ?? name;

  static Future<List<DraftAttachment>> readClipboard() async {
    final List<Map<Object?, Object?>>? items;
    try {
      items = await _channel.invokeListMethod<Map<Object?, Object?>>('read');
    } on MissingPluginException {
      return const [];
    }
    if (items == null || items.isEmpty) return const [];
    _checkAttachmentCount(items.length);
    return [
      for (final item in items)
        await DraftAttachment.fromBytes(
          item['name'] as String,
          item['bytes'] as Uint8List,
        ),
    ];
  }

  static Future<List<DraftAttachment>> pickFiles() async {
    final files = await openFiles();
    _checkAttachmentCount(files.length);
    return [for (final file in files) await _readFile(file)];
  }

  static Future<DraftAttachment> _readFile(XFile file) async {
    final buffer = BytesBuilder(copy: false);
    var checked = false;
    await for (final chunk in file.openRead()) {
      buffer.add(chunk);
      if (!checked && buffer.length > _maxTextBytes) {
        final prefix = buffer.takeBytes();
        if (_imageMime(prefix) == null) {
          throw _textTooLarge(file.name, file.name);
        }
        buffer.add(prefix);
        checked = true;
      }
    }
    return fromBytes(file.name, buffer.takeBytes());
  }

  static Future<DraftAttachment> fromBytes(
    String rawName,
    Uint8List bytes, {
    String? englishName,
  }) async {
    final name = rawName
        .split(RegExp(r'[/\\]'))
        .last
        .replaceAll(RegExp(r'[\x00-\x1f\x7f\[\]]'), '_')
        .trim();
    final label = name.isEmpty
        ? '附件'
        : String.fromCharCodes(name.runes.take(160));
    final displayName = englishName ?? (name.isEmpty ? 'Attachment' : label);
    final mime = _imageMime(bytes);
    if (mime != null) {
      final buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
      try {
        final image = await ui.ImageDescriptor.encoded(buffer);
        try {
          return DraftAttachment._(
            label,
            bytes,
            displayName,
            mime: mime,
            imageSide: math.max(image.width, image.height),
          );
        } finally {
          image.dispose();
        }
      } on FormatException {
        rethrow;
      } on Exception {
        throw DraftAttachmentException(
          '$label 无法读取为图片。',
          '$displayName could not be read as an image.',
        );
      } finally {
        buffer.dispose();
      }
    }

    if (bytes.length > _maxTextBytes) throw _textTooLarge(label, displayName);
    final String content;
    try {
      content = utf8.decode(bytes);
    } on FormatException {
      throw _invalidFile;
    }
    if (RegExp(r'[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]').hasMatch(content) ||
        content.startsWith('%PDF-') ||
        RegExp(
          r'\.(pdf|docx?|xlsx?|pptx?|zip|rar|7z|gif|webp|heic|heif|bmp)$',
          caseSensitive: false,
        ).hasMatch(label)) {
      throw _invalidFile;
    }
    return DraftAttachment._(label, bytes, displayName, text: content);
  }

  static DraftAttachmentException _textTooLarge(
    String label,
    String displayName,
  ) => DraftAttachmentException(
    '$label 超过文本附件 32 KiB 上限。',
    '$displayName exceeds the 32 KiB text attachment limit.',
  );

  static String? _imageMime(Uint8List bytes) {
    const png = [137, 80, 78, 71, 13, 10, 26, 10];
    if (bytes.length >= png.length &&
        Iterable<int>.generate(png.length).every((i) => bytes[i] == png[i])) {
      return 'image/png';
    }
    if (bytes.length >= 3 &&
        bytes[0] == 255 &&
        bytes[1] == 216 &&
        bytes[2] == 255) {
      return 'image/jpeg';
    }
    return null;
  }

  static void _checkAttachmentCount(int count) {
    if (count > _maxAttachments) {
      throw const DraftAttachmentException(
        '最多可添加 8 个附件。',
        'You can add up to 8 attachments.',
      );
    }
  }

  static void validateCount(List<DraftAttachment> files) {
    _checkAttachmentCount(files.length);
    final images = files.where((file) => file.mime != null);
    if (images.length > 4) {
      throw const DraftAttachmentException(
        '最多可添加 4 张图片。',
        'You can add up to 4 images.',
      );
    }
  }

  static String promptText(String text, List<DraftAttachment> files) {
    final result = [
      if (text.isNotEmpty) text,
      for (final file in files)
        if (file.text != null) '[附件：${file.name}]\n${file.text}',
    ].join('\n');
    if (utf8.encode(result).length > _maxTextBytes) {
      throw const DraftAttachmentException(
        '消息和文本附件合计超过 32 KiB。',
        'The message and text attachments exceed the combined 32 KiB limit.',
      );
    }
    return result;
  }

  // Allocate small images first so they can pass through unchanged. Restore
  // the original order when constructing the content blocks.
  static Future<List<Map<String, Object>>> imageBlocks(
    Iterable<DraftAttachment> images,
  ) async {
    final ordered = images.toList();
    validateCount(ordered);
    final indices = List.generate(ordered.length, (i) => i)
      ..sort(
        (a, b) => ordered[a].bytes.length.compareTo(ordered[b].bytes.length),
      );
    final blocks = List<Map<String, Object>>.filled(ordered.length, const {});
    var remaining = _wireTotalBytes;
    for (final (position, index) in indices.indexed) {
      final image = ordered[index];
      final budget = math.min(
        _wireImageBytes,
        remaining ~/ (ordered.length - position),
      );
      if (image.bytes.length <= budget && image._imageSide <= _wireImageSide) {
        blocks[index] = image.imageBlock();
        remaining -= image.bytes.length;
      } else {
        final scaled = await image._scaledPng(budget);
        blocks[index] = {
          'type': 'image',
          'mimeType': 'image/png',
          'data': base64Encode(scaled),
        };
        remaining -= scaled.length;
      }
    }
    return blocks;
  }

  Future<Uint8List> _scaledPng(int budget) async {
    final buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
    try {
      final descriptor = await ui.ImageDescriptor.encoded(buffer);
      try {
        var side = math.min(_imageSide, _wireImageSide);
        final wide = descriptor.width >= descriptor.height;
        while (side > 0) {
          final codec = await descriptor.instantiateCodec(
            targetWidth: wide ? side : null,
            targetHeight: wide ? null : side,
          );
          try {
            final frame = await codec.getNextFrame();
            try {
              final png = await frame.image.toByteData(
                format: ui.ImageByteFormat.png,
              );
              if (png == null) break;
              if (png.lengthInBytes <= budget) {
                return Uint8List.sublistView(png);
              }
              side = (side * math.sqrt(budget / png.lengthInBytes) * 0.95)
                  .floor();
            } finally {
              frame.image.dispose();
            }
          } finally {
            codec.dispose();
          }
        }
        throw const FormatException();
      } finally {
        descriptor.dispose();
      }
    } on Exception {
      throw DraftAttachmentException(
        '$name 无法缩放，请重新选择图片。',
        '$englishName could not be resized. Choose another image.',
      );
    } finally {
      buffer.dispose();
    }
  }

  Map<String, Object> imageBlock() => {
    'type': 'image',
    'mimeType': mime!,
    'data': base64Encode(bytes),
  };
}
