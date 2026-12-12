part of 'transcript.dart';

typedef _HistoryImage = ({String? mime, String? data});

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

List<_HistoryImage> _historyImages(Object? content) {
  if (content is Json && !content.containsKey('type')) {
    content = content['content'];
  }
  return [
    for (final part in content is List ? content : [content])
      if (part is Json && part['type'] == 'image')
        (
          mime: _string(part['mimeType'] ?? part['mediaType']),
          data: _string(part['data']),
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
    final data = image.data;
    final extension = switch (image.mime) {
      'image/png' => 'png',
      'image/jpeg' => 'jpg',
      _ => throw unavailable,
    };
    if (data == null || data.isEmpty || data.length > 1398104) {
      throw unavailable;
    }
    try {
      final file = await DraftAttachment.fromBytes(
        'image-${index + 1}.$extension',
        base64Decode(data),
      );
      if (file.mime != image.mime) throw unavailable;
      files.add(file);
      DraftAttachment.validateCount(files);
    } on FormatException {
      throw unavailable;
    }
  }
  // Mobile serializes text files into the prompt. Keep other formats (including
  // desktop references) inline. Only detach files that round-trip byte for byte.
  final body = message._body;
  final headers = RegExp(
    r'^\[附件：([^\]\r\n]+)\]\n',
    multiLine: true,
  ).allMatches(body).toList();
  if (headers.isNotEmpty && headers.length + files.length <= 8) {
    final prefix = headers.first.start;
    final draft = prefix == 0 ? '' : body.substring(0, prefix - 1);
    final recovered = [...files];
    try {
      for (final (index, header) in headers.indexed) {
        final end = index + 1 == headers.length
            ? body.length
            : headers[index + 1].start - 1;
        if (end < header.end) return (text: body, attachments: files);
        recovered.add(
          await DraftAttachment.fromBytes(
            header[1]!,
            utf8.encode(body.substring(header.end, end)),
          ),
        );
      }
      if (DraftAttachment.promptText(draft, recovered) == body) {
        return (text: draft, attachments: recovered);
      }
    } on FormatException {
      // The original text is still available verbatim.
    }
  }
  return (text: body, attachments: files);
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
    required this.message,
    required this.text,
    required this.child,
  });
  final ChatMessage message;
  final String text;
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
          onPressed: () => setState(() => collapsed = !collapsed),
          icon: Icon(collapsed ? Icons.expand_more : Icons.expand_less),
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
