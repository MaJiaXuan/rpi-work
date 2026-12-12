part of 'workspace.dart';

typedef _SidebarAction = Future<void> Function();

extension _SidebarActions on _WorkspaceScreenState {
  WorkMenuItem<_SidebarAction> _item(
    String zh,
    String en,
    IconData icon,
    _SidebarAction run, {
    bool remote = false,
    bool enabled = true,
    bool destructive = false,
  }) => WorkMenuItem(
    value: () async {
      if (!remote || _online) await run();
    },
    label: context.tr(zh, en),
    icon: icon,
    enabled: enabled && (!remote || _online),
    destructive: destructive,
  );

  Future<bool> _supportsAction(
    WorkNode node,
    String action,
    bool Function() current,
  ) async {
    final actions = await node.sessionManagementCapabilities().timeout(
      const Duration(seconds: 10),
      onTimeout: () =>
          throw const NodeException('The node did not respond in time.'),
    );
    if (!mounted || !current() || !_online) return false;
    if (actions.contains(action)) return true;
    _snack(context.tr('节点不支持此操作。', 'This node does not support this action.'));
    return false;
  }

  Future<void> _runSidebarMenu(
    String title,
    Offset? position,
    List<WorkMenuItem<_SidebarAction>> items,
    bool Function() current,
  ) async {
    final run = await showWorkContextMenu<_SidebarAction>(
      context,
      title: title,
      items: items,
      position: position,
    );
    if (run == null || !current() || _busy) return;
    try {
      await run();
    } on NodeException catch (error) {
      if (!mounted || !current()) return;
      if (error.authorizationLost) {
        widget.authorizationLost();
      } else {
        _snack(workNodeErrorLabel(context, error));
      }
    }
  }

  SessionSummary? _catalogSession(String id) =>
      _catalog?.sessions.where((s) => s.id == id).firstOrNull;

  bool _canDelete(SessionSummary session) {
    final submission = _submissions[(session.projectId, session.id)];
    final live = _liveStatusFor(session);
    return _online &&
        (live == null ||
            live == 'idle' ||
            live == 'ready' ||
            live == 'closed' ||
            live == 'interrupted') &&
        const {'ready', 'idle', 'closed', 'offline'}.contains(session.status) &&
        (session.activity == null || session.activity == 'inactive') &&
        !session.pendingResume &&
        session.latestSettlement?['pendingResume'] != true &&
        submission?.sending != true &&
        submission?.unknown != true &&
        submission?.queueOutcomeUnknown != true;
  }

  Future<void> _sessionActions(
    SessionSummary session,
    Offset? position,
    VoidCallback? closeDrawer,
  ) async {
    final node = widget.node;
    if (node == null) return;
    final id = session.id;
    final project = session.projectId;
    final revision = widget.authorizationRevision;
    bool current() =>
        mounted &&
        widget.node == node &&
        widget.authorizationRevision == revision &&
        _catalog?.sessions.any((s) => s.id == id && s.projectId == project) ==
            true;
    final status = _navigationSessionStatus(session);
    bool waiting(String status) =>
        status == 'awaiting_input' || status == 'waiting_for_input';
    bool stoppable(String status) => status == 'running' || waiting(status);
    final unread = _sidebar.has('unread:$id');
    void openSession() {
      closeDrawer?.call();
      _openConversation(_catalogSession(id) ?? session);
    }

    Future<void> preferences({bool? pinned, bool? archived}) =>
        _mutate(() async {
          if (await _supportsAction(node, 'session_metadata', current)) {
            await node.setSessionPreferences(
              id,
              pinned: pinned,
              archived: archived,
            );
          }
        });
    await _runSidebarMenu(session.title, position, [
      _item(
        '重命名',
        'Rename',
        LucideIcons300.squarePen,
        () => _rename(node, session, current),
        remote: true,
      ),
      _item(
        '克隆会话',
        'Clone session',
        LucideIcons300.copy,
        () async {
          closeDrawer?.call();
          await _branchSession(session);
        },
        remote: true,
        enabled: !_uncertainBranches.contains(id),
      ),
      _item(
        session.pinned ? '取消置顶' : '置顶',
        session.pinned ? 'Unpin' : 'Pin',
        LucideIcons300.pin,
        () => preferences(pinned: !session.pinned),
        remote: true,
      ),
      _item(
        session.archived ? '恢复会话（所有设备）' : '归档会话（所有设备）',
        session.archived ? 'Restore on all devices' : 'Archive on all devices',
        LucideIcons300.archive,
        () => preferences(archived: !session.archived),
        remote: true,
      ),
      _item(
        unread ? '标记为已读' : '标记为未读',
        unread ? 'Mark as read' : 'Mark as unread',
        LucideIcons300.mail,
        () => _setSidebarPreference('unread:$id', unread ? null : '1'),
      ),
      _item(
        '更换图标',
        'Change icon',
        LucideIcons300.palette,
        () => _pickIcon('session:$id', current),
      ),
      _item(
        '复制会话 ID',
        'Copy session ID',
        LucideIcons300.copy,
        () => copyWorkContent(context, id),
      ),
      _item('复制会话链接', 'Copy session link', LucideIcons300.link, () async {
        final link = await node.sessionWebLink(id);
        if (!mounted || !current()) return;
        if (link == null) {
          _snack(
            context.tr('节点尚未提供 Web 访问链接。', 'The node has no Web access link.'),
          );
        } else {
          await copyWorkContent(context, link.toString());
        }
      }, remote: true),
      _item(
        '查看会话状态',
        'View session status',
        LucideIcons300.info,
        () => _showSessionStatus(_catalogSession(id)!),
      ),
      _item(
        '查看用量',
        'View usage',
        LucideIcons300.gauge,
        () => _showUsage(node, session, current),
        remote: true,
      ),
      if (stoppable(status) && _submissions[(project, id)]?.stopBlocked != true)
        _item(
          '停止运行',
          'Stop run',
          LucideIcons300.circleStop,
          () => _mutate(() async {
            final access = await node.access(id);
            if (!mounted || !current() || !_online) return;
            if (!access.commands.contains('abort')) {
              _snack(
                context.tr(
                  '此会话不支持停止运行。',
                  'This session does not support stopping the run.',
                ),
              );
              return;
            }
            final fresh = await node.getSession(id);
            if (!mounted ||
                !current() ||
                !_online ||
                fresh.id != id ||
                fresh.projectId != project ||
                !stoppable(catalogSessionStatus(fresh)) ||
                !stoppable(_navigationSessionStatus(_catalogSession(id)!))) {
              return;
            }
            final submission = _submission(project, id);
            await submission.stopRun(
              node,
              id,
              recoverQueue: access.commands.contains('get_queue'),
            );
          }),
          remote: true,
        ),
      if (waiting(status))
        _item(
          '查看审批',
          'View approval',
          LucideIcons300.listChecks,
          () => _showApproval(node, session, current, openSession),
          remote: true,
        ),
      if (status == 'needs_resume' ||
          (status != 'offline' &&
              sessionIssue(session) == SessionIssue.needsResume))
        _item(
          '打开会话以恢复运行',
          'Open session to resume',
          LucideIcons300.play,
          () async => openSession(),
          remote: true,
        ),
      _item(
        '会话资源配置',
        'Session resources',
        LucideIcons300.settings,
        () => showNodeResourceConfiguration(
          context,
          node,
          projectId: project!,
          sessionId: id,
        ),
        remote: true,
        enabled: project != null,
      ),
      _item(
        '永久删除会话',
        'Delete session permanently',
        LucideIcons300.trash2,
        () async {
          if (!_canDelete(_catalogSession(id)!) ||
              !await _confirmSidebarAction(
                title: context.tr('永久删除会话？', 'Permanently delete session?'),
                node: node.origin.authority,
                project: _projectNames[project] ?? project,
                session: session.title,
                detail: context.tr(
                  '会话记录将从节点永久删除，所有设备都将无法访问。此操作无法撤销。',
                  'The session and its history will be permanently deleted from this node for all connected devices. This cannot be undone.',
                ),
                confirm: context.tr('永久删除', 'Delete permanently'),
              ) ||
              !current() ||
              !_canDelete(_catalogSession(id)!)) {
            return;
          }
          await _mutate(() async {
            if (!await _supportsAction(node, 'session_organization', current) ||
                !_canDelete(_catalogSession(id)!)) {
              return;
            }
            await node.deleteSession(id, projectId: project);
            if (!mounted || !current()) return;
            _forgetSession(project, id);
            await _setSidebarPreference('session:$id', null);
            await _setSidebarPreference('unread:$id', null);
          });
        },
        enabled: _canDelete(session),
        remote: true,
        destructive: true,
      ),
    ], current);
  }

  Future<void> _projectActions(
    WorkProject project,
    Offset? position,
    VoidCallback? closeDrawer,
  ) async {
    final node = widget.node;
    if (node == null) return;
    final id = project.id;
    final revision = widget.authorizationRevision;
    bool current() =>
        mounted &&
        widget.node == node &&
        widget.authorizationRevision == revision &&
        _catalog?.projects.any((p) => p.id == id && p.path == project.path) ==
            true;
    bool canRemove() =>
        current() &&
        _online &&
        !_switcherSessions().any(
          (s) =>
              s.projectId == id &&
              (activeSessionStatusLabel(catalogSessionStatus(s)) != null ||
                  activeSessionStatusLabel(_liveStatusFor(s)) != null),
        );
    final pinned = _sidebar.has('pin:$id');
    final archived = _sidebar.has('archive:$id');
    await _runSidebarMenu(project.name, position, [
      _item(
        '打开项目文件',
        'Open project files',
        LucideIcons300.folderOpen,
        () async {
          closeDrawer?.call();
          await showProjectBrowser(
            context,
            node,
            id,
            authorizationLost: widget.authorizationLost,
          );
        },
        remote: true,
      ),
      _item('新建会话', 'New session', LucideIcons300.squarePen, () async {
        closeDrawer?.call();
        await _newSession(inProject: id);
      }, remote: true),
      _item(
        '复制项目路径',
        'Copy project path',
        LucideIcons300.copy,
        () => copyWorkContent(context, project.path),
        enabled: project.path.isNotEmpty,
      ),
      _item('节点信息', 'Node info', workNodeIcon, _nodeDetails),
      if (!archived)
        _item(
          _sidebar.values['defaultProject'] == id ? '取消默认项目' : '设为默认项目',
          _sidebar.values['defaultProject'] == id
              ? 'Clear default project'
              : 'Set as default project',
          LucideIcons300.star,
          () async {
            await _setSidebarPreference(
              'defaultProject',
              _sidebar.values['defaultProject'] == id ? null : id,
            );
            if (current()) _clearWelcomeOverride();
          },
        ),
      _item('重命名项目', 'Rename project', LucideIcons300.pencil, () async {
        final name = await showDialog<String>(
          context: context,
          builder: (context) => _NameDialog(
            heading: context.tr('重命名项目', 'Rename project'),
            label: context.tr('项目名称', 'Project name'),
            initialValue: project.name,
            maxLength: null,
          ),
        );
        if (!mounted ||
            !current() ||
            !_online ||
            name == null ||
            name == project.name) {
          return;
        }
        await _mutate(() async {
          await node.renameProject(id, name);
        });
      }, remote: true),
      _item(
        pinned ? '取消置顶项目' : '置顶项目',
        pinned ? 'Unpin project' : 'Pin project',
        LucideIcons300.pin,
        () => _setSidebarPreference('pin:$id', pinned ? null : '1'),
      ),
      _item(
        '项目排序',
        'Project order',
        LucideIcons300.list,
        _pickProjectOrder,
        enabled: WorkPreferencesScope.maybeOf(context)?.update != null,
      ),
      _item(
        '更换图标',
        'Change icon',
        LucideIcons300.palette,
        () => _pickIcon('project:$id', current),
      ),
      _item(
        '项目默认资源',
        'Project default resources',
        LucideIcons300.settings,
        () => showNodeResourceConfiguration(context, node, projectId: id),
        remote: true,
      ),
      _item(
        archived ? '在本设备重新显示' : '在本设备隐藏项目',
        archived ? 'Show on this device' : 'Hide on this device',
        LucideIcons300.archive,
        () => _setSidebarPreference('archive:$id', archived ? null : '1'),
      ),
      _item(
        '从节点移除项目',
        'Remove project from node',
        LucideIcons300.trash2,
        () async {
          if (!canRemove() ||
              !await _confirmSidebarAction(
                title: context.tr('从节点移除项目？', 'Remove project from node?'),
                node: node.origin.authority,
                project: project.name,
                detail: context.tr(
                  '连接此节点的所有设备都将看不到这个项目。\n项目目录、文件和会话历史都会保留。重新添加同一目录可恢复访问。',
                  'This project will disappear from all devices connected to this node.\nThe folder, files and conversation history will be kept. Add the same folder to restore access.',
                ),
                confirm: context.tr('确认移除', 'Confirm removal'),
              ) ||
              !canRemove()) {
            return;
          }
          await _mutate(() async {
            await node.removeProject(id);
            if (!mounted || !current()) return;
            if (_selected?.projectId == id) _closeConversation();
            for (final key in ['pin:$id', 'archive:$id', 'project:$id']) {
              await _setSidebarPreference(key, null);
            }
          });
        },
        enabled: canRemove(),
        remote: true,
        destructive: true,
      ),
    ], current);
  }

  Future<void> _pickIcon(String key, bool Function() current) async {
    final picked = await showWorkContextMenu<String>(
      context,
      title: context.tr('更换图标', 'Change icon'),
      items: [
        WorkMenuItem(
          value: '',
          label: context.tr('默认图标', 'Default icon'),
          icon: LucideIcons300.rotateCcw,
        ),
        for (final entry in _sidebarIcons.entries)
          WorkMenuItem(
            value: entry.key,
            label: context.tr(entry.value.$2, entry.value.$3),
            icon: entry.value.$1,
          ),
      ],
    );
    if (current() && picked != null) {
      await _setSidebarPreference(key, picked.isEmpty ? null : picked);
    }
  }

  Future<void> _pickProjectOrder() async {
    final update = WorkPreferencesScope.maybeOf(context)?.update;
    if (update == null) return;
    final picked = await showWorkContextMenu<String>(
      context,
      title: context.tr('项目排序', 'Project order'),
      items: [
        WorkMenuItem(
          value: 'default',
          label: context.tr('节点顺序', 'Node order'),
          icon: LucideIcons300.list,
        ),
        WorkMenuItem(
          value: 'name',
          label: context.tr('按名称', 'By name'),
          icon: LucideIcons300.type,
        ),
        WorkMenuItem(
          value: 'recent',
          label: context.tr('最近活动', 'Recent activity'),
          icon: LucideIcons300.clock,
        ),
      ],
    );
    if (mounted &&
        picked != null &&
        !await update((p) => p.copyWith(projectOrder: picked)) &&
        mounted) {
      _snack(context.tr('未能保存项目排序。', 'Could not save project order.'));
    }
  }

  Future<bool> _confirmSidebarAction({
    required String title,
    required String node,
    required String? project,
    String? session,
    required String detail,
    required String confirm,
  }) async =>
      await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          scrollable: true,
          title: Text(title),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text("${context.tr('节点', 'Node')} · $node"),
              if (project != null)
                Text("${context.tr('项目', 'Project')} · $project"),
              if (session != null)
                Text("${context.tr('会话', 'Session')} · $session"),
              const SizedBox(height: 12),
              Text(detail),
            ],
          ),
          actions: [
            TextButton(
              autofocus: true,
              onPressed: () => Navigator.pop(context, false),
              child: Text(context.tr('取消', 'Cancel')),
            ),
            FilledButton(
              style: FilledButton.styleFrom(
                backgroundColor: Theme.of(context).colorScheme.error,
              ),
              onPressed: () => Navigator.pop(context, true),
              child: Text(confirm),
            ),
          ],
        ),
      ) ??
      false;

  Future<void> _showSessionStatus(SessionSummary session) =>
      _details('会话状态', 'Session status', session.title, {
        context.tr('状态', 'Status'):
            _sessionStatusIndicator(session)?.label ??
            _navigationSessionStatus(session),
        context.tr('项目', 'Project'):
            _projectNames[session.projectId] ?? session.projectId,
        context.tr('节点', 'Node'): widget.node?.origin.authority,
        context.tr('会话 ID', 'Session ID'): session.id,
        context.tr('最新序号', 'Latest sequence'): session.lastSeq.toString(),
        context.tr('错误', 'Error'): session.error,
      });

  Future<void> _showUsage(
    WorkNode node,
    SessionSummary session,
    bool Function() current,
  ) async {
    final access = await node.access(session.id);
    final summary = access.commands.contains('get_state')
        ? await node.runtimeSummary(session.id)
        : null;
    var usage = RuntimeUsage(summary);
    if (usage.input == null && usage.output == null && usage.total == null) {
      final snapshot = await node.snapshot(
        session.id,
        limit: access.snapshotLimit ? 24 : null,
      );
      usage = RuntimeUsage(
        summary,
        recentReplies: Transcript.fromSnapshot(snapshot).recentReplyUsage,
      );
    }
    if (!mounted || !current()) return;
    await _details('会话用量', 'Session usage', session.title, {
      context.tr('上下文', 'Context'): usage.tokens?.toString(),
      context.tr('上下文窗口', 'Context window'): usage.window?.toString(),
      context.tr('输入', 'Input'): usage.input?.toString(),
      context.tr('输出', 'Output'): usage.output?.toString(),
      context.tr('缓存读取', 'Cache read'): usage.read?.toString(),
      context.tr('缓存写入', 'Cache write'): usage.written?.toString(),
      context.tr('总计', 'Total'): usage.total?.toString(),
    }, empty: context.tr('节点未报告用量。', 'The node did not report usage.'));
  }

  Future<void> _showApproval(
    WorkNode node,
    SessionSummary session,
    bool Function() current,
    VoidCallback openSession,
  ) async {
    final access = await node.access(session.id);
    final snapshot = await node.snapshot(
      session.id,
      limit: access.snapshotLimit ? 1 : null,
    );
    if (!mounted || !current()) return;
    final dialogs = Transcript.fromSnapshot(snapshot).dialogs;
    final open = await showWorkPanel<bool>(
      context,
      title: '查看审批',
      englishTitle: 'View approval',
      builder: (context) => Column(
        children: [
          if (dialogs.isEmpty)
            Text(context.tr('没有待处理的审批。', 'No pending approvals.')),
          for (final dialog in dialogs)
            ListTile(
              title: Text(dialog.title ?? session.title),
              subtitle: SelectableText(dialog.message),
            ),
          if (dialogs.isNotEmpty)
            WorkPanelAction(
              icon: LucideIcons300.messageCircle,
              label: context.tr('打开会话', 'Open session'),
              onPressed: () => Navigator.pop(context, true),
            ),
        ],
      ),
    );
    if (current() && open == true) openSession();
  }

  Future<void> _details(
    String zh,
    String en,
    String title,
    Map<String, String?> fields, {
    String? empty,
  }) => showWorkPanel<void>(
    context,
    title: zh,
    englishTitle: en,
    builder: (context) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(title, style: Theme.of(context).textTheme.titleMedium),
        for (final entry in fields.entries)
          if (entry.value case final value?)
            ListTile(
              title: Text(entry.key),
              subtitle: SelectableText(
                value,
                contextMenuBuilder: workEditableMenu,
              ),
            ),
        if (empty != null && fields.values.every((v) => v == null)) Text(empty),
      ],
    ),
  );
}
