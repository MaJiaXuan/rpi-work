import 'dart:async';
import 'dart:convert';

import 'package:crypto/crypto.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';

// Keep the framework Material theme shared with the Markdown renderer.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import 'conversation/conversation.dart';
import 'conversation/draft_store.dart';
import 'conversation/draft_attachment.dart';
import 'conversation/question_history.dart' show QuestionHistoryForkCancelled;
import 'conversation/runtime_panel.dart' show RuntimePicker, RuntimeUsage;
import 'conversation/transcript.dart' show Transcript;
import 'node/work_node.dart';
import 'node_invitations.dart';
import 'node_diagnostics.dart';
import 'project_browser.dart';
import 'runtime_defaults.dart';
import 'session_status.dart';
import 'task_alerts.dart';
import 'work_controls.dart';
import 'work_language.dart';
import 'work_notice.dart';
import 'work_theme.dart';
import 'work_settings.dart';
import 'work_preferences.dart';
import 'work_context_menu.dart';
import 'work_content_actions.dart' show copyWorkContent;
import 'node_resource_configuration.dart';
import 'workspace_welcome.dart';

part 'project_picker.dart';
part 'sidebar_actions.dart';
part 'workspace_tablet.dart';
part 'sidebar_preferences.dart';

typedef NodeConnectionsAction = void Function(
  ValueListenable<WorkNodeConnectionStatus> status,
);

const _presentationChannel = MethodChannel(
  'rpi_work/conversation_presentation',
);

class WorkspaceScreen extends StatefulWidget {
  const WorkspaceScreen({
    super.key,
    required this.node,
    required this.disconnect,
    required this.authorizationLost,
    this.showUpdates,
    this.authorizationRevision = 0,
    this.reauthorize,
    this.welcomeDraft,
    this.draftStore,
    this.connectForInput,
    this.recentStore,
    this.recentEntries = const [],
    this.openRecentNode,
  });

  final WorkNode? node;
  final NodeConnectionsAction disconnect;
  final VoidCallback authorizationLost;
  final VoidCallback? showUpdates;
  final int authorizationRevision;
  final VoidCallback? reauthorize;
  final TextEditingController? welcomeDraft;
  final DraftStore? draftStore;
  final NodeConnectionsAction? connectForInput;
  final RecentNodes? recentStore;
  final List<RecentNode> recentEntries;
  final Future<void> Function(RecentNode)? openRecentNode;

  @override
  State<WorkspaceScreen> createState() => _WorkspaceScreenState();
}

class _WorkspaceScreenState extends State<WorkspaceScreen>
    with WidgetsBindingObserver {
  final _submissions = <(String?, String), SessionSubmission>{};
  Set<String> _savedKeys = {};
  DraftWriter? _welcomeWriter;
  List<DraftAttachment> _welcomeFiles = const [];
  bool _pickingWelcome = false;
  bool _missingWelcomeFiles = false;

  DraftSnapshot get _welcomeSnapshot => DraftSnapshot(
    widget.welcomeDraft!.text,
    files: _welcomeFiles,
    missingFiles: _missingWelcomeFiles,
  );

  void _setWelcomeFiles(List<DraftAttachment> files) {
    setState(() => _welcomeFiles = files);
    _welcomeChanged();
  }

  Future<void> _pickWelcomeFiles() async {
    if (_pickingWelcome ||
        _restoringWelcome ||
        !await _ensureWelcomeConnection() ||
        !mounted) {
      return;
    }
    final project = _welcomeProject?.id;
    final node = widget.node;
    setState(() => _pickingWelcome = true);
    try {
      final files = await DraftAttachment.pickFiles();
      if (!mounted ||
          files.isEmpty ||
          node != widget.node ||
          project != _welcomeProject?.id ||
          _selected != null) {
        return;
      }
      final next = [..._welcomeFiles, ...files];
      DraftAttachment.validateCount(next);
      _setWelcomeFiles(next);
    } on DraftAttachmentException catch (error) {
      if (mounted) _snack(context.tr(error.message, error.englishMessage));
    } on Exception {
      if (mounted) {
        _snack(
          context.tr(
            '无法读取附件，请重新选择文件。',
            'Could not read the attachments. Select the files again.',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _pickingWelcome = false);
    }
  }

  String? _boundProject;
  bool _restoringWelcome = false;
  bool _warnedAboutStorage = false;

  void _storageError() {
    if (!mounted || _warnedAboutStorage) return;
    _warnedAboutStorage = true;
    _snack(
      context.tr(
        '无法读写本机草稿，请在离开前保留副本。',
        'Local draft storage is unavailable. Keep a copy before leaving.',
      ),
    );
  }

  Future<void> _indexDrafts(DraftStore store) async {
    try {
      final keys = await store.keys();
      if (mounted) setState(() => _savedKeys = keys);
    } catch (_) {
      _storageError();
    }
  }

  SessionSubmission _submission(
    String? project,
    String session, {
    bool created = false,
  }) => _submissions.putIfAbsent((project, session), () {
    final writer = widget.draftStore?.open(
      project,
      session,
      onError: _storageError,
    );
    final submission = SessionSubmission(writer: writer);
    if (!created && writer != null) {
      unawaited(submission.restoreDraft(onError: _storageError));
    }
    return submission;
  });

  void _flushDrafts() {
    unawaited(_welcomeWriter?.flush());
    for (final submission in _submissions.values) {
      unawaited(submission.flushDraft());
    }
  }

  void _welcomeChanged() {
    if (!_restoringWelcome) {
      final snapshot = _welcomeSnapshot;
      if (_attemptedDraft != null && !_attemptedDraft!.matches(snapshot)) {
        setState(() {
          _welcomeDelivery = null;
          _attemptedDraft = null;
        });
      }
      _welcomeWriter?.update(snapshot);
    }
  }

  void _bindWelcome() {
    final store = widget.draftStore;
    final controller = widget.welcomeDraft;
    final project = _welcomeProject?.id;
    if (store == null ||
        controller == null ||
        _selected != null ||
        _boundProject == project) {
      return;
    }
    final initial = _boundProject == null
        ? _welcomeSnapshot
        : DraftSnapshot('');
    _welcomeFiles = const [];
    _missingWelcomeFiles = false;
    unawaited(_welcomeWriter?.flush());
    _boundProject = project;
    _attemptedDraft = null;
    _welcomeDelivery = null;
    _restoringWelcome = true;
    controller.clear();
    if (project == null) {
      _welcomeWriter = null;
      _restoringWelcome = false;
      return;
    }
    final writer = _welcomeWriter = store.open(
      project,
      null,
      onError: _storageError,
    );
    unawaited(_restoreWelcome(writer, controller, initial));
  }

  Future<void> _restoreWelcome(
    DraftWriter writer,
    TextEditingController controller,
    DraftSnapshot initial,
  ) async {
    var text = initial.text;
    var files = initial.files;
    var missing = initial.missingFiles;
    try {
      final saved = await writer.restore();
      if (saved.text.isNotEmpty) {
        text = initial.text.isEmpty || initial.text == saved.text
            ? saved.text
            : '${saved.text}\n\n${initial.text}';
      }
      files = [...saved.files, ...initial.files];
      missing = missing || saved.missingFiles;
    } catch (_) {
      _storageError();
    }
    if (!mounted || writer != _welcomeWriter) return;
    controller.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
    setState(() {
      _welcomeFiles = files;
      _missingWelcomeFiles = missing;
      _restoringWelcome = false;
    });
    if (missing) {
      _snack(
        context.tr(
          '部分草稿附件未能恢复，请重新添加。',
          'Some draft attachments are missing. Please add them again.',
        ),
      );
    }
    if (!initial.empty) _welcomeChanged();
  }

  final _uncertainBranches = <String>{};
  final _search = TextEditingController();
  final _welcomeFocus = FocusNode();
  final _welcomeSelections = <String?, RuntimeDefaults>{};
  Future<WelcomeOptions>? _welcomeOptions;
  bool _configuringWelcome = false;
  DateTime? _catalogSyncedAt;
  final _drawerSearch = TextEditingController();
  final _aggregateTools = ValueNotifier(true);
  final _openProjects = <String>{};
  final _tabs = <String>[];
  final _activeTabKey = GlobalKey();
  final _workspaceKey = GlobalKey<ScaffoldState>();
  var _narrowDrawer = GlobalKey<ScaffoldState>();
  String? _switchingNode;
  bool _restoreChecked = false;
  bool _sidebarReady = false;
  ({String sessionId, String? path, int? line})? _files;
  void _setFiles(({String sessionId, String? path, int? line})? value) =>
      setState(() => _files = value);
  void _clearWelcomeOverride() => setState(() => _welcomeProjectId = null);
  void _setSwitching(String? key) => setState(() => _switchingNode = key);
  void _closeTab(SessionSummary item, List<SessionSummary> tabs) {
    final index = tabs.indexOf(item);
    setState(() => _tabs.remove(item.id));
    if (_selected?.id == item.id) {
      if (tabs.length == 1) {
        _closeConversation();
      } else {
        _openConversation(tabs[index == 0 ? 1 : index - 1]);
      }
    }
  }

  void _restoreSelection() {
    if (!_sidebarReady || _restoreChecked || _catalog == null || !_online) {
      return;
    }
    final preferences = WorkPreferencesScope.maybeOf(context);
    if (preferences?.ready == false) return;
    _restoreChecked = true;
    if (preferences?.preferences.restoreLastSession != true ||
        _selected != null ||
        _welcomeFocus.hasFocus ||
        _welcomeFiles.isNotEmpty ||
        _pickingWelcome ||
        widget.welcomeDraft?.text.isNotEmpty == true) {
      return;
    }
    final last = _sidebar.values['lastSession'];
    final entry = last == null ? null : _catalogSession(last);
    if (entry != null &&
        !entry.archived &&
        !_sidebar.has('archive:${entry.projectId}')) {
      _openConversation(entry);
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    WorkPreferencesScope.maybeOf(context);
    if (!_restoreChecked) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _restoreSelection();
      });
    }
  }

  late _SidebarPreferences _sidebar;
  bool _recentOpen = true;
  bool _nodeOpen = true;
  bool _unassignedOpen = false;
  bool _presentationChanged = false;
  final _previews = <String, String>{};
  final _taskAlerts = WorkspaceTaskAlerts();
  late bool _foreground;
  int _foregroundRevision = 0;
  String? _lastSessionId;
  WorkspaceCatalog? _catalog;
  SessionSummary? _selected;
  String? _liveSessionStatus;
  String? _projectId;
  String? _welcomeProjectId;
  NodeException? _error;
  Timer? _refreshTimer;
  Future<void>? _loading;
  bool _includeArchived = false;
  bool _onlyActive = false;
  bool _busy = false;
  final _connectionStatus = ValueNotifier(WorkNodeConnectionStatus.connecting);
  bool _projectsLoaded = false;

  String _connectionStep(BuildContext context) => _projectsLoaded
      ? context.tr('正在更新会话列表…', 'Updating conversations…')
      : context.tr('正在连接电脑…', 'Connecting to computer…');
  bool get _online =>
      _connectionStatus.value == WorkNodeConnectionStatus.connected;
  bool _checkingInput = false;
  DraftDelivery? _welcomeDelivery;
  DraftSnapshot? _attemptedDraft;
  String? _attemptedProject;
  int _catalogRevision = 0;

  @override
  void initState() {
    super.initState();
    _loadSidebarPreferences();
    final lifecycle = WidgetsBinding.instance.lifecycleState;
    _foreground = lifecycle == null || lifecycle == AppLifecycleState.resumed;
    WidgetsBinding.instance.addObserver(this);
    widget.welcomeDraft?.addListener(_welcomeChanged);
    _welcomeFocus.addListener(_previewWelcome);
    if (widget.draftStore case final store?) unawaited(_indexDrafts(store));
    widget.node?.recovery.listen(_linkChanged);
    if (widget.node?.keepsHistory == true) unawaited(_restoreCatalog());
    unawaited(_refresh());
    unawaited(_loadPresentation());
  }

  @override
  void didUpdateWidget(covariant WorkspaceScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.authorizationRevision != widget.authorizationRevision ||
        widget.node != oldWidget.node) {
      _taskAlerts.reset();
      _welcomeOptions = null;
      _welcomeSelections.clear();
      _welcomeDelivery = null;
      _attemptedDraft = null;
      _foregroundRevision++;
    }
    if (widget.node != oldWidget.node) {
      oldWidget.node?.recovery.remove(_linkChanged);
      widget.node?.recovery.listen(_linkChanged);
      _invalidateCatalog();
      _catalog = null;
      _error = null;
      _catalogSyncedAt = null;
      _sidebar.dispose();
      _loadSidebarPreferences();
    }
    if (widget.node != oldWidget.node ||
        oldWidget.authorizationRevision != widget.authorizationRevision) {
      // The connections route can still be listening while it closes.
      scheduleMicrotask(() {
        if (mounted) unawaited(_refresh(manual: true));
      });
    }
  }

  void _loadSidebarPreferences() {
    _sidebarReady = false;
    _restoreChecked = false;
    final sidebar = _sidebar = _SidebarPreferences(widget.node);
    unawaited(
      sidebar.ready.then((_) {
        if (!mounted || !identical(sidebar, _sidebar)) return;
        setState(() {
          _sidebarReady = true;
          _recentOpen = !sidebar.has('recentClosed');
          _nodeOpen = !sidebar.has('nodeClosed');
          _unassignedOpen = sidebar.has('unassignedOpen');
          _openProjects.addAll(
            sidebar.values.keys
                .where((key) => key.startsWith('expanded:'))
                .map((key) => key.substring(9)),
          );
        });
        _restoreSelection();
      }),
    );
  }

  Future<void> _setSidebarPreference(String key, String? value) async {
    final sidebar = _sidebar;
    await sidebar.ready;
    if (!mounted || sidebar != _sidebar || sidebar.values[key] == value) return;
    setState(() {
      if (value == null) {
        sidebar.values.remove(key);
      } else {
        sidebar.values[key] = value;
      }
    });
    if (!await sidebar.save() &&
        mounted &&
        sidebar == _sidebar &&
        widget.node?.keepsHistory == true) {
      _snack(context.tr('未能保存侧栏偏好。', 'Could not save sidebar preferences.'));
    }
  }

  Future<void> _restoreCatalog() async {
    final node = widget.node;
    final catalog = await node?.cachedCatalog();
    if (mounted && widget.node == node && _catalog == null && catalog != null) {
      setState(() {
        _catalog = catalog;
        _catalogSyncedAt = catalog.syncedAt;
      });
      _bindWelcome();
    }
  }

  int _idleRefreshes = 0;

  void _invalidateCatalog() {
    _catalogRevision++;
    _foregroundRevision++;
    _loading = null;
    _refreshTimer?.cancel();
    _idleRefreshes = 0;
  }

  void _linkChanged(LinkEvent event) {
    if (!mounted || event == LinkEvent.verified) return;
    _invalidateCatalog();
    if (event == LinkEvent.retry) {
      if (!_foreground) return;
      unawaited(_refresh(reconnecting: true));
      return;
    }
    setState(() {
      _connectionStatus.value = WorkNodeConnectionStatus.disconnected;
      if (event == LinkEvent.offline) {
        _error = const TransportFailure(
          'Network offline.',
          LinkFailure.network,
        );
      } else if (event == LinkEvent.blocked &&
          widget.node!.recovery.blocked == LinkFailure.authorization) {
        _error = const NodeException('Sign-in expired.', status: 401);
      } else {
        _error ??= const NodeException('The connection to the node failed.');
      }
    });
  }

  void _startRefreshTimer() {
    _refreshTimer?.cancel();
    final link = widget.node?.recovery;
    if (!_foreground ||
        link == null ||
        !link.available ||
        link.waiting ||
        link.blocked != null) {
      return;
    }
    final busy =
        _catalog?.sessions.any(
          (entry) =>
              activeSessionStatusLabel(catalogSessionStatus(entry)) != null,
        ) ??
        false;
    if (busy) _idleRefreshes = 0;
    // Keep the initial check responsive. Quiet workspaces settle at two reads per minute.
    final seconds = busy || _idleRefreshes < 3
        ? 5
        : _idleRefreshes < 5
        ? 15
        : 30;
    _refreshTimer = Timer(Duration(seconds: seconds), () {
      _idleRefreshes++;
      unawaited(_refresh());
    });
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _foreground = state == AppLifecycleState.resumed;
    final link = widget.node?.recovery;
    if (_foreground) {
      final resuming = link != null && !link.available;
      link?.resume();
      if (link?.offline == true) {
        _linkChanged(LinkEvent.offline);
      } else {
        _idleRefreshes = 0;
        unawaited(_refresh(reconnecting: resuming));
      }
    } else {
      _flushDrafts();
      _foregroundRevision++;
      _taskAlerts.paused();
      _refreshTimer?.cancel();
      if (state == AppLifecycleState.hidden ||
          state == AppLifecycleState.paused) {
        _invalidateCatalog();
        final selected = _selected;
        if (selected == null ||
            _submissions[(selected.projectId, selected.id)]?.needsDelivery !=
                true) {
          link?.suspend();
        }
      }
    }
  }

  @override
  void dispose() {
    widget.welcomeDraft?.removeListener(_welcomeChanged);
    _flushDrafts();
    _sidebar.dispose();
    _search.dispose();
    _welcomeFocus.dispose();
    _drawerSearch.dispose();
    _aggregateTools.dispose();
    widget.node?.recovery.remove(_linkChanged);
    _connectionStatus.dispose();
    _refreshTimer?.cancel();
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  Future<void> _refresh({
    bool manual = false,
    bool reconnecting = false,
    bool afterCompletion = false,
  }) async {
    if (_busy || widget.node == null || !_foreground) return;
    final link = widget.node!.recovery;
    if (manual) {
      _idleRefreshes = 0;
      if (link.manual()) return _loading;
    }
    if (!link.available || link.waiting || link.blocked != null) return;
    _refreshTimer?.cancel();
    final active = _loading;
    if (active != null) {
      if (!manual && !afterCompletion) return active;
      await active;
      if (!mounted ||
          _busy ||
          !_foreground ||
          link != widget.node?.recovery ||
          !link.available ||
          link.waiting ||
          link.blocked != null) {
        return;
      }
      final queued = _loading;
      if (queued != null) return queued;
    }
    final clearReadError =
        _catalog == null &&
        _error?.authorizationLost == false &&
        !link.recovering;
    if (clearReadError || reconnecting || !_online) {
      setState(() {
        _projectsLoaded = false;
        if (clearReadError) _error = null;
        _connectionStatus.value = WorkNodeConnectionStatus.connecting;
      });
    }
    final revision = _catalogRevision;
    final pending = _loadCatalog(widget.node!, revision);
    _loading = pending;
    try {
      await pending;
    } finally {
      if (identical(_loading, pending)) {
        _loading = null;
        if (mounted) _startRefreshTimer();
        if (mounted &&
            _connectionStatus.value == WorkNodeConnectionStatus.connecting) {
          setState(
            () =>
                _connectionStatus.value = WorkNodeConnectionStatus.disconnected,
          );
        }
      }
    }
  }

  Future<void> _loadCatalog(WorkNode node, int revision) async {
    final foregroundRevision = _foregroundRevision;
    try {
      final catalog = await node.catalog(
        onProjectsLoaded: () {
          if (!mounted ||
              revision != _catalogRevision ||
              _connectionStatus.value != WorkNodeConnectionStatus.connecting) {
            return;
          }
          setState(() => _projectsLoaded = true);
        },
      );
      if (!mounted || revision != _catalogRevision) return;
      setState(() {
        _catalog = catalog;
        _catalogSyncedAt = catalog.syncedAt ?? DateTime.now();
        _tabs.removeWhere(
          (id) =>
              id != _selected?.id && !catalog.sessions.any((s) => s.id == id),
        );
        _connectionStatus.value = WorkNodeConnectionStatus.connected;
        _error = null;
        if (!catalog.projects.any((project) => project.id == _projectId)) {
          _projectId = null;
        }
      });
      node.recovery.verified();
      _bindWelcome();
      if (node.keepsHistory && !node.recovery.recovering) {
        unawaited(node.cacheRecentSessions(catalog));
      }
      if (_foreground && foregroundRevision == _foregroundRevision) {
        _restoreSelection();
        _taskAlerts.present(
          context,
          catalog.sessions,
          selectedId: _selected?.id,
          onResult: (session, kind) {
            if (kind == TaskAlertKind.completed &&
                !_sidebar.has('archive:${session.projectId}')) {
              unawaited(_setSidebarPreference('unread:${session.id}', '1'));
            }
          },
          openSession: (id) {
            if (!mounted ||
                widget.node != node ||
                _foregroundRevision != foregroundRevision) {
              return;
            }
            final current = _catalogSession(id);
            if (current != null) _openConversation(current);
          },
        );
      }
    } on NodeException catch (error) {
      if (!mounted || revision != _catalogRevision) return;
      if (_online && node.recovery.tolerateReadFailure(error)) {
        _idleRefreshes = 0;
        return;
      }
      if (error.authorizationLost ||
          error is NodeCertificateException ||
          error is TransportFailure ||
          (error.status ?? 0) >= 500) {
        node.recovery.fail(error);
      }
      if (error.authorizationLost) {
        _taskAlerts.reset();
        widget.authorizationLost();
        if (!node.keepsHistory) {
          setState(
            () =>
                _connectionStatus.value = WorkNodeConnectionStatus.disconnected,
          );
          return;
        }
      }
      setState(() {
        _connectionStatus.value = WorkNodeConnectionStatus.disconnected;
        _error = error;
      });
    }
  }

  Future<bool> _ensureWelcomeConnection() async {
    if (_checkingInput || _busy) return false;
    if (widget.node != null && !_online) {
      setState(() => _checkingInput = true);
      try {
        final pending = _loading;
        if (pending != null) {
          await pending;
        } else {
          await _refresh(manual: true);
        }
      } finally {
        if (mounted) setState(() => _checkingInput = false);
      }
      if (!mounted) return false;
    }
    if (_online) return true;
    _welcomeFocus.unfocus();
    if (_error?.authorizationLost == true && widget.reauthorize != null) {
      widget.reauthorize!();
    } else {
      (widget.connectForInput ?? widget.disconnect)(_connectionStatus);
    }
    return false;
  }

  Future<void> _focusWelcome() async {
    if (!await _ensureWelcomeConnection() || !mounted) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _online && _selected == null) _welcomeFocus.requestFocus();
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  WorkProject? get _welcomeProject {
    final projects =
        _catalog?.projects
            .where((item) => !_sidebar.has('archive:${item.id}'))
            .toList() ??
        const <WorkProject>[];
    final id =
        _welcomeProjectId ??
        _sidebar.values['defaultProject'] ??
        _catalog?.sessions
            .where((session) => session.id == _lastSessionId)
            .firstOrNull
            ?.projectId;
    return projects.where((project) => project.id == id).firstOrNull ??
        projects.firstOrNull;
  }

  void _previewWelcome() {
    final node = widget.node;
    if (_configuringWelcome || node == null) return;
    if (!_welcomeFocus.hasFocus || !_online) {
      _welcomeOptions = null;
      return;
    }
    if (_welcomeOptions != null) return;
    _loadWelcomeOptions(node);
  }

  void _loadWelcomeOptions(WorkNode node) {
    final options = WelcomeOptions.load(node);
    setState(() {
      _welcomeOptions = options;
    });
    // A focus change can dispose the composer before the read finishes.
    unawaited(
      options.then<void>(
        (_) {},
        onError: (Object error) {
          if (mounted &&
              _welcomeOptions == options &&
              error is NodeException &&
              error.authorizationLost) {
            widget.authorizationLost();
          }
        },
      ),
    );
  }

  Future<void> _configureWelcome(RuntimePicker picker) async {
    final node = widget.node;
    if (_configuringWelcome ||
        node == null ||
        !_online ||
        _busy ||
        _checkingInput) {
      return;
    }
    final project = _welcomeProject?.id;
    if (_welcomeOptions == null) _loadWelcomeOptions(node);
    final options = _welcomeOptions!;
    _configuringWelcome = true;
    try {
      final result = await showWelcomePicker(
        context,
        node: node,
        options: options,
        authorizationLost: widget.authorizationLost,
        picker: picker,
        selection: _welcomeSelections[project] ?? const RuntimeDefaults(),
      );
      if (!mounted ||
          _welcomeOptions != options ||
          _selected != null ||
          project != _welcomeProject?.id ||
          !_online) {
        return;
      }
      if (result?.agent case final agent?) {
        _configuringWelcome = false;
        await _startWelcomeConversation(backend: agent);
        return;
      }
      if (result?.selection case final value?) {
        setState(() => _welcomeSelections[project] = value);
      }
      _welcomeFocus.requestFocus();
    } finally {
      _configuringWelcome = false;
    }
  }

  Future<void> _startWelcomeConversation({String? backend}) async {
    if (_restoringWelcome ||
        _configuringWelcome ||
        _pickingWelcome ||
        _busy ||
        _checkingInput ||
        _welcomeDelivery == DraftDelivery.waiting) {
      return;
    }
    final draft = widget.welcomeDraft!;
    if (backend == null && draft.text.trim().isEmpty && _welcomeFiles.isEmpty) {
      await _focusWelcome();
      return;
    }
    final visibleProjectId = _welcomeProject?.id;
    if (backend != null || widget.node == null || visibleProjectId == null) {
      await _createWelcomeSession(backend: backend);
      return;
    }
    final snapshot = _welcomeSnapshot;
    final node = widget.node;
    if (_welcomeDelivery == DraftDelivery.unconfirmed &&
        _attemptedProject == visibleProjectId) {
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(
            context.tr('上次创建会话的结果未确认', 'Session creation unconfirmed'),
          ),
          content: Text(
            context.tr(
              '请先核对会话列表，避免重复创建。消息仍在草稿中。',
              'Check the session list to avoid creating a duplicate. Your draft is still here.',
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: Text(context.tr('返回核对', 'Go back')),
            ),
            TextButton(
              onPressed: () => Navigator.pop(context, true),
              child: Text(context.tr('仍然创建', 'Create anyway')),
            ),
          ],
        ),
      );
      if (!mounted ||
          confirmed != true ||
          node != widget.node ||
          visibleProjectId != _welcomeProject?.id ||
          !snapshot.matches(_welcomeSnapshot) ||
          _selected != null ||
          _busy) {
        return;
      }
    }
    setState(() {
      _attemptedDraft = snapshot;
      _attemptedProject = visibleProjectId;
      _welcomeDelivery = DraftDelivery.waiting;
    });
    _welcomeFocus.unfocus();
    try {
      await _createWelcomeSession(attempt: snapshot);
    } finally {
      if (mounted &&
          identical(_attemptedDraft, snapshot) &&
          _welcomeDelivery == DraftDelivery.waiting) {
        setState(() => _welcomeDelivery = DraftDelivery.failed);
      }
    }
  }

  Future<void> _createWelcomeSession({
    String? backend,
    DraftSnapshot? attempt,
  }) async {
    final draft = widget.welcomeDraft!;
    final visibleProjectId = _welcomeProject?.id;
    final selection =
        _welcomeSelections[visibleProjectId] ?? const RuntimeDefaults();
    final sourceNode = widget.node;
    final sourceWriter = _welcomeWriter;
    // A connected node already has a project list. A background catalog read
    // must not block creation. The node validates the project on POST.
    if (!await _ensureWelcomeConnection() || !mounted) return;
    if (attempt != null && !identical(attempt, _attemptedDraft)) return;
    final node = widget.node!;
    _welcomeFocus.unfocus();
    final projects = _catalog!.projects;
    if (projects.isEmpty ||
        (visibleProjectId == null && _welcomeProject == null)) {
      await _createProject();
      return;
    }
    if (visibleProjectId != null &&
        !projects.any((project) => project.id == visibleProjectId)) {
      _snack(
        context.tr(
          '原项目已不可用，草稿已保留。',
          'The previous project is unavailable. Your draft was kept.',
        ),
      );
      return;
    }
    final projectId = visibleProjectId ?? _welcomeProject!.id;
    final snapshot = attempt ?? _welcomeSnapshot;
    bool sameDestination() =>
        widget.node == sourceNode &&
        sourceWriter == _welcomeWriter &&
        !_restoringWelcome &&
        _selected == null &&
        projectId == _welcomeProject?.id;
    final text = snapshot.text;
    if (!sameDestination() ||
        _busy ||
        (backend == null && text.trim().isEmpty && snapshot.files.isEmpty)) {
      return;
    }
    if (sourceWriter != null) {
      await sourceWriter.flush();
      if (!mounted ||
          !sameDestination() ||
          !snapshot.matches(_welcomeSnapshot) ||
          _busy) {
        return;
      }
    }
    await _mutate(() async {
      final String id;
      try {
        id = backend == null
            ? await node.createSession(projectId)
            : await node.createAgentSession(projectId, backend);
      } on NodeException catch (error) {
        if (mounted && attempt != null && identical(attempt, _attemptedDraft)) {
          setState(
            () => _welcomeDelivery = error.outcomeUnknown
                ? DraftDelivery.unconfirmed
                : DraftDelivery.failed,
          );
        }
        rethrow;
      }
      if (!mounted ||
          !sameDestination() ||
          !snapshot.matches(_welcomeSnapshot)) {
        return;
      }
      final submission = _submission(projectId, id, created: true);
      submission.importWelcomeDraft(snapshot);
      // Publish the destination before removing the original project draft.
      final moved = await submission.flushDraft();
      if (!mounted ||
          !sameDestination() ||
          !snapshot.matches(_welcomeSnapshot)) {
        return;
      }
      _attemptedDraft = null;
      _welcomeDelivery = null;
      if (moved) {
        _welcomeSelections.remove(visibleProjectId);
        _welcomeFiles = const [];
        _missingWelcomeFiles = false;
        draft.clear();
        _welcomeChanged();
        await sourceWriter?.flush();
        if (!mounted || !sameDestination()) return;
        if (backend == null) {
          submission.prepareFirstPrompt(text, selection: selection);
        }
      } else if (backend == null) {
        submission.prepareFirstPrompt(text, selection: selection, send: false);
      }
      _openConversation(
        SessionSummary(
          id: id,
          title: context.tr('新会话', 'New session'),
          projectId: projectId,
          status: 'idle',
          updatedAt: DateTime.now().millisecondsSinceEpoch,
          lastSeq: 0,
          pinned: false,
          archived: false,
        ),
      );
    });
  }

  Future<void> _createProject() async {
    if (widget.welcomeDraft != null && !await _ensureWelcomeConnection()) {
      return;
    }
    if (!mounted) return;
    final node = widget.node;
    if (node == null) return;
    final revision = widget.authorizationRevision;
    bool current() =>
        mounted &&
        widget.node == node &&
        widget.authorizationRevision == revision;
    final choice = await _chooseProjectSource(context);
    if (!mounted || !current() || choice == null) return;
    await _sidebar.ready;
    if (!mounted || !current()) return;
    final creating = choice == _ProjectSource.create;
    final folder = await showDialog<ProjectFolder>(
      context: context,
      builder: (_) => _ProjectPicker(
        node: node,
        initialPath: _sidebar.values['projectParent'] ?? '',
        creating: creating,
        current: current,
        authorizationLost: widget.authorizationLost,
      ),
    );
    if (!mounted || !current() || folder == null) return;
    final name = await showDialog<String>(
      context: context,
      builder: (context) => _NameDialog(
        heading: creating
            ? context.tr('新建项目', 'New project')
            : context.tr('添加项目', 'Add project'),
        label: context.tr('项目名称', 'Project name'),
        initialValue: creating ? '' : folder.name,
        description: creating ? null : folder.path,
        projectParent: creating ? folder.path : null,
      ),
    );
    if (!mounted || !current() || name == null) return;
    await _mutate(() async {
      final WorkProject project;
      try {
        project = creating
            ? await node.createProjectIn(name, folder.path, isCurrent: current)
            : await node.registerProject(name, folder.path, isCurrent: current);
      } on NodeException catch (error) {
        if (!mounted || !current()) return;
        if (!creating || error.authorizationLost) rethrow;
        if (error.outcomeUnknown) {
          _snack(
            context.tr(
              '创建结果未知，请先核对电脑目录和项目列表。',
              'Creation unconfirmed. Check the folder and project list first.',
            ),
          );
        } else if (error.status == 409) {
          _snack(
            context.tr(
              '同名文件或目录已存在。要打开已有项目，请选「添加已有目录」。',
              'Name already in use. To open a project, choose Add existing folder.',
            ),
          );
        } else if (error.status == 400) {
          _snack(
            context.tr(
              '请检查项目名称、保存位置和电脑上的目录授权。',
              'Check the project name, location and folder permission.',
            ),
          );
        } else {
          rethrow;
        }
        return;
      }
      if (!mounted || !current()) return;
      await _setSidebarPreference(
        'projectParent',
        creating ? folder.path : _parentFolder(folder.path) ?? folder.path,
      );
      if (!mounted || !current()) return;
      await _setSidebarPreference('archive:${project.id}', null);
      if (!mounted || !current()) return;
      setState(() {
        _catalog = WorkspaceCatalog(
          projects: [
            ...?_catalog?.projects.where((item) => item.id != project.id),
            project,
          ],
          sessions: _catalog?.sessions ?? const [],
        );
        _welcomeProjectId = project.id;
        if (_welcomeSelections.remove(null) case final selection?) {
          _welcomeSelections[project.id] = selection;
        }
        _nodeOpen = true;
        _openProjects.add(project.id);
      });
      _bindWelcome();
      if (!creating) {
        _snack(
          context.tr(
            '已选择项目「${project.name}」',
            'Selected project “${project.name}”',
          ),
        );
      }
    });
  }

  Future<void> _newSession({String? inProject, String? backend}) async {
    if (backend == null && widget.welcomeDraft != null) {
      _restoreChecked = true;
      setState(() {
        _welcomeProjectId = inProject;
        _selected = null;
        _liveSessionStatus = null;
      });
      _bindWelcome();
      return;
    }
    if (!mounted) return;
    final projects = _catalog?.projects ?? const <WorkProject>[];
    if (_busy || projects.isEmpty) return;
    final projectId = inProject ?? _projectId ?? await _chooseProject(projects);
    if (!mounted || projectId == null || _busy) return;
    await _mutate(() async {
      final node = widget.node!;
      final original = _selected;
      final id = backend == null
          ? await node.createSession(projectId)
          : await node.createAgentSession(projectId, backend);
      final summary = await node.getSession(id);
      if (mounted && widget.node == node && _selected == original) {
        _openConversation(summary);
      }
    });
  }

  Future<String?> _chooseProject(List<WorkProject> projects) =>
      showWorkPanel<String>(
        context,
        title: '选择会话所属项目',
        englishTitle: 'Choose a project for the session',
        builder: (context) => Column(
          children: [
            for (final project in projects)
              WorkPanelAction(
                icon: LucideIcons300.folder,
                label: project.name,
                description: project.path,
                onPressed: () => Navigator.pop(context, project.id),
              ),
          ],
        ),
      );

  Future<void> _showFilters(List<WorkProject> projects) async {
    final filter =
        await showWorkPanel<({String? project, bool archived, bool active})>(
          context,
          title: '筛选项目',
          englishTitle: 'Filter projects',
          builder: (context) {
            void pick(String? project, {bool? archived, bool? active}) =>
                Navigator.pop(context, (
                  project: project,
                  archived: archived ?? _includeArchived,
                  active: active ?? _onlyActive,
                ));
            return Column(
              children: [
                WorkPanelAction(
                  icon: LucideIcons300.folders,
                  label: context.tr('全部项目', 'All projects'),
                  selected: _projectId == null,
                  onPressed: () => pick(null),
                ),
                for (final project in projects)
                  WorkPanelAction(
                    icon: LucideIcons300.folder,
                    label: project.name,
                    description: project.path,
                    selected: project.id == _projectId,
                    onPressed: () => pick(project.id),
                  ),
                const Divider(),
                WorkPanelAction(
                  icon: LucideIcons300.activity,
                  label: context.tr('只看进行中', 'Active only'),
                  description: context.tr(
                    '运行中或等待回答的会话',
                    'Sessions running or awaiting input',
                  ),
                  selected: _onlyActive,
                  onPressed: () => pick(_projectId, active: !_onlyActive),
                ),
                WorkPanelAction(
                  icon: LucideIcons300.archive,
                  label: context.tr(
                    '包含隐藏项目和归档会话',
                    'Include hidden projects and archived sessions',
                  ),
                  selected: _includeArchived,
                  onPressed: () =>
                      pick(_projectId, archived: !_includeArchived),
                ),
              ],
            );
          },
        );
    if (!mounted || filter == null) return;
    setState(() {
      _projectId = _catalog?.projects.any((p) => p.id == filter.project) == true
          ? filter.project
          : null;
      _includeArchived = filter.archived;
      _onlyActive = filter.active;
    });
  }

  String? _liveStatusFor(SessionSummary session) =>
      session.id == _selected?.id ? _liveSessionStatus : null;

  String _navigationSessionStatus(SessionSummary session) {
    final live = _liveStatusFor(session);
    final status = catalogSessionStatus(session);
    if (live != null) return live;
    return !_online && activeSessionStatusLabel(status) != null
        ? 'offline'
        : status;
  }

  ({IconData? icon, String label})? _sessionStatusIndicator(
    SessionSummary session,
  ) {
    final status = _navigationSessionStatus(session);
    if (status == 'offline') {
      return (icon: LucideIcons300.unplug, label: context.tr('离线', 'Offline'));
    }
    final issue = switch (_liveStatusFor(session)) {
      'needs_resume' => SessionIssue.needsResume,
      'interrupted' => SessionIssue.interrupted,
      null => sessionIssue(session),
      _ => null,
    };
    if (issue != null) {
      return (
        icon: switch (issue) {
          SessionIssue.interrupted => LucideIcons300.circleAlert,
          SessionIssue.needsResume => LucideIcons300.circlePause,
        },
        label: issue.localizedLabel(context: context),
      );
    }
    if (status == 'idle' || status == 'ready') {
      switch (session.latestSettlement?['outcome']) {
        case 'completed':
          return (
            icon: LucideIcons300.circleCheck,
            label: context.tr('已完成', 'Completed'),
          );
        case 'failed':
        case 'error':
          return (
            icon: LucideIcons300.circleAlert,
            label: context.tr('执行失败', 'Failed'),
          );
        case 'aborted':
        case 'cancelled':
          return (
            icon: LucideIcons300.circleStop,
            label: context.tr('已停止', 'Stopped'),
          );
      }
      return (icon: LucideIcons300.circle, label: context.tr('空闲', 'Idle'));
    }
    final icon = switch (status) {
      'starting' => LucideIcons300.clock,
      'awaiting_input' || 'waiting_for_input' => LucideIcons300.circleHelp,
      'cancelling' || 'stopping' => LucideIcons300.circleStop,
      'closed' => LucideIcons300.circleX,
      _ => null,
    };
    final label = sessionStatusLabel(status, context: context);
    return label == null ? null : (icon: icon, label: label);
  }

  List<Widget> _sessionIndicators(
    SessionSummary session, {
    bool compact = false,
  }) {
    final colors = Theme.of(context).colorScheme;
    final status = _sessionStatusIndicator(session);
    return [
      for (final indicator in [
        if (status != null &&
            (!compact || status.icon != LucideIcons300.circle))
          status,
        if (_sidebar.has('unread:${session.id}'))
          (icon: LucideIcons300.mail, label: context.tr('未读', 'Unread')),
        if (_submissions[(session.projectId, session.id)]?.hasUnsentContent ??
            (_savedKeys.isNotEmpty &&
                _savedKeys.contains(draftKey(session.projectId, session.id))))
          (icon: LucideIcons300.squarePen, label: context.tr('有草稿', 'Draft')),
        if (session.archived)
          (icon: LucideIcons300.archive, label: context.tr('已归档', 'Archived')),
      ])
        SizedBox.square(
          dimension: compact ? 18 : 22,
          child: _sessionIndicator(indicator, colors, tooltip: compact),
        ),
    ];
  }

  Widget _sessionIndicator(
    ({IconData? icon, String label}) indicator,
    ColorScheme colors, {
    required bool tooltip,
  }) {
    final mark = switch (indicator.icon) {
      final icon? => Icon(
        icon,
        size: 15,
        color: switch (icon) {
          LucideIcons300.circleAlert => colors.error,
          LucideIcons300.mail => colors.primary,
          _ => colors.onSurfaceVariant,
        },
        semanticLabel: indicator.label,
      ),
      null => Semantics(label: indicator.label, child: const WorkRunningDot()),
    };
    return tooltip
        ? Tooltip(
            message: indicator.label,
            excludeFromSemantics: true,
            child: mark,
          )
        : mark;
  }

  void _sessionStatusChanged(String id, String? status) {
    if (!mounted || _selected?.id != id || _liveSessionStatus == status) return;
    setState(() => _liveSessionStatus = status);
  }

  Future<void> _loadPresentation() async {
    try {
      final saved = await _presentationChannel.invokeMethod<bool>(
        'getAggregateActivity',
      );
      if (mounted && !_presentationChanged && saved != null) {
        setState(() => _aggregateTools.value = saved);
      }
    } on MissingPluginException {
      // The default remains available without the native preference store.
    } on PlatformException {
      // Keep the default when reading the saved preference fails.
    }
  }

  Future<void> _setAggregateTools(bool value) async {
    setState(() {
      _presentationChanged = true;
      _aggregateTools.value = value;
    });
    try {
      await _presentationChannel.invokeMethod<void>(
        'setAggregateActivity',
        value,
      );
    } on MissingPluginException {
      // The preference is still available for this workspace.
    } on PlatformException {
      if (mounted && _aggregateTools.value == value) {
        _snack(
          context.tr(
            '当前视图已切换，未能保存显示偏好。',
            'The view changed, but the display preference could not be saved.',
          ),
        );
      }
    }
  }

  void _showConnections() => widget.disconnect(_connectionStatus);

  Future<void> _showSettings() => showWorkSettings(
    context,
    node: widget.node,
    recentStore: widget.recentStore,
    nodeDetails: widget.node == null ? _showConnections : _nodeDetails,
    showUpdates: widget.showUpdates,
    aggregateTools: _aggregateTools,
    setAggregateTools: _setAggregateTools,
  );

  Future<void> _mutate(Future<void> Function() operation) async {
    if (_busy) return;
    _catalogRevision++;
    setState(() => _busy = true);
    try {
      await operation();
    } on NodeException catch (error) {
      if (!mounted) return;
      if (error.authorizationLost) {
        widget.authorizationLost();
        return;
      }
      _snack(
        error.outcomeUnknown
            ? context.tr(
                '操作结果未知。请核对最新的会话列表。',
                'The outcome is unknown. Check the latest session list.',
              )
            : workNodeErrorLabel(context, error),
      );
    } finally {
      if (mounted) setState(() => _busy = false);
    }
    if (mounted) await _refresh(manual: true);
  }

  void _snack(String message) => showWorkNotice(context, message);

  Future<void> _rename(
    WorkNode node,
    SessionSummary session,
    bool Function() current,
  ) async {
    final title = await showDialog<String>(
      context: context,
      builder: (context) => _NameDialog(
        heading: context.tr('重命名会话', 'Rename session'),
        label: context.tr('会话名称', 'Session name'),
        initialValue: session.title,
      ),
    );
    if (!current() || !_online || title == null || title == session.title) {
      return;
    }
    await _mutate(() async {
      if (await _supportsAction(node, 'session_organization', current)) {
        await node.renameSession(session.id, title);
      }
    });
  }

  Future<void> _forkFromQuestion(SessionSummary session, String entryId) async {
    if (_selected?.id != session.id ||
        !await _branchSession(session, entryId: entryId)) {
      throw const QuestionHistoryForkCancelled();
    }
  }

  Future<bool> _branchSession(SessionSummary source, {String? entryId}) async {
    if (_busy) return false;
    if (_uncertainBranches.contains(source.id)) {
      _snack(
        context.tr(
          '上次创建结果未知。请核对会话列表，本次连接内无法从此会话再次创建。',
          'The last creation attempt could not be confirmed. Check the session list. You can try again after reconnecting.',
        ),
      );
      return false;
    }
    final node = widget.node!;
    final revision = widget.authorizationRevision;
    bool current() =>
        mounted &&
        widget.node == node &&
        revision == widget.authorizationRevision &&
        _online &&
        _catalog?.sessions.any(
              (s) => s.id == source.id && s.projectId == source.projectId,
            ) ==
            true;
    final selection = _selected?.id;
    final workspaceRoute = ModalRoute.of(context);
    final title = await showDialog<String>(
      context: context,
      builder: (context) => _NameDialog(
        heading: entryId == null
            ? context.tr('克隆会话', 'Clone session')
            : context.tr('从此提问创建分支', 'Branch from this question'),
        label: context.tr('新会话名称', 'New session name'),
      ),
    );
    if (!current() || title == null || _busy || _selected?.id != selection) {
      return false;
    }

    String? destination;
    var opened = false;
    await _mutate(() async {
      try {
        if (!await _supportsAction(node, 'fork', current) ||
            _selected?.id != selection) {
          return;
        }
        final id = entryId == null
            ? await node.cloneSession(source.id, title: title)
            : await node.forkSession(source.id, entryId: entryId, title: title);
        if (!mounted) return;
        if (_catalog?.sessions.any((session) => session.id == id) == true) {
          throw const NodeException('节点返回了已有会话的 ID。', outcomeUnknown: true);
        }
        destination = id;
        final summary = await node.getSession(id);
        if (!mounted || !current()) return;
        if (source.projectId != null && summary.projectId != source.projectId) {
          throw NodeException(
            context.tr(
              '新会话的项目与来源会话不一致。',
              'The new session belongs to a different project than the source session.',
            ),
          );
        }
        if (_catalog case final catalog?) {
          setState(() {
            _catalog = WorkspaceCatalog(
              projects: catalog.projects,
              sessions: [...catalog.sessions, summary],
            );
          });
        }
        if (_selected?.id == selection) {
          _openConversation(summary);
          opened = true;
        } else {
          _snack(
            context.tr(
              '已创建会话「${summary.title}」。',
              'Created session “${summary.title}”.',
            ),
          );
        }
      } on NodeException catch (error) {
        if (!mounted) return;
        if (destination == null && error.outcomeUnknown) {
          _uncertainBranches.add(source.id);
          _snack(
            context.tr(
              '创建结果未知。请核对会话列表，避免重复创建。',
              'Creation could not be confirmed. Check the session list to avoid creating a duplicate.',
            ),
          );
        } else if (destination != null) {
          _snack(
            context.tr(
              '节点已创建会话 $destination。无法读取会话，请在列表中查找。',
              'The node created session $destination. It could not be loaded. Look for it in the session list.',
            ),
          );
        } else if (!error.authorizationLost) {
          _snack(workNodeErrorLabel(context, error));
        }
        if (error.authorizationLost) {
          if (entryId != null && workspaceRoute?.isActive == true) {
            workspaceRoute!.navigator?.popUntil(
              (route) => route == workspaceRoute,
            );
          }
          rethrow;
        }
      }
    });
    return opened;
  }

  void _openConversation(SessionSummary session) {
    _restoreChecked = true;
    unawaited(_setSidebarPreference('unread:${session.id}', null));
    unawaited(_setSidebarPreference('lastSession', session.id));
    if (!_tabs.contains(session.id)) _tabs.add(session.id);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _selected?.id != session.id) return;
      final tab = _activeTabKey.currentContext;
      if (tab != null) Scrollable.ensureVisible(tab, alignment: 0.5);
    });
    if (session.id == _selected?.id) return;
    setState(() {
      _narrowDrawer = GlobalKey<ScaffoldState>();
      _selected = session;
      _liveSessionStatus = null;
      _lastSessionId = session.id;
    });
  }

  void _forgetSession(String? project, String id) {
    setState(() {
      if (_selected?.id == id) {
        _selected = null;
        _liveSessionStatus = null;
      }
      if (_lastSessionId == id) _lastSessionId = null;
      _tabs.remove(id);
      _submissions.remove((project, id));
      _previews.remove(id);
      _uncertainBranches.remove(id);
      if (_catalog case final catalog?) {
        _catalog = WorkspaceCatalog(
          projects: catalog.projects,
          sessions: catalog.sessions.where((s) => s.id != id).toList(),
        );
      }
    });
  }

  void _closeConversation() {
    setState(() {
      _selected = null;
      _liveSessionStatus = null;
    });
    _bindWelcome();
    unawaited(_refresh(manual: true));
  }

  List<SessionSummary> _switcherSessions() =>
      _sidebar.orderedSessions(_catalog, _selected);

  Map<String, String> get _projectNames => {
    for (final project in _catalog?.projects ?? const <WorkProject>[])
      project.id: project.name,
  };

  Widget _sessionLocation(SessionSummary session, String? projectName) {
    final project =
        projectName ??
        (session.projectId == null
            ? context.tr('未归属目录', 'Unassigned')
            : context.tr('未知项目', 'Unknown project'));
    final theme = Theme.of(context);
    final style = theme.textTheme.labelSmall?.copyWith(
      color: theme.colorScheme.onSurfaceVariant,
    );
    Widget label(String text) =>
        Text(text, maxLines: 1, overflow: TextOverflow.ellipsis, style: style);

    final node = widget.node?.origin.authority;
    if (node == null) return label(project);
    return LayoutBuilder(
      builder: (context, constraints) => Row(
        spacing: 4,
        children: [
          ConstrainedBox(
            constraints: BoxConstraints(maxWidth: constraints.maxWidth / 2),
            child: label(project),
          ),
          ExcludeSemantics(child: label('·')),
          Flexible(child: label(node)),
        ],
      ),
    );
  }

  Widget _switcherAction(
    SessionSummary session,
    String? projectName,
    VoidCallback onPressed, {
    required String keyPrefix,
  }) {
    Widget action() => WorkPanelAction(
      key: ValueKey('$keyPrefix-${session.id}'),
      icon:
          _sidebar.icon('session:${session.id}') ??
          (session.pinned ? LucideIcons300.pin : LucideIcons300.messageSquare),
      label: session.title,
      descriptionWidget: _sessionLocation(session, projectName),
      indicators: _sessionIndicators(session),
      selected: session.id == _selected?.id,
      onPressed: onPressed,
    );
    final submission = _submissions[(session.projectId, session.id)];
    return submission == null
        ? action()
        : ListenableBuilder(
            listenable: submission,
            builder: (_, _) => action(),
          );
  }

  Widget _sessionDrawer() => Drawer(
    width: 304,
    semanticLabel: context.tr('会话侧栏', 'Session sidebar'),
    backgroundColor: Theme.of(context).colorScheme.surface,
    child: SafeArea(
      child: Builder(
        builder: (context) {
          final keyboard = MediaQuery.viewInsetsOf(context).bottom;
          void closeDrawer() {
            FocusScope.of(context).unfocus();
            Scaffold.of(context).closeDrawer();
          }

          return Padding(
            padding: EdgeInsets.only(bottom: keyboard),
            child: Column(
              children: [
                Expanded(
                  child: _navigationList(
                    compact: true,
                    closeDrawer: closeDrawer,
                  ),
                ),
                if (keyboard == 0)
                  WorkSettingsFooter(
                    onPressed: () {
                      closeDrawer();
                      _showSettings();
                    },
                  ),
              ],
            ),
          );
        },
      ),
    ),
  );

  Widget _sessionSidebar() => ColoredBox(
    key: const ValueKey('session-sidebar'),
    color: Theme.of(context).colorScheme.surface,
    child: Column(
      children: [
        Expanded(child: _navigationList(compact: true)),
        if (MediaQuery.viewInsetsOf(context).bottom == 0)
          WorkSettingsFooter(onPressed: _showSettings),
      ],
    ),
  );

  Future<void> _showSessionSwitcher() async {
    FocusScope.of(context).unfocus();
    final sessions = _switcherSessions()
        .where(
          (s) => _includeArchived || !_sidebar.has('archive:${s.projectId}'),
        )
        .toList();
    final projectNames = _projectNames;
    var query = '';
    var matches = sessions;
    final picked = await showWorkPanel<SessionSummary>(
      context,
      title: '切换会话',
      englishTitle: 'Switch session',
      avoidKeyboard: true,
      builder: (context) => StatefulBuilder(
        builder: (context, setPanelState) {
          return Column(
            children: [
              if (sessions.isNotEmpty) ...[
                TextField(
                  contextMenuBuilder: workEditableMenu,
                  onChanged: (value) {
                    final next = value.trim().toLowerCase();
                    if (next == query) return;
                    setPanelState(() {
                      // A longer substring can only narrow the previous hits.
                      final candidates = next.startsWith(query)
                          ? matches
                          : sessions;
                      query = next;
                      matches = query.isEmpty
                          ? sessions
                          : candidates
                                .where(
                                  (session) => _matchesSession(
                                    session,
                                    projectNames[session.projectId],
                                    query,
                                  ),
                                )
                                .toList();
                    });
                  },
                  decoration: InputDecoration(
                    labelText: context.tr(
                      '搜索会话标题或项目名',
                      'Session title or project name',
                    ),
                    prefixIcon: const Icon(LucideIcons300.search, size: 16),
                  ),
                ),
                const SizedBox(height: 8),
              ],
              if (matches.isEmpty)
                Padding(
                  padding: const EdgeInsets.all(12),
                  child: Semantics(
                    liveRegion: true,
                    child: Text(
                      sessions.isEmpty
                          ? context.tr('暂无可切换的会话。', 'No sessions to switch to.')
                          : context.tr('没有符合条件的会话。', 'No matching sessions.'),
                    ),
                  ),
                ),
              for (final session in matches)
                _switcherAction(
                  session,
                  projectNames[session.projectId],
                  () => Navigator.pop(context, session),
                  keyPrefix: 'switch',
                ),
            ],
          );
        },
      ),
    );
    if (mounted && picked != null) _openConversation(picked);
  }

  Future<void> _nodeDetails() => showWorkPanel<void>(
    context,
    title: '当前节点',
    englishTitle: 'Current node',
    builder: (context) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.all(10),
          child: SelectableText(
            '${widget.node!.origin}',
            contextMenuBuilder: workEditableMenu,
          ),
        ),
        const Divider(),
        WorkPanelAction(
          icon: LucideIcons300.activity,
          label: context.tr('连接诊断', 'Connection diagnostics'),
          onPressed: () {
            Navigator.pop(context);
            showNodeDiagnostics(this.context, widget.node!);
          },
        ),
        if (_online && widget.node!.canManageInvitations)
          WorkPanelAction(
            icon: LucideIcons300.share2,
            label: context.tr('分享电脑', 'Share computer'),
            onPressed: () {
              Navigator.pop(context);
              showNodeInvitations(this.context, widget.node!);
            },
          ),
        if (widget.reauthorize case final reauthorize?)
          WorkPanelAction(
            icon: LucideIcons300.logIn,
            label: context.tr('重新登录', 'Sign in again'),
            onPressed: () {
              Navigator.pop(context);
              reauthorize();
            },
          ),
        WorkPanelAction(
          icon: LucideIcons300.logOut,
          label: widget.node!.keepsHistory
              ? context.tr('返回连接列表', 'Back to connections')
              : context.tr('断开连接', 'Disconnect'),
          onPressed: () {
            Navigator.pop(context);
            _showConnections();
          },
        ),
      ],
    ),
  );

  Widget _welcomeWorkspace(TextEditingController draft, {required bool wide}) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final project = _welcomeProject;
    final keyboardOpen = MediaQuery.viewInsetsOf(context).bottom > 0;
    final busy =
        _busy ||
        _checkingInput ||
        _restoringWelcome ||
        _pickingWelcome ||
        _welcomeDelivery == DraftDelivery.waiting;
    final scaled = MediaQuery.textScalerOf(context).scale(14) > 19;
    return Scaffold(
      key: _workspaceKey,
      drawer: wide ? null : _sessionDrawer(),
      appBar: AppBar(
        leadingWidth: 48,
        titleSpacing: 0,
        leading: Builder(
          builder: (context) => IconButton(
            tooltip: wide
                ? context.tr('切换会话侧栏', 'Toggle session sidebar')
                : context.tr('打开会话侧栏', 'Open session sidebar'),
            onPressed: wide ? _toggleSidebar : Scaffold.of(context).openDrawer,
            icon: const Icon(LucideIcons300.panelLeft, size: 20),
          ),
        ),
        title: Tooltip(
          message: context.tr('切换会话', 'Switch sessions'),
          child: InkWell(
            onTap: busy ? null : _showSessionSwitcher,
            borderRadius: workControlRadius,
            child: Flex(
              direction: scaled ? Axis.horizontal : Axis.vertical,
              crossAxisAlignment: scaled
                  ? CrossAxisAlignment.center
                  : CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Flexible(
                  flex: scaled ? 1 : 0,
                  child: ListenableBuilder(
                    listenable: _welcomeFocus,
                    builder: (context, _) {
                      final node = widget.node;
                      final issue = node == null
                          ? null
                          : WorkConnectionIssue.of(
                              node.recovery,
                              signIn: _error?.authorizationLost == true,
                            );
                      if (node != null &&
                          (issue != null ||
                              _connectionStatus.value ==
                                  WorkNodeConnectionStatus.connecting)) {
                        return Semantics(
                          liveRegion: true,
                          child: Text(
                            issue?.label(context) ?? _connectionStep(context),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: theme.textTheme.titleSmall,
                          ),
                        );
                      }
                      final device = node != null && _welcomeFocus.hasFocus
                          ? node.deviceName ?? node.origin.host
                          : null;
                      return Text(
                        device == null ? 'WorkrPi' : 'WorkrPi · $device',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      );
                    },
                  ),
                ),
                if (scaled) const SizedBox(width: 8),
                Flexible(
                  flex: scaled ? 1 : 0,
                  child: Row(
                    children: [
                      Flexible(
                        child: Text(
                          project?.name ?? context.tr('新建会话', 'New session'),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.labelMedium?.copyWith(
                            color: colors.onSurfaceVariant,
                          ),
                        ),
                      ),
                      Icon(
                        LucideIcons300.chevronsUpDown,
                        size: 15,
                        color: colors.onSurfaceVariant,
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
        actions: [
          IconButton(
            tooltip: context.tr('节点连接', 'Node connections'),
            onPressed: _showConnections,
            icon: widget.node == null
                ? const Icon(workNodeIcon, size: 19)
                : WorkNodeConnectionIndicator(_connectionStatus.value),
          ),
          const SizedBox(width: 4),
        ],
      ),
      body: SafeArea(
        child: WorkSplitView(
          sidebar: _showSidebar ? _sessionSidebar() : null,
          child: WorkspaceWelcome(
            draft: draft,
            focus: _welcomeFocus,
            keyboardOpen: keyboardOpen,
            online: _online && !_restoringWelcome,
            busy: busy,
            onInput: _focusWelcome,
            files: _welcomeFiles,
            onAttach: _pickWelcomeFiles,
            onRemove: (file) =>
                _setWelcomeFiles([..._welcomeFiles]..remove(file)),
            options: _welcomeOptions,
            selection:
                _welcomeSelections[project?.id] ?? const RuntimeDefaults(),
            onConfigure: _configureWelcome,
            delivery: _attemptedProject == project?.id
                ? _welcomeDelivery
                : null,
            onSend: _startWelcomeConversation,
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => CallbackShortcuts(
    bindings: {
      for (final meta in [true, false]) ...{
        SingleActivator(LogicalKeyboardKey.keyK, meta: meta, control: !meta):
            _showSessionSwitcher,
        SingleActivator(
          LogicalKeyboardKey.keyN,
          meta: meta,
          control: !meta,
        ): () {
          if (!_busy) _newSession();
        },
        SingleActivator(
          LogicalKeyboardKey.keyB,
          meta: meta,
          control: !meta,
        ): () {
          if (!_wide && _selected != null) {
            final scaffold = _narrowDrawer.currentState;
            if (scaffold?.isDrawerOpen == true) {
              scaffold?.closeDrawer();
            } else {
              scaffold?.openDrawer();
            }
          } else {
            _toggleSidebar();
          }
        },
      },
    },
    child: Focus(autofocus: true, skipTraversal: true, child: _workspace()),
  );

  Widget _workspace() {
    final selected = _selected;
    final node = widget.node;
    final wide = widget.welcomeDraft != null && workUsesWideLayout(context);
    if (selected != null && node != null) {
      final current =
          _catalog?.sessions
              .where((session) => session.id == selected.id)
              .firstOrNull ??
          selected;
      return PopScope(
        canPop: false,
        onPopInvokedWithResult: (didPop, _) {
          if (didPop || !mounted) return;
          if (ModalRoute.of(context)?.willHandlePopInternally == true) {
            Navigator.of(context).pop();
          } else {
            _closeConversation();
          }
        },
        child: _ConversationReveal(
          key: ValueKey('reveal-${selected.id}'),
          child: ConversationScreen(
            key: ValueKey((current.projectId, current.id)),
            scaffoldKey: _narrowDrawer,
            node: node,
            session: current,
            submission: _submission(current.projectId, current.id),
            close: _closeConversation,
            previewChanged: (preview) {
              if (preview.isEmpty) {
                _previews.remove(selected.id);
              } else {
                _previews[selected.id] = preview;
              }
            },
            switchSession: _showSessionSwitcher,
            startAgent: current.projectId == null
                ? null
                : (backend) {
                    if (mounted &&
                        _selected?.id == current.id &&
                        widget.node == node) {
                      _newSession(
                        inProject: current.projectId,
                        backend: backend,
                      );
                    }
                  },
            showSettings: _showSettings,
            forkFromQuestion: (entryId) => _forkFromQuestion(current, entryId),
            drawer: wide ? null : _sessionDrawer(),
            sidebar: _showSidebar ? _sessionSidebar() : null,
            toggleSidebar: wide ? _toggleSidebar : null,
            projectPane: _projectPane(node, current),
            sessionTabs: wide ? _tabBar(node, current) : null,
            aggregateTools: _aggregateTools.value,
            sessionStatusChanged: (status) =>
                _sessionStatusChanged(selected.id, status),
            turnCompleted: () => unawaited(_refresh(afterCompletion: true)),
            authorizationLost: widget.authorizationLost,
            authorizationRevision: widget.authorizationRevision,
            reauthorize: widget.reauthorize,
            openProject: current.projectId == null
                ? null
                : () => _openFiles(node, current),
            openProjectLink: (href) {
              if (_openSessionLink(node, current, href)) return true;
              final project = current.projectId;
              if (project == null) return false;
              final link = projectFileLink(
                href,
                projectRoot: _projectPath(project),
              );
              if (link == null) return false;
              unawaited(
                _openFiles(node, current, path: link.path, line: link.line),
              );
              return true;
            },
          ),
        ),
      );
    }

    if (widget.welcomeDraft case final draft?) {
      return _welcomeWorkspace(draft, wide: wide);
    }

    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: theme.appBarTheme.systemOverlayStyle!,
      child: Scaffold(
        drawer: _sessionDrawer(),
        backgroundColor: colors.surfaceContainerLow,
        body: SafeArea(
          child: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 720),
              child: Padding(
                padding: const EdgeInsets.fromLTRB(10, 8, 10, 12),
                child: Material(
                  color: colors.surface,
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(24),
                    side: BorderSide(color: colors.outlineVariant),
                  ),
                  clipBehavior: Clip.antiAlias,
                  child: Column(
                    children: [
                      Container(
                        color: theme.appBarTheme.backgroundColor,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 16,
                          vertical: 10,
                        ),
                        child: Row(
                          children: [
                            Builder(
                              builder: (context) => IconButton(
                                tooltip: context.tr(
                                  '打开会话侧栏',
                                  'Open session sidebar',
                                ),
                                color: colors.onSurfaceVariant,
                                onPressed: Scaffold.of(context).openDrawer,
                                icon: const Icon(LucideIcons300.panelLeft),
                              ),
                            ),
                            Expanded(
                              child: DefaultTextStyle(
                                style: theme.textTheme.titleMedium!.copyWith(
                                  fontWeight: FontWeight.w700,
                                ),
                                child: const WorkWordmark(logoSize: 34),
                              ),
                            ),
                            if (node?.keepsHistory == true)
                              IconButton(
                                tooltip: context.tr('节点连接', 'Node connections'),
                                onPressed: _showConnections,
                                icon: WorkNodeConnectionIndicator(
                                  _connectionStatus.value,
                                ),
                              ),
                          ],
                        ),
                      ),
                      const Divider(),
                      Expanded(child: _navigationList()),
                      if (MediaQuery.viewInsetsOf(context).bottom == 0)
                        WorkSettingsFooter(onPressed: _showSettings),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  void _setNavigationQuery(String value) {
    setState(() {
      for (final controller in [_search, _drawerSearch]) {
        if (controller.text != value) controller.text = value;
      }
    });
  }

  Widget _navigationList({bool compact = false, VoidCallback? closeDrawer}) {
    final catalog = _catalog;
    final connectionIssue = widget.node == null
        ? null
        : WorkConnectionIssue.of(
            widget.node!.recovery,
            signIn: _error?.authorizationLost == true,
          );
    final authorizationExpired = connectionIssue == WorkConnectionIssue.signIn;
    final reconnecting =
        _connectionStatus.value == WorkNodeConnectionStatus.connecting;
    final projects = _sidebar.orderedProjects(
      catalog,
      WorkPreferences.of(context).projectOrder,
    );
    final projectNames = _projectNames;
    final search = closeDrawer != null ? _drawerSearch : _search;
    final query = search.text.trim().toLowerCase();
    final filtered =
        query.isNotEmpty ||
        _projectId != null ||
        _includeArchived ||
        _onlyActive;
    final sessions = _switcherSessions().where((session) {
      return (_includeArchived ||
              (!session.archived &&
                  !_sidebar.has('archive:${session.projectId}'))) &&
          (!_onlyActive ||
              activeSessionStatusLabel(_navigationSessionStatus(session)) !=
                  null) &&
          (_projectId == null || session.projectId == _projectId) &&
          _matchesSession(session, projectNames[session.projectId], query);
    }).toList();
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final now = DateTime.now();
    final pinned = sessions.where((session) => session.pinned);
    final recent = sessions
        .where((session) => !session.pinned)
        .take(WorkPreferences.of(context).recentLimit);
    final byProject = <String?, List<SessionSummary>>{};
    for (final session in sessions) {
      final project = session.projectId;
      final id = projectNames.containsKey(project) ? project : null;
      (byProject[id] ??= []).add(session);
    }
    Widget sessionRow(SessionSummary session, {bool inDirectory = false}) {
      Widget tile() => _sessionTile(
        session,
        projectNames[session.projectId],
        theme,
        now,
        keyPrefix: inDirectory ? 'directory' : 'recent',
        compact: compact || inDirectory,
        inDirectory: inDirectory,
        closeDrawer: closeDrawer,
      );
      final submission = _submissions[(session.projectId, session.id)];
      return submission == null
          ? tile()
          : ListenableBuilder(
              listenable: submission,
              builder: (_, _) => tile(),
            );
    }

    void openFilters() {
      FocusScope.of(context).unfocus();
      _showFilters(projects);
    }

    Future<void> refresh() => _refresh(manual: true);
    return RefreshIndicator(
      onRefresh: refresh,
      child: ListView(
        key: compact && closeDrawer == null
            ? const PageStorageKey('session-sidebar-scroll')
            : null,
        physics: const AlwaysScrollableScrollPhysics(),
        keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
        padding: compact
            ? const EdgeInsets.fromLTRB(10, 6, 10, 12)
            : const EdgeInsets.fromLTRB(16, 12, 16, 16),
        children: [
          Row(
            children: [
              Expanded(
                child: Semantics(
                  header: true,
                  child: Text(
                    context.tr('会话', 'Sessions'),
                    style: theme.textTheme.titleLarge,
                  ),
                ),
              ),
              IconButton(
                tooltip: context.tr('添加节点', 'Add node'),
                onPressed: () {
                  closeDrawer?.call();
                  _showConnections();
                },
                icon: const Icon(LucideIcons300.plug, size: 19),
              ),
              if (compact) ...[
                IconButton(
                  tooltip: context.tr('新建会话', 'New session'),
                  onPressed:
                      _busy || (projects.isEmpty && widget.welcomeDraft == null)
                      ? null
                      : () {
                          closeDrawer?.call();
                          _newSession();
                        },
                  icon: const Icon(LucideIcons300.squarePen, size: 19),
                ),
                if (closeDrawer != null)
                  IconButton(
                    tooltip: context.tr('关闭会话侧栏', 'Close session sidebar'),
                    onPressed: closeDrawer,
                    icon: const Icon(LucideIcons300.x, size: 19),
                  ),
              ] else
                Flexible(
                  flex: 2,
                  child: FilledButton.icon(
                    onPressed:
                        _busy || (projects.isEmpty && widget.node != null)
                        ? null
                        : _newSession,
                    icon: const Icon(LucideIcons300.plus, size: 16),
                    label: Text(context.tr('新建会话', 'New session')),
                  ),
                ),
            ],
          ),
          const SizedBox(height: 8),
          Row(
            children: [
              Expanded(child: _searchField(colors, search)),
              const SizedBox(width: 8),
              IconButton.outlined(
                key: const ValueKey('project-filter'),
                tooltip: [
                  context.tr('筛选会话', 'Filter sessions'),
                  ?projectNames[_projectId],
                  if (_onlyActive) context.tr('只看进行中', 'Active only'),
                  if (_includeArchived)
                    context.tr(
                      '包含隐藏项目和归档会话',
                      'Include hidden projects and archived sessions',
                    ),
                ].join(' · '),
                onPressed: catalog == null ? null : openFilters,
                style: IconButton.styleFrom(
                  minimumSize: const Size.square(44),
                  side: BorderSide(color: colors.outlineVariant),
                  backgroundColor:
                      _projectId != null || _includeArchived || _onlyActive
                      ? colors.primaryContainer
                      : colors.surface,
                  foregroundColor: colors.onSurfaceVariant,
                ),
                icon: const Icon(LucideIcons300.funnel, size: 18),
              ),
            ],
          ),
          const SizedBox(height: 8),
          if (_busy ||
              (widget.node != null && catalog == null && _error == null))
            LinearProgressIndicator(
              semanticsLabel: _busy
                  ? context.tr('正在保存更改', 'Saving changes')
                  : context.tr('正在读取项目和会话', 'Loading projects and sessions'),
            ),
          if (reconnecting &&
              widget.node != null &&
              !authorizationExpired &&
              widget.welcomeDraft == null)
            Semantics(
              liveRegion: true,
              child: Text(
                _connectionStep(context),
                style: theme.textTheme.bodySmall,
              ),
            ),
          if (_error case final error?
              when !reconnecting &&
                  !authorizationExpired &&
                  widget.welcomeDraft == null &&
                  (catalog == null || !widget.node!.keepsHistory)) ...[
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 8),
              child: Semantics(
                liveRegion: true,
                child: Text(
                  context.tr(
                        '无法刷新项目和会话。',
                        'Could not refresh projects and sessions. ',
                      ) +
                      (catalog == null
                          ? ''
                          : context.tr(
                              '显示上次读取的结果。',
                              'Showing the last results. ',
                            )) +
                      workNodeErrorLabel(context, error),
                  style: TextStyle(color: colors.error),
                ),
              ),
            ),
            if (catalog == null)
              Align(
                alignment: AlignmentDirectional.centerStart,
                child: OutlinedButton(
                  onPressed: refresh,
                  child: Text(context.tr('重试', 'Retry')),
                ),
              ),
          ],
          if (catalog == null &&
              widget.welcomeDraft != null &&
              query.isEmpty) ...[
            _sectionHeading(context.tr('最近会话', 'Recent sessions'), theme),
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 8),
              child: Text(context.tr('暂无本地会话。', 'No local sessions yet.')),
            ),
            if (widget.node == null)
              _sectionHeading(context.tr('项目', 'Projects'), theme),
          ],
          if (catalog != null) ...[
            if (query.isNotEmpty) ...[
              _sectionHeading(context.tr('搜索结果', 'Search results'), theme),
              for (final session in sessions) sessionRow(session),
            ] else ...[
              _NavigationBranch(
                title: context.tr('最近会话', 'Recent sessions'),
                icon: LucideIcons300.history,
                expanded: _recentOpen,
                onPressed: () {
                  setState(() => _recentOpen = !_recentOpen);
                  unawaited(
                    _setSidebarPreference(
                      'recentClosed',
                      _recentOpen ? null : '1',
                    ),
                  );
                },
              ),
              if (_recentOpen && pinned.isNotEmpty) ...[
                _sectionHeading(context.tr('置顶', 'Pinned'), theme),
                for (final session in pinned) sessionRow(session),
              ],
              if (_recentOpen)
                for (final session in recent) sessionRow(session),
            ],
            if (sessions.isEmpty)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 12),
                child: Column(
                  children: [
                    Semantics(
                      liveRegion: true,
                      child: Text(
                        catalog.sessions.isEmpty
                            ? (projects.isEmpty
                                  ? context.tr(
                                      '节点还没有项目。请先添加项目。',
                                      'No projects on this node. Add a project to get started.',
                                    )
                                  : context.tr('暂无会话。', 'No sessions yet.'))
                            : filtered
                            ? context.tr('没有符合条件的会话。', 'No matching sessions.')
                            : context.tr('暂无未归档会话。', 'No unarchived sessions.'),
                        textAlign: TextAlign.center,
                      ),
                    ),
                    if (filtered && catalog.sessions.isNotEmpty)
                      TextButton(
                        onPressed: () {
                          _setNavigationQuery('');
                          setState(() {
                            _projectId = null;
                            _includeArchived = false;
                            _onlyActive = false;
                          });
                        },
                        child: Text(context.tr('清除筛选', 'Clear filters')),
                      ),
                  ],
                ),
              ),
          ],
          if (query.isEmpty && widget.node != null) ...[
            if (catalog != null) const Divider(),
            if (widget.welcomeDraft != null)
              _sectionHeading(context.tr('项目', 'Projects'), theme),
            Row(
              children: [
                Expanded(
                  child: _NavigationBranch(
                    title: widget.node!.origin.authority,
                    icon: workNodeIcon,
                    indicator: WorkNodeConnectionIndicator(
                      _connectionStatus.value,
                      route: widget.node!.recovery.route,
                    ),
                    expanded: _nodeOpen,
                    onPressed: () {
                      setState(() => _nodeOpen = !_nodeOpen);
                      unawaited(
                        _setSidebarPreference(
                          'nodeClosed',
                          _nodeOpen ? null : '1',
                        ),
                      );
                    },
                  ),
                ),
                IconButton(
                  tooltip: context.tr('刷新会话', 'Refresh sessions'),
                  onPressed: _busy ? null : refresh,
                  icon: const Icon(LucideIcons300.refreshCw, size: 16),
                ),
                IconButton(
                  tooltip: context.tr('添加项目', 'Add project'),
                  onPressed: _busy || catalog == null
                      ? null
                      : () {
                          closeDrawer?.call();
                          _createProject();
                        },
                  icon: const Icon(LucideIcons300.folderPlus, size: 18),
                ),
              ],
            ),
            if (_connectionStatus.value != WorkNodeConnectionStatus.connected &&
                (authorizationExpired ||
                    (_error != null &&
                        (widget.welcomeDraft != null ||
                            (!reconnecting && widget.node!.keepsHistory)))))
              WorkOfflineNotice(
                syncedAt: _catalogSyncedAt,
                blocked:
                    authorizationExpired ||
                    widget.node!.recovery.blocked != null,
                label:
                    connectionIssue?.label(context) ??
                    (reconnecting
                        ? _connectionStep(context)
                        : WorkConnectionIssue.disconnected.label(context)),
                actionLabel: authorizationExpired
                    ? context.tr('重新登录', 'Sign in again')
                    : context.tr('重连', 'Reconnect'),
                onPressed: authorizationExpired
                    ? () {
                        closeDrawer?.call();
                        (widget.reauthorize ?? _showConnections)();
                      }
                    : reconnecting
                    ? null
                    : refresh,
              ),
            if (widget.openRecentNode != null &&
                widget.recentEntries.length > 1)
              for (final entry in widget.recentEntries.where(
                (entry) => entry.nodeId != widget.node!.nodeId,
              ))
                WorkPanelAction(
                  icon: LucideIcons300.monitor,
                  label: entry.origin.authority,
                  description: _switchingNode == entry.key
                      ? context.tr('正在连接电脑…', 'Connecting to computer…')
                      : null,
                  indicators: [
                    if (_switchingNode == entry.key)
                      const WorkNodeConnectionIndicator(
                        WorkNodeConnectionStatus.connecting,
                      ),
                  ],
                  onPressed: _busy || _switchingNode != null
                      ? null
                      : () => _switchRecent(entry, closeDrawer),
                ),
            if (projects.any((p) => _sidebar.has('archive:${p.id}')))
              WorkPanelAction(
                icon: LucideIcons300.archive,
                label: context.tr('本设备隐藏的项目', 'Projects hidden on this device'),
                onPressed: _archivedProjects,
              ),
            if (_nodeOpen && catalog != null) ...[
              for (final project in projects.where(
                (item) =>
                    (_projectId == null || item.id == _projectId) &&
                    (_includeArchived || !_sidebar.has('archive:${item.id}')),
              )) ...[
                Padding(
                  padding: const EdgeInsetsDirectional.only(start: 12),
                  child: Row(
                    children: [
                      Expanded(
                        child: _NavigationBranch(
                          key: ValueKey('project-${project.id}'),
                          title: project.name,
                          tooltip: project.path,
                          icon:
                              _sidebar.icon('project:${project.id}') ??
                              (_openProjects.contains(project.id)
                                  ? LucideIcons300.folderOpen
                                  : LucideIcons300.folder),
                          indicator: _sidebar.has('pin:${project.id}')
                              ? Icon(
                                  LucideIcons300.pin,
                                  size: 14,
                                  semanticLabel: context.tr('已置顶', 'Pinned'),
                                )
                              : null,
                          onMenu: _busy
                              ? null
                              : (position) => _projectActions(
                                  project,
                                  position,
                                  closeDrawer,
                                ),
                          expanded: _openProjects.contains(project.id),
                          onPressed: () => setState(() {
                            if (!_openProjects.remove(project.id)) {
                              _openProjects.add(project.id);
                            }
                            unawaited(
                              _setSidebarPreference(
                                'expanded:${project.id}',
                                _openProjects.contains(project.id) ? '1' : null,
                              ),
                            );
                          }),
                        ),
                      ),
                      IconButton(
                        tooltip: context.tr(
                          '${project.name}：项目操作',
                          'Project actions for ${project.name}',
                        ),
                        onPressed: _busy
                            ? null
                            : () => _projectActions(project, null, closeDrawer),
                        icon: const Icon(LucideIcons300.ellipsis, size: 17),
                      ),
                      IconButton(
                        tooltip: context.tr(
                          '在 ${project.name} 中新建会话',
                          'New session in ${project.name}',
                        ),
                        onPressed: _busy
                            ? null
                            : () {
                                closeDrawer?.call();
                                _newSession(inProject: project.id);
                              },
                        icon: const Icon(LucideIcons300.plus, size: 17),
                      ),
                    ],
                  ),
                ),
                if (_openProjects.contains(project.id))
                  ..._directoryRows(
                    byProject[project.id] ?? const [],
                    sessionRow,
                  ),
              ],
              if (byProject[null] case final unassigned?) ...[
                Padding(
                  padding: const EdgeInsetsDirectional.only(start: 12),
                  child: _NavigationBranch(
                    title: context.tr('未归属目录', 'Unassigned'),
                    icon: LucideIcons300.folder,
                    expanded: _unassignedOpen,
                    onPressed: () {
                      setState(() => _unassignedOpen = !_unassignedOpen);
                      unawaited(
                        _setSidebarPreference(
                          'unassignedOpen',
                          _unassignedOpen ? '1' : null,
                        ),
                      );
                    },
                  ),
                ),
                if (_unassignedOpen) ..._directoryRows(unassigned, sessionRow),
              ],
            ],
          ],
        ],
      ),
    );
  }

  Iterable<Widget> _directoryRows(
    List<SessionSummary> sessions,
    Widget Function(SessionSummary, {bool inDirectory}) sessionRow,
  ) sync* {
    if (sessions.isEmpty) {
      yield Padding(
        padding: const EdgeInsetsDirectional.fromSTEB(36, 4, 8, 8),
        child: Text(context.tr('此目录暂无会话。', 'No sessions in this folder.')),
      );
    }
    for (final session in sessions) {
      yield Padding(
        padding: const EdgeInsetsDirectional.only(start: 16),
        child: sessionRow(session, inDirectory: true),
      );
    }
  }

  Widget _searchField(ColorScheme colors, TextEditingController controller) {
    final border = OutlineInputBorder(
      borderRadius: BorderRadius.circular(9),
      borderSide: BorderSide(color: colors.outlineVariant),
    );
    return Semantics(
      label: context.tr('搜索会话标题或项目名', 'Search session titles or project names'),
      child: TextField(
        controller: controller,
        contextMenuBuilder: workEditableMenu,
        onChanged: _setNavigationQuery,
        decoration: InputDecoration(
          hintText: context.tr('会话标题或项目名', 'Session title or project name'),
          border: border,
          enabledBorder: border,
          focusedBorder: border.copyWith(
            borderSide: BorderSide(color: colors.onSurfaceVariant),
          ),
          prefixIcon: const Icon(LucideIcons300.search, size: 16),
          suffixIcon: controller.text.isEmpty
              ? null
              : IconButton(
                  tooltip: context.tr('清除搜索', 'Clear search'),
                  onPressed: () => _setNavigationQuery(''),
                  icon: const Icon(LucideIcons300.x),
                ),
        ),
      ),
    );
  }

  Widget _sessionTile(
    SessionSummary session,
    String? projectName,
    ThemeData theme,
    DateTime now, {
    required String keyPrefix,
    bool compact = false,
    bool inDirectory = false,
    VoidCallback? closeDrawer,
  }) {
    final subject = projectName == null
        ? session.title
        : '$projectName · ${session.title}';
    final indicators = _sessionIndicators(session, compact: compact);
    final preview = compact ? null : _previews[session.id];
    final colors = theme.colorScheme;
    final supportingStyle = theme.textTheme.bodySmall?.copyWith(
      color: colors.onSurfaceVariant,
    );
    final selected = session.id == _lastSessionId;
    final unread = _sidebar.has('unread:${session.id}');
    final time = compact ? null : _updatedLabel(session.lastSentAt, now);
    void menu([Offset? position]) =>
        _sessionActions(session, position, closeDrawer);
    return Column(
      children: [
        Material(
          color: selected ? colors.surfaceContainerHighest : colors.surface,
          borderRadius: compact ? workControlRadius : null,
          child: Row(
            children: [
              IconButton(
                onPressed: _busy ? null : () => menu(),
                tooltip: context.tr(
                  '$subject：会话操作',
                  'Session actions for $subject',
                ),
                style: IconButton.styleFrom(
                  minimumSize: const Size.square(44),
                  padding: EdgeInsets.zero,
                ),
                icon: Semantics(
                  container: session.pinned,
                  label: session.pinned ? context.tr('已置顶', 'Pinned') : null,
                  child: Ink(
                    width: 26,
                    height: 26,
                    decoration: BoxDecoration(
                      color: session.pinned
                          ? colors.primaryContainer
                          : compact
                          ? Colors.transparent
                          : colors.surfaceContainer,
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Icon(
                      _sidebar.icon('session:${session.id}') ??
                          (session.pinned
                              ? LucideIcons300.pin
                              : LucideIcons300.messageCircle),
                      size: 14,
                      color: session.pinned
                          ? colors.primary
                          : colors.onSurfaceVariant,
                    ),
                  ),
                ),
              ),
              Expanded(
                child: Semantics(
                  selected: selected,
                  button: true,
                  child: InkWell(
                    key: ValueKey(
                      keyPrefix == 'recent'
                          ? session.id
                          : '$keyPrefix-${session.id}',
                    ),
                    onTap: () {
                      closeDrawer?.call();
                      _openConversation(session);
                    },
                    onLongPress: _busy ? null : () => menu(),
                    onSecondaryTapUp: _busy
                        ? null
                        : (event) => menu(event.globalPosition),
                    child: Padding(
                      padding: EdgeInsetsDirectional.fromSTEB(
                        2,
                        compact ? 4 : 10,
                        4,
                        compact ? 4 : 10,
                      ),
                      child: ConstrainedBox(
                        constraints: const BoxConstraints(minHeight: 40),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          mainAxisAlignment: MainAxisAlignment.center,
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            LayoutBuilder(
                              builder: (context, constraints) => Row(
                                crossAxisAlignment: compact
                                    ? CrossAxisAlignment.center
                                    : CrossAxisAlignment.start,
                                children: [
                                  Expanded(
                                    child: Text(
                                      session.title,
                                      maxLines: 2,
                                      overflow: TextOverflow.ellipsis,
                                      style: theme.textTheme.titleSmall
                                          ?.copyWith(
                                            fontSize: 15,
                                            fontWeight:
                                                compact && !selected && !unread
                                                ? FontWeight.w500
                                                : FontWeight.w700,
                                            color: unread
                                                ? colors.primary
                                                : null,
                                          ),
                                    ),
                                  ),
                                  if (compact && indicators.isNotEmpty) ...[
                                    const SizedBox(width: 6),
                                    ...indicators,
                                  ],
                                  if (time != null) ...[
                                    const SizedBox(width: 6),
                                    ConstrainedBox(
                                      constraints: BoxConstraints(
                                        maxWidth: constraints.maxWidth * 0.38,
                                      ),
                                      child: Text(
                                        time,
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: supportingStyle,
                                        textAlign: TextAlign.end,
                                      ),
                                    ),
                                  ],
                                ],
                              ),
                            ),
                            if ((!compact && indicators.isNotEmpty) ||
                                !inDirectory)
                              Row(
                                spacing: 4,
                                children: [
                                  if (!compact) ...indicators,
                                  if (!inDirectory)
                                    Expanded(
                                      child: _sessionLocation(
                                        session,
                                        projectName,
                                      ),
                                    ),
                                ],
                              ),
                            if (preview != null)
                              Text(
                                preview,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: supportingStyle,
                              ),
                          ],
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
        if (!compact) const Divider(),
      ],
    );
  }

  String? _updatedLabel(int timestamp, DateTime now) {
    if (timestamp <= 0 || timestamp > 8640000000000000) return null;
    final date = DateTime.fromMillisecondsSinceEpoch(timestamp);
    final day = DateTime.utc(date.year, date.month, date.day);
    final today = DateTime.utc(now.year, now.month, now.day);
    return switch (today.difference(day).inDays) {
      0 => MaterialLocalizations.of(context).formatTimeOfDay(
        TimeOfDay.fromDateTime(date),
        alwaysUse24HourFormat: true,
      ),
      1 => context.tr('昨天', 'Yesterday'),
      >= 2 && <= 6 => context.tr(
        const ['周一', '周二', '周三', '周四', '周五', '周六', '周日'][date.weekday - 1],
        const ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'][date.weekday -
            1],
      ),
      _ when date.year == now.year => '${date.month}/${date.day}',
      _ => MaterialLocalizations.of(context).formatCompactDate(date),
    };
  }
}

int _compareSessions(SessionSummary a, SessionSummary b) {
  if (a.pinned != b.pinned) return a.pinned ? -1 : 1;
  final bySent = b.lastSentAt.compareTo(a.lastSentAt);
  return bySent != 0 ? bySent : a.id.compareTo(b.id);
}

bool _matchesSession(
  SessionSummary session,
  String? projectName,
  String query,
) =>
    query.isEmpty ||
    session.title.toLowerCase().contains(query) ||
    projectName?.toLowerCase().contains(query) == true;

Widget _sectionHeading(String title, ThemeData theme) => Padding(
  padding: const EdgeInsetsDirectional.fromSTEB(2, 16, 0, 6),
  child: Semantics(
    header: true,
    child: Text(
      title,
      style: theme.textTheme.labelLarge?.copyWith(
        color: theme.colorScheme.onSurfaceVariant,
        fontWeight: FontWeight.w700,
      ),
    ),
  ),
);

class _NavigationBranch extends StatelessWidget {
  const _NavigationBranch({
    super.key,
    required this.title,
    required this.icon,
    required this.expanded,
    required this.onPressed,
    this.tooltip,
    this.indicator,
    this.onMenu,
  });

  final String title;
  final IconData icon;
  final Widget? indicator;
  final ValueChanged<Offset?>? onMenu;
  final bool expanded;
  final VoidCallback onPressed;
  final String? tooltip;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final row = Semantics(
      expanded: expanded,
      child: TextButton(
        onPressed: onPressed,
        onLongPress: onMenu == null ? null : () => onMenu!(null),
        style: TextButton.styleFrom(
          minimumSize: const Size(44, 48),
          padding: const EdgeInsets.symmetric(horizontal: 6),
          foregroundColor: colors.onSurface,
        ),
        child: Row(
          spacing: 8,
          children: [
            Icon(
              expanded
                  ? LucideIcons300.chevronDown
                  : LucideIcons300.chevronRight,
              size: 14,
              color: colors.onSurfaceVariant,
            ),
            Icon(icon, size: 16, color: colors.onSurfaceVariant),
            Expanded(
              child: Text(title, maxLines: 1, overflow: TextOverflow.ellipsis),
            ),
            ?indicator,
          ],
        ),
      ),
    );
    final target = onMenu == null
        ? row
        : GestureDetector(
            onSecondaryTapUp: (event) => onMenu!(event.globalPosition),
            child: row,
          );
    return tooltip == null ? target : Tooltip(message: tooltip!, child: target);
  }
}

class _ConversationReveal extends StatefulWidget {
  const _ConversationReveal({super.key, required this.child});

  final Widget child;

  @override
  State<_ConversationReveal> createState() => _ConversationRevealState();
}

class _ConversationRevealState extends State<_ConversationReveal>
    with SingleTickerProviderStateMixin {
  late final _controller = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 190),
  );
  late final _curve = CurvedAnimation(
    parent: _controller,
    curve: Curves.easeOutCubic,
  );
  late final _slide = Tween(
    begin: const Offset(0.035, 0),
    end: Offset.zero,
  ).animate(_curve);
  bool _started = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    if (MediaQuery.of(context).disableAnimations) {
      _controller.value = 1;
    } else {
      _controller.forward();
    }
  }

  @override
  void dispose() {
    _curve.dispose();
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => FadeTransition(
    opacity: _curve,
    child: SlideTransition(position: _slide, child: widget.child),
  );
}

class _NameDialog extends StatefulWidget {
  const _NameDialog({
    required this.heading,
    required this.label,
    this.initialValue = '',
    this.description,
    this.projectParent,
    this.maxLength = 120,
  });
  final String heading;
  final String label;
  final String initialValue;
  final String? description;
  final String? projectParent;
  final int? maxLength;

  @override
  State<_NameDialog> createState() => _NameDialogState();
}

class _NameDialogState extends State<_NameDialog> {
  late final _controller = TextEditingController(text: widget.initialValue);

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  String get _name => _controller.text.trim();
  bool get _invalidFolder =>
      widget.projectParent != null &&
      (_name.endsWith('.') || RegExp(r'[/\\:\x00-\x1f\x7f]').hasMatch(_name));

  void _submit() {
    if (_name.isNotEmpty && !_invalidFolder) Navigator.pop(context, _name);
  }

  @override
  Widget build(BuildContext context) => WorkDialog(
    title: widget.heading,
    content: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (widget.description case final path?)
          Padding(
            padding: const EdgeInsets.only(bottom: 12),
            child: Text(path),
          ),
        TextField(
          controller: _controller,
          contextMenuBuilder: workEditableMenu,
          autofocus: true,
          maxLength: widget.maxLength,
          onChanged: widget.projectParent == null
              ? null
              : (_) => setState(() {}),
          onSubmitted: (_) => _submit(),
          decoration: InputDecoration(
            labelText: widget.label,
            errorText: _invalidFolder
                ? context.tr('请输入单个有效的文件夹名称', 'Enter one valid folder name')
                : null,
          ),
        ),
        if (widget.projectParent case final parent?) ...[
          Text(
            context.tr('保存路径', 'Save path'),
            style: Theme.of(context).textTheme.labelMedium,
          ),
          Text(
            _name.isEmpty || _invalidFolder
                ? parent
                : _projectDestination(parent, _name),
            textDirection: TextDirection.ltr,
          ),
        ],
      ],
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: Text(context.tr('取消', 'Cancel')),
      ),
      FilledButton(
        onPressed:
            widget.projectParent != null && (_invalidFolder || _name.isEmpty)
            ? null
            : _submit,
        child: Text(context.tr('保存', 'Save')),
      ),
    ],
  );
}
