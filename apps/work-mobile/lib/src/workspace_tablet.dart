part of 'workspace.dart';

extension _TabletWorkspace on _WorkspaceScreenState {
  bool get _wide => widget.welcomeDraft != null && workUsesWideLayout(context);
  bool get _hasRoomForFiles =>
      _wide &&
      MediaQuery.sizeOf(context).width -
              MediaQuery.paddingOf(context).horizontal >=
          1000;
  bool get _showSidebar =>
      _wide && !WorkPreferences.of(context).sidebarCollapsed;

  void _toggleSidebar() {
    if (!_wide) {
      final state = _workspaceKey.currentState;
      if (state != null) {
        if (state.isDrawerOpen) {
          state.closeDrawer();
        } else {
          state.openDrawer();
        }
      }
      return;
    }
    final update = WorkPreferencesScope.maybeOf(context)?.update;
    if (update != null) {
      unawaited(
        update((p) => p.copyWith(sidebarCollapsed: !p.sidebarCollapsed)),
      );
    }
  }

  void _addReference(WorkNode node, SessionSummary target, String path) {
    if (!mounted ||
        widget.node != node ||
        _selected?.id != target.id ||
        _selected?.projectId != target.projectId) {
      return;
    }
    final submission = _submissions[(target.projectId, target.id)];
    if (submission == null || submission.sending) return;
    final prefix = submission.draft.trim().isEmpty
        ? ''
        : '${submission.draft}\n';
    submission.changeDraft('$prefix$path\n');
  }

  String? _projectPath(String id) {
    for (final project in _catalog?.projects ?? const <WorkProject>[]) {
      if (project.id == id) return project.path;
    }
    return null;
  }

  bool _openSessionLink(WorkNode node, SessionSummary source, String? href) {
    final uri = href == null ? null : Uri.tryParse(href);
    if (uri == null || uri.scheme != 'workrpi' || uri.host != 'session') {
      return false;
    }
    if (!mounted || widget.node != node || _selected?.id != source.id) {
      return true;
    }
    final parts = uri.pathSegments;
    final target =
        parts.length == 1 &&
            RegExp(r'^[A-Za-z0-9_-]{1,128}$').hasMatch(parts.single) &&
            uri.authority == 'session' &&
            !uri.hasQuery &&
            !uri.hasFragment
        ? _catalogSession(parts.single)
        : null;
    if (target == null || target.projectId != source.projectId) {
      _snack(
        context.tr(
          '当前项目中找不到此会话。',
          'This session is unavailable in the current project.',
        ),
      );
    } else {
      _openConversation(target);
    }
    return true;
  }

  Future<void> _openFiles(
    WorkNode node,
    SessionSummary target, {
    String? path,
    int? line,
  }) async {
    final project = target.projectId;
    if (project == null || _selected?.id != target.id || widget.node != node) {
      return;
    }
    if (_hasRoomForFiles) {
      _setFiles((sessionId: target.id, path: path, line: line));
      return;
    }
    await showProjectBrowser(
      context,
      node,
      project,
      authorizationLost: widget.authorizationLost,
      initialPath: path,
      line: line,
      onReference: (value) => _addReference(node, target, value),
    );
  }

  Widget? _projectPane(WorkNode node, SessionSummary session) {
    final files = _files;
    if (!_hasRoomForFiles ||
        files == null ||
        files.sessionId != session.id ||
        session.projectId == null) {
      return null;
    }
    return ProjectBrowserPane(
      key: ValueKey((
        node.nodeId,
        session.id,
        session.projectId,
        files.path,
        files.line,
      )),
      node: node,
      projectId: session.projectId!,
      authorizationLost: widget.authorizationLost,
      initialPath: files.path,
      line: files.line,
      onClose: () => _setFiles(null),
      onReference: (value) => _addReference(node, session, value),
    );
  }

  Widget _tabBar(WorkNode node, SessionSummary current) {
    final colors = Theme.of(context).colorScheme;
    final catalog = {
      for (final item in _catalog?.sessions ?? const <SessionSummary>[])
        item.id: item,
      current.id: current,
    };
    final tabs = [
      for (final id in _tabs)
        if (catalog[id] != null) catalog[id]!,
    ];
    return Material(
      color: colors.surfaceContainerLow,
      child: SizedBox(
        height: 46,
        child: Row(
          children: [
            Expanded(
              child: SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: Row(
                  children: [
                    for (final item in tabs)
                      Material(
                        key: ValueKey('tab-${item.id}'),
                        color: item.id == current.id
                            ? colors.surface
                            : Colors.transparent,
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Semantics(
                              selected: item.id == current.id,
                              button: true,
                              child: InkWell(
                                key: item.id == current.id
                                    ? _activeTabKey
                                    : null,
                                onTap: () => _openConversation(item),
                                child: Container(
                                  height: 46,
                                  alignment: Alignment.centerLeft,
                                  constraints: const BoxConstraints(
                                    maxWidth: 185,
                                  ),
                                  padding: const EdgeInsetsDirectional.only(
                                    start: 14,
                                  ),
                                  child: Text(
                                    item.title,
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: Theme.of(context)
                                        .textTheme
                                        .labelLarge,
                                  ),
                                ),
                              ),
                            ),
                            IconButton(
                              tooltip: context.tr(
                                '关闭标签 ${item.title}',
                                'Close tab ${item.title}',
                              ),
                              icon: const Icon(Icons.close, size: 16),
                              onPressed: () => _closeTab(item, tabs),
                            ),
                          ],
                        ),
                      ),
                  ],
                ),
              ),
            ),
            IconButton(
              tooltip: context.tr('新建标签', 'New tab'),
              onPressed: _busy ? null : _newSession,
              icon: const Icon(Icons.add, size: 20),
            ),
            if (_hasRoomForFiles && current.projectId != null)
              IconButton(
                key: const ValueKey('toggle-project-pane'),
                tooltip: context.tr('文件与 Git 变更', 'Files and Git changes'),
                isSelected: _files?.sessionId == current.id,
                onPressed: () => _files?.sessionId == current.id
                    ? _setFiles(null)
                    : _openFiles(node, current),
                icon: const Icon(Icons.folder_outlined, size: 20),
              ),
          ],
        ),
      ),
    );
  }

  Future<void> _switchRecent(
    RecentNode entry,
    VoidCallback? closeDrawer,
  ) async {
    final open = widget.openRecentNode;
    if (open == null || _switchingNode != null || _busy) return;
    _setSwitching(entry.key);
    closeDrawer?.call();
    try {
      await open(entry);
    } on NodeException catch (error) {
      if (mounted) {
        _snack(
          '${entry.origin.authority} · ${workNodeErrorLabel(context, error)}',
        );
      }
    } finally {
      if (mounted) _setSwitching(null);
    }
  }

  Future<void> _archivedProjects() async {
    final archived =
        _catalog?.projects
            .where((p) => _sidebar.has('archive:${p.id}'))
            .toList() ??
        [];
    final chosen = await showWorkPanel<String>(
      context,
      title: '本设备隐藏的项目',
      englishTitle: 'Projects hidden on this device',
      builder: (context) => Column(
        children: [
          for (final p in archived)
            WorkPanelAction(
              icon: LucideIcons300.archiveRestore,
              label: p.name,
              description: context.tr('在本设备重新显示', 'Show on this device'),
              onPressed: () => Navigator.pop(context, p.id),
            ),
        ],
      ),
    );
    if (mounted && chosen != null) {
      await _setSidebarPreference('archive:$chosen', null);
    }
  }
}
