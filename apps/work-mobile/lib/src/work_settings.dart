// Use Material controls shared by the workspace and connection screens.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:url_launcher/url_launcher.dart';

import 'conversation/read_aloud.dart';
import 'conversation/runtime_panel.dart';
import 'node/work_node.dart';
import 'runtime_defaults.dart';
import 'offline_storage.dart';
import 'task_alerts.dart';
import 'work_controls.dart';
import 'work_language.dart';
import 'work_preferences.dart';
import 'work_theme.dart';

Future<void> showWorkSettings(
  BuildContext context, {
  WorkNode? node,
  RecentNodes? recentStore,
  VoidCallback? nodeDetails,
  VoidCallback? showUpdates,
  ValueNotifier<bool>? aggregateTools,
  ValueChanged<bool>? setAggregateTools,
}) => Navigator.of(context).push<void>(
  MaterialPageRoute<void>(
    builder: (_) => _SettingsPage(
      node: node,
      recentStore: recentStore,
      nodeDetails: nodeDetails,
      showUpdates: showUpdates,
      aggregateTools: aggregateTools,
      setAggregateTools: setAggregateTools,
    ),
  ),
);

class _SettingsPage extends StatefulWidget {
  const _SettingsPage({
    this.node,
    this.recentStore,
    this.nodeDetails,
    this.showUpdates,
    this.aggregateTools,
    this.setAggregateTools,
  });

  final WorkNode? node;
  final RecentNodes? recentStore;
  final VoidCallback? nodeDetails;
  final VoidCallback? showUpdates;
  final ValueNotifier<bool>? aggregateTools;
  final ValueChanged<bool>? setAggregateTools;

  @override
  State<_SettingsPage> createState() => _SettingsPageState();
}

typedef _Setting = (String, Widget);

class _SettingsPageState extends State<_SettingsPage> {
  final _search = TextEditingController();
  final _scroll = ScrollController();
  String? _installedVersion;

  @override
  void initState() {
    super.initState();
    _loadInstalledVersion();
  }

  Future<void> _loadInstalledVersion() async {
    try {
      final version = await const MethodChannel('rpi_work/app_info')
          .invokeMethod<String>('version');
      if (mounted && version != null && version.isNotEmpty) {
        setState(() => _installedVersion = version);
      }
    } on PlatformException {
      // Embedded hosts can still expose the compile-time version.
    } on MissingPluginException {
      // No platform metadata in widget tests.
    }
  }

  @override
  void dispose() {
    _search.dispose();
    _scroll.dispose();
    super.dispose();
  }

  void _filter(String value) {
    if (_scroll.hasClients) _scroll.jumpTo(0);
    setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    final tr = context.tr;
    final scope = WorkPreferencesScope.maybeOf(context);
    final values = scope?.preferences ?? const WorkPreferences();
    final update = scope?.update;
    Future<void> save(WorkPreferenceChange change) async {
      if (update == null) return;
      if (!await update(change) && context.mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              context.tr(
                '当前设置已更改，但未能保存。',
                'The setting changed but could not be saved.',
              ),
            ),
          ),
        );
      }
    }

    final query = _search.text.trim().toLowerCase();
    Widget? group({required String title, required List<_Setting> children}) {
      final matches = [
        for (final (terms, child) in children)
          if ('$title $terms'.toLowerCase().contains(query)) child,
      ];
      return matches.isEmpty
          ? null
          : _SettingsGroup(title: title, children: matches);
    }

    _Setting choice<T>(
      String title,
      T value,
      Map<T, String> options,
      WorkPreferences Function(WorkPreferences, T) change,
    ) => (
      '$title ${options.values.join(' ')}',
      ListTile(
        title: Text(title),
        subtitle: Text(options[value] ?? value.toString()),
        trailing: const Icon(LucideIcons300.chevronRight, size: 18),
        onTap: update == null
            ? null
            : () async {
                final selected = await showWorkPanel<T>(
                  context,
                  title: title,
                  builder: (context) => Column(
                    children: [
                      for (final entry in options.entries)
                        WorkPanelAction(
                          icon: entry.key == value
                              ? LucideIcons300.circleCheck
                              : LucideIcons300.circle,
                          label: entry.value,
                          selected: entry.key == value,
                          onPressed: () => Navigator.pop(context, entry.key),
                        ),
                    ],
                  ),
                );
                if (selected != null && context.mounted) {
                  await save((current) => change(current, selected));
                }
              },
      ),
    );

    _Setting toggle(
      String title,
      bool value,
      WorkPreferences Function(WorkPreferences, bool) change, {
      String? subtitle,
    }) => (
      '$title ${subtitle ?? ''}',
      SwitchListTile(
        title: Text(title),
        subtitle: subtitle == null ? null : Text(subtitle),
        value: value,
        onChanged: update == null
            ? null
            : (value) => save((current) => change(current, value)),
      ),
    );

    final avatars = {
      'none': tr('无', 'None'),
      'person': tr('人物', 'Person'),
      'bot': tr('机器人', 'Bot'),
      'star': tr('星星', 'Star'),
      'terminal': tr('终端', 'Terminal'),
      'sparkles': tr('星光', 'Sparkles'),
    };
    final general = group(
      title: tr('通用', 'General'),
      children: [
        if (WorkLanguageScope.maybeOf(context) case final language?)
          _link(
            icon: LucideIcons300.languages,
            title: tr('语言', 'Language'),
            subtitle: language.language.label,
            onTap: () => _showLanguages(context, language),
          ),
        if (widget.nodeDetails case final open?)
          _link(
            icon: workNodeIcon,
            title: tr('节点连接', 'Node connection'),
            onTap: () {
              Navigator.pop(context);
              open();
            },
          ),
        if (widget.recentStore case final store?)
          _link(
            icon: LucideIcons300.database,
            title: tr('离线存储', 'Offline storage'),
            onTap: () => showOfflineStorage(context, store),
          ),
        if (widget.showUpdates case final open?)
          _link(
            icon: LucideIcons300.download,
            title: tr('应用更新', 'App updates'),
            onTap: open,
          ),
      ],
    );
    final conversation = group(
      title: tr('对话', 'Conversation'),
      children: [
        if (widget.node case final node?)
          for (final picker in RuntimePicker.values)
            (
              tr(
                '新对话 默认模型 默认思考等级 跟随节点',
                'New conversations Default model Default thinking level Follow node',
              ),
              _RuntimeDefaultTile(node: node, picker: picker),
            ),
        if (widget.aggregateTools case final tools?)
          (
            tr('工具消息展示 合并展示 平铺', 'Tool message display Grouped Flat'),
            ListTile(
              leading: const Icon(LucideIcons300.layers, size: 20),
              title: Text(tr('工具消息展示', 'Tool message display')),
              subtitle: Padding(
                padding: const EdgeInsets.only(top: 8),
                child: ValueListenableBuilder(
                  valueListenable: tools,
                  builder: (context, value, _) => SegmentedButton<bool>(
                    segments: [
                      ButtonSegment(
                        value: true,
                        label: Text(tr('合并展示', 'Grouped')),
                      ),
                      ButtonSegment(
                        value: false,
                        label: Text(tr('平铺', 'Flat')),
                      ),
                    ],
                    selected: {value},
                    onSelectionChanged: widget.setAggregateTools == null
                        ? null
                        : (selected) =>
                              widget.setAggregateTools!(selected.single),
                  ),
                ),
              ),
            ),
          ),
        _link(
          icon: LucideIcons300.volume2,
          title: tr('回复朗读', 'Read replies aloud'),
          onTap: () => showReplyReadingSettings(context),
        ),
        toggle(
          tr('显示上下文用量', 'Show context usage'),
          values.showContextUsage,
          (p, v) => p.copyWith(showContextUsage: v),
        ),
        toggle(
          tr('显示代码行号', 'Show code line numbers'),
          values.showCodeLineNumbers,
          (p, v) => p.copyWith(showCodeLineNumbers: v),
        ),
        toggle(
          tr('显示消息时间', 'Show message time'),
          values.showMessageTime,
          (p, v) => p.copyWith(showMessageTime: v),
        ),
        toggle(
          tr('阅读模式', 'Reading layout'),
          values.readingLayout,
          (p, v) => p.copyWith(readingLayout: v),
        ),
        choice(
          tr('我的头像', 'User avatar'),
          values.userAvatar,
          avatars,
          (p, v) => p.copyWith(userAvatar: v),
        ),
        choice(
          tr('助手头像', 'Assistant avatar'),
          values.assistantAvatar,
          avatars,
          (p, v) => p.copyWith(assistantAvatar: v),
        ),
        toggle(
          tr('代码自动换行', 'Wrap code'),
          values.wrapCode,
          (p, v) => p.copyWith(wrapCode: v),
        ),
        choice(tr('代码字号', 'Code font size'), values.codeFontSize, {
          for (final size in WorkPreferences.codeFontSizes)
            size: '${size.toInt()} px',
        }, (p, v) => p.copyWith(codeFontSize: v)),
      ],
    );
    final appearance = group(
      title: tr('外观', 'Appearance'),
      children: [
        choice(tr('主题', 'Theme'), values.themeMode, {
          ThemeMode.system: tr('跟随系统', 'System'),
          ThemeMode.light: tr('浅色', 'Light'),
          ThemeMode.dark: tr('深色', 'Dark'),
        }, (p, v) => p.copyWith(themeMode: v)),
        choice(tr('配色方案', 'Color scheme'), values.themeScheme, {
          'codex': 'Codex',
          'ocean': tr('海洋', 'Ocean'),
          'sand': tr('沙丘', 'Sand'),
          'forest': tr('森林', 'Forest'),
        }, (p, v) => p.copyWith(themeScheme: v)),
        choice(tr('强调色', 'Accent color'), values.accentColor, {
          'default': tr('跟随配色', 'Scheme default'),
          'blue': tr('蓝色', 'Blue'),
          'green': tr('绿色', 'Green'),
          'purple': tr('紫色', 'Purple'),
          'orange': tr('橙色', 'Orange'),
        }, (p, v) => p.copyWith(accentColor: v)),
        choice(tr('聊天字号', 'Chat font size'), values.messageFontSize, {
          for (final size in WorkPreferences.fontSizes) size: '${size.toInt()}',
        }, (p, v) => p.copyWith(messageFontSize: v)),
        choice(tr('聊天行距', 'Chat line spacing'), values.messageLineHeight, {
          1.4: tr('紧凑', 'Compact'),
          1.65: tr('标准', 'Standard'),
          1.9: tr('宽松', 'Relaxed'),
        }, (p, v) => p.copyWith(messageLineHeight: v)),
        (
          tr(
            '消息预览 聊天字号 聊天行距',
            'Message preview Chat font size Chat line spacing',
          ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
            child: DecoratedBox(
              decoration: BoxDecoration(
                color: Theme.of(context).colorScheme.surfaceContainerLow,
                borderRadius: workControlRadius,
              ),
              child: Padding(
                padding: const EdgeInsets.all(12),
                child: Text(
                  tr(
                    '消息预览\n回复将以此字号和行距显示。',
                    'Message preview\nReplies use this font size and line spacing.',
                  ),
                  style: Theme.of(context).textTheme.bodyLarge?.copyWith(
                    fontSize: values.messageFontSize,
                    height: values.messageLineHeight,
                  ),
                ),
              ),
            ),
          ),
        ),
        choice(tr('聊天宽度', 'Chat width'), values.messageWidth, {
          600.0: tr('较窄', 'Narrow'),
          760.0: tr('标准', 'Standard'),
          960.0: tr('较宽', 'Wide'),
        }, (p, v) => p.copyWith(messageWidth: v)),
      ],
    );
    final alerts = group(
      title: tr('提醒', 'Alerts'),
      children: [
        toggle(
          tr('任务与审批提醒', 'Task and approval alerts'),
          values.taskAlerts,
          (p, v) => p.copyWith(taskAlerts: v),
          subtitle: tr(
            '打开或返回应用时检查任务结果和待处理请求。',
            'Check for task results and requests when the app is open or resumes.',
          ),
        ),
        toggle(
          tr('任务完成提醒', 'Completion alerts'),
          values.completionAlerts,
          (p, v) => p.copyWith(completionAlerts: v),
        ),
        toggle(
          tr('任务失败提醒', 'Failure alerts'),
          values.failureAlerts,
          (p, v) => p.copyWith(failureAlerts: v),
        ),
        toggle(
          tr('审批提醒', 'Approval alerts'),
          values.approvalAlerts,
          (p, v) => p.copyWith(approvalAlerts: v),
        ),
        toggle(
          tr('通知声音', 'Notification sound'),
          values.notificationSound,
          (p, v) => p.copyWith(notificationSound: v),
        ),
        toggle(
          tr('通知振动', 'Notification vibration'),
          values.notificationVibration,
          (p, v) => p.copyWith(notificationVibration: v),
        ),
        _link(
          icon: LucideIcons300.bell,
          title: tr('系统通知权限', 'System notification permission'),
          subtitle: tr(
            '允许在通知中心保留提醒。应用挂起期间的实时提醒需要节点推送支持。',
            'Keep alerts in the notification center. Live updates while the app is suspended require node push support.',
          ),
          onTap: values.taskAlerts
              ? () async {
                  final allowed =
                      await TaskSystemNotifications.requestPermission();
                  if (!context.mounted) return;
                  ScaffoldMessenger.of(context).showSnackBar(
                    SnackBar(
                      content: Text(
                        allowed
                            ? tr(
                                '系统通知已开启。',
                                'System notifications are enabled.',
                              )
                            : tr(
                                '可在系统设置中检查 WorkrPi 的通知权限。',
                                'Check notification permissions for WorkrPi in system settings.',
                              ),
                      ),
                    ),
                  );
                }
              : null,
        ),
      ],
    );
    final keyboard = group(
      title: tr('实体键盘', 'Hardware keyboard'),
      children: [
        toggle(
          tr('按 Enter 发送', 'Enter to send'),
          values.enterToSend,
          (p, v) => p.copyWith(enterToSend: v),
        ),
        _link(
          icon: LucideIcons300.keyboard,
          title: tr('键盘快捷键', 'Keyboard shortcuts'),
          subtitle: 'Ctrl/Cmd + K, N, B',
          onTap: () => _showShortcuts(context, values.enterToSend),
        ),
      ],
    );
    final projects = group(
      title: tr('项目', 'Projects'),
      children: [
        choice(tr('项目排序', 'Project order'), values.projectOrder, {
          'default': tr('默认顺序', 'Default order'),
          'name': tr('按名称', 'Name'),
          'recent': tr('最近使用', 'Recent'),
        }, (p, v) => p.copyWith(projectOrder: v)),
        choice(tr('最近会话数量', 'Recent session limit'), values.recentLimit, {
          for (final n in WorkPreferences.recentLimits) n: '$n',
        }, (p, v) => p.copyWith(recentLimit: v)),
        choice(tr('侧边栏宽度', 'Sidebar width'), values.sidebarWidth, {
          for (final n in {
            ...WorkPreferences.sidebarWidths,
            values.sidebarWidth,
          })
            n: '${n.toInt()} px',
        }, (p, v) => p.copyWith(sidebarWidth: v)),
        toggle(
          tr('收起侧边栏', 'Collapse sidebar'),
          values.sidebarCollapsed,
          (p, v) => p.copyWith(sidebarCollapsed: v),
        ),
        toggle(
          tr('恢复上次会话', 'Restore last session'),
          values.restoreLastSession,
          (p, v) => p.copyWith(restoreLastSession: v),
        ),
      ],
    );
    const version = String.fromEnvironment('FLUTTER_BUILD_NAME');
    const build = String.fromEnvironment('FLUTTER_BUILD_NUMBER');
    final about = group(
      title: tr('关于', 'About'),
      children: [
        (
          tr('WorkrPi 版本', 'WorkrPi version'),
          ListTile(
            title: const WorkWordmark(),
            subtitle: Text(
              _installedVersion ??
                  (version.isEmpty
                      ? tr('开发版本', 'Development build')
                      : '${tr('版本', 'Version')} $version${build.isEmpty ? '' : ' ($build)'}'),
            ),
          ),
        ),
        _link(
          icon: LucideIcons300.history,
          title: tr('更新日志', 'Changelog'),
          onTap: () => _openChangelog(context),
        ),
      ],
    );
    final left = <Widget>[?general, ?conversation, ?alerts];
    final right = <Widget>[?appearance, ?keyboard, ?projects, ?about];
    return Scaffold(
      appBar: AppBar(title: Text(tr('设置', 'Settings'))),
      body: SafeArea(
        top: false,
        child: LayoutBuilder(
          builder: (context, constraints) {
            final wide =
                constraints.maxWidth >= workWideLayoutWidth &&
                MediaQuery.textScalerOf(context).scale(16) <= 24;
            return Align(
              alignment: Alignment.topCenter,
              child: ConstrainedBox(
                constraints: BoxConstraints(maxWidth: wide ? 1080 : 600),
                child: Column(
                  children: [
                    Padding(
                      padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
                      child: TextField(
                        controller: _search,
                        onChanged: _filter,
                        textInputAction: TextInputAction.search,
                        decoration: InputDecoration(
                          hintText: tr('搜索设置', 'Search settings'),
                          prefixIcon: const Icon(LucideIcons300.search),
                          suffixIcon: _search.text.isEmpty
                              ? null
                              : IconButton(
                                  tooltip: tr('清除搜索', 'Clear search'),
                                  icon: const Icon(LucideIcons300.x),
                                  onPressed: () {
                                    _search.clear();
                                    _filter('');
                                  },
                                ),
                        ),
                      ),
                    ),
                    Expanded(
                      child: SingleChildScrollView(
                        controller: _scroll,
                        keyboardDismissBehavior:
                            ScrollViewKeyboardDismissBehavior.onDrag,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 12,
                          vertical: 8,
                        ),
                        child: left.isEmpty && right.isEmpty
                            ? Text(tr('没有匹配的设置', 'No matching settings'))
                            : wide && left.isNotEmpty && right.isNotEmpty
                            ? Row(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Expanded(child: Column(children: left)),
                                  const SizedBox(width: 24),
                                  Expanded(child: Column(children: right)),
                                ],
                              )
                            : Column(
                                children: [
                                  ?general,
                                  ?conversation,
                                  ?appearance,
                                  ?alerts,
                                  ?keyboard,
                                  ?projects,
                                  ?about,
                                ],
                              ),
                      ),
                    ),
                  ],
                ),
              ),
            );
          },
        ),
      ),
    );
  }
}

class _RuntimeDefaultTile extends StatefulWidget {
  const _RuntimeDefaultTile({required this.node, required this.picker});
  final WorkNode node;
  final RuntimePicker picker;

  @override
  State<_RuntimeDefaultTile> createState() => _RuntimeDefaultTileState();
}

class _RuntimeDefaultTileState extends State<_RuntimeDefaultTile> {
  late Future<RuntimeDefaults> _saved = RuntimeDefaults.load(widget.node);
  bool _saving = false;

  Future<void> _select(String title, String follow) async {
    final node = widget.node;
    final picker = widget.picker;
    setState(() => _saving = true);
    try {
      final saved = await RuntimeDefaults.load(node);
      if (!mounted) return;
      late final available = RuntimeDefaults.available(
        node,
        picker,
        model: saved.model,
      );
      final result = await showWorkPanel<RuntimeDefaults>(
        context,
        title: title,
        builder: (context) {
          final tr = context.tr;
          Widget option(
            String label,
            RuntimeDefaults value, {
            String? description,
          }) {
            final selected =
                value.model == saved.model && value.thinking == saved.thinking;
            return WorkPanelAction(
              icon: selected
                  ? LucideIcons300.circleCheck
                  : LucideIcons300.circle,
              selected: selected,
              label: label,
              description: description,
              onPressed: () => Navigator.pop(context, value),
            );
          }

          return Column(
            children: [
              Text(
                tr(
                  '仅用于从欢迎页发送的新对话 · ${node.origin.authority}',
                  'New conversations sent from Welcome only · ${node.origin.authority}',
                ),
              ),
              option(
                follow,
                picker == RuntimePicker.model
                    ? RuntimeDefaults(thinking: saved.thinking)
                    : RuntimeDefaults(model: saved.model),
              ),
              FutureBuilder(
                future: available,
                builder: (context, snapshot) {
                  if (snapshot.hasError) {
                    return Text(
                      tr(
                        '无法读取节点选项，请稍后重试。',
                        'Could not load node options. Try again later.',
                      ),
                    );
                  }
                  final choices = snapshot.data;
                  if (choices == null) return const LinearProgressIndicator();
                  if (choices.isEmpty) {
                    return Text(
                      tr(
                        '节点未提供可选项，可在会话中查看可用设置。',
                        'No options reported. Check available settings in a conversation.',
                      ),
                    );
                  }
                  return Column(
                    children: [
                      for (final choice in choices)
                        switch (choice) {
                          ModelChoice(:final model) => option(
                            model.name,
                            RuntimeDefaults(
                              model: (model.provider, model.id),
                              thinking: saved.thinking,
                            ),
                            description: '${model.provider} · ${model.id}',
                          ),
                          ThinkingChoice(:final level) => option(
                            runtimeThinkingLabel(level, context: context),
                            RuntimeDefaults(
                              model: saved.model,
                              thinking: level,
                            ),
                          ),
                        },
                    ],
                  );
                },
              ),
            ],
          );
        },
      );
      if (result != null) {
        await result.save(node);
        if (mounted) _saved = Future.value(result);
      }
    } on Exception {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              context.tr('无法读取或保存默认设置。', 'Could not read or save defaults.'),
            ),
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final tr = context.tr;
    final model = widget.picker == RuntimePicker.model;
    final title = model
        ? tr('默认模型', 'Default model')
        : tr('默认思考等级', 'Default thinking level');
    final follow = tr('跟随节点', 'Follow node');
    return FutureBuilder(
      future: _saved,
      builder: (context, snapshot) {
        final saved = snapshot.data;
        final label = saved == null
            ? (snapshot.hasError ? tr('读取失败', 'Unavailable') : '…')
            : model
            ? (saved.model == null
                  ? follow
                  : '${saved.model!.$1} · ${saved.model!.$2}')
            : (saved.thinking == null
                  ? follow
                  : runtimeThinkingLabel(saved.thinking!, context: context));
        return ListTile(
          title: Text(title),
          subtitle: Text(tr('新对话 · $label', 'New conversations · $label')),
          trailing: const Icon(LucideIcons300.chevronRight, size: 18),
          onTap: _saving ? null : () => _select(title, follow),
        );
      },
    );
  }
}

class _SettingsGroup extends StatelessWidget {
  const _SettingsGroup({required this.title, required this.children});
  final String title;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => children.isEmpty
      ? const SizedBox.shrink()
      : Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 16, 16, 4),
              child: Semantics(
                header: true,
                child: Text(
                  title,
                  style: Theme.of(context).textTheme.titleSmall,
                ),
              ),
            ),
            const Divider(),
            ...children,
          ],
        );
}

Future<void> _showShortcuts(BuildContext context, bool enterToSend) =>
    showWorkPanel<void>(
      context,
      title: context.tr('键盘快捷键', 'Keyboard shortcuts'),
      builder: (context) => Column(
        children: [
          for (final (key, action) in [
            ('K', context.tr('打开快速切换器', 'Open switcher')),
            ('N', context.tr('新建会话', 'New session')),
            ('B', context.tr('切换侧边栏', 'Toggle sidebar')),
          ])
            ListTile(title: Text('Ctrl/Cmd + $key'), subtitle: Text(action)),
          ListTile(
            title: const Text('Enter'),
            subtitle: Text(
              enterToSend
                  ? context.tr('发送消息', 'Send message')
                  : context.tr('插入换行', 'Insert a line break'),
            ),
          ),
          if (enterToSend)
            ListTile(
              title: const Text('Shift + Enter'),
              subtitle: Text(context.tr('插入换行', 'Insert a line break')),
            ),
          ListTile(
            title: const Text('Tab / Shift + Tab'),
            subtitle: Text(
              context.tr('移至下一个或上一个控件', 'Focus the next or previous control'),
            ),
          ),
          ListTile(
            title: const Text('Space'),
            subtitle: Text(
              context.tr('按下当前聚焦的按钮', 'Activate the focused button'),
            ),
          ),
        ],
      ),
    );

Future<void> _openChangelog(BuildContext context) async {
  final uri = Uri.https('github.com', '/pi-rust/rpi-work/releases');
  try {
    if (await launchUrl(uri, mode: LaunchMode.externalApplication)) return;
  } on Exception {
    // Provide a copyable address when no browser can be launched.
  }
  if (context.mounted) {
    await showWorkPanel<void>(
      context,
      title: context.tr('更新日志', 'Changelog'),
      builder: (_) => SelectableText('$uri'),
    );
  }
}

_Setting _link({
  required IconData icon,
  required String title,
  String? subtitle,
  required VoidCallback? onTap,
}) => (
  '$title ${subtitle ?? ''}',
  ListTile(
    leading: Icon(icon, size: 20),
    title: Text(title),
    subtitle: subtitle == null ? null : Text(subtitle),
    trailing: const Icon(LucideIcons300.chevronRight, size: 18),
    onTap: onTap,
  ),
);

Future<void> _showLanguages(
  BuildContext context,
  WorkLanguageScope settings,
) async {
  final selected = await showWorkPanel<WorkLanguage>(
    context,
    title: context.tr('语言', 'Language'),
    builder: (context) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final language in WorkLanguage.values)
          WorkPanelAction(
            icon: LucideIcons300.languages,
            label: language.label,
            selected: language == settings.language,
            onPressed: () => Navigator.pop(context, language),
          ),
      ],
    ),
  );
  if (selected == null || !context.mounted) return;
  final saved = await settings.select(selected);
  if (!saved && context.mounted) {
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(
          context.tr('无法保存语言设置。', 'Could not save the language preference.'),
        ),
      ),
    );
  }
}

class WorkSettingsFooter extends StatelessWidget {
  const WorkSettingsFooter({super.key, required this.onPressed});

  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    children: [
      const Divider(),
      Padding(
        padding: const EdgeInsets.fromLTRB(12, 2, 12, 4),
        child: WorkPanelAction(
          icon: LucideIcons300.settings,
          label: context.tr('设置', 'Settings'),
          onPressed: onPressed,
        ),
      ),
    ],
  );
}
