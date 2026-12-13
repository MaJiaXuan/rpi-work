// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import 'conversation/attachment_tile.dart';
import 'conversation/draft_attachment.dart';
import 'conversation/runtime_panel.dart';
import 'node/work_node.dart';
import 'runtime_defaults.dart';
import 'work_controls.dart';
import 'work_language.dart';
import 'work_preferences.dart';
import 'work_theme.dart' show workComposerRadius;

/// Handles physical keys on the focused editor. Software keyboards continue to
/// update the multiline TextField through the text input connection.
class WorkComposerKeyboard extends StatelessWidget {
  const WorkComposerKeyboard({
    super.key,
    required this.controller,
    required this.onSend,
    required this.child,
    this.onFocusChange,
  });

  final TextEditingController controller;
  final VoidCallback? onSend;
  final ValueChanged<bool>? onFocusChange;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final enabled = WorkPreferences.of(context).enterToSend;
    return Focus(
      canRequestFocus: false,
      onFocusChange: onFocusChange,
      onKeyEvent: (_, event) {
        if (!enabled ||
            (event.logicalKey != LogicalKeyboardKey.enter &&
                event.logicalKey != LogicalKeyboardKey.numpadEnter)) {
          return KeyEventResult.ignored;
        }
        final keys = HardwareKeyboard.instance;
        if (keys.isAltPressed || keys.isControlPressed || keys.isMetaPressed) {
          return KeyEventResult.ignored;
        }
        final value = controller.value;
        if (value.isComposingRangeValid && !value.composing.isCollapsed) {
          return KeyEventResult.skipRemainingHandlers;
        }
        if (keys.isShiftPressed) return KeyEventResult.skipRemainingHandlers;
        if (event is KeyDownEvent) onSend?.call();
        return KeyEventResult.handled;
      },
      child: child,
    );
  }
}

class WorkspaceWelcome extends StatelessWidget {
  const WorkspaceWelcome({
    super.key,
    required this.draft,
    required this.focus,
    required this.keyboardOpen,
    required this.online,
    required this.busy,
    required this.onInput,
    required this.onAttach,
    required this.onRemove,
    required this.files,
    required this.onConfigure,
    this.options,
    this.selection = const RuntimeDefaults(),
    required this.onSend,
  });

  final TextEditingController draft;
  final FocusNode focus;
  final bool keyboardOpen;
  final bool online;
  final bool busy;
  final VoidCallback onInput;
  final VoidCallback onAttach;
  final ValueChanged<DraftAttachment> onRemove;
  final List<DraftAttachment> files;
  final ValueChanged<RuntimePicker> onConfigure;
  final Future<WelcomeOptions>? options;
  final RuntimeDefaults selection;
  final VoidCallback onSend;

  void _addSuggestion(String prompt) {
    final current = draft.text;
    final text = current.trim().isEmpty ? prompt : '$current\n\n$prompt';
    draft.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
    onInput();
  }

  Widget _shortcuts(BuildContext context) {
    final theme = Theme.of(context);
    final suggestions = [
      (
        LucideIcons300.folder,
        context.tr('了解项目', 'Explore project'),
        context.tr(
          '梳理项目结构，列出主要入口和模块边界。',
          'Explore the project structure and list the main entry points and module boundaries.',
        ),
      ),
      (
        LucideIcons300.gitPullRequest,
        context.tr('审阅变更', 'Review changes'),
        context.tr(
          '审阅当前工作区变更，指出可能的回归。',
          'Review the current workspace changes and identify possible regressions.',
        ),
      ),
      (
        LucideIcons300.listChecks,
        context.tr('检查测试', 'Check tests'),
        context.tr(
          '找出当前功能缺少的测试覆盖。',
          'Identify gaps in test coverage for the current functionality.',
        ),
      ),
    ];
    return Wrap(
      alignment: WrapAlignment.center,
      spacing: 6,
      children: [
        for (final (icon, label, prompt) in suggestions)
          OutlinedButton.icon(
            style: OutlinedButton.styleFrom(
              foregroundColor: theme.colorScheme.onSurface,
              backgroundColor: theme.colorScheme.surface,
              side: BorderSide(color: theme.colorScheme.outlineVariant),
              shape: const StadiumBorder(),
              minimumSize: const Size(44, 36),
              tapTargetSize: MaterialTapTargetSize.padded,
              padding: const EdgeInsets.symmetric(horizontal: 10),
            ),
            onPressed: busy ? null : () => _addSuggestion(prompt),
            icon: Icon(icon, size: 17),
            label: Text(label),
          ),
      ],
    );
  }

  Widget _composer(BuildContext context, {required bool compact}) {
    final theme = Theme.of(context);
    return ListenableBuilder(
      listenable: Listenable.merge([draft, focus]),
      builder: (context, _) {
        final focused = online && focus.hasFocus;
        final ready =
            online &&
            !busy &&
            (draft.text.trim().isNotEmpty || files.isNotEmpty);
        final send = WorkComposerAction(
          tooltip: context.tr('发送消息', 'Send message'),
          onPressed: busy ? null : onSend,
          primary: ready,
          icon: LucideIcons300.arrowUp,
        );
        return Material(
          color: theme.colorScheme.surface,
          elevation: 2,
          shadowColor: Colors.black26,
          shape: focused || files.isNotEmpty
              ? RoundedRectangleBorder(
                  borderRadius: workComposerRadius,
                  side: BorderSide(color: theme.colorScheme.onSurfaceVariant),
                )
              : StadiumBorder(
                  side: BorderSide(color: theme.colorScheme.outlineVariant),
                ),
          child: Padding(
            padding: const EdgeInsetsDirectional.fromSTEB(4, 3, 6, 3),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (files.isNotEmpty)
                  SingleChildScrollView(
                    scrollDirection: Axis.horizontal,
                    child: Row(
                      children: [
                        for (final file in files)
                          AttachmentTile(
                            file: file,
                            onRemove: busy ? null : () => onRemove(file),
                          ),
                      ],
                    ),
                  ),
                Row(
                  children: [
                    TextFieldTapRegion(
                      child: IconButton(
                        tooltip: context.tr('添加附件', 'Add attachment'),
                        icon: const Icon(LucideIcons300.paperclip, size: 19),
                        onPressed: busy ? null : onAttach,
                      ),
                    ),
                    Expanded(
                      child: WorkComposerKeyboard(
                        controller: draft,
                        onSend: ready ? onSend : null,
                        child: TextField(
                          key: const ValueKey('welcome-composer'),
                          controller: draft,
                          focusNode: focus,
                          canRequestFocus: online,
                          readOnly: !online,
                          minLines: 1,
                          maxLines: compact ? 2 : 4,
                          textInputAction: TextInputAction.newline,
                          keyboardType: TextInputType.multiline,
                          style: theme.textTheme.bodyLarge,
                          contextMenuBuilder: workEditableMenu,
                          onTap: online || busy ? null : onInput,
                          onTapOutside: (_) => focus.unfocus(),
                          decoration: InputDecoration(
                            isCollapsed: true,
                            contentPadding: const EdgeInsets.symmetric(
                              vertical: 8,
                            ),
                            border: InputBorder.none,
                            enabledBorder: InputBorder.none,
                            focusedBorder: InputBorder.none,
                            hintText: context.tr('输入消息', 'Enter a message'),
                            filled: false,
                          ),
                        ),
                      ),
                    ),
                    if (!focused) send,
                  ],
                ),
                if (focused)
                  TextFieldTapRegion(
                    child: FutureBuilder(
                      future: options,
                      builder: (context, snapshot) {
                        final info = snapshot.data;
                        final current =
                            info?.defaults.overlay(selection) ?? selection;
                        final level = current.thinking;
                        return Row(
                          children: [
                            Expanded(
                              child: Align(
                                alignment: AlignmentDirectional.centerStart,
                                child: RuntimeComposerButton(
                                  picker: RuntimePicker.model,
                                  label:
                                      info?.modelLabel(current.model) ??
                                      current.model?.$2,
                                  onPressed: busy
                                      ? null
                                      : () => onConfigure(RuntimePicker.model),
                                ),
                              ),
                            ),
                            ConstrainedBox(
                              constraints: const BoxConstraints(maxWidth: 92),
                              child: RuntimeComposerButton(
                                picker: RuntimePicker.thinking,
                                label: level == null
                                    ? null
                                    : runtimeThinkingLabel(
                                        level,
                                        context: context,
                                      ),
                                onPressed: busy
                                    ? null
                                    : () => onConfigure(RuntimePicker.thinking),
                              ),
                            ),
                            send,
                          ],
                        );
                      },
                    ),
                  ),
              ],
            ),
          ),
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        final compact = keyboardOpen || constraints.maxHeight < 300;
        final bottom = compact ? 6.0 : 14.0;
        return Center(
          child: ConstrainedBox(
            constraints: BoxConstraints(
              maxWidth: WorkPreferences.of(context).messageWidth,
            ),
            child: Padding(
              padding: EdgeInsets.fromLTRB(16, 0, 16, bottom),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (!compact)
                    Expanded(
                      child: Align(
                        alignment: const Alignment(0, -0.25),
                        child: SingleChildScrollView(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 8,
                            vertical: 12,
                          ),
                          child: Column(
                            children: [
                              Image.asset(
                                'assets/rpi-gear.png',
                                width: 48,
                                height: 48,
                                color: theme.colorScheme.onSurface,
                                excludeFromSemantics: true,
                              ),
                              const SizedBox(height: 12),
                              Text(
                                context.tr(
                                  '今天想做点什么？',
                                  'What would you like to do today?',
                                ),
                                textAlign: TextAlign.center,
                                style: theme.textTheme.headlineSmall?.copyWith(
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                              const SizedBox(height: 16),
                              _shortcuts(context),
                            ],
                          ),
                        ),
                      ),
                    ),
                  if (compact) const Spacer(),
                  ConstrainedBox(
                    constraints: BoxConstraints(
                      maxHeight: (constraints.maxHeight - bottom).clamp(
                        0.0,
                        double.infinity,
                      ),
                    ),
                    child: SingleChildScrollView(
                      child: _composer(context, compact: compact),
                    ),
                  ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

Future<RuntimeDefaults?> showWelcomePicker(
  BuildContext context, {
  required WorkNode node,
  required Future<WelcomeOptions> options,
  required RuntimeDefaults selection,
  required RuntimePicker picker,
}) {
  final isModel = picker == RuntimePicker.model;
  final pending = isModel
      ? selection.model != null
      : selection.thinking != null;
  late final choices = options.then((info) async {
    final current = info.defaults.overlay(selection);
    final list = await RuntimeDefaults.available(
      node,
      picker,
      catalog: info.catalog,
      model: current.model,
    );
    return (current, list);
  });
  return showRuntimePickerSheet<RuntimeDefaults>(
    context,
    picker,
    Builder(
      builder: (context) {
        void select(RuntimeDefaults value) => Navigator.pop(context, value);
        return Column(
          children: [
            Padding(
              padding: const EdgeInsetsDirectional.only(start: 16, end: 4),
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      picker.titleFor(context),
                      style: Theme.of(context).textTheme.titleMedium,
                    ),
                  ),
                  if (pending)
                    TextButton(
                      onPressed: () => select(
                        isModel
                            ? const RuntimeDefaults()
                            : RuntimeDefaults(model: selection.model),
                      ),
                      child: Text(context.tr('恢复默认', 'Reset')),
                    ),
                  IconButton(
                    tooltip: context.tr('关闭', 'Close'),
                    icon: const Icon(Icons.close),
                    onPressed: () => Navigator.pop(context),
                  ),
                ],
              ),
            ),
            if (MediaQuery.viewInsetsOf(context).bottom == 0)
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 16),
                child: Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: Text(
                    context.tr(
                      '首次发送时，所选配置将成为节点默认值。',
                      'Your selection becomes the node default on first send.',
                    ),
                    style: Theme.of(context).textTheme.bodySmall?.copyWith(
                      color: Theme.of(context).colorScheme.onSurfaceVariant,
                    ),
                  ),
                ),
              ),
            Expanded(
              child: FutureBuilder(
                future: choices,
                builder: (context, snapshot) {
                  if (snapshot.hasError) {
                    return Center(
                      child: Text(
                        context.tr(
                          '无法读取节点选项，请稍后重试。',
                          'Could not load node options. Try again later.',
                        ),
                      ),
                    );
                  }
                  final data = snapshot.data;
                  if (data == null) {
                    return const Center(child: CircularProgressIndicator());
                  }
                  final (current, list) = data;
                  if (list.isEmpty) {
                    return Center(
                      child: Padding(
                        padding: const EdgeInsets.all(16),
                        child: Text(
                          isModel
                              ? context.tr(
                                  '节点未提供模型列表，可直接使用默认模型发送。',
                                  'No models reported. You can send with the default model.',
                                )
                              : context.tr(
                                  '节点未提供此模型的思考等级，可在会话中查看。',
                                  'No thinking levels reported for this model. Check in the conversation.',
                                ),
                        ),
                      ),
                    );
                  }
                  if (isModel) {
                    return RuntimeChoices<RuntimeModel>(
                      options: list
                          .whereType<ModelChoice>()
                          .map((c) => c.model)
                          .toList(),
                      label: (_, m) => m.name,
                      detail: (m) => m.name == m.id ? null : m.id,
                      groupBy: (m) => m.provider,
                      searchTerms: (m) => m.id,
                      selected: (m) => current.model == (m.provider, m.id),
                      choose: (m) =>
                          select(RuntimeDefaults(model: (m.provider, m.id))),
                    );
                  }
                  return RuntimeChoices<String>(
                    options: list
                        .whereType<ThinkingChoice>()
                        .map((c) => c.level)
                        .toList(),
                    label: (context, level) =>
                        runtimeThinkingLabel(level, context: context),
                    selected: (level) => current.thinking == level,
                    choose: (level) => select(
                      RuntimeDefaults(model: selection.model, thinking: level),
                    ),
                  );
                },
              ),
            ),
          ],
        );
      },
    ),
  );
}
