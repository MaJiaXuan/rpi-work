part of 'transcript.dart';

class _HistoryImage {
  _HistoryImage(this.mime, this._data) : _local = null;

  _HistoryImage.local(DraftAttachment file)
    : mime = file.mime,
      _data = null,
      _local = file.bytes;

  final String? mime;
  String? _data;
  final Uint8List? _local;
  late final Uint8List? bytes = _local ?? _decode();

  Uint8List? _decode() {
    // The transcript can outlive the visible tiles. Keep just one encoded copy.
    final data = _data;
    _data = null;
    if (data == null) return null;
    try {
      final decoded = base64Decode(data);
      final type = DraftAttachment.imageMime(decoded);
      return type != null && (mime == null || mime == type) ? decoded : null;
    } on FormatException {
      return null;
    }
  }
}

bool _hiddenPart(Json part) =>
    part['redacted'] == true ||
    part['truncated'] == true ||
    part.containsKey('thinking') ||
    part.containsKey('reasoning');

bool _missingDraftContent(Object? content) {
  if (content is List) return content.any(_missingDraftContent);
  if (content is! Json) return false;
  if (_hiddenPart(content)) return true;
  if (const [
    null,
    'text',
    'input_text',
    'output_text',
  ].contains(content['type'])) {
    final text = content['content'] ?? content['text'];
    return text == null || _missingDraftContent(text);
  }
  return false;
}

List<_HistoryImage> _toolImages(Object? result) {
  if (result is Json && _hiddenPart(result)) return const [];
  final content =
      result is Json &&
          !result.containsKey('type') &&
          result.containsKey('content')
      ? result['content']
      : result;
  return _historyImages([
    for (final part in content is List ? content : [content])
      if (part is Json && !_hiddenPart(part)) part,
  ]);
}

List<_HistoryImage> _historyImages(Object? content) {
  if (content is Json && !content.containsKey('type')) {
    content = content['content'];
  }
  return [
    for (final part in content is List ? content : [content])
      if (part is Json && part['type'] == 'image')
        _HistoryImage(
          _string(part['mimeType'] ?? part['mediaType']),
          _string(part['data']),
        ),
  ];
}

Future<({String text, List<DraftAttachment> attachments})> _restoreDraft(
  ChatMessage message,
) async {
  const unavailable = DraftAttachmentException(
    '无法完整恢复原消息附件。',
    'The original attachments could not be recovered.',
  );
  if (message.role != 'user' ||
      message._incompleteDraft ||
      message._hasImage && message._images.isEmpty ||
      message._images.length > 4) {
    throw unavailable;
  }
  final files = <DraftAttachment>[];
  for (final (index, image) in message._images.indexed) {
    final data = image.bytes;
    final extension = switch (image.mime) {
      'image/png' => 'png',
      'image/jpeg' => 'jpg',
      _ => throw unavailable,
    };
    if (data == null || data.isEmpty) {
      throw unavailable;
    }
    try {
      final file = await DraftAttachment.fromBytes(
        'image-${index + 1}.$extension',
        data,
      );
      if (file.mime != image.mime) throw unavailable;
      files.add(file);
      DraftAttachment.validateCount(files);
    } on FormatException {
      throw unavailable;
    }
  }
  final stored = message._textAttachments;
  if (stored != null) {
    final recovered = [...files];
    try {
      for (final attachment in stored.files) {
        recovered.add(
          await DraftAttachment.fromBytes(
            attachment.name,
            utf8.encode(attachment.source),
          ),
        );
      }
      if (DraftAttachment.promptText(stored.caption, recovered) ==
          message._body) {
        return (text: stored.caption, attachments: recovered);
      }
    } on FormatException {
      // The original text is still available verbatim.
    }
  }
  return (text: message._body, attachments: files);
}

typedef _TextAttachment = ({String name, String source});
typedef _TextAttachments = ({String caption, List<_TextAttachment> files});

final _textAttachmentHeader = RegExp(
  r'^\[附件：([^\]\r\n]+)\]\n',
  multiLine: true,
);

// The wire format predates attachment metadata. Only split bounded, complete
// prompts with the same framing used by DraftAttachment.promptText.
_TextAttachments? _splitTextAttachments(String body, int imageCount) {
  if (body.length > 32 * 1024 || !body.contains('[附件：')) return null;
  final remaining = 8 - imageCount;
  if (remaining <= 0) return null;
  final headers = _textAttachmentHeader
      .allMatches(body)
      .take(remaining + 1)
      .toList();
  if (headers.isEmpty || headers.length > remaining) return null;
  final files = <_TextAttachment>[];
  for (final (index, header) in headers.indexed) {
    final end = index + 1 == headers.length
        ? body.length
        : headers[index + 1].start - 1;
    if (end < header.end) return null;
    files.add((name: header[1]!, source: body.substring(header.end, end)));
  }
  final prefix = headers.first.start;
  return (
    caption: prefix == 0 ? '' : body.substring(0, prefix - 1),
    files: files,
  );
}

String _plainReply(String source) {
  final nodes = md.Document(
    extensionSet: md.ExtensionSet.gitHubFlavored,
    encodeHtml: false,
  ).parse(source);
  String render(md.Node node) {
    if (node is! md.Element) return node.textContent;
    final children = node.children ?? const <md.Node>[];
    return switch (node.tag) {
      'br' => '\n',
      'img' => node.attributes['alt'] ?? '',
      'pre' => node.textContent.replaceFirst(RegExp(r'\n$'), ''),
      'tr' => children.map(render).join('\t'),
      'ul' || 'ol' =>
        children.indexed
            .map(
              (item) =>
                  '${node.tag == 'ul' ? '•' : '${item.$1 + 1}.'} ${render(item.$2)}',
            )
            .join('\n'),
      'table' ||
      'thead' ||
      'tbody' ||
      'blockquote' ||
      'li' => children.map(render).join('\n'),
      _ => children.map(render).join(),
    };
  }

  return nodes.map(render).join('\n\n');
}

String? _messageTime(Object? raw) {
  DateTime? time;
  if (raw is num && raw.isFinite && raw >= 1000000000 && raw < 10000000000000) {
    time = DateTime.fromMillisecondsSinceEpoch(
      (raw < 10000000000 ? raw * 1000 : raw).toInt(),
    );
  } else if (raw is String && raw.contains(':')) {
    time = DateTime.tryParse(raw)?.toLocal();
  }
  if (time == null) return null;
  String two(int value) => value.toString().padLeft(2, '0');
  return '${time.year}-${two(time.month)}-${two(time.day)} ${two(time.hour)}:${two(time.minute)}';
}

IconData? _avatar(String value) => switch (value) {
  'person' => Icons.person_outline,
  'bot' => Icons.smart_toy_outlined,
  'star' => Icons.star_outline,
  'terminal' => Icons.terminal,
  'sparkles' => Icons.auto_awesome_outlined,
  _ => null,
};

class _FoldableReply extends StatefulWidget {
  const _FoldableReply({
    super.key,
    required this.onExpansionChanged,
    required this.message,
    required this.text,
    required this.child,
  });
  final ChatMessage message;
  final String text;
  final void Function(BuildContext, bool)? onExpansionChanged;
  final Widget child;
  @override
  State<_FoldableReply> createState() => _FoldableReplyState();
}

class _FoldableReplyState extends State<_FoldableReply> {
  bool collapsed = false;
  @override
  Widget build(BuildContext context) {
    if (!widget.message._complete ||
        (widget.text.length < 1200 &&
            '\n'.allMatches(widget.text).length < 24)) {
      return widget.child;
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        TextButton.icon(
          onPressed: () {
            widget.onExpansionChanged?.call(context, collapsed);
            setState(() => collapsed = !collapsed);
          },
          icon: WorkDisclosureChevron(expanded: !collapsed),
          label: Text(
            collapsed
                ? context.tr('展开回复', 'Expand reply')
                : context.tr('折叠回复', 'Collapse reply'),
          ),
        ),
        if (collapsed)
          Text(widget.text, maxLines: 3, overflow: TextOverflow.ellipsis)
        else
          widget.child,
      ],
    );
  }
}

// Flutter can recreate equal localized themes while building a long list.
// Reuse only the last matching style without keeping a theme alive.
// No message content, callbacks or build contexts are shared across tiles.
class _MessageTheme {
  _MessageTheme(this.base, this.size, this.height, this.data);

  static WeakReference<_MessageTheme>? _last;
  ThemeData base;
  final double size;
  final double height;
  final ThemeData data;
  late final MarkdownStyleSheet markdown = _replyStyle(data);

  static _MessageTheme of(ThemeData base, WorkPreferences preferences) {
    final size = preferences.messageFontSize;
    final height = preferences.messageLineHeight;
    final cached = _last?.target;
    if (cached != null && cached.size == size && cached.height == height) {
      if (identical(cached.base, base)) return cached;
      if (cached.base == base) {
        // Pay for deep equality only once per new localized theme.
        cached.base = base;
        return cached;
      }
    }
    final textTheme = base.textTheme.apply(fontSizeFactor: size / 16);
    final data = base.copyWith(
      textTheme: textTheme.copyWith(
        bodyLarge: textTheme.bodyLarge?.copyWith(
          fontSize: size,
          height: height,
        ),
        bodyMedium: textTheme.bodyMedium?.copyWith(height: height),
        bodySmall: textTheme.bodySmall?.copyWith(height: height),
      ),
    );
    final styles = _MessageTheme(base, size, height, data);
    _last = WeakReference(styles);
    return styles;
  }
}

class _ReplyMarkdown extends StatefulWidget {
  _ReplyMarkdown({
    required this.text,
    required this.styleSheet,
    required WorkPreferences preferences,
    required this.openProjectLink,
    required this.loadProjectImage,
    this.allowLanImages = false,
  }) : showLineNumbers = preferences.showCodeLineNumbers,
       super(
         key: ValueKey((
           preferences.showCodeLineNumbers,
           preferences.wrapCode,
           preferences.codeFontSize,
           openProjectLink != null,
           loadProjectImage,
           allowLanImages,
         )),
       );

  final String text;
  final MarkdownStyleSheet styleSheet;
  final bool showLineNumbers;
  final bool Function(String?)? openProjectLink;
  final Future<Uint8List> Function(String)? loadProjectImage;
  final bool allowLanImages;

  @override
  State<_ReplyMarkdown> createState() => _ReplyMarkdownState();
}

class _ReplyMarkdownState extends State<_ReplyMarkdown> {
  // The key tracks code preferences, link availability and the image loader.
  // Read the current link handler even for spans parsed before a parent update.
  late final _builders = chatPreviewBuilders(
    showLineNumbers: widget.showLineNumbers,
    openProjectLink: widget.openProjectLink == null ? null : _openProjectLink,
    loadProjectImage: widget.loadProjectImage,
    allowLanImages: widget.allowLanImages,
  );
  MarkdownBody? _body;

  bool _openProjectLink(String? href) =>
      widget.openProjectLink?.call(href) ?? false;

  @override
  void didUpdateWidget(_ReplyMarkdown oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.text != oldWidget.text ||
        widget.styleSheet != oldWidget.styleSheet) {
      _body = null;
    }
  }

  @override
  Widget build(BuildContext context) => _body ??= MarkdownBody(
    data: widget.text,
    builders: _builders,
    inlineSyntaxes: widget.openProjectLink == null
        ? null
        : chatFileLinkSyntaxes,
    onTapLink: (_, href, _) {
      if (!_openProjectLink(href)) openWorkWebLink(context, href);
    },
    styleSheet: widget.styleSheet,
  );
}

MarkdownStyleSheet _replyStyle(ThemeData theme) {
  final reading = theme.textTheme.bodyLarge!;
  final colors = theme.colorScheme;
  return MarkdownStyleSheet.fromTheme(theme).copyWith(
    p: reading,
    a: reading.copyWith(decoration: TextDecoration.underline),
    h1: theme.textTheme.headlineSmall,
    h2: theme.textTheme.titleLarge,
    h3: theme.textTheme.titleMedium,
    h4: theme.textTheme.titleSmall,
    h5: theme.textTheme.titleSmall,
    h6: theme.textTheme.titleSmall,
    listBullet: reading,
    listIndent: 20,
    blockSpacing: 10,
    code: TextStyle(
      fontFamily: 'monospace',
      fontSize: theme.textTheme.bodySmall!.fontSize,
      height: reading.height,
      backgroundColor: colors.surfaceContainer,
    ),
    codeblockDecoration: BoxDecoration(
      color: colors.surfaceContainer,
      borderRadius: workControlRadius,
      border: Border.all(color: colors.outlineVariant),
    ),
    blockquote: reading.copyWith(color: colors.onSurfaceVariant),
    blockquoteDecoration: BoxDecoration(
      border: BorderDirectional(
        start: BorderSide(color: colors.outline, width: 2),
      ),
    ),
    tableColumnWidth: const FixedColumnWidth(144),
    tableBorder: TableBorder.all(color: colors.outlineVariant),
  );
}
