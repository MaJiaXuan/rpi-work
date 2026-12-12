import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';

import 'draft_attachment.dart';

/// The parent directory belongs to one verified node. A null session
/// identifies a project's new-conversation composer.
String draftKey(String? project, String? session) =>
    sha256.convert(utf8.encode(jsonEncode([project, session]))).toString();

class DraftSnapshot {
  DraftSnapshot(
    this.text, {
    List<DraftAttachment> files = const [],
    this.unconfirmed = false,
    this.missingFiles = false,
  }) : files = List.unmodifiable(files);

  final String text;
  final List<DraftAttachment> files;
  final bool unconfirmed;
  final bool missingFiles;

  bool get empty => text.isEmpty && files.isEmpty;

  bool matches(DraftSnapshot other) =>
      text == other.text &&
      unconfirmed == other.unconfirmed &&
      missingFiles == other.missingFiles &&
      listEquals(files, other.files);
}

/// Serialize publication and recovery, including a quick disconnect/reopen.
/// The small manifest is the commit point. Typing reuses attachment bytes.
class DraftStore {
  DraftStore(this._directory);
  final Future<Directory> Function() _directory;
  Future<void> _tail = Future.value();
  final _digests = Expando<String>();
  final _owners = <String, Object>{};

  Future<T> _ordered<T>(Future<T> Function(Directory) operation) {
    final result = _tail.then((_) async => operation(await _directory()));
    _tail = result.then<void>((_) {}, onError: (Object _) {});
    return result;
  }

  Future<Set<String>> keys() => _ordered((dir) async {
    final keys = <String>{};
    if (!await dir.exists()) return keys;
    await for (final entity in dir.list(followLinks: false)) {
      final name = entity.uri.pathSegments.last;
      if (entity is File && RegExp(r'^[a-f0-9]{64}\.json$').hasMatch(name)) {
        keys.add(name.substring(0, 64));
      }
    }
    return keys;
  });

  DraftWriter open(
    String? project,
    String? session, {
    required VoidCallback onError,
  }) {
    final key = draftKey(project, session);
    final owner = Object();
    _owners[key] = owner;
    return DraftWriter._(this, key, owner, onError);
  }

  static const _maxManifest = 1024 * 1024;

  Future<DraftSnapshot> _read(String key) => _ordered((dir) async {
    final file = File('${dir.path}/$key.json');
    if (!await file.exists()) return DraftSnapshot('');
    if (await file.length() > _maxManifest) throw const FormatException();
    final doc = jsonDecode(await file.readAsString()) as Map;
    final items = doc['files'] as List;
    if (items.length > 8) throw const FormatException();
    final files = <DraftAttachment>[];
    var missing = doc['missingFiles'] == true;
    for (final item in items) {
      try {
        final digest = item['digest'] as String;
        if (!RegExp(r'^[a-f0-9]{64}$').hasMatch(digest)) {
          throw const FormatException();
        }
        final payload = File('${dir.path}/$key/$digest');
        if (await payload.length() > 1048576) throw const FormatException();
        final bytes = await payload.readAsBytes();
        if (sha256.convert(bytes).toString() != digest) {
          throw const FormatException();
        }
        final attachment = await DraftAttachment.fromBytes(
          item['name'] as String,
          bytes,
          englishName: item['englishName'] as String?,
        );
        _digests[attachment] = digest;
        DraftAttachment.validateCount([...files, attachment]);
        files.add(attachment);
      } on Exception {
        missing = true;
      } on TypeError {
        missing = true;
      }
    }
    return DraftSnapshot(
      doc['text'] as String,
      files: files,
      unconfirmed: doc['unconfirmed'] as bool,
      missingFiles: missing,
    );
  });

  Future<void> _write(String key, DraftSnapshot draft) => _ordered((dir) async {
    final manifest = File('${dir.path}/$key.json');
    final assets = Directory('${dir.path}/$key');
    if (draft.empty) {
      if (await manifest.exists()) await manifest.delete();
      if (await assets.exists()) await assets.delete(recursive: true);
      return;
    }
    DraftAttachment.validateCount(draft.files);
    final keep = <String>{};
    final items = <Map<String, String>>[];
    for (final file in draft.files) {
      final digest = _digests[file] ??= sha256.convert(file.bytes).toString();
      final payload = File('${assets.path}/$digest');
      if (keep.add(digest) && !await payload.exists()) {
        await _publish(payload, file.bytes);
      }
      items.add({
        'name': file.name,
        'englishName': file.englishName,
        'digest': digest,
      });
    }
    final bytes = utf8.encode(
      jsonEncode({
        'text': draft.text,
        'unconfirmed': draft.unconfirmed,
        if (draft.missingFiles) 'missingFiles': true,
        'files': items,
      }),
    );
    if (bytes.length > _maxManifest) throw const FormatException();
    await _publish(manifest, bytes);
    if (await assets.exists()) {
      if (keep.isEmpty) {
        await assets.delete(recursive: true);
      } else {
        await for (final file in assets.list(followLinks: false)) {
          if (file is File && !keep.contains(file.uri.pathSegments.last)) {
            await file.delete();
          }
        }
      }
    }
  });

  Future<void> _publish(File file, List<int> bytes) async {
    await file.parent.create(recursive: true);
    final staging = File('${file.path}.tmp');
    try {
      await staging.writeAsBytes(bytes, flush: true);
      await staging.rename(file.path);
    } finally {
      if (await staging.exists()) await staging.delete();
    }
  }
}

class DraftWriter {
  DraftWriter._(this._store, this._key, this._owner, this._onError);
  final DraftStore _store;
  final String _key;
  final Object _owner;
  final VoidCallback _onError;
  DraftSnapshot? _latest;
  Timer? _timer;
  bool _dirty = false;
  Future<bool> _last = Future.value(true);

  Future<DraftSnapshot> restore() async {
    final saved = await _store._read(_key);
    _latest ??= saved;
    return saved;
  }

  void update(DraftSnapshot next) {
    if (_latest?.matches(next) == true) return;
    _latest = next;
    _dirty = true;
    _timer?.cancel();
    if (next.empty) {
      unawaited(flush());
    } else {
      _timer = Timer(const Duration(milliseconds: 250), flush);
    }
  }

  Future<bool> flush() {
    _timer?.cancel();
    if (_store._owners[_key] != _owner) return Future.value(false);
    if (!_dirty) return _last;
    _dirty = false;
    final draft = _latest!;
    return _last = _store
        ._write(_key, draft)
        .then(
          (_) => true,
          onError: (Object _) {
            if (identical(_latest, draft)) _dirty = true;
            _onError();
            return false;
          },
        );
  }
}
