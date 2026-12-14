part of 'transcript.dart';

String? _resultPatch(Object? value) {
  final record = _toolRecord(value);
  final details = _toolRecord(record?['details']);
  if (record?['redacted'] == true || details?['redacted'] == true) return null;
  return _toolText(details?['patch']);
}

// A streamed preview or text that happens to look like a diff can be rendered,
// but only a patch field from the final result can be copied as the patch.
String? _finalResultPatch(Json envelope, Object? result) {
  String? patch;
  for (final layer in [envelope, ..._toolResultLayers(result)]) {
    final record = _toolRecord(layer);
    for (final fields in [record, _toolRecord(record?['details'])]) {
      if (fields?['truncated'] == true ||
          fields?['redacted'] == true ||
          fields?['truncation'] != null) {
        return null;
      }
    }
    patch ??= _resultPatch(layer);
  }
  return patch;
}

class _ToolDiff {
  const _ToolDiff(this.code, {this.patch});

  static const _maxBytes = 128 * 1024;
  static const _maxLines = 2000;
  final WorkCodeContent code;
  final String? patch;

  static _ToolDiff? forMessage(ChatMessage message) {
    final output = message._body.trimLeft();
    for (final candidate in [
      message._toolPatch,
      for (final layer in _toolResultLayers(_structuredResult(message)))
        _resultPatch(layer),
      if (output.startsWith('diff --git ') || output.startsWith('--- ')) output,
    ]) {
      if (candidate == null || !_fits(candidate)) continue;
      final code = WorkCodeContent(
        candidate,
        isDiff: true,
        completePatchSource: candidate == message._completeToolPatch,
      );
      if (code.hasCompleteDiff) return _ToolDiff(code, patch: candidate);
    }
    return _requested(message);
  }

  static bool _fits(String text) {
    if (text.length > _maxBytes) return false;
    // Count like LineSplitter without allocating every line of a rejected
    // patch. CRLF is one separator and a trailing separator adds no empty row.
    var lines = 0;
    for (var i = 0; i < text.length; i++) {
      final unit = text.codeUnitAt(i);
      if (unit != 10 && unit != 13) continue;
      lines++;
      if (unit == 13 && i + 1 < text.length && text.codeUnitAt(i + 1) == 10) {
        i++;
      }
      if (lines == _maxLines && i + 1 < text.length) return false;
    }
    return utf8.encode(text).length <= _maxBytes;
  }

  static _ToolDiff? _requested(ChatMessage message) {
    if (!const {
      'edit',
      'edit_file',
      'multiedit',
    }.contains(normalizeToolName(message.toolName))) {
      return null;
    }
    final args = _structuredArgs(message);
    final path = _toolField(args, const [
      'path',
      'filePath',
      'file_path',
      'file',
    ]);
    if (args == null ||
        path == null ||
        !_fits(path) ||
        path.contains(RegExp(r'[\r\n]'))) {
      return null;
    }
    final edits = args['edits'] ?? [args];
    if (edits is! List || edits.isEmpty || edits.length > _maxLines) {
      return null;
    }

    String? field(Map<Object?, Object?>? edit, List<String> keys) {
      for (final key in keys) {
        if (edit?[key] case final String text) return text;
      }
      return null;
    }

    final rows = [' $path'];
    var bytes = utf8.encode(path).length;
    var lineCount = 0;
    for (final edit in edits) {
      final record = _toolRecord(edit);
      final old = field(record, const [
        'oldText',
        'old_text',
        'old_string',
        'oldString',
        'old_content',
        'oldContent',
      ]);
      final next = field(record, const [
        'newText',
        'new_text',
        'new_string',
        'newString',
        'new_content',
        'newContent',
      ]);
      if (old == null ||
          next == null ||
          bytes + old.length + next.length > _maxBytes) {
        return null;
      }
      bytes += utf8.encode(old).length + utf8.encode(next).length;
      if (bytes > _maxBytes) return null;
      final before = const LineSplitter().convert(old);
      final after = const LineSplitter().convert(next);
      lineCount += before.length + after.length;
      if (lineCount > _maxLines) return null;
      var start = 0;
      while (start < before.length &&
          start < after.length &&
          before[start] == after[start]) {
        start++;
      }
      var oldEnd = before.length;
      var newEnd = after.length;
      while (oldEnd > start &&
          newEnd > start &&
          before[oldEnd - 1] == after[newEnd - 1]) {
        oldEnd--;
        newEnd--;
      }
      if (oldEnd == start && newEnd == start) continue;
      if (rows.length > 1) rows.add(' ⋯');
      rows.addAll(before.getRange(start, oldEnd).map((line) => '-$line'));
      rows.addAll(after.getRange(start, newEnd).map((line) => '+$line'));
    }
    return rows.length == 1
        ? null
        : _ToolDiff(WorkCodeContent.replacement(rows));
  }
}

Widget _toolDiffPreview(BuildContext context, ThemeData theme, _ToolDiff diff) {
  final dark = theme.brightness == Brightness.dark;
  final code = diff.code;
  final fontSize = WorkPreferences.of(context).codeFontSize;
  final lineHeight = WorkPreferences.of(context).messageLineHeight;
  final rowHeight =
      MediaQuery.textScalerOf(context).scale(fontSize) * (lineHeight + 0.1) + 2;
  return _toolSections([
    Wrap(
      crossAxisAlignment: WrapCrossAlignment.center,
      spacing: 8,
      children: [
        _toolLabel(
          theme,
          diff.patch == null
              ? context.tr('编辑预览', 'Requested edit')
              : context.tr('变更差异', 'Diff'),
        ),
        if (code.completePatch == null) ...[
          Text(
            '+${code.added}',
            style: TextStyle(color: Color(dark ? 0xffaff5b4 : 0xff116329)),
          ),
          Text(
            '−${code.removed}',
            style: TextStyle(color: Color(dark ? 0xffffdcd7 : 0xff82071e)),
          ),
        ],
        if (code.completePatch case final patch?)
          WorkContentActions(context.tr('补丁操作', 'Patch actions'), [
            workCopyItem(context, context.tr('复制补丁', 'Copy patch'), patch),
          ]).button(),
      ],
    ),
    SizedBox(
      // Reserve space for the embedded code viewer toolbar.
      height: 48 + (rowHeight * code.lines.length).clamp(0.0, 200.0),
      child: WorkCodeView(code: code, lineHeight: lineHeight),
    ),
  ], spacing: 4);
}
