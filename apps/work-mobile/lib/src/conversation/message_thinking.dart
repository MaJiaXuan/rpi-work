part of 'transcript.dart';

// Only the node's explicit, unredacted assistant thinking channel is eligible.
// Keep it out of answer text, message previews, speech and reply actions.
class _Thinking {
  _Thinking(this.blocks);
  final _MessageBlocks blocks;
  late final String text = blocks.parts.values
      .map((s) => s.trim())
      .where((s) => s.isNotEmpty)
      .join('\n\n');

  static bool hidden(Json data) =>
      data['redacted'] == true ||
      data['private'] == true ||
      data['truncated'] == true;

  static _Thinking? project({
    required _Thinking? previous,
    required Json data,
    required Json message,
    required Json update,
    required Object? content,
    required Object? kind,
  }) {
    if (hidden(data) || hidden(message) || hidden(update)) return null;
    if (content == null && kind == null) return previous;
    final index = data['contentIndex'] ?? update['contentIndex'];
    final slot = index is int && index >= 0 ? index : 0;
    final value = kind == 'thinking_end'
        ? update['content']
        : data['delta'] ?? update['delta'];
    if (content is List || content is Json) {
      final blocks = content is List ? content : [content];
      Map<int, String>? snapshot;
      for (final (index, block) in blocks.indexed) {
        if (block is! Json ||
            !const {'thinking', 'redacted_thinking'}.contains(block['type'])) {
          continue;
        }
        snapshot ??= {};
        if (block['thinking'] case final String text
            when block['type'] == 'thinking' && !hidden(block)) {
          // A partial frame can retain the empty thinking_start placeholder
          // while its indexed delta already carries the new visible text.
          if (index == slot &&
              kind == 'thinking_delta' &&
              text.isEmpty &&
              value is String) {
            snapshot[index] = (previous?.blocks.parts[index] ?? '') + value;
          } else {
            snapshot[index] = text;
          }
        }
      }
      if (snapshot != null) {
        return snapshot.isEmpty ? null : _Thinking(_MessageBlocks(snapshot));
      }
    }
    if (kind != 'thinking_delta' && kind != 'thinking_end') return previous;
    if (value is! String) return previous;
    if (kind == 'thinking_delta') {
      return _Thinking(_MessageBlocks.append(previous?.blocks, slot, value));
    }
    // A completed slot replaces its deltas without changing earlier snapshots.
    final parts = SplayTreeMap<int, String>.of(
      previous?.blocks.parts ?? const {},
    );
    parts[slot] = value;
    return _Thinking(_MessageBlocks(parts));
  }
}

// Match the desktop fallback only at the start of assistant text. Inline
// examples, Markdown fences and indented code remain part of the answer.
final _thinkingPrefix = RegExp(r'^[\r\n]* {0,3}<(think|thinking|reasoning)>');

(String, String)? _taggedThinking(String body, {required bool streaming}) {
  final opening = _thinkingPrefix.firstMatch(body);
  if (opening == null) {
    if (streaming && body.length < 32) {
      final prefix = body.trimLeft();
      if (prefix.startsWith('<') &&
          const [
            '<think>',
            '<thinking>',
            '<reasoning>',
          ].any((tag) => tag.startsWith(prefix))) {
        return ('', '');
      }
    }
    return null;
  }
  final closing = '</${opening[1]}>';
  final end = body.indexOf(closing, opening.end);
  if (end < 0) {
    final tail = body.lastIndexOf('<');
    final partial =
        streaming &&
        tail >= opening.end &&
        closing.startsWith(body.substring(tail));
    return (body.substring(opening.end, partial ? tail : null).trim(), '');
  }
  return (
    body.substring(opening.end, end).trim(),
    body.substring(end + closing.length).replaceFirst(RegExp(r'^[\r\n]+'), ''),
  );
}

class _ThinkingSection extends StatelessWidget {
  const _ThinkingSection({required this.message, this.onExpansionChanged});

  final ChatMessage message;
  final void Function(BuildContext, bool)? onExpansionChanged;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final muted = theme.colorScheme.onSurfaceVariant;
    return ListTileTheme.merge(
      minLeadingWidth: 16,
      horizontalTitleGap: 8,
      child: ExpansionTile(
        // Show the first live fragment immediately. PageStorage keeps a
        // manual collapse in effect as more fragments and the answer arrive.
        initiallyExpanded: !message._complete,
        key: PageStorageKey((
          message._sessionId,
          'thinking',
          message._displayIdentity,
        )),
        onExpansionChanged: (open) => onExpansionChanged?.call(context, open),
        expansionAnimationStyle: AnimationStyle.noAnimation,
        tilePadding: const EdgeInsets.symmetric(horizontal: 8),
        minTileHeight: 44,
        expandedCrossAxisAlignment: CrossAxisAlignment.stretch,
        shape: const RoundedRectangleBorder(borderRadius: workControlRadius),
        collapsedShape: const RoundedRectangleBorder(
          borderRadius: workControlRadius,
        ),
        trailing: const _NoticeChevron(),
        leading: Icon(LucideIcons300.listChecks, size: 16, color: muted),
        title: Text(
          context.tr('思考过程', 'Reasoning'),
          style: theme.textTheme.bodySmall?.copyWith(color: muted),
        ),
        children: [
          Container(
            margin: const EdgeInsets.fromLTRB(15, 0, 8, 8),
            padding: const EdgeInsetsDirectional.only(start: 12),
            decoration: BoxDecoration(
              border: BorderDirectional(
                start: BorderSide(color: theme.colorScheme.outlineVariant),
              ),
            ),
            child: _NoticeMarkdown(message),
          ),
        ],
      ),
    );
  }
}

class _NoticeChevron extends StatelessWidget {
  const _NoticeChevron();

  @override
  Widget build(BuildContext context) {
    final controller = ExpansibleController.of(context);
    return ListenableBuilder(
      listenable: controller,
      builder: (_, _) => Icon(
        controller.isExpanded
            ? LucideIcons300.chevronDown
            : LucideIcons300.chevronRight,
        size: 15,
        color: Theme.of(context).colorScheme.onSurfaceVariant,
      ),
    );
  }
}

// Build only when expanded. Use the chat code and inert image builders without
// fetching project files or including this section in the reply's copy action.
class _NoticeMarkdown extends StatefulWidget {
  const _NoticeMarkdown(this.message);

  final ChatMessage message;

  @override
  State<_NoticeMarkdown> createState() => _NoticeMarkdownState();
}

class _NoticeMarkdownState extends State<_NoticeMarkdown> {
  late MarkdownStyleSheet _style;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final body = theme.textTheme.bodyMedium!.copyWith(
      color: colors.onSurfaceVariant,
    );
    _style = MarkdownStyleSheet.fromTheme(theme).copyWith(
      p: body,
      listBullet: body,
      listIndent: 20,
      blockSpacing: 6,
      h1: theme.textTheme.titleLarge,
      h2: theme.textTheme.titleMedium,
      h3: theme.textTheme.titleSmall,
      code: body.copyWith(
        fontFamily: 'monospace',
        backgroundColor: colors.surfaceContainer,
      ),
      codeblockDecoration: BoxDecoration(
        color: colors.surfaceContainer,
        borderRadius: workControlRadius,
      ),
      tableColumnWidth: const FixedColumnWidth(144),
      tableBorder: TableBorder.all(color: colors.outlineVariant),
    );
  }

  @override
  Widget build(BuildContext context) => SelectionArea(
    key: PageStorageKey(widget.message.isGoal ? 'goal-body' : 'thinking-body'),
    contextMenuBuilder: workReadOnlyMenu,
    child: _ReplyMarkdown(
      text: widget.message.isGoal
          ? widget.message.text
          : widget.message._thinkingText,
      styleSheet: _style,
      preferences: WorkPreferences.of(context),
      openProjectLink: null,
      loadProjectImage: null,
    ),
  );
}
