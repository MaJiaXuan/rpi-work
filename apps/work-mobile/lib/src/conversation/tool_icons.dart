import 'dart:convert';
import 'dart:math' show pi;

// Use the Material theme shared by transcript cards and the trace panel.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import '../work_language.dart';

String normalizeToolName(String? name) {
  final tool = (name ?? '').trim().toLowerCase();
  return tool.startsWith('functions.')
      ? tool.substring('functions.'.length)
      : tool;
}

bool isShellTool(String name) => const {
  'bash',
  'shell',
  'sh',
  'zsh',
  'terminal',
  'cmd',
  'command',
  'exec_command',
  'execute_command',
  'run_shell_command',
  'shell_command',
  'run_command',
  'exec',
  'powershell',
  'pwsh',
}.contains(name);

String? displayToolName(String? name) {
  final raw = name?.trim();
  if (raw == null || raw.isEmpty) return null;
  return raw.replaceFirst(RegExp(r'^functions\.', caseSensitive: false), '');
}

// Match the desktop category order when counts tie.
enum ToolKind {
  delegate(LucideIcons300.network, '委派任务', 'Delegate task'),
  shell(LucideIcons300.terminal, '运行命令', 'Run commands'),
  search(LucideIcons300.search, '搜索', 'Search'),
  read(LucideIcons300.fileText, '读取文件', 'Read files'),
  list(LucideIcons300.folder, '列出文件', 'List files'),
  write(LucideIcons300.fileCode, '写入文件', 'Write files'),
  edit(LucideIcons300.pencil, '编辑文件', 'Edit files'),
  plan(LucideIcons300.listChecks),
  question(LucideIcons300.messageCircleQuestionMark),
  fetch(LucideIcons300.globe),
  other(LucideIcons300.wrench);

  const ToolKind(this.icon, [this.zh = '', this.en = '']);
  final IconData icon;
  final String zh, en;
}

ToolKind toolKind(String? name) => switch (normalizeToolName(name)) {
  final tool when isShellTool(tool) => ToolKind.shell,
  'delegate_task' || 'subagent' => ToolKind.delegate,
  final tool when _readTools.contains(tool) => ToolKind.read,
  'edit' || 'edit_file' || 'multiedit' || 'apply_patch' => ToolKind.edit,
  'write' || 'write_file' || 'writefile' => ToolKind.write,
  'plan' ||
  'todo' ||
  'durable' ||
  'update_plan' ||
  'todowrite' ||
  'todo_write' => ToolKind.plan,
  'ask_user' || 'ask' || 'ask_user_question' => ToolKind.question,
  'fetch' ||
  'webfetch' ||
  'web_fetch' ||
  'http_get' ||
  'open_url' ||
  'browse' => ToolKind.fetch,
  'grep' ||
  'glob' ||
  'find' ||
  'search' ||
  'search_files' ||
  'file_search' ||
  'rg' ||
  'websearch' ||
  'web_search' ||
  'codegraph_search' => ToolKind.search,
  'ls' ||
  'list' ||
  'list_files' ||
  'list_directory' ||
  'list_dir' => ToolKind.list,
  _ => ToolKind.other,
};

IconData toolKindIcon(String? name, Object? arguments) =>
    skillReadName(name, arguments) != null
    ? LucideIcons300.bookOpen
    : toolKind(name).icon;

String toolGroupSummary(BuildContext context, Iterable<String?> names) {
  final counts = <ToolKind, int>{};
  var remaining = 0;
  for (final name in names) {
    final kind = toolKind(name);
    if (kind.zh.isNotEmpty) counts[kind] = (counts[kind] ?? 0) + 1;
    remaining++;
  }
  if (counts.isEmpty) {
    return context.tr(
      '$remaining 次工具调用',
      remaining == 1 ? '1 tool call' : '$remaining tool calls',
    );
  }
  final ranked = counts.keys.toList()
    ..sort((a, b) {
      final byCount = counts[b]!.compareTo(counts[a]!);
      return byCount != 0 ? byCount : a.index.compareTo(b.index);
    });
  final labels = <String>[];
  for (final kind in ranked.take(2)) {
    final count = counts[kind]!;
    remaining -= count;
    labels.add(context.tr('${kind.zh} $count 次', '${kind.en} ×$count'));
  }
  return labels.join(' · ') + (remaining == 0 ? '' : ' +$remaining');
}

Color toolSuccessColor(Brightness brightness) =>
    Color(brightness == Brightness.dark ? 0xffa1d8b6 : 0xff2d694d);

const _readTools = {'read', 'read_file', 'readfile', 'cat', 'view_file'};

/// An explicit SKILL.md read is a display hint, not proof of activation.
String? skillReadName(String? tool, Object? arguments) {
  if (!_readTools.contains(normalizeToolName(tool))) return null;
  var record = arguments;
  if (record is String && record.trimLeft().startsWith('{')) {
    try {
      record = jsonDecode(record);
    } on FormatException {
      return null;
    }
  }
  if (record is! Map) return null;
  for (final key in const ['path', 'filePath', 'file_path', 'file']) {
    if (!record.containsKey(key)) continue;
    final path = record[key];
    if (path is! String || RegExp(r'[\r\n\x00]').hasMatch(path)) return null;
    final parts = path.split(RegExp(r'[/\\]'));
    if (parts.last != 'SKILL.md') return null;
    final name = parts.length < 2 ? '' : parts[parts.length - 2].trim();
    if (name.isEmpty ||
        RegExp(r'^(?:\.{1,2}|[a-z]:)$', caseSensitive: false).hasMatch(name)) {
      return 'SKILL.md';
    }
    return name;
  }
  return null;
}

// Status fields on the tool envelope take precedence over a normal end event.
String finishedToolStatus(Map<String, Object?> data, {required bool failed}) {
  final result = data['result'];
  if (failed ||
      data['status'] == 'failed' ||
      (result is Map && result['isError'] == true)) {
    return 'Failed';
  }
  if (data['cancelled'] == true ||
      const {'cancelled', 'canceled', 'aborted'}.contains(data['status'])) {
    return 'Cancelled';
  }
  if (data['status'] == 'unknown') return 'Unknown';
  return 'Completed';
}

class ToolStatusIcon extends StatelessWidget {
  const ToolStatusIcon({super.key, required this.kind, this.status});

  final IconData kind;
  final String? status;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final icon = Icon(
      switch (status) {
        'Pending' || 'Running' => LucideIcons300.loaderCircle,
        'Failed' => LucideIcons300.circleAlert,
        'Completed' => LucideIcons300.check,
        'Cancelled' => LucideIcons300.x,
        'Unknown' => LucideIcons300.circleHelp,
        _ => kind,
      },
      size: 16,
      color: switch (status) {
        'Completed' => toolSuccessColor(colors.brightness),
        'Failed' => colors.error,
        'Cancelled' => Color(
          colors.brightness == Brightness.dark ? 0xfff0d294 : 0xff855b17,
        ),
        'Running' || 'Pending' => Color(
          colors.brightness == Brightness.dark ? 0xffa6d0f5 : 0xff285f90,
        ),
        _ => colors.onSurfaceVariant,
      },
    );
    if (status != 'Running' && status != 'Pending') return icon;
    return RepeatingAnimationBuilder<double>(
      animatable: Tween(begin: 0.0, end: 2 * pi),
      duration: const Duration(seconds: 1),
      paused: MediaQuery.disableAnimationsOf(context),
      builder: (_, angle, child) =>
          Transform.rotate(angle: angle, child: child),
      child: icon,
    );
  }
}
