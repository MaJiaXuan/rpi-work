// Match the workspace Material routes and controls.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'node/work_node.dart';
import 'work_controls.dart' show workNodeErrorLabel;
import 'work_language.dart';

Future<void> showNodeResourceConfiguration(
  BuildContext context,
  WorkNode node, {
  required String projectId,
  String? sessionId,
}) => Navigator.of(context).push<void>(
  MaterialPageRoute<void>(
    fullscreenDialog: true,
    builder: (_) =>
        _ResourceScreen(node: node, projectId: projectId, sessionId: sessionId),
  ),
);

class _ResourceScreen extends StatefulWidget {
  const _ResourceScreen({
    required this.node,
    required this.projectId,
    this.sessionId,
  });
  final WorkNode node;
  final String projectId;
  final String? sessionId;
  @override
  State<_ResourceScreen> createState() => _ResourceScreenState();
}

class _ResourceScreenState extends State<_ResourceScreen> {
  final _instructions = TextEditingController();
  NodeResourceConfiguration? _configuration;
  NodeResourceSelection? _draft;
  NodeException? _error;
  int? _draftRevision;
  bool _stale = false;

  bool get _conflict =>
      _draft != null && _draftRevision != _configuration?.revision;
  bool get _canSave =>
      !_loading &&
      !_saving &&
      !_stale &&
      !_conflict &&
      _draft != null &&
      _configuration?.canApply(_draft!) == true;
  bool _loading = true, _saving = false;
  ResourceKind _kind = ResourceKind.package;
  bool get _project => widget.sessionId == null;

  @override
  void initState() {
    super.initState();
    _read();
  }

  @override
  void dispose() {
    _instructions.dispose();
    super.dispose();
  }

  void _setDraft(NodeResourceSelection? draft) {
    _draft = draft;
    _draftRevision = _configuration?.revision;
    final text = draft?.supplementaryInstructions ?? '';
    if (_instructions.text != text) _instructions.text = text;
  }

  Future<void> _read({NodeException? writeError}) async {
    final previous = _configuration;
    setState(() {
      _loading = true;
      _error = writeError;
    });
    try {
      final config = await widget.node.resourceConfiguration(
        widget.projectId,
        sessionId: widget.sessionId,
      );
      if (!mounted) return;
      setState(() {
        final draft = _draft;
        final edited =
            draft != null &&
            (_conflict || previous?.saved?.sameAs(draft) != true);
        _configuration = config;
        _stale = config.saved == null;
        final latest = config.unconfirmed ?? config.saved;
        if (!edited || latest?.sameAs(draft) == true) {
          _setDraft(latest);
        }
      });
    } on NodeException catch (error) {
      if (mounted) {
        setState(() {
          _stale = true;
          _error = error;
        });
      }
    } finally {
      if (mounted) setState(() => _loading = false);
    }
  }

  Future<void> _save() async {
    final config = _configuration, draft = _draft;
    if (!_canSave || config == null || draft == null) return;
    setState(() {
      _saving = true;
      _error = null;
    });
    try {
      await widget.node.applyResourceConfiguration(
        config,
        draft,
        isCurrent: () => mounted && ModalRoute.of(context)?.isCurrent == true,
      );
      if (!mounted) return;
      if (ModalRoute.of(context)?.isCurrent == true) {
        Navigator.of(context).pop();
      } else {
        await _read();
      }
    } on NodeException catch (error) {
      if (mounted) await _read(writeError: error);
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  String _kindLabel(ResourceKind kind) => switch (kind) {
    ResourceKind.package => context.tr('主包', 'Package'),
    ResourceKind.skill => context.tr('技能', 'Skills'),
    ResourceKind.extension => context.tr('扩展', 'Extensions'),
  };

  String _errorLabel(NodeException error) => switch (error.status) {
    404 || 405 || 501 => context.tr(
      '节点未提供此资源配置，或目标已移除。',
      'Resource configuration is unavailable on this node or the target was removed.',
    ),
    409 => context.tr(
      '节点报告配置冲突。请核对最新选择。',
      'The node reported a conflict. Review the latest selection.',
    ),
    401 || 403 => context.tr(
      '节点未授权此操作。请检查连接授权。',
      'The node denied access. Check the connection authorization.',
    ),
    _ when error.outcomeUnknown => context.tr(
      '尚未确认保存结果。请核对节点配置。',
      'Save unconfirmed. Check the configuration on the node.',
    ),
    _ => workNodeErrorLabel(context, error),
  };

  List<Widget> _instructionChoices(
    NodeResourceConfiguration config,
    NodeResourceSelection draft,
    bool editing,
  ) {
    if (draft.mainPackage.isEmpty) return const [];
    final options = config.instructionOptions(draft.mainPackage).toSet();
    final selected = draft.packageInstructions;
    final checkedPaths = selected.toSet();
    return [
      ExpansionTile(
        tilePadding: EdgeInsets.zero,
        title: Text(context.tr('主包指引', 'Package instructions')),
        subtitle: Text(
          context.tr('已选择 ${selected.length} 项', '${selected.length} selected'),
        ),
        children: [
          if (options.isEmpty && selected.isEmpty)
            ListTile(
              title: Text(
                context.tr(
                  '节点未报告可选的指引文件。',
                  'The node reported no instruction files.',
                ),
              ),
            ),
          for (final path in {...options, ...selected})
            CheckboxListTile(
              title: Text(path),
              subtitle: options.contains(path)
                  ? null
                  : Text(
                      context.tr('已保存，当前不可用', 'Saved, currently unavailable'),
                    ),
              value: checkedPaths.contains(path),
              onChanged: editing && options.contains(path)
                  ? (checked) => setState(
                      () => _draft = draft.edit(
                        packageInstructions: [
                          ...selected.where((item) => item != path),
                          if (checked == true) path,
                        ],
                      ),
                    )
                  : null,
            ),
        ],
      ),
    ];
  }

  List<Widget> _toolChoices(
    NodeResourceConfiguration config,
    NodeResourceSelection draft,
    bool editing,
  ) {
    final registered = config.registeredTools?.toSet();
    final selected = draft.toolNames;
    final checkedTools = selected.toSet();
    final saved = config.saved?.toolNames.toSet() ?? const <String>{};
    final options = {...?registered, ...saved, ...selected};
    final mode = draft.tools['mode'];
    return [
      Text(
        context.tr('工具权限', 'Tool access'),
        style: Theme.of(context).textTheme.titleMedium,
      ),
      Wrap(
        spacing: 8,
        children: [
          for (final (value, label) in [
            ('default', context.tr('节点默认', 'Node default')),
            ('only', context.tr('仅允许所选工具', 'Selected tools only')),
            ('none', context.tr('禁用所有工具', 'No tools')),
          ])
            ChoiceChip(
              label: Text(label),
              selected: mode == value,
              onSelected: editing && (value != 'only' || options.isNotEmpty)
                  ? (_) => setState(() => _draft = draft.edit(toolMode: value))
                  : null,
            ),
        ],
      ),
      if (registered == null)
        Text(
          _project
              ? context.tr(
                  '项目默认配置没有运行中的工具列表。',
                  'Project defaults have no live tool list.',
                )
              : context.tr(
                  '会话工具列表不可用。',
                  'The session tool list is unavailable.',
                ),
        ),
      if (mode == 'only') ...[
        if (selected.isEmpty)
          Text(
            context.tr(
              '请选择至少一个工具，或禁用所有工具。',
              'Select a tool or choose No tools.',
            ),
          ),
        for (final name in options)
          CheckboxListTile(
            contentPadding: EdgeInsets.zero,
            title: Text(name),
            subtitle: registered?.contains(name) == true
                ? null
                : Text(
                    context.tr(
                      '已保存的工具名称，尚未验证注册状态',
                      'Saved name, registration unverified',
                    ),
                  ),
            value: checkedTools.contains(name),
            onChanged:
                editing &&
                    (registered?.contains(name) == true || saved.contains(name))
                ? (checked) => setState(
                    () => _draft = draft.edit(
                      toolNames: [
                        ...selected.where((item) => item != name),
                        if (checked == true) name,
                      ],
                    ),
                  )
                : null,
          ),
      ],
    ];
  }

  @override
  Widget build(BuildContext context) {
    final config = _configuration, draft = _draft;
    final saved = config?.saved;
    final editing =
        !_saving &&
        !_loading &&
        !_stale &&
        !_conflict &&
        saved != null &&
        config != null &&
        !config.busySession &&
        !config.applying &&
        config.unconfirmed == null;
    final choices =
        config?.resources
            .where((r) => r.kind == _kind && r.available)
            .toList() ??
        [];
    final selected = draft?.selected(_kind) ?? [];
    final checkedRefs = selected.toSet();
    final missing = selected.where(
      (ref) => config?.isAvailable(_kind, ref) != true,
    );
    void choose(String ref) =>
        setState(() => _draft = draft!.choose(_kind, ref, saved!));
    return PopScope(
      canPop: !_saving,
      child: Scaffold(
        appBar: AppBar(
          title: Text(
            _project
                ? context.tr('项目默认资源', 'Project defaults')
                : context.tr('会话资源', 'Conversation resources'),
          ),
          actions: [
            IconButton(
              tooltip: context.tr('刷新', 'Reload'),
              onPressed: _loading || _saving ? null : () => _read(),
              icon: const Icon(Icons.refresh),
            ),
          ],
        ),
        body: SafeArea(
          child: ListView(
            padding: const EdgeInsets.all(16),
            children: [
              Text(
                _project
                    ? context.tr(
                        '仅用于此项目的新会话',
                        'Applies to new conversations in this project',
                      )
                    : context.tr('仅用于此会话', 'Applies to this conversation'),
                style: Theme.of(context).textTheme.titleMedium,
              ),
              SelectableText(widget.sessionId ?? widget.projectId),
              Text(
                context.tr(
                  '如需安装其他资源，请使用桌面端。',
                  'Use the desktop app to install additional resources.',
                ),
              ),

              if (_loading || _saving) const LinearProgressIndicator(),
              if (_error case final error?)
                Text(
                  _errorLabel(error),
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              if (config != null) ...[
                Text(
                  context.tr(
                    '配置修订 ${config.revision}',
                    'Configuration revision ${config.revision}',
                  ),
                ),
                if (_stale && draft != null)
                  Text(
                    context.tr(
                      '配置可能已过期。已保留草稿，刷新成功后才能保存。',
                      'Configuration may be stale. Draft retained. Reload successfully before saving.',
                    ),
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                if (!_stale && _conflict) ...[
                  Text(
                    context.tr(
                      '节点配置已更改。下方是修订 $_draftRevision 的草稿。保留草稿后保存会覆盖节点上的最新选择。',
                      'The node changed. Saving the draft below from revision $_draftRevision will replace the latest selection.',
                    ),
                  ),
                  Wrap(
                    children: [
                      TextButton(
                        onPressed: _loading || _saving
                            ? null
                            : () => setState(
                                () => _draftRevision = config.revision,
                              ),
                        child: Text(context.tr('保留草稿', 'Keep draft')),
                      ),
                      TextButton(
                        onPressed: _loading || _saving
                            ? null
                            : () => setState(() => _setDraft(saved)),
                        child: Text(
                          context.tr(
                            '放弃草稿并加载最新配置',
                            'Discard draft and load latest',
                          ),
                        ),
                      ),
                    ],
                  ),
                ],
                if (config.diagnostic case final message?
                    when message.isNotEmpty)
                  Text(message),
                if (config.readiness case final readiness?
                    when !config.applying)
                  Text(switch (readiness) {
                    'verified' => context.tr(
                      '节点已验证当前运行资源。',
                      'The node verified the active resources.',
                    ),
                    'legacy' => context.tr(
                      '此会话尚无已保存的资源配置。',
                      'This conversation has no saved resource configuration.',
                    ),
                    'closed' => context.tr(
                      '会话已关闭，显示已保存的配置。',
                      'The conversation is closed. Showing its saved configuration.',
                    ),
                    'blocked' => context.tr(
                      '节点已阻止上次资源变更。请检查选择，或在桌面端恢复。',
                      'The node blocked the last change. Review the selection or recover it on desktop.',
                    ),
                    'unknown' => context.tr(
                      '节点尚未确认实际运行的资源。',
                      'The node could not verify the active resources.',
                    ),
                    _ => '',
                  }),
                if (config.busySession)
                  Text(
                    context.tr(
                      '会话空闲后可以保存。',
                      'Wait until the conversation is idle to save.',
                    ),
                  ),
                if (config.applying)
                  Text(
                    context.tr(
                      '节点正在应用配置。请刷新查看结果。',
                      'The node is applying resources. Reload to check progress.',
                    ),
                  ),
                if (saved == null)
                  Text(
                    context.tr(
                      '无法读取已保存的附加指引，请刷新。',
                      'Reload to read the saved supplementary instructions.',
                    ),
                  ),
                if (!_stale && config.unconfirmed != null)
                  Text(
                    context.tr(
                      '上次保存结果待确认。可刷新或重试同一请求。',
                      'The previous save is unconfirmed. Reload or retry the same request.',
                    ),
                  ),
                const SizedBox(height: 12),
                Wrap(
                  spacing: 8,
                  children: [
                    for (final kind in ResourceKind.values)
                      ChoiceChip(
                        label: Text(_kindLabel(kind)),
                        selected: kind == _kind,
                        onSelected: (_) => setState(() => _kind = kind),
                      ),
                  ],
                ),
                for (final choice in choices)
                  CheckboxListTile(
                    contentPadding: EdgeInsets.zero,
                    title: Text(choice.name),
                    subtitle: Text(
                      [
                        choice.scope == 'project'
                            ? context.tr('项目', 'Project')
                            : context.tr('全局', 'Global'),
                        if (choice.version case final v? when v.isNotEmpty) v,
                      ].join(' · '),
                    ),
                    value: checkedRefs.contains(choice.reference),
                    onChanged: editing ? (_) => choose(choice.reference) : null,
                  ),
                for (final ref in missing)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    title: Text(
                      context.tr('已保存的资源不可用', 'Saved resource unavailable'),
                    ),
                    subtitle: Text(ref),
                    trailing: _kind == ResourceKind.package
                        ? null
                        : IconButton(
                            tooltip: context.tr('移除', 'Remove'),
                            onPressed: editing ? () => choose(ref) : null,
                            icon: const Icon(Icons.remove_circle_outline),
                          ),
                  ),
                if (choices.isEmpty && missing.isEmpty)
                  Text(context.tr('没有可选资源。', 'No available resources.')),
                if (draft != null) ...[
                  const Divider(),
                  ..._instructionChoices(config, draft, editing),
                  TextField(
                    controller: _instructions,
                    enabled: editing,
                    minLines: 2,
                    maxLines: 6,
                    decoration: InputDecoration(
                      labelText: context.tr(
                        '附加指引',
                        'Supplementary instructions',
                      ),
                      errorText: draft.instructionsTooLong
                          ? context.tr(
                              '指引超过 64 KiB（UTF-8）。',
                              'Instructions exceed 64 KiB in UTF-8.',
                            )
                          : null,
                    ),
                    onChanged: (text) => setState(
                      () =>
                          _draft = draft.edit(supplementaryInstructions: text),
                    ),
                  ),
                  const SizedBox(height: 12),
                  ..._toolChoices(config, draft, editing),
                  if (saved != null &&
                      saved.mainPackage != draft.mainPackage &&
                      saved.packageInstructions.isNotEmpty)
                    Text(
                      context.tr(
                        '更换主包会清除原主包的指引。',
                        'Changing the package clears its saved package instructions.',
                      ),
                    ),
                  if (_project && !draft.sameAs(NodeResourceSelection.empty))
                    Align(
                      alignment: AlignmentDirectional.centerStart,
                      child: TextButton(
                        onPressed: editing
                            ? () => setState(
                                () => _setDraft(NodeResourceSelection.empty),
                              )
                            : null,
                        child: Text(
                          context.tr('清除项目默认配置', 'Clear project defaults'),
                        ),
                      ),
                    ),
                ],
              ],
            ],
          ),
        ),
        bottomNavigationBar: SafeArea(
          child: Padding(
            padding: const EdgeInsets.all(12),
            child: Row(
              mainAxisAlignment: MainAxisAlignment.end,
              children: [
                TextButton(
                  onPressed: _saving ? null : () => Navigator.of(context).pop(),
                  child: Text(context.tr('取消', 'Cancel')),
                ),
                const SizedBox(width: 8),
                Flexible(
                  child: FilledButton(
                    onPressed: _canSave ? _save : null,
                    child: Text(
                      config?.unconfirmed != null
                          ? context.tr('重试保存', 'Retry save')
                          : _project
                          ? context.tr('保存为项目默认', 'Save defaults')
                          : context.tr('应用到此会话', 'Apply to conversation'),
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
