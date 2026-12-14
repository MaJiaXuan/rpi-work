// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import '../node/work_node.dart';
import '../work_language.dart';

String agentLabel(String id) => switch (id) {
  'rpi' => 'RPI',
  'claude' => 'Claude',
  'codex' => 'Codex',
  'opencode' => 'OpenCode',
  'pi' => 'Pi',
  _ => id,
};

class AgentIcon extends StatelessWidget {
  const AgentIcon(this.id, {super.key, this.size = 20});
  final String id;
  final double size;
  @override
  Widget build(BuildContext context) {
    final color = Theme.of(context).colorScheme.onSurface;
    return Semantics(
      label: agentLabel(id),
      image: true,
      child: SizedBox.square(
        dimension: size,
        child: switch (id) {
          'rpi' => Image.asset('assets/rpi.png', excludeFromSemantics: true),
          'claude' ||
          'codex' ||
          'pi' ||
          'opencode' => CustomPaint(painter: _AgentMark(id, color)),
          _ => Icon(LucideIcons300.terminal, size: size, color: color),
        },
      ),
    );
  }
}

class _AgentMark extends CustomPainter {
  const _AgentMark(this.id, this.color);
  final String id;
  final Color color;
  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 24);
    final pen = Paint()
      ..color = color
      ..strokeCap = StrokeCap.round
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2;
    switch (id) {
      case 'pi':
        // assets/branding/pi.svg uses a 4×4 grid, at 16/20 of the desktop slot.
        canvas.translate(2.4, 2.4);
        canvas.scale(4.8);
        pen.style = PaintingStyle.fill;
        canvas.drawPath(
          Path()
            ..moveTo(0, 0)
            ..lineTo(3, 0)
            ..lineTo(3, 2)
            ..lineTo(2, 2)
            ..lineTo(2, 1)
            ..lineTo(0, 1)
            ..close(),
          pen..color = const Color(0xfff09082),
        );
        canvas.drawPath(
          Path()
            ..moveTo(0, 1)
            ..lineTo(1, 1)
            ..lineTo(1, 2)
            ..lineTo(2, 2)
            ..lineTo(2, 3)
            ..lineTo(1, 3)
            ..lineTo(1, 4)
            ..lineTo(0, 4)
            ..close(),
          pen..color = const Color(0xff4d9abf),
        );
        canvas.drawRect(
          const Rect.fromLTWH(3, 2, 1, 2),
          pen..color = const Color(0xfff1be58),
        );
      case 'opencode':
        canvas.drawRect(
          const Rect.fromLTWH(5, 4, 14, 16),
          pen..strokeWidth = 4,
        );
        canvas.drawRect(
          const Rect.fromLTWH(7, 12, 10, 6),
          pen
            ..style = PaintingStyle.fill
            ..color = color.withValues(alpha: .4),
        );
      case 'claude':
        canvas.translate(12, 12);
        pen.color = const Color(0xffd97757);
        for (var i = 0; i < 14; i++) {
          canvas.drawLine(Offset.zero, Offset(i.isEven ? 10.5 : 8.5, 0), pen);
          canvas.rotate(6.283185307 / 14);
        }
      case 'codex':
        canvas.translate(12, 12);
        pen
          ..strokeWidth = 1.55
          ..strokeJoin = StrokeJoin.round;
        final lobe = Path()
          ..moveTo(-3.6, 2.1)
          ..lineTo(-3.6, -5.4)
          ..cubicTo(-3.6, -11.9, 5, -12.9, 7.5, -7.4)
          ..lineTo(8.1, -5.9);
        for (var i = 0; i < 6; i++) {
          canvas.drawPath(lobe, pen);
          canvas.rotate(6.283185307 / 6);
        }
    }
  }

  @override
  bool shouldRepaint(_AgentMark old) => id != old.id || color != old.color;
}

class PickerEntry {
  const PickerEntry(
    this.id,
    this.label,
    this.selected,
    this.select, {
    this.provider = '',
  });
  final String id;
  final String label;
  final String provider;
  final bool selected;
  final VoidCallback? select;
}

class AgentModelPicker extends StatefulWidget {
  const AgentModelPicker({
    super.key,
    required this.node,
    required this.title,
    required this.models,
    required this.levels,
    this.backend = 'rpi',
    this.loading = false,
    this.notice,
    this.action,
    this.refresh,
    this.startAgent,
    this.authorizationLost,
  });
  final WorkNode node;
  final String title, backend;
  final List<PickerEntry> models, levels;
  final bool loading;
  final String? notice;
  final Widget? action;
  final VoidCallback? refresh, authorizationLost;
  final ValueChanged<String>? startAgent;
  @override
  State<AgentModelPicker> createState() => _AgentModelPickerState();
}

class _AgentModelPickerState extends State<AgentModelPicker> {
  final _search = TextEditingController();
  final _scroll = ScrollController();
  late String _tab = widget.backend;
  List<AgentBackend> _agents = const [AgentBackend.rpi];
  String _query = '';
  final _searchText = <(PickerEntry, String)?>[];
  bool _failed = false;
  int? _preview;

  @override
  void initState() {
    super.initState();
    _loadAgents();
  }

  @override
  void dispose() {
    _search.dispose();
    _scroll.dispose();
    super.dispose();
  }

  Future<void> _loadAgents() async {
    try {
      final entries = await widget.node.agentBackends();
      if (!mounted) return;
      final agents = {'rpi': AgentBackend.rpi};
      for (final agent in entries) {
        if (agent.id.trim().isNotEmpty) {
          agents.putIfAbsent(agent.id, () => agent);
        }
      }
      setState(() {
        _agents = agents.values.toList();
        if (!agents.containsKey(_tab)) _tab = widget.backend;
        _failed = false;
      });
    } on NodeException catch (error) {
      if (!mounted) return;
      if (error.authorizationLost && widget.authorizationLost != null) {
        widget.authorizationLost!();
      } else {
        setState(() => _failed = true);
      }
    }
  }

  void _filter(String value) {
    if (_scroll.hasClients) _scroll.jumpTo(0);
    setState(() => _query = value.trim().toLowerCase());
  }

  void _browse(String id) {
    FocusScope.of(context).unfocus();
    _search.clear();
    _tab = id;
    _preview = null;
    _filter('');
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final agents = [
      ..._agents,
      if (!_agents.any((e) => e.id == widget.backend))
        AgentBackend(widget.backend, agentLabel(widget.backend), true),
    ];
    final tab = _query.isEmpty ? _tab : widget.backend;
    final active = tab == widget.backend;
    return LayoutBuilder(
      builder: (context, constraints) {
        final compact = constraints.maxHeight < 330;
        final showLevel =
            active &&
            widget.levels.isNotEmpty &&
            constraints.maxHeight >= 205 &&
            !(_query.isNotEmpty && compact);
        final close = IconButton(
          tooltip: context.tr('关闭', 'Close'),
          icon: const Icon(LucideIcons300.x, size: 19),
          onPressed: () => Navigator.pop(context),
        );
        return Column(
          children: [
            if (!compact)
              Padding(
                padding: const EdgeInsetsDirectional.only(start: 16, end: 4),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                        widget.title,
                        style: Theme.of(context).textTheme.titleMedium,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                    ?widget.action,
                    if (widget.refresh != null || _failed)
                      IconButton(
                        tooltip: context.tr('刷新', 'Refresh'),
                        icon: const Icon(LucideIcons300.refreshCw, size: 17),
                        onPressed: widget.loading
                            ? null
                            : () {
                                _loadAgents();
                                widget.refresh?.call();
                              },
                      ),
                    close,
                  ],
                ),
              ),
            Padding(
              padding: EdgeInsetsDirectional.only(
                start: 12,
                end: compact ? 4 : 12,
              ),
              child: Row(
                children: [
                  Icon(
                    LucideIcons300.search,
                    size: 17,
                    color: colors.onSurfaceVariant,
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: TextField(
                      key: const ValueKey('agent-model-search'),
                      controller: _search,
                      onChanged: _filter,
                      style: Theme.of(context).textTheme.bodyMedium,
                      textInputAction: TextInputAction.search,
                      decoration: InputDecoration(
                        border: InputBorder.none,
                        enabledBorder: InputBorder.none,
                        focusedBorder: InputBorder.none,
                        filled: false,
                        contentPadding: EdgeInsets.zero,
                        hintText: context.tr(
                          '搜索模型、供应商或智能体…',
                          'Search models, providers or Agents…',
                        ),
                        hintMaxLines: 1,
                      ),
                    ),
                  ),
                  if (_search.text.isNotEmpty)
                    IconButton(
                      tooltip: context.tr('清空搜索', 'Clear search'),
                      icon: const Icon(LucideIcons300.circleX, size: 17),
                      onPressed: () {
                        _search.clear();
                        _filter('');
                      },
                    ),
                  if (compact) close,
                ],
              ),
            ),
            if (widget.loading)
              const LinearProgressIndicator(minHeight: 2)
            else
              const Divider(height: 1),
            Expanded(
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  SizedBox(
                    width: 56,
                    child: ListView(
                      padding: const EdgeInsets.symmetric(
                        vertical: 4,
                        horizontal: 4,
                      ),
                      children: [
                        for (final a in agents)
                          Padding(
                            padding: const EdgeInsets.symmetric(vertical: 1),
                            child: IconButton(
                              key: ValueKey('agent-tab-${a.id}'),
                              tooltip: a.name,
                              isSelected: tab == a.id,
                              style: IconButton.styleFrom(
                                minimumSize: const Size.square(48),
                                shape: RoundedRectangleBorder(
                                  borderRadius: BorderRadius.circular(12),
                                ),
                                backgroundColor: tab == a.id
                                    ? colors.surfaceContainerHighest
                                    : null,
                              ),
                              onPressed: () => _browse(a.id),
                              icon: Opacity(
                                opacity: a.available ? 1 : .5,
                                child: AgentIcon(a.id, size: 23),
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                  const VerticalDivider(width: 1),
                  Expanded(
                    child: active
                        ? _results(agents)
                        : _connect(agents.firstWhere((a) => a.id == tab)),
                  ),
                ],
              ),
            ),
            if (showLevel) _slider(compact),
          ],
        );
      },
    );
  }

  Widget _connect(AgentBackend agent) {
    final ready =
        agent.available && widget.startAgent != null && !widget.loading;
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(12),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(agent.name, style: Theme.of(context).textTheme.titleMedium),
            const SizedBox(height: 6),
            Text(
              agent.available
                  ? context.tr(
                      '新建对话后选择模型。草稿不会自动发送。',
                      'Choose a model in a new chat. Your draft will not be sent.',
                    )
                  : context.tr(
                      '请先在节点上配置此智能体。',
                      'Set up this Agent on the node first.',
                    ),
              textAlign: TextAlign.center,
            ),
            if (agent.available)
              Padding(
                padding: const EdgeInsets.only(top: 12),
                child: FilledButton(
                  key: const ValueKey('new-agent-session'),
                  onPressed: ready ? () => widget.startAgent!(agent.id) : null,
                  child: Text(
                    context.tr(
                      '用 ${agent.name} 新建对话',
                      'New chat with ${agent.name}',
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }

  List<PickerEntry> _matchingModels(List<PickerEntry> models, String query) {
    if (query.isEmpty) return models;
    final terms = query.split(RegExp(r'\s+'));
    final matches = <PickerEntry>[];
    // Index labels only while searching. Compare each immutable entry so
    // model refreshes also replace callbacks and selection state.
    _searchText.length = models.length;
    for (var i = 0; i < models.length; i++) {
      final m = models[i];
      var entry = _searchText[i];
      if (entry == null || !identical(entry.$1, m)) {
        entry = (m, '${m.id} ${m.label} ${m.provider}'.toLowerCase());
        _searchText[i] = entry;
      }
      if (terms.every(entry.$2.contains)) matches.add(m);
    }
    return matches;
  }

  Widget _results(List<AgentBackend> agents) {
    final colors = Theme.of(context).colorScheme;
    final matches =
        _query.isEmpty
              ? <AgentBackend>[]
              : agents
                    .where(
                      (agent) => '${agent.id} ${agent.name}'
                          .toLowerCase()
                          .contains(_query),
                    )
                    .toList()
          ..sort(
            (a, b) => (a.id.toLowerCase() == _query ? 0 : 1).compareTo(
              b.id.toLowerCase() == _query ? 0 : 1,
            ),
          );
    final models = _matchingModels(widget.models, _query);
    final notices = [
      if (widget.notice != null) widget.notice!,
      if (_failed)
        context.tr(
          '无法读取智能体列表，请刷新。',
          'Could not list Agents. Refresh to retry.',
        ),
      if (!widget.loading && matches.isEmpty && models.isEmpty)
        _query.isEmpty
            ? context.tr('当前没有可选模型。', 'No selectable models.')
            : context.tr('没有匹配的模型或智能体。', 'No matching models or Agents.'),
    ];
    return ListView.builder(
      controller: _scroll,
      keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
      padding: EdgeInsets.zero,
      itemCount: notices.length + matches.length + models.length,
      itemBuilder: (context, index) {
        if (index < notices.length) {
          return Padding(
            padding: const EdgeInsets.all(12),
            child: Text(
              notices[index],
              style: Theme.of(context).textTheme.bodySmall,
            ),
          );
        }
        index -= notices.length;
        if (index < matches.length) {
          final agent = matches[index];
          return ListTile(
            leading: AgentIcon(agent.id),
            title: Text(agent.name),
            trailing: const Icon(LucideIcons300.chevronRight, size: 16),
            onTap: () => _browse(agent.id),
          );
        }
        final i = index - matches.length;
        final m = models[i];
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (m.provider.isNotEmpty &&
                (i == 0 || models[i - 1].provider != m.provider))
              Padding(
                padding: const EdgeInsetsDirectional.fromSTEB(14, 9, 10, 2),
                child: Text(
                  m.provider,
                  style: Theme.of(context).textTheme.labelSmall
                      ?.copyWith(color: colors.onSurfaceVariant),
                ),
              ),
            Tooltip(
              message: m.provider.isEmpty ? m.id : '${m.provider} · ${m.id}',
              child: ListTile(
                key: ValueKey(('model', m.provider, m.id)),
                minTileHeight: 48,
                contentPadding: const EdgeInsets.symmetric(horizontal: 14),
                title: Text(
                  m.label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: Theme.of(context).textTheme.bodyMedium,
                ),
                enabled: m.select != null,
                selected: m.selected,
                trailing: m.selected
                    ? const Icon(LucideIcons300.check, size: 17)
                    : null,
                onTap: m.select,
              ),
            ),
          ],
        );
      },
    );
  }

  Widget _slider(bool compact) {
    final levels = widget.levels;
    final current = levels.indexWhere((e) => e.selected);
    final selected = (_preview ?? current).clamp(-1, levels.length - 1);
    final colors = Theme.of(context).colorScheme;
    final title = selected < 0
        ? context.tr('思考', 'Thinking')
        : levels[selected].label;
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        const Divider(height: 1),
        Padding(
          padding: const EdgeInsetsDirectional.only(start: 16, end: 8),
          child: Row(
            children: [
              SizedBox(
                width: 64,
                child: Text(
                  title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: Theme.of(context).textTheme.labelLarge,
                ),
              ),
              if (levels.length > 1)
                Expanded(
                  child: SliderTheme(
                    data: SliderTheme.of(context).copyWith(
                      trackHeight: 8,
                      activeTrackColor: colors.onSurface,
                      inactiveTrackColor: colors.surfaceContainerHighest,
                      thumbColor: colors.onSurface,
                      overlayShape: const RoundSliderOverlayShape(
                        overlayRadius: 19,
                      ),
                    ),
                    child: Slider(
                      key: const ValueKey('thinking-slider'),
                      min: 0,
                      max: (levels.length - 1).toDouble(),
                      divisions: levels.length - 1,
                      value: selected < 0 ? 0 : selected.toDouble(),
                      semanticFormatterCallback: (v) => levels[v.round()].label,
                      onChanged: levels.first.select == null
                          ? null
                          : (value) => setState(() => _preview = value.round()),
                      onChangeEnd: (value) {
                        setState(() => _preview = null);
                        levels[value.round()].select?.call();
                      },
                    ),
                  ),
                ),
            ],
          ),
        ),
        if (!compact && levels.length > 1)
          SizedBox(
            height: 44,
            child: ListView(
              scrollDirection: Axis.horizontal,
              padding: const EdgeInsets.symmetric(horizontal: 8),
              children: [
                for (final e in levels)
                  TextButton(
                    onPressed: e.select,
                    style: TextButton.styleFrom(
                      minimumSize: const Size(48, 44),
                      foregroundColor: e.selected
                          ? colors.onSurface
                          : colors.onSurfaceVariant,
                    ),
                    child: Text(e.label),
                  ),
              ],
            ),
          ),
      ],
    );
  }
}
