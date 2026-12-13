import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/conversation.dart';
import 'package:work_mobile/src/conversation/draft_attachment.dart';
import 'package:work_mobile/src/conversation/draft_store.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late Directory root;
  late DraftStore store;
  DraftStore at(String node) =>
      DraftStore(() async => Directory('${root.path}/$node'));
  DraftWriter open(DraftStore target, String? project, String? session) =>
      target.open(
        project,
        session,
        onError: () => fail('Unexpected storage error'),
      );

  setUp(() async {
    root = await Directory.systemTemp.createTemp('mobile-drafts-');
    store = at('a');
  });
  tearDown(() => root.delete(recursive: true));

  test(
    'large originals survive draft restore and fit the image protocol on send',
    () async {
      const width = 2400, height = 300;
      final random = Random(17);
      final pixels = Uint8List(width * height * 4);
      for (var i = 0; i < pixels.length; i++) {
        pixels[i] = i % 4 == 3 ? 255 : random.nextInt(256);
      }
      final buffer = await ui.ImmutableBuffer.fromUint8List(pixels);
      addTearDown(buffer.dispose);
      final descriptor = ui.ImageDescriptor.raw(
        buffer,
        width: width,
        height: height,
        pixelFormat: ui.PixelFormat.rgba8888,
      );
      addTearDown(descriptor.dispose);
      final codec = await descriptor.instantiateCodec();
      addTearDown(codec.dispose);
      final image = (await codec.getNextFrame()).image;
      addTearDown(image.dispose);
      final data = await image.toByteData(format: ui.ImageByteFormat.png);
      final bytes = Uint8List.sublistView(data!);
      expect(bytes.length, greaterThan(1024 * 1024));
      final file = await DraftAttachment.fromBytes('wide.png', bytes);
      final writer = open(store, 'alpha', null)
        ..update(DraftSnapshot('', files: [file]));
      expect(await writer.flush(), isTrue);
      final saved = await open(store, 'alpha', null).restore();
      expect(saved.missingFiles, isFalse);
      final original = saved.files.single;
      final blocks = await DraftAttachment.imageBlocks([
        original,
        original,
        original,
      ]);
      var total = 0;
      for (final block in blocks) {
        final payload = base64Decode(block['data'] as String);
        expect(payload.length, lessThanOrEqualTo(1024 * 1024));
        total += payload.length;
        final encoded = await ui.ImmutableBuffer.fromUint8List(payload);
        addTearDown(encoded.dispose);
        final scaled = await ui.ImageDescriptor.encoded(encoded);
        addTearDown(scaled.dispose);
        expect(scaled.width, lessThanOrEqualTo(2000));
        expect(scaled.width / scaled.height, closeTo(width / height, 0.1));
      }
      expect(total, lessThanOrEqualTo(2 * 1024 * 1024));
      expect(original.bytes, bytes);
    },
  );

  test(
    'scopes by node, project and session, including a separate welcome draft',
    () async {
      for (final (project, session, text) in [
        ('alpha', null, '新对话'),
        ('beta', 's', '另一个项目'),
        ('alpha', 's', '已有会话'),
        (null, 's', '未分配'),
      ]) {
        final writer = open(store, project, session)
          ..update(DraftSnapshot(text));
        expect(await writer.flush(), isTrue);
      }
      final reopened = at('a');
      expect(await reopened.keys(), hasLength(4));
      expect((await open(reopened, 'alpha', null).restore()).text, '新对话');
      expect((await open(reopened, 'beta', 's').restore()).text, '另一个项目');
      expect((await open(reopened, 'alpha', 's').restore()).text, '已有会话');
      expect((await open(reopened, null, 's').restore()).text, '未分配');
      expect((await open(at('b'), 'alpha', 's').restore()).empty, isTrue);
      expect((await open(reopened, 'alpha', 'other').restore()).empty, isTrue);
    },
  );

  test(
    'Follow-ups and unsent text share one durable attachment manifest',
    () async {
      final file = await DraftAttachment.fromBytes(
        'notes.md',
        utf8.encode('one'),
      );
      final writer = open(store, 'p', 's')
        ..update(
          DraftSnapshot(
            'new',
            files: [file],
            followUps: [
              LocalFollowUp('first', [file]),
              LocalFollowUp('second', []),
            ],
          ),
        );
      expect(await writer.flush(), isTrue);
      final restored = open(at('a'), 'p', 's');
      final snapshot = await restored.restore();
      expect(snapshot.text, 'new');
      expect(snapshot.followUps.map((m) => m.text), ['first', 'second']);
      expect(snapshot.followUps.first.files.single.text, 'one');
      restored.update(DraftSnapshot('', followUps: snapshot.followUps));
      expect(await restored.flush(), isTrue);
      final assets = Directory('${root.path}/a/${draftKey("p", "s")}');
      expect(await assets.list().length, 1);
      await (await assets.list().single).delete();
      final missing = await restored.restore();
      expect(missing.missingFiles, isFalse);
      expect(missing.followUps.first.missingFiles, isTrue);
      expect(missing.followUps.last.missingFiles, isFalse);
    },
  );

  test(
    'attachment-only drafts restore in order and cleanup removes local bytes',
    () async {
      final png = await DraftAttachment.fromBytes(
        '图片.png',
        base64Decode(
          'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAwUBAScY42YAAAAASUVORK5CYII=',
        ),
      );
      final txt = await DraftAttachment.fromBytes(
        '说明.txt',
        utf8.encode('完整内容'),
      );
      final writer = open(store, 'p', 's')
        ..update(DraftSnapshot('', files: [png, txt]));
      await writer.flush();
      final restored = open(at('a'), 'p', 's');
      final draft = await restored.restore();
      expect(draft.files.map((e) => e.name), ['图片.png', '说明.txt']);
      expect(draft.files.first.bytes, png.bytes);
      expect(draft.files.last.text, '完整内容');
      final assets = Directory('${root.path}/a/${draftKey("p", "s")}');
      expect(await assets.list().length, 2);
      restored.update(
        DraftSnapshot('新消息', files: [draft.files.last], unconfirmed: true),
      );
      await restored.flush();
      expect(await assets.list().length, 1);
      expect((await restored.restore()).unconfirmed, isTrue);
      restored.update(DraftSnapshot(''));
      await restored.flush();
      expect(await assets.exists(), isFalse);
      expect(await store.keys(), isEmpty);
    },
  );

  test('a fast re-open waits for pending writes and stale callbacks cannot erase new edits', () async {
    final old = open(store, 'p', 's')
      ..update(DraftSnapshot('submitted', unconfirmed: true));
    final pending = old.flush();
    final current = open(store, 'p', 's');
    expect((await current.restore()).unconfirmed, isTrue);
    expect(await pending, isTrue);
    current.update(DraftSnapshot('new'));
    await current.flush();
    old.update(DraftSnapshot(''));
    expect(await old.flush(), isFalse);
    expect((await current.restore()).text, 'new');
  });

  test(
    'failed publication preserves previous checkpoint and can be retried',
    () async {
      var failed = 0;
      final writer = store.open('p', 's', onError: () => failed++)
        ..update(DraftSnapshot('old'));
      await writer.flush();
      writer.update(DraftSnapshot('x' * 1048576));
      expect(await writer.flush(), isFalse);
      expect(failed, 1);
      expect((await writer.restore()).text, 'old');
      writer.update(DraftSnapshot('new'));
      expect(await writer.flush(), isTrue);
      expect((await writer.restore()).text, 'new');
    },
  );

  test('a corrupt attachment is never silently sent as valid', () async {
    final file = await DraftAttachment.fromBytes(
      'a.txt',
      utf8.encode('original'),
    );
    final writer = open(store, 'p', 's')
      ..update(DraftSnapshot('text', files: [file]));
    await writer.flush();
    final assets = Directory('${root.path}/a/${draftKey("p", "s")}');
    await (await assets.list().single as File).writeAsString('changed');
    final recovered = await writer.restore();
    expect(recovered.text, 'text');
    expect(recovered.files, isEmpty);
    expect(recovered.missingFiles, isTrue);
  });

  test(
    'submission saves the last edit on flush and restores without sending',
    () async {
      final submission = SessionSubmission(writer: open(store, 'p', 's'))
        ..changeDraft('first')
        ..changeDraft('second');
      await submission.flushDraft();
      final restarted = SessionSubmission(writer: open(at('a'), 'p', 's'));
      await restarted.restoreDraft(onError: () => fail('Could not restore'));
      expect(restarted.draft, 'second');
      expect(restarted.sending, isFalse);
      restarted.changeDraft('');
      await restarted.flushDraft();
      expect(await store.keys(), isEmpty);
    },
  );
}
