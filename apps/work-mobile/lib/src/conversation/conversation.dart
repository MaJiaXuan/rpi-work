import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart' show defaultTargetPlatform, listEquals;
// Keep the framework Material theme shared with the Markdown renderer.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart'
    show RenderAbstractViewport, ScrollDirection;
import 'package:flutter/services.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import '../node/work_node.dart';
import '../runtime_defaults.dart';
import '../session_status.dart';
import '../work_controls.dart';
import '../work_language.dart';
import '../work_notice.dart';
import '../work_preferences.dart';
import '../work_settings.dart';
import '../work_theme.dart';
import '../workspace_welcome.dart' show WorkComposerKeyboard;
import 'delivery_window.dart';
import 'draft_attachment.dart';
import 'attachment_tile.dart';
import 'draft_store.dart';
import 'external_drop.dart';
import 'execution_trace.dart';
import 'history_rail.dart';
import 'live_questions.dart';
import 'message_queue.dart';
import 'question_history.dart';
import 'read_aloud.dart';
import 'runtime_panel.dart';
import 'agent_model_picker.dart';
import 'session_actions.dart';
import 'skill_prompt.dart';
import 'tool_icons.dart';
import 'transcript.dart';

part 'goal_strip.dart';

typedef _ConversationText = (String, String);
typedef _ToolCardKey = (ChatMessage, ExecutionDuration?, WorkLanguage?);
typedef _SessionShortcut = ({IconData icon, String label, VoidCallback? open});
typedef _StatusAction = ({String label, IconData icon, VoidCallback run});

enum _AttachmentRead { empty, added, failed }

class SessionSubmission extends ChangeNotifier {
  SessionSubmission({this._writer});
  final DraftWriter? _writer;
  final _turnTiming = SessionTurnTiming();
  bool _restoring = false;
  bool _checkDelivery = false;
  bool _missingFiles = false;
  bool get _needsConfirmation => _checkDelivery || _missingFiles;
  bool _submittingDraft = false;

  Future<void> restoreDraft({required VoidCallback onError}) async {
    final writer = _writer;
    if (writer == null || hasDraft || _restoring) return;
    _restoring = true;
    final revision = draftRevision;
    try {
      final saved = await writer.restore();
      if (revision != draftRevision || hasDraft) return;
      draft = saved.text;
      _attachments.addAll(saved.files);
      for (final item in saved.followUps) {
        _priorityQueue.add(
          PriorityMessage(
            item.text,
            local: item,
            stage: PriorityMessageStage.paused,
          ),
        );
      }
      _checkDelivery = saved.unconfirmed;
      _missingFiles = saved.missingFiles;
      draftRevision++;
    } catch (_) {
      onError();
    } finally {
      _restoring = false;
      notifyListeners();
    }
  }

  void _checkpoint() {
    if (_restoring || _savingFollowUp) return;
    if (!hasDraft && !_submittingDraft) {
      _checkDelivery = false;
      _missingFiles = false;
    }
    _writer?.update(
      DraftSnapshot(
        draft,
        files: _attachments,
        unconfirmed: _checkDelivery || _submittingDraft,
        missingFiles: _missingFiles,
        followUps: _localFollowUps,
      ),
    );
  }

  Future<bool> flushDraft() => _writer?.flush() ?? Future.value(true);

  Future<bool> _beforeDelivery() {
    _submittingDraft = true;
    _checkpoint();
    return flushDraft();
  }

  void _consume(int revision, List<DraftAttachment> files) {
    _checkDelivery = false;
    _missingFiles = false;
    _submittingDraft = false;
    _attachments.removeWhere(files.contains);
    if (revision == draftRevision) changeDraft('');
    _checkpoint();
    unawaited(flushDraft());
  }

  String draft = '';
  int draftRevision = 0;
  // Delivery belongs to one revision. Edits immediately detach the old status.
  int? _failedRevision;
  int? _sendingRevision;
  int? _defaultsRevision;
  int? _firstPromptRevision;
  RuntimeDefaults _welcomeSelection = const RuntimeDefaults();
  final _attachments = <DraftAttachment>[];
  final _reclaimedImages = <ReclaimedQueueImage>[];
  bool? _expandActivities;
  final _activityOverrides = <String, bool>{};
  Object _activityRevision = Object();

  void _setActivities(bool open, {String? id}) {
    if (id == null) {
      _expandActivities = open;
      _activityOverrides.clear();
    } else {
      _activityOverrides[id] = open;
    }
    _activityRevision = Object();
  }

  bool _readingAttachments = false;
  final _localPrompts = <_PendingPrompt>[];
  _PendingPrompt? _activePrompt;
  _PendingPrompt? _queuedPrompt;
  Set<String>? _priorQueueIds;
  final _priorityQueue = <PriorityMessage>[];
  bool _savingFollowUp = false;
  bool _transferringPriority = false;
  bool _changingGoal = false;
  void _setChangingGoal(bool value) {
    _changingGoal = value;
    notifyListeners();
  }

  List<LocalFollowUp> get _localFollowUps => [
    for (final entry in _priorityQueue) ?entry.local,
  ];

  // Commit a single manifest before consuming any text or attachment.
  Future<bool> _defer(LocalFollowUp item) async {
    final writer = _writer;
    if (writer == null || _savingFollowUp) return false;
    final revision = draftRevision;
    _savingFollowUp = true;
    notifyListeners();
    writer.update(DraftSnapshot('', followUps: [..._localFollowUps, item]));
    final saved = await writer.flush();
    _savingFollowUp = false;
    if (saved) {
      _priorityQueue.add(PriorityMessage(item.text, local: item));
      _consume(revision, item.files);
    }
    refresh();
    return saved;
  }

  final _runtimeChoices = <RuntimePicker, RuntimeChoice>{};
  RuntimeChoice? _unverifiedRuntimeChoice;
  bool _writingRuntimeChoice = false;
  (String, String)? _runtimeNotice;

  bool get _runtimeBlocksSend =>
      _writingRuntimeChoice ||
      _unverifiedRuntimeChoice != null ||
      _runtimeChoices.isNotEmpty;

  void _prioritize(PriorityMessage message) {
    _priorityQueue.remove(message);
    final firstIsSending =
        _priorityQueue.firstOrNull?.stage == PriorityMessageStage.sending;
    _priorityQueue.insert(firstIsSending ? 1 : 0, message);
    message.prioritized = true;
    message.stage = PriorityMessageStage.waiting;
    refresh();
  }

  void _removePriority(PriorityMessage message) {
    if (_priorityQueue.remove(message)) refresh();
  }

  void _keepQueueCopy(PriorityMessage message) {
    _priorityQueue.add(message);
    refresh();
  }

  void _restoreQueuedDraft(String text) {
    changeDraft(draft.isEmpty ? text : '$draft\n\n$text');
  }

  bool get _hasContent => draft.trim().isNotEmpty || _attachments.isNotEmpty;
  bool get hasDraft => _hasContent || _reclaimedImages.isNotEmpty;
  bool get hasUnsentContent =>
      hasDraft || _priorityQueue.any((item) => item.local != null);
  // Only already requested work may keep a session alive. Unsent drafts,
  // recovered/paused items and ambiguous writes must never trigger a retry.
  bool get needsDelivery =>
      sending ||
      _savingFollowUp ||
      _transferringPriority ||
      (!unknown &&
          _unverifiedRuntimeChoice == null &&
          !queueOutcomeUnknown &&
          switch (_priorityQueue.firstOrNull?.stage) {
            PriorityMessageStage.waiting ||
            PriorityMessageStage.sending => true,
            _ => false,
          });

  bool get _waitingLocal {
    final first = _priorityQueue.firstOrNull;
    return first?.local != null && first?.stage != PriorityMessageStage.paused;
  }

  bool get stopBlocked =>
      _stopping ||
      _awaitingStop ||
      unknown ||
      queueOutcomeUnknown ||
      _unverifiedRuntimeChoice != null;

  bool _stopping = false;
  bool _awaitingStop = false;
  int _stopReceipt = 0;
  int _settlements = 0;

  // The acknowledgement belongs to this session even if its screen closes.
  Future<void> stopRun(
    WorkNode node,
    String id, {
    required bool recoverQueue,
  }) async {
    if (stopBlocked) return;
    _stopping = true;
    final settled = _settlements;
    refresh();
    try {
      if (recoverQueue) {
        final recovery = await node.abortWithQueueRecovery(id);
        _reclaimedImages.addAll(
          recovery.messages.expand((message) => message.images),
        );
        changeDraft(recovery.prependTo(draft));
      } else {
        await node.abort(id);
      }
      if (settled == _settlements) {
        _awaitingStop = true;
        _stopReceipt++;
      }
    } finally {
      _stopping = false;
      refresh();
    }
  }

  // The optimistic bubble owns the visible copy. Keep this revision intact
  // for persistence and recovery until a receipt or a fresh read resolves it.
  bool get _draftInTimeline {
    final prompt = _localPrompts.lastOrNull;
    return prompt != null &&
        !prompt.accepted &&
        prompt.draftRevision == draftRevision;
  }

  String get _editorText => _draftInTimeline ? '' : draft;

  List<DraftAttachment> get _editorAttachments {
    // These files still belong to the pending message if the user starts
    // typing a new draft before the receipt arrives.
    final pending = _localPrompts.lastOrNull;
    if (pending == null || pending.accepted || pending.draftFiles.isEmpty) {
      return _attachments;
    }
    return _attachments
        .where((file) => !pending.draftFiles.contains(file))
        .toList();
  }

  void changeDraft(String value) {
    // Typing the same words again in a cleared editor is a new revision.
    if (draft == value && !_draftInTimeline) return;
    draft = value;
    draftRevision++;
    refresh();
  }

  void importWelcomeDraft(DraftSnapshot snapshot) {
    draft = snapshot.text;
    _attachments.addAll(snapshot.files);
    _missingFiles = snapshot.missingFiles;
    draftRevision++;
    refresh();
  }

  void prepareFirstPrompt(
    String value, {
    RuntimeDefaults selection = const RuntimeDefaults(),
    bool send = true,
  }) {
    changeDraft(value);
    _defaultsRevision = draftRevision;
    if (send) {
      _firstPromptRevision = draftRevision;
    } else {
      _failedRevision = draftRevision;
    }
    _welcomeSelection = selection;
  }

  void refresh() {
    _checkpoint();
    notifyListeners();
  }

  bool sending = false;
  bool unknown = false;
  bool get queueOutcomeUnknown => _queuedPrompt != null;
  int? cursor;
}

class _PendingPrompt {
  _PendingPrompt(this.message, Transcript transcript)
    : cursor = transcript.cursor,
      anchor = transcript.lastDisplayMessage {
    takeEcho(transcript, <ChatMessage>{});
  }

  final ChatMessage message;
  final ChatMessage? anchor;
  final int cursor;
  bool accepted = false;
  bool steer = false;
  int? draftRevision;
  List<DraftAttachment> draftFiles = const [];
  VoidCallback? consumeDraft;
  final receipt = Completer<bool>();

  void finishWithoutConfirmation() {
    consumeDraft = null;
    if (!receipt.isCompleted) receipt.complete(false);
  }

  void confirm() {
    if (accepted) return;
    accepted = true;
    consumeDraft?.call();
    consumeDraft = null;
    receipt.complete(true);
  }

  final _seenIds = <String>{};
  int _seenAnonymous = 0;

  bool isAnchor(ChatMessage entry) {
    final previous = anchor;
    return previous != null &&
        (identical(entry, previous) ||
            (previous.id != null &&
                entry.id == previous.id &&
                entry.role == previous.role));
  }

  // Some nodes acknowledge a prompt without echoing it. Before the timeline
  // is replaced, remember the first row after it as a second placement hint.
  (String, String)? _following;

  void rememberFollowing(Transcript? transcript) {
    if (_following != null || transcript == null) return;
    final rows = transcript.timelineRows;
    final before = anchor == null
        ? -1
        : rows.lastIndexWhere((row) => isAnchor(row.message));
    if (before < 0 && (anchor != null || transcript.hasMore)) return;
    if (before + 1 >= rows.length) return;
    final next = rows[before + 1].message;
    if (next.id case final id?) _following = (next.role, id);
  }

  int? positionIn(
    List<TranscriptRow> rows, {
    required bool hasMore,
    required bool active,
  }) {
    if (anchor != null) {
      final before = rows.lastIndexWhere((row) => isAnchor(row.message));
      if (before >= 0) return before + 1;
    }
    if (_following case final following?) {
      final after = rows.indexWhere(
        (row) => (row.message.role, row.message.id) == following,
      );
      if (after >= 0) return after;
    }
    if (anchor == null && (!hasMore || (active && _following == null))) {
      return 0;
    }
    // A missing anchor in a bounded snapshot is not the end of the chat.
    // Leave the local copy available for an earlier page and late echoes.
    return !accepted || (active && _following == null && rows.isEmpty)
        ? rows.length
        : null;
  }

  bool takeEcho(
    Transcript transcript,
    Set<ChatMessage> claimed, {
    bool preview = false,
  }) {
    final messages = transcript.messages;
    final after = anchor == null ? -1 : messages.lastIndexWhere(isAnchor);
    var anonymous = 0;
    ChatMessage? echo;
    for (final (index, entry) in transcript.matchingUserPrompts(message)) {
      final id = entry.id;
      final unseen = id == null
          ? ++anonymous > _seenAnonymous
          : preview
          ? !_seenIds.contains(id)
          : _seenIds.add(id);
      if (unseen && index > after && !claimed.contains(entry)) echo = entry;
    }
    if (!preview && anonymous > _seenAnonymous) _seenAnonymous = anonymous;
    return echo != null && claimed.add(echo);
  }
}

class ConversationScreen extends StatefulWidget {
  const ConversationScreen({
    super.key,
    required this.node,
    required this.session,
    required this.submission,
    required this.close,
    this.switchSession,
    this.startAgent,
    this.showSettings,
    this.drawer,
    this.sidebar,
    this.projectPane,
    this.sessionTabs,
    this.toggleSidebar,
    this.scaffoldKey,
    this.aggregateTools = true,
    this.sessionStatusChanged,
    this.turnCompleted,
    this.previewChanged,
    this.openProject,
    this.openProjectLink,
    this.forkFromQuestion,
    required this.authorizationLost,
    this.authorizationRevision = 0,
    this.reauthorize,
  });

  final WorkNode node;
  final SessionSummary session;
  final SessionSubmission submission;
  final VoidCallback close;
  final VoidCallback? switchSession;
  final ValueChanged<String>? startAgent;
  final VoidCallback? showSettings;
  final Widget? drawer;
  final Widget? sidebar;
  final Widget? projectPane;
  final Widget? sessionTabs;
  final VoidCallback? toggleSidebar;
  final GlobalKey<ScaffoldState>? scaffoldKey;
  final bool aggregateTools;
  final ValueChanged<String?>? sessionStatusChanged;
  final VoidCallback? turnCompleted;
  final ValueChanged<String>? previewChanged;
  final VoidCallback? openProject;
  final bool Function(String? href)? openProjectLink;
  final Future<void> Function(String entryId)? forkFromQuestion;
  final VoidCallback authorizationLost;
  final int authorizationRevision;
  final VoidCallback? reauthorize;

  @override
  State<ConversationScreen> createState() => _ConversationScreenState();
}

class _TimelineItems {
  final items = <({Key key, WidgetBuilder builder})>[];
  final indices = <Key, int>{};
  final questions = <HistoryMark>[];
  final loadedIds = <String>{};

  void add(Key key, WidgetBuilder builder) {
    indices[key] = items.length;
    items.add((key: key, builder: builder));
  }
}

class _ConversationScreenState extends State<ConversationScreen>
    with WidgetsBindingObserver {
  late final _draft = TextEditingController(text: _submission._editorText);
  final _draftFocus = FocusNode();
  final _scroll = ScrollController(keepScrollOffset: false);
  final _replyUpdates = ValueNotifier(0);
  final _toolUpdates = ValueNotifier(0);
  final _toolRowUpdates = <String, ValueNotifier<int>>{};
  bool _scrollScheduled = false;
  final _queueUpdates = ValueNotifier(0);
  final _goalUpdates = ValueNotifier(0);
  late final _trace = ExecutionTrace(timing: _submission._turnTiming);
  late final _scaffold = widget.scaffoldKey ?? GlobalKey<ScaffoldState>();
  late final Future<Uint8List> Function(String)? _loadProjectImage =
      widget.session.projectId == null ? null : _projectImage;
  RuntimeSummary? _runtimeSummary;
  Map<(String, String), RuntimeModel> _runtimeModels = const {};
  RuntimeConfiguration? _agentConfig;
  String _backend = 'rpi';
  int _runtimeRevision = 0;
  static const _latestDistance = 120.0;
  bool _showLatest = false;
  bool _earlierScheduled = false;
  Object? _pendingExpansion;
  bool _correctingExpansion = false;
  static const _readingChannel = MethodChannel('rpi_work/reading_mode');
  LocalHistoryEntry? _readingEntry;
  bool get _reading => _readingEntry != null;
  bool _showHistoryRail = false;
  bool _loadingHistoryMarks = false;
  Key? _historyAnchor;
  ({Record key, _TimelineItems layout})? _cachedTimeline;
  int _historyLatestRevision = 0;
  final _olderQuestions = <QuestionSummary>[];
  final _historyPreviews = Expando<(WorkLanguage?, String)>();
  String? _historyLeaf;
  String? _historyBefore;
  bool _historyEnd = false;
  bool _historyUnavailable = false;
  StreamSubscription<WireEvent>? _live;
  Timer? _syncDeadline;
  Timer? _retryUnlock;
  Timer? _restoredNotice;
  Timer? _latencyTimer;
  final _latency = ValueNotifier<Duration?>(null);
  _ConversationText? _syncStep;
  bool _showSyncProgress = false;
  bool get _canRefresh => _retryUnlock?.isActive != true;
  String? _epoch;
  bool _incremental = false;
  NodeRecovery get _link => widget.node.recovery;
  Timer? _receiptTimer;
  bool _readingQueueReceipt = false;
  int? _readbackGeneration;
  Transcript? _transcript;
  bool _showingCache = false;
  SessionAccess? _access;
  String? _runtimeStatus;
  bool _pendingResume = false;
  bool _canContinueRun = false;
  bool _runInterrupted = false;
  String? _runError;
  DateTime? _lastSync;
  _ConversationText? _connectionError;
  _ConversationText? _actionError;
  String? _dialogRequest;
  bool _loading = true;
  bool _online = false;
  bool _opened = false;
  bool _verifyOpen = false;
  bool _active = true;
  bool get _stopping => _submission._stopping;
  late int _stopReceipt;
  bool _cancelRequested = false;
  bool _canReadState = false;
  bool _composerFocused = false;
  bool _nodeSupportsFork = false;
  int? _firstPromptRevision;
  int _generation = 0;
  static const _maxIncrementalReplay = 200;
  int _limit = 80;
  int _targetSeq = 0;

  String get _id => widget.session.id;
  SessionSubmission get _submission => widget.submission;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _link.listen(_linkChanged);
    _firstPromptRevision = _submission._firstPromptRevision;
    _submission._firstPromptRevision = null;
    _draft.addListener(_draftUpdated);
    _stopReceipt = _submission._stopReceipt;
    _cancelRequested = _submission._awaitingStop;
    _submission.addListener(_submissionChanged);
    _scheduleImageRecovery();
    _scroll.addListener(_updateLatestShortcut);
    unawaited(initializeReplyAutoRead());
    if (widget.node.keepsHistory) unawaited(_restoreSnapshot());
    unawaited(_sync());
  }

  @override
  void didUpdateWidget(covariant ConversationScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.authorizationRevision != oldWidget.authorizationRevision) {
      _epoch = null;
      _cancelLive();
    }
    if (widget.node != oldWidget.node) {
      oldWidget.node.recovery.remove(_linkChanged);
      _link.listen(_linkChanged);
      _epoch = null;
      _opened = false;
    }
    if (_active &&
        (widget.node != oldWidget.node ||
            oldWidget.authorizationRevision != widget.authorizationRevision)) {
      unawaited(_sync());
    }
  }

  Future<void> _restoreSnapshot() async {
    final snapshot = await widget.node.cachedSnapshot(_id);
    if (!mounted || _transcript != null || snapshot == null) return;
    final projection = Transcript.fromSnapshot(snapshot);
    setState(() {
      _transcript = projection;
      _showingCache = true;
      _lastSync = snapshot.syncedAt;
    });
    _trace.replace(snapshot, messages: projection.messages, cached: true);
    widget.previewChanged?.call(projection.latestPreview);
  }

  bool _composing = false;
  bool _editingTextOnly = false;
  void _draftUpdated() {
    final composing = !_draft.value.composing.isCollapsed;
    if (composing != _composing) setState(() => _composing = composing);
    if (_caughtUp && _link.heartbeat.inSeconds == 20) {
      _link.liveActivity(_id, running: _transcript?.running == true);
    }
    final text = _draft.text;
    if (text == _submission._editorText) return;
    // The controller already updates the editor. Only content transitions
    // affect the surrounding controls. Keep checkpointing every edit.
    _editingTextOnly =
        _deliveryStatus == null &&
        _submission._hasContent ==
            (text.trim().isNotEmpty || _submission._attachments.isNotEmpty);
    try {
      _submission.changeDraft(text);
    } finally {
      _editingTextOnly = false;
    }
  }

  void _syncDraftEditor() {
    final text = _submission._editorText;
    if (_draft.text == text) return;
    _draft.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
  }

  void _submissionChanged() {
    if (!mounted) return;
    _updateDeliveryWindow();
    if (_stopReceipt != _submission._stopReceipt) {
      _stopReceipt = _submission._stopReceipt;
      _queueUpdates.value++;
      if (_transcript?.running != false) {
        _cancelRequested = true;
        _reportSessionStatus();
      }
    }
    _scheduleImageRecovery();
    _syncDraftEditor();
    if (!_editingTextOnly) setState(() {});
    _scheduleReadback();
    _schedulePendingWork();
  }

  @override
  void dispose() {
    final readingEntry = _readingEntry;
    if (readingEntry != null) {
      _readingEntry = null;
      readingEntry.remove();
      unawaited(_setReadingSystemUi(false));
    }
    _interruptEntry();
    _deliveryCheck?.cancel();
    _delivery.end();
    WidgetsBinding.instance.removeObserver(this);
    _link.remove(_linkChanged);
    _link.liveActivity(_id, running: false, viewing: false);
    _cancelSyncTimers();
    _receiptTimer?.cancel();
    _cancelLive();
    _rememberPromptPosition();
    _submission.removeListener(_submissionChanged);
    unawaited(_submission.flushDraft());
    _draftFocus.dispose();
    _draft.dispose();
    _scroll.dispose();
    _latency.dispose();
    _replyUpdates.dispose();
    _toolUpdates.dispose();
    for (final updates in _toolRowUpdates.values) {
      updates.dispose();
    }
    _queueUpdates.dispose();
    _goalUpdates.dispose();
    _trace.dispose();
    stopAutoRead(sessionId: _id);
    super.dispose();
  }

  bool _hidden = false;
  Timer? _deliveryCheck;
  late final _delivery = DeliveryWindow(() {
    if (mounted && _hidden) _pauseConversation();
  });

  bool get _waitingForDelivery =>
      _submission.needsDelivery &&
      _submission._priorityQueue.firstOrNull?.stage ==
          PriorityMessageStage.waiting;

  void _updateDeliveryWindow() {
    if (!_submission.needsDelivery) {
      _deliveryCheck?.cancel();
      _deliveryCheck = null;
      _delivery.end();
      if (_hidden) _pauseConversation();
    } else if (!_hidden &&
        _active &&
        defaultTargetPlatform == TargetPlatform.android &&
        (_waitingForDelivery ||
            _submission._savingFollowUp ||
            _submission._transferringPriority)) {
      // Android can already disallow a foreground service by the time Flutter
      // reports inactive. Start while the user is still queuing the follow-up.
      _delivery.start();
    }
  }

  void _scheduleDeliveryCheck() {
    if (!_hidden ||
        !_active ||
        !_delivery.held ||
        !_waitingForDelivery ||
        _deliveryCheck != null) {
      return;
    }
    _deliveryCheck = Timer(const Duration(seconds: 5), _checkLockedSession);
  }

  // No frames are produced while locked. A live socket may also silently miss
  // settlement. A summary can request a resync but never authorizes a send.
  Future<void> _checkLockedSession() async {
    final generation = _generation;
    final timer = _deliveryCheck;
    bool current() =>
        _current(generation) &&
        _hidden &&
        _delivery.held &&
        _waitingForDelivery &&
        _caughtUp &&
        !_submission.sending &&
        !_submission._writingRuntimeChoice &&
        !_checkingPriorQueue;
    try {
      if (!current()) return;
      final transcript = _transcript!;
      if (!transcript.running || transcript.dialogs.isNotEmpty) return;
      final summary = await widget.node.getSession(_id);
      if (!current() || !transcript.running || transcript.dialogs.isNotEmpty) {
        return;
      }
      if (summary.lastSeq >= transcript.cursor &&
          const {'idle', 'ready'}.contains(catalogSessionStatus(summary)) &&
          !summary.pendingResume) {
        await _sync();
      }
    } on NodeException catch (error) {
      if (current() &&
          !_link.tolerateReadFailure(error) &&
          (error is TransportFailure ||
              error is NodeCertificateException ||
              error.authorizationLost)) {
        _liveFailed(generation, error);
      }
    } finally {
      if (identical(timer, _deliveryCheck)) {
        _deliveryCheck = null;
        if (mounted) _scheduleDeliveryCheck();
      }
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) {
      if (_access?.clientProfiles == true) {
        widget.node.setAppToolPresence(_id, true);
      }
      final wasHidden = _hidden;
      _hidden = false;
      _deliveryCheck?.cancel();
      _deliveryCheck = null;
      if (defaultTargetPlatform != TargetPlatform.android ||
          !_waitingForDelivery) {
        _delivery.end();
      }
      if (_active) {
        if (wasHidden && _caughtUp) {
          unawaited(_sampleLatency());
          _queueUpdates.value++;
          if (_waitingForDelivery &&
              !_submission.sending &&
              !_checkingPriorQueue &&
              !_submission._writingRuntimeChoice) {
            unawaited(_sync(resume: true));
          }
        }
        return;
      }
      _active = true;
      _link.resume();
      unawaited(_sync(resume: true));
      return;
    }
    if (state == AppLifecycleState.detached) {
      _delivery.end();
      _pauseConversation();
      return;
    }
    if (!_active) return;
    // Request background time while the activity is still visible. A normal
    // conversation with nothing to deliver still suspends on screen lock.
    if (!_hidden && _submission.needsDelivery) _delivery.start();
    if (state == AppLifecycleState.hidden ||
        state == AppLifecycleState.paused) {
      _hidden = true;
      if (_access?.clientProfiles == true) {
        widget.node.setAppToolPresence(_id, false);
      }
      _interruptEntry();
      stopAutoRead(sessionId: _id);
      if (_delivery.held) {
        _scheduleDeliveryCheck();
      } else {
        _pauseConversation();
      }
    }
  }

  void _pauseConversation() {
    if (_access?.clientProfiles == true) {
      widget.node.setAppToolPresence(_id, false);
    }
    if (!_active) return;
    _active = false;
    _deliveryCheck?.cancel();
    _deliveryCheck = null;
    _link.suspend();
    _trace.interrupt();
    _generation++;
    _cancelSyncTimers();
    _receiptTimer?.cancel();
    if (!_link.livePaused || !_caughtUp || !_canReplay) _cancelLive();
    setState(() => _online = false);
  }

  bool _current(int generation) =>
      mounted && _active && generation == _generation;

  void _cancelLive() {
    final live = _live;
    _live = null;
    // Cancellation stops delivery immediately. Socket cleanup can finish
    // independently of the next snapshot and subscription.
    live?.cancel().ignore();
  }

  void _linkChanged(LinkEvent event) {
    if (!mounted || !_active || event == LinkEvent.verified) return;
    if (event == LinkEvent.retry) {
      unawaited(_sync(resume: true));
      return;
    }
    _interruptEntry();
    _generation++;
    _receiptTimer?.cancel();
    _cancelSyncTimers();
    _cancelLive();
    setState(() {
      _online = false;
      _loading = false;
      _connectionError ??= ('连接已断开', 'Connection lost');
    });
    _reportSessionStatus();
  }

  void _setSyncStep(_ConversationText step) {
    // The retry button has a cooldown, but progress should be visible immediately.
    setState(() => _syncStep = step);
  }

  void _cancelSyncTimers() {
    _latencyTimer?.cancel();
    _latencyTimer = null;
    // The notifier can have listeners in the currently mounted header.
    if (_latency.value != null) _latency.value = null;
    _restoredNotice?.cancel();
    _restoredNotice = null;
    _syncStep = null;
    _showSyncProgress = false;
    _syncDeadline?.cancel();
    _syncDeadline = null;
    _retryUnlock?.cancel();
    _retryUnlock = null;
  }

  // A healthy catalog does not guarantee that this session can subscribe.
  // Bound the whole phase, including transport setup and credential renewal.
  void _expectSyncProgress(int generation, Duration limit) {
    _syncDeadline?.cancel();
    _syncDeadline = Timer(limit, () {
      if (!_current(generation) || _caughtUp) return;
      _liveFailed(
        generation,
        const TransportFailure(
          'Session synchronization timed out.',
          LinkFailure.timeout,
        ),
      );
    });
  }

  void _expectReplay(int generation) {
    _syncDeadline?.cancel();
    _syncDeadline = Timer(const Duration(seconds: 8), () {
      if (!_current(generation) || _caughtUp) return;
      _liveFailed(generation, const TranscriptResyncRequired(0));
    });
  }

  Future<void> _manualSync() async {
    if (!_canRefresh) return;
    _epoch = null;
    if (_link.manual()) return;
    await _sync(manual: true);
  }

  // Unconfirmed writes still need the canonical history for receipt checks.
  bool get _canReplay =>
      _epoch != null &&
      _transcript != null &&
      _opened &&
      !_submission.sending &&
      !_submission.unknown &&
      !_submission.queueOutcomeUnknown &&
      (_submission.cursor == null ||
          (_submission._activePrompt?.accepted == true &&
              _transcript!.running)) &&
      !_submission._awaitingStop;

  Future<void> _sync({
    bool resume = false,
    bool manual = false,
    bool forceSnapshot = false,
  }) async {
    if (!_active) return;
    if (!_link.available || _link.waiting || _link.blocked != null) {
      _interruptEntry();
      _cancelLive();
      setState(() {
        _loading = false;
        _online = false;
        _connectionError ??= ('连接已断开', 'Connection lost');
      });
      return;
    }
    final generation = ++_generation;
    _receiptTimer?.cancel();
    _cancelSyncTimers();
    _incremental = resume && _canReplay;
    final probe = _incremental && _live != null && _epoch == _link.ownerEpoch
        ? _link.probeLive(_id)
        : null;
    _showSyncProgress = manual || resume;
    _syncStep = probe != null
        ? ('正在检查上次连接…', 'Checking the previous connection…')
        : ('正在连接电脑…', 'Connecting to the computer…');
    _expectSyncProgress(generation, const Duration(seconds: 35));
    _retryUnlock = Timer(const Duration(seconds: 3), () {
      if (!_current(generation) || _caughtUp) return;
      setState(() {
        if (_online) return;
        _connectionError ??= (
          '会话同步较慢。',
          'Session sync is taking longer than usual.',
        );
        _loading = true;
      });
    });
    _readbackGeneration = _submission.sending ? null : generation;
    final current = _transcript;
    if (probe == null) {
      _cancelLive();
      _link.liveActivity(_id, running: current?.running == true);
    }
    setState(() {
      _loading = true;
      _online = false;
      if (resume && current != null && probe == null) {
        _connectionError ??= ('正在重连…', 'Reconnecting…');
      }
      if (!_incremental) _nodeSupportsFork = false;
    });
    final link = _link;
    var checkingNode = true;
    void reportVerification(NodeVerificationStep step) {
      if (!checkingNode || !_current(generation)) return;
      final secure = widget.node.origin.scheme == 'https';
      _setSyncStep(switch (step) {
        NodeVerificationStep.connecting =>
          widget.node.origin.scheme == 'https'
              ? ('正在连接电脑并验证证书…', 'Connecting and verifying the certificate…')
              : ('正在连接电脑…', 'Connecting to the computer…'),
        NodeVerificationStep.checkingIdentity =>
          secure
              ? (
                  '证书已验证，正在核对电脑身份…',
                  'Certificate verified. Checking computer identity…',
                )
              : (
                  '连接已建立，正在核对电脑身份…',
                  'Connection open. Checking computer identity…',
                ),
        NodeVerificationStep.checkingLogin => (
          '电脑身份已确认，正在验证登录…',
          'Computer verified. Checking sign-in…',
        ),
        NodeVerificationStep.renewingLogin => (
          '电脑身份已确认，正在续签设备登录…',
          'Computer verified. Renewing device sign-in…',
        ),
      });
    }

    link.listenVerification(reportVerification);
    try {
      if (probe != null) {
        await _resumeLive(generation, current!, probe);
        return;
      }
      NodeException? openError;
      if (!_opened) {
        try {
          // A disconnect can lose the response to POST /open. Read the session
          // before attempting another open on a replacement connection.
          if (_verifyOpen) {
            final summary = await widget.node.getSession(_id);
            if (!_current(generation)) return;
            _opened = !const {'offline', 'closed'}.contains(summary.status);
          }
          if (!_opened) {
            _verifyOpen = true;
            await widget.node.openSession(_id);
            if (!_current(generation)) return;
            _opened = true;
          }
          _verifyOpen = false;
        } on NodeException catch (error) {
          if (!_current(generation)) return;
          if (!error.outcomeUnknown && error is! TransportFailure) {
            _verifyOpen = false;
          }
          if (error.authorizationLost ||
              error is TransportFailure ||
              error is NodeCertificateException) {
            rethrow;
          }
          openError = error;
        }
      }
      SessionAccess? access;
      if (openError == null) {
        try {
          _setSyncStep(('正在恢复会话权限…', 'Restoring conversation access…'));
          access = await widget.node.access(_id);
        } on NodeException catch (error) {
          if (error.authorizationLost ||
              error is TransportFailure ||
              error is NodeCertificateException) {
            rethrow;
          }
          openError = error;
        }
      }
      checkingNode = false;
      if (!_current(generation)) return;
      if (openError != null &&
          widget.node.keepsHistory &&
          _transcript != null) {
        _liveFailed(generation, openError);
        return;
      }
      if (!forceSnapshot &&
          !_submission.unknown &&
          access != null &&
          current != null) {
        if (_incremental) {
          _access = access;
          _targetSeq = current.cursor;
          _subscribe(generation, current);
          return;
        }
        // The local transcript already owns the content through its cursor.
        // Check the remote cursor before requesting another message window.
        // Equal cursors need no history read. A newer cursor can be replayed
        // through the live subscription, which requests only missing events.
        final summary = await widget.node.getSession(_id);
        if (!_current(generation)) return;
        final gap = summary.lastSeq - current.cursor;
        if (!const {'offline', 'closed'}.contains(summary.status) &&
            summary.lastSeq >= current.cursor &&
            current.cursor > 0 &&
            _epoch == _link.ownerEpoch &&
            gap <= _maxIncrementalReplay) {
          _access = access;
          _targetSeq = summary.lastSeq;
          _subscribe(generation, current);
          return;
        }
      }
      _incremental = false;
      _epoch = null;
      _setSyncStep(('正在加载聊天记录…', 'Loading messages…'));
      final snapshot = await widget.node.snapshot(
        _id,
        limit: access?.snapshotLimit == true ? _limit : null,
      );
      if (!_current(generation)) return;
      final projection = Transcript.fromSnapshot(snapshot);
      final settlement =
          snapshot.latestSettlement ??
          (snapshot.lastSeq >= widget.session.lastSeq
              ? widget.session.latestSettlement
              : null);
      _rememberPromptPosition();
      setState(() {
        _transcript = projection;
        _showingCache = false;
        _lastSync = snapshot.syncedAt ?? DateTime.now();
        _reconcilePrompts(projection);
        _runtimeStatus = snapshot.status;
        _pendingResume = snapshot.pendingResume;
        _setSettlement(settlement);
        _access = access;
        if (_isAcp && _backend == 'rpi') _backend = 'ACP';
        _targetSeq = snapshot.lastSeq;
        _canReadState =
            _knownState(snapshot.status) || _pendingResume || _canContinueRun;
        // A snapshot alone does not restore the live connection.
        _loading = _connectionError != null && openError == null;
        if (openError != null) {
          _connectionError = workNodeErrorTranslation(openError);
        }
        _settledThrough(snapshot);
        if (!projection.running) {
          _submission._settlements++;
          _submission._awaitingStop = false;
          _cancelRequested = false;
        }
      });
      if (widget.forkFromQuestion != null &&
          _hasNativeHistory &&
          access?.commands.contains('navigate') == true) {
        unawaited(_readForkCapability(generation));
      }
      _reportSessionStatus();
      _trace.replace(
        snapshot,
        messages: projection.messages,
        latestSettlement: settlement,
        replyEntry: projection.latestReplyEntry,
      );
      _toolUpdates.value++;
      unawaited(_refreshRuntimeSummary());
      if (_hasRuntime &&
          access?.commands.contains(RuntimePicker.model.listCommand) == true) {
        unawaited(_refreshRuntimeModels(generation));
      }
      widget.previewChanged?.call(projection.latestPreview);
      if (openError != null) {
        _cancelSyncTimers();
        _interruptEntry();
        if (widget.node.keepsHistory) {
          _liveFailed(generation, openError);
        }
        return;
      }
      _subscribe(generation, projection);
    } on NodeException catch (error) {
      _liveFailed(generation, error);
    } finally {
      link.removeVerification(reportVerification);
    }
  }

  void _subscribe(int generation, Transcript projection) {
    _setSyncStep(('正在握手并恢复实时消息…', 'Handshaking and restoring live messages…'));
    _expectSyncProgress(generation, const Duration(seconds: 15));
    _link.liveActivity(_id, running: projection.running);
    final cursor = projection.cursor;
    _live = widget.node
        .events(
          _id,
          afterSeq: cursor,
          onSubscribed: () => unawaited(_subscriptionReady(generation, cursor)),
        )
        .listen(null, cancelOnError: true);
    _listenLive(generation, projection);
  }

  void _listenLive(int generation, Transcript projection) {
    _live!
      ..onData((event) => _onEvent(generation, projection, event))
      ..onError((Object error) => _liveFailed(generation, error))
      ..onDone(() => _liveFailed(generation, null));
  }

  Future<void> _resumeLive(
    int generation,
    Transcript projection,
    Future<bool> probe,
  ) async {
    final cursor = projection.cursor;
    // Check access before draining buffered events. Keep actions disabled until
    // this socket answers the new ping and the transcript reaches the summary.
    late SessionAccess access;
    late SessionSummary summary;
    await Future.wait<void>([
      widget.node.access(_id).then((value) => access = value),
      widget.node.getSession(_id).then((value) => summary = value),
    ], eagerError: true);
    if (!_current(generation)) return;
    if (_epoch != _link.ownerEpoch ||
        summary.lastSeq < cursor ||
        const {'offline', 'closed'}.contains(summary.status)) {
      _freshSnapshot(reopen: true);
      return;
    }
    _setSyncStep((
      '会话权限已确认，正在检查实时连接…',
      'Access verified. Checking the live connection…',
    ));
    final connected = await probe;
    if (!_current(generation)) return;
    _access = access;
    _targetSeq = summary.lastSeq;
    final events = connected ? _link.takeStandbyEvents(_id) : null;
    if (events == null) {
      // Access was just confirmed. Only replace the stale subscription.
      _cancelLive();
      _subscribe(generation, projection);
      return;
    }
    _listenLive(generation, projection);
    for (final event in events) {
      _onEvent(generation, projection, event);
      if (!_current(generation)) return;
    }
    _link.liveActivity(_id, running: projection.running);
    _applySummary(generation, cursor, summary);
  }

  void _freshSnapshot({bool reopen = false}) {
    _epoch = null;
    if (reopen) _opened = false;
    _trace.interrupt();
    unawaited(_sync(resume: true));
  }

  void _caughtUpNow() {
    if (!_caughtUp) return;
    _cancelSyncTimers();
    _incremental = false;
    final recoveries = _link.recoveries;
    _link.verified(live: true);
    if (_link.recoveries > recoveries) {
      setState(() {
        _restoredNotice = Timer(const Duration(seconds: 2), () {
          if (mounted) setState(() => _restoredNotice = null);
        });
      });
    }
    _latencyTimer = Timer.periodic(const Duration(seconds: 15), (_) {
      unawaited(_sampleLatency());
    });
    unawaited(_sampleLatency());
    _finishEntry();
  }

  Future<void> _sampleLatency() async {
    if (!mounted || _hidden || !_active || !_caughtUp) return;
    final generation = _generation;
    final revision = _link.revision;
    final elapsed = await _link.conversationLatency(_id);
    if (_current(generation) &&
        !_hidden &&
        _caughtUp &&
        revision == _link.revision) {
      _latency.value = elapsed;
    }
  }

  void _showConnectionLatency() {
    unawaited(_sampleLatency());
    showWorkPanel<void>(
      context,
      title: '连接延迟',
      englishTitle: 'Connection latency',
      builder: (context) => ValueListenableBuilder<Duration?>(
        valueListenable: _latency,
        builder: (context, latency, _) => ListTile(
          title: Text(
            context.tr('到电脑的往返延迟', 'Round-trip time to the computer'),
          ),
          subtitle: Text(
            latency == null
                ? context.tr('暂无延迟读数', 'No latency reading yet')
                : context.tr(
                    '${latency.inMilliseconds} 毫秒',
                    '${latency.inMilliseconds} ms',
                  ),
          ),
        ),
      ),
    );
  }

  void _settledThrough(SessionSnapshot snapshot) {
    final start = _submission.cursor;
    if (start != null &&
        (!_submission.unknown || _submission._activePrompt?.accepted == true) &&
        snapshot.events.any(
          (event) => event.type == 'agent_settled' && (event.seq ?? -1) > start,
        )) {
      _settled();
    }
  }

  void _rememberPromptPosition() {
    final prompt = _submission._activePrompt;
    if (prompt != null && _submission._localPrompts.contains(prompt)) {
      prompt.rememberFollowing(_transcript);
    }
  }

  void _settled() {
    _rememberPromptPosition();
    _submission.cursor = null;
    _submission.unknown = false;
    _submission._activePrompt = null;
    _cancelRequested = false;
  }

  bool _knownState(String? status) => switch (status) {
    'ready' ||
    'idle' ||
    'failed' ||
    'interrupted' ||
    'running' ||
    'awaiting_input' ||
    'waiting_for_input' ||
    'cancelling' ||
    'stopping' => true,
    _ => false,
  };

  String? get _sessionStatus {
    final projection = _transcript;
    if (projection == null) return catalogSessionStatus(widget.session);
    if (_cancelRequested) return 'stopping';
    if (projection.dialogs.isNotEmpty) return 'awaiting_input';
    if (activeSessionStatusLabel(_runtimeStatus) != null) return _runtimeStatus;
    return projection.running ? 'running' : _runtimeStatus;
  }

  String? _timingEntry;
  bool _completedTurn = false;
  String? _settlementOutcome;

  Future<void> _readTurnTiming(int generation) async {
    final transcript = _transcript;
    if (!_caughtUp ||
        !_completedTurn ||
        _pendingResume ||
        transcript == null ||
        transcript.running) {
      return;
    }
    final entry = transcript.latestReplyEntry;
    if (entry == null ||
        entry == _timingEntry ||
        _submission._turnTiming.finishedFor(entry)?.source ==
            ExecutionDurationSource.recorded) {
      return;
    }
    _timingEntry = entry;
    try {
      final duration = await widget.node.runTiming(_id, entry);
      if (_current(generation) && _timingEntry == entry && duration != null) {
        setState(() => _submission._turnTiming.record(entry, duration));
      }
    } on NodeException catch (error) {
      // Older nodes may not expose persisted timings.
      if (_current(generation) && error.authorizationLost) {
        widget.authorizationLost();
      }
    }
  }

  void _setSettlement(Json? settlement) {
    final outcome = settlement?['outcome'];
    _settlementOutcome = outcome is String ? outcome : null;
    _completedTurn =
        outcome == 'completed' ||
        (outcome == null &&
            (_runtimeStatus == 'idle' || _runtimeStatus == 'ready'));
    _timingEntry = null;
    const failures = {'failed', 'error', 'interrupted'};
    _runInterrupted = failures.contains(outcome ?? _runtimeStatus);
    _canContinueRun =
        _runInterrupted || outcome == 'aborted' || outcome == 'cancelled';
    final error = settlement?['error'];
    _runError = error is String && _canContinueRun ? error : null;
  }

  void _reportSessionStatus() {
    final status = _sessionStatus;
    widget.sessionStatusChanged?.call(switch (status) {
      _ when _connectionError != null => 'offline',
      'offline' || 'closed' => status,
      _ when activeSessionStatusLabel(status) != null => status,
      _ when _pendingResume => 'needs_resume',
      _ when _runInterrupted => 'interrupted',
      _ => status,
    });
  }

  void _onEvent(int generation, Transcript projection, WireEvent event) {
    if (!_current(generation)) return;
    if (event.seq case final seq? when seq <= projection.cursor) return;
    final nearEnd = !_awayFromLatest;
    final wasCaughtUp = _caughtUp;
    final live = wasCaughtUp && event.seq != null && event.seq! > _targetSeq;
    final canUpdateRow =
        live && _submission._localPrompts.isEmpty && _connectionError == null;
    final previousReply = canUpdateRow && event.type == 'message_update'
        ? projection.streamingReply
        : null;
    final previousTool = canUpdateRow && event.type == 'tool_execution_update'
        ? projection.runningTool(event.data['toolCallId'])
        : null;
    try {
      projection.apply(event);
    } on TranscriptResyncRequired catch (error) {
      _liveFailed(generation, error);
      return;
    }
    _lastSync = DateTime.now();
    final reply = previousReply == null ? null : projection.streamingReply;
    final tool = previousTool == null
        ? null
        : projection.runningTool(previousTool.id);
    // A partial result can reveal an image or a skill read and change the
    // group layout. Only leave the update to _toolUpdates if it stays stable.
    final sameToolRow =
        previousTool != null &&
        tool != null &&
        !identical(tool, previousTool) &&
        tool.toolName == previousTool.toolName &&
        tool.groupWithTools == previousTool.groupWithTools &&
        tool.opensToolGroup == previousTool.opensToolGroup;
    // Keep event sequencing, trace updates and follow-scroll below. Only skip
    // rebuilding the screen if the same visible row was actually replaced.
    if (reply != null &&
        previousReply != null &&
        !identical(reply, previousReply) &&
        reply.id == previousReply.id) {
      _replyUpdates.value++;
    } else if (sameToolRow) {
      final updates = _toolRowUpdates[tool.id];
      if (updates != null) updates.value++;
    } else {
      setState(() {
        if (event.data['message'] case final Json message
            when event.type.startsWith('message_') &&
                (message['role'] ?? message['kind']) == 'user') {
          _reconcilePrompts(projection);
        }
        if (event.type == 'ready') {
          final target = event.data['lastSeq'];
          if (target is int && target > _targetSeq) _targetSeq = target;
        }
        if (event.type == 'operation_accepted' || event.type == 'agent_start') {
          _canReadState = true;
          _runtimeStatus = 'running';
          _pendingResume = false;
          _setSettlement(null);
        }
        if (event.type == 'ui_dialog_closed' && projection.dialogs.isEmpty) {
          _runtimeStatus = projection.running ? 'running' : 'idle';
        }
        if (event.type == 'agent_settled') {
          _submission._settlements++;
          _submission._awaitingStop = false;
          _canReadState = true;
          _runtimeStatus = 'idle';
          _pendingResume = event.data['pendingResume'] == true;
          _setSettlement(event.data);
          if (_submission.cursor case final start?) {
            if ((event.seq ?? projection.cursor) > start &&
                (!_submission.unknown ||
                    _submission._activePrompt?.accepted == true)) {
              _settled();
            }
          }
          _cancelRequested = false;
        }
      });
    }
    _trace.observe(
      event,
      live: live,
      running: projection.running,
      replyEntry: event.type == 'agent_settled'
          ? projection.latestReplyEntry
          : null,
    );
    if (event.type == 'agent_settled' || (!wasCaughtUp && _caughtUp)) {
      unawaited(_readTurnTiming(generation));
    }
    _reportSessionStatus();
    if (event.type.startsWith('tool_execution_')) {
      _toolUpdates.value++;
    }
    if ({
          'agent_start',
          'agent_settled',
          'message_start',
          'operation_accepted',
        }.contains(event.type) ||
        event.type.contains('queue')) {
      _queueUpdates.value++;
    }
    final goalNotice = switch (event.data['message']) {
      {'data': {'customType': 'goal', 'display': true}} => true,
      _ => false,
    };
    if (event.type == 'agent_start' ||
        event.type == 'agent_settled' ||
        (event.type == 'message_end' && goalNotice)) {
      _goalUpdates.value++;
    }
    if (event.type == 'message_end') {
      widget.previewChanged?.call(projection.latestPreview);
      final reply = projection.justCompletedReply;
      if (live &&
          reply?.replyId != null &&
          WidgetsBinding.instance.lifecycleState == AppLifecycleState.resumed &&
          ModalRoute.of(context)?.isCurrent == true &&
          _scaffold.currentState?.isDrawerOpen != true) {
        autoReadNewReply(
          _id,
          reply!.text,
          replyId: reply.replyId!,
          synthesize: widget.node.synthesizeReply,
        );
      }
    }
    if (event.type == 'agent_start' ||
        event.type == 'operation_accepted' ||
        event.type == 'agent_settled') {
      _link.liveActivity(_id, running: projection.running);
    }
    // A ready frame may raise the replay target after the summary arrived.
    if (wasCaughtUp && !_caughtUp) _expectReplay(generation);
    if (!wasCaughtUp && _caughtUp) _caughtUpNow();
    if (event.type == 'agent_settled') {
      if (live && event.data['outcome'] == 'completed') {
        widget.turnCompleted?.call();
      }
      if (widget.node.keepsHistory) {
        widget.node
            .snapshot(
              _id,
              limit: _access?.snapshotLimit == true ? _limit : null,
            )
            .ignore();
      }
      unawaited(_refreshRuntimeSummary());
      _checkReadback();
    } else if ((!wasCaughtUp && _caughtUp) ||
        (_submission.queueOutcomeUnknown && event.type.contains('queue'))) {
      _checkReadback();
    }
    _schedulePendingWork();
    if (!_hidden && nearEnd) _scrollToEnd();
  }

  Future<void> _subscriptionReady(int generation, int cursor) async {
    if (!_current(generation)) return;
    _expectSyncProgress(generation, const Duration(seconds: 15));
    if (_incremental && _epoch != _link.ownerEpoch) {
      _freshSnapshot(reopen: true);
      return;
    }
    _setSyncStep((
      '握手成功，正在核对消息进度…',
      'Handshake complete. Checking message progress…',
    ));
    try {
      final summary = await widget.node.getSession(_id);
      if (!_current(generation) || _live == null) return;
      _applySummary(generation, cursor, summary);
    } on NodeException catch (error) {
      _liveFailed(generation, error);
    }
  }

  void _applySummary(int generation, int cursor, SessionSummary summary) {
    if (_incremental &&
        (summary.lastSeq < cursor ||
            (summary.lastSeq == cursor &&
                _transcript!.cursor == cursor &&
                _transcript!.running !=
                    (activeSessionStatusLabel(catalogSessionStatus(summary)) !=
                        null)))) {
      _freshSnapshot();
      return;
    }
    _epoch = _link.ownerEpoch;
    final restored = _connectionError != null || _incremental;
    setState(() {
      if (summary.lastSeq > _targetSeq) _targetSeq = summary.lastSeq;
      if (summary.lastSeq >= (_transcript?.cursor ?? 0)) {
        _pendingResume = summary.pendingResume;
        _runtimeStatus = summary.status;
        if (summary.latestSettlement != null && _transcript?.running != true) {
          _setSettlement(summary.latestSettlement);
        }
      }
      _loading = false;
      _online = true;
      _connectionError = null;
    });
    unawaited(_readTurnTiming(generation));
    // A node can consume a queued text while our stream is suspended.
    if (restored) {
      _queueUpdates.value++;
      _reportSessionStatus();
    }
    if (_incremental) unawaited(_refreshRuntimeSummary());
    if (!_caughtUp) _expectReplay(generation);
    _caughtUpNow();
    _checkReadback();
    _schedulePendingWork();
  }

  void _liveFailed(int generation, Object? error) {
    if (!_current(generation)) return;
    _interruptEntry();
    final gap =
        error is TranscriptResyncRequired ||
        (error is TransportFailure && error.reason == LinkFailure.protocol);
    if (_incremental &&
        (gap || (error is NodeException && error.status == 404))) {
      _freshSnapshot(reopen: !gap);
      return;
    }
    _cancelLive();
    _cancelSyncTimers();
    // A failed incremental attempt can repeatedly replay the same unusable
    // event. Let the shared retry clock fetch a fresh snapshot next time.
    if (gap || _incremental || _epoch == null) {
      _epoch = null;
      _trace.interrupt();
    }
    setState(() {
      _loading = false;
      _online = false;
      _connectionError = switch (error) {
        NodeException() => workNodeErrorTranslation(error),
        null => ('实时连接已结束。', 'The live connection ended.'),
        _ => ('会话需要重新同步。', 'The session needs to resync.'),
      };
    });
    _reportSessionStatus();
    if (error is NodeException && error.status == 404) {
      _link.liveActivity(_id, running: false, viewing: false);
      return;
    }
    _link.fail(error);
    if (error is NodeException && error.authorizationLost) {
      widget.authorizationLost();
    }
  }

  bool get _caughtUp => _online && (_transcript?.cursor ?? -1) >= _targetSeq;
  bool get _cancelling =>
      _stopping ||
      _submission._awaitingStop ||
      _cancelRequested ||
      _runtimeStatus == 'stopping' ||
      _runtimeStatus == 'cancelling';

  SessionActions get _actions => SessionActions(
    online: _caughtUp && _canReadState,
    commands: _access?.commands ?? const {},
    running: _transcript?.running == true,
    dialogs: _transcript?.dialogs.isNotEmpty == true,
    cancelling: _cancelling,
    submitting:
        _submission.sending ||
        _submission._savingFollowUp ||
        _submission._transferringPriority ||
        _submission._changingGoal,
    awaiting: _submission.cursor != null,
    uncertain:
        _submission.unknown ||
        _submission.queueOutcomeUnknown ||
        _submission._unverifiedRuntimeChoice != null,
    configuring: _submission._writingRuntimeChoice,
    pendingModel: _submission._runtimeChoices.isNotEmpty,
  );

  bool get _canSend => !_submission._restoring && _actions.send;

  DraftAction get _draftAction => _actions.draftAction(
    ready:
        !_submission._restoring &&
        !_composing &&
        !_submission._readingAttachments &&
        (_transcript?.running == true || !_submission._waitingLocal) &&
        _submission._hasContent,
    files: _submission._attachments.isNotEmpty,
    local: _submission._writer != null,
    backlog: _submission._priorityQueue.any((item) => item.local != null),
  );

  bool get _canAddAttachments =>
      !_submission._restoring &&
      _access?.commands.contains('prompt') == true &&
      !_submission.sending &&
      !_submission._readingAttachments;

  Future<void> _pickAttachments(BuildContext panel) async {
    if (!_canAddAttachments) return;
    final result = await _loadAttachments(DraftAttachment.pickFiles);
    if (result == _AttachmentRead.added &&
        panel.mounted &&
        ModalRoute.of(panel)?.isCurrent == true) {
      Navigator.of(panel).pop();
    }
  }

  Future<void> _paste(VoidCallback pasteText) async {
    if (_submission._readingAttachments) return;
    if (_canAddAttachments) {
      final result = await _loadAttachments(DraftAttachment.readClipboard);
      if (result != _AttachmentRead.empty) return;
    }
    if (mounted) pasteText();
  }

  Future<_AttachmentRead> _loadAttachments(
    Future<List<DraftAttachment>> Function() read,
  ) async {
    final submission = _submission;
    submission._readingAttachments = true;
    submission.refresh();
    try {
      final files = await read();
      if (files.isEmpty) return _AttachmentRead.empty;
      DraftAttachment.validateCount([...submission._attachments, ...files]);
      submission._attachments.addAll(files);
      submission.draftRevision++;
      if (mounted) _actionError = null;
      return _AttachmentRead.added;
    } on FormatException catch (error) {
      if (mounted) _actionError = _attachmentError(error);
    } on PlatformException catch (error) {
      if (mounted) {
        final message = error.message;
        _actionError = message == null
            ? ('无法读取附件。', 'Could not read the attachments.')
            : (message, message);
      }
    } on MissingPluginException {
      if (mounted) {
        _actionError = (
          '此设备无法打开文件选择器。',
          'This device could not open the file picker.',
        );
      }
    } on FileSystemException {
      if (mounted) {
        _actionError = (
          '无法读取附件，请重新选择文件。',
          'Could not read the attachments. Select the files again.',
        );
      }
    } finally {
      submission._readingAttachments = false;
      submission.refresh();
    }
    return _AttachmentRead.failed;
  }

  _ConversationText _attachmentError(FormatException error) => (
    error.message,
    error is DraftAttachmentException ? error.englishMessage : error.message,
  );

  Widget _pasteMenu(BuildContext context, EditableTextState editor) {
    final buttons = editor.contextMenuButtonItems;
    if (_access?.commands.contains('prompt') == true) {
      final paste = ContextMenuButtonItem(
        kind: ContextMenuButtonKind.paste,
        onPressed: () {
          editor.hideToolbar();
          unawaited(
            _paste(() {
              if (editor.mounted) {
                unawaited(editor.pasteText(SelectionChangedCause.toolbar));
              }
            }),
          );
        },
      );
      final index = buttons.indexWhere(
        (item) => item.kind == ContextMenuButtonKind.paste,
      );
      if (index == -1) {
        buttons.insert(0, paste);
      } else {
        buttons[index] = paste;
      }
    }
    return workSelectionMenu(context, editor.contextMenuAnchors, buttons);
  }

  bool get _canQueue => switch (_draftAction) {
    DraftAction.queue || DraftAction.defer => true,
    _ => false,
  };

  bool get _canResumeQueue =>
      !_submission._runtimeBlocksSend &&
      _pendingResume &&
      _canMutateQueue &&
      _transcript?.running == false &&
      _transcript!.dialogs.isEmpty &&
      _submission.cursor == null &&
      _access?.commands.contains('resume_pending') == true;

  bool get _canContinue =>
      !_submission.hasDraft &&
      !_submission._readingAttachments &&
      (_pendingResume ? _canResumeQueue : _canContinueRun && _canSend);

  Future<void> _continue() async {
    if (!_canContinue) return;
    if (_pendingResume) {
      await _resumeQueue();
    } else {
      await _send(continueRun: true);
    }
  }

  Future<void> _resumeQueue() async {
    if (!_canResumeQueue) return;
    final submission = _submission;
    final start = _transcript!.cursor;
    _readbackGeneration = null;
    setState(() {
      _actionError = null;
      submission.sending = true;
      submission.cursor = start;
      submission.unknown = false;
    });
    try {
      if (!await widget.node.resumePending(_id)) {
        if (submission.cursor == start) _settled();
        if (mounted) await _sync();
      } else if (mounted && submission.cursor == start) {
        setState(() => _pendingResume = false);
      }
    } on NodeException catch (error) {
      if (submission.cursor == start) {
        if (error.outcomeUnknown) {
          submission.unknown = true;
        } else {
          _settled();
        }
      }
      _actionFailed(error);
    } finally {
      _submissionFinished(submission);
    }
  }

  Future<bool> _confirmResend() async {
    final submission = _submission;
    final revision = submission.draftRevision;
    final files = List.of(submission._attachments);
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(
          submission._missingFiles
              ? context.tr('部分附件未能恢复', 'Some attachments could not be restored')
              : context.tr('上次发送结果未确认', 'Previous delivery unconfirmed'),
        ),
        content: Text(
          [
            if (submission._missingFiles)
              context.tr(
                '请返回重新添加缺失的附件，或仅发送当前内容。',
                'Go back to reattach missing files or send only the current contents.',
              ),
            if (submission._checkDelivery)
              context.tr(
                '请先核对会话记录和消息队列，避免重复发送。',
                'Check the conversation and queue first to avoid sending twice.',
              ),
          ].join('\n'),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: Text(context.tr('返回核对', 'Go back')),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context, true),
            child: Text(context.tr('仍然发送', 'Send anyway')),
          ),
        ],
      ),
    );
    return mounted &&
        confirmed == true &&
        submission.draftRevision == revision &&
        listEquals(files, submission._attachments);
  }

  Future<void> _enqueue() async {
    if (!_canQueue) return;
    final route = _draftAction;
    if (_submission._needsConfirmation &&
        (!await _confirmResend() || _draftAction != route)) {
      return;
    }
    final submission = _submission;
    final revision = submission.draftRevision;
    if (route == DraftAction.defer) {
      if (submission._localFollowUps.length >= maxLocalFollowUps) {
        setState(
          () => _actionError = (
            '本机后续消息已满，草稿已保留。',
            'The local queue is full. Draft kept.',
          ),
        );
        return;
      }
      final item = LocalFollowUp(_draft.text, submission._attachments);
      if (_preparePrompt(item.text, item.files) == null) return;
      final saved = await submission._defer(item);
      if (mounted && !saved) {
        setState(
          () => _actionError = (
            '本机保存失败，草稿已保留。',
            'Local save failed. Draft kept.',
          ),
        );
      }
      return;
    }
    try {
      final accepted = await _submitQueued(
        _draft.text,
        consumeDraft: () => submission._consume(revision, const []),
      );
      if (!mounted) return;
      if (accepted && _access?.commands.contains('get_queue') != true) {
        showWorkNotice(
          context,
          context.tr('已加入消息队列', 'Added to the message queue'),
        );
      }
    } on NodeException catch (error) {
      if (mounted) _actionFailed(error);
    }
  }

  // Check again after the optional queue read and disk flush. This operation
  // owns the submission lock, so it must not block on itself.
  bool get _canFinishEnqueue =>
      _caughtUp &&
      _canReadState &&
      !_cancelling &&
      !_submission._runtimeBlocksSend &&
      _transcript?.running == true &&
      _transcript!.dialogs.isEmpty &&
      _access?.commands.contains('queue_message') == true;

  Future<bool> _submitQueued(
    String text, {
    VoidCallback? consumeDraft,
    bool Function()? sameTurn,
  }) async {
    final submission = _submission;
    final steer = sameTurn != null;
    _readbackGeneration = null;
    setState(() {
      _actionError = null;
      submission.sending = true;
    });
    if (defaultTargetPlatform == TargetPlatform.android) _delivery.start();
    Set<String>? queueIds;
    _PendingPrompt? pending;
    try {
      if (_access?.commands.contains('get_queue') == true) {
        try {
          queueIds = (await widget.node.getQueue(_id))
              .map((item) => item.entryId)
              .toSet();
        } on NodeException catch (error) {
          if (error.authorizationLost) rethrow;
        }
      }
      if (!mounted || !_canFinishEnqueue || (steer && !sameTurn())) {
        return false;
      }
      pending = _PendingPrompt(ChatMessage.pendingPrompt(text), _transcript!)
        ..steer = steer
        ..consumeDraft = consumeDraft;
      if (!steer && submission._writer != null) {
        await submission._beforeDelivery();
        if (!mounted) return false;
        if (!_canFinishEnqueue) {
          return false;
        }
      }
      final accepted = await widget.node.enqueueMessage(
        _id,
        text,
        deliverAs: steer ? 'steer' : 'followUp',
      );
      if (accepted) {
        pending.confirm();
        if (mounted) _queueUpdates.value++;
      } else if (mounted && !steer) {
        setState(
          () => _actionError = (
            '节点未接受这条排队消息，草稿已保留。',
            'The node declined to queue this message. Your draft was kept.',
          ),
        );
      }
      return accepted;
    } on NodeException catch (error) {
      if (!error.outcomeUnknown || pending == null) rethrow;
      submission
        .._queuedPrompt = pending
        .._priorQueueIds = queueIds;
      if (mounted) _reconcilePrompts(_transcript!);
    } finally {
      _submissionFinished(submission);
    }
    return pending.receipt.future;
  }

  WorkConnectionIssue? get _connectionIssue => WorkConnectionIssue.of(_link);

  Widget _connectionNotice(
    String label,
    WorkConnectionIssue? issue, {
    required bool compact,
    required bool restored,
    required bool showIndicator,
  }) {
    final signIn = issue == WorkConnectionIssue.signIn;
    return WorkOfflineNotice(
      syncedAt: restored ? null : _lastSync,
      compact: compact,
      restored: restored,
      showIndicator: showIndicator,
      reconnecting:
          !restored && !signIn && issue != WorkConnectionIssue.certificate,
      blocked: signIn || issue == WorkConnectionIssue.certificate,
      label: label,
      actionLabel: restored
          ? null
          : signIn
          ? context.tr('重新登录', 'Sign in again')
          : context.tr('重连', 'Reconnect'),
      onPressed: restored
          ? null
          : signIn
          ? widget.reauthorize
          : (_canRefresh ? _manualSync : null),
    );
  }

  void _showOfflineSend() {
    final reauthorize = widget.node.needsAuthorization
        ? widget.reauthorize
        : null;
    showWorkNotice(
      context,
      reauthorize != null
          ? context.tr(
              '请重新登录节点后再发送。',
              'Sign in to the node again to send messages.',
            )
          : _online && !_caughtUp
          ? context.tr(
              '消息补齐后就可以发送。',
              'You can send once the conversation has caught up.',
            )
          : context.tr(
              '节点尚未连接，请连接后再发送。',
              'Connect to the node before sending.',
            ),
      action: reauthorize == null
          ? null
          : (
              label: context.tr('重新登录', 'Sign in again'),
              onPressed: reauthorize,
            ),
      replace: true,
    );
  }

  bool _sameFirstDraft(int revision) =>
      revision == _submission.draftRevision && !_submission._readingAttachments;

  void _interruptEntry() {
    final revision = _firstPromptRevision;
    _firstPromptRevision = null;
    if (revision != null) _submission._failedRevision = revision;
  }

  DraftDelivery? get _deliveryStatus {
    if (_submission.unknown || _submission.queueOutcomeUnknown) {
      return _caughtUp ? DraftDelivery.checking : DraftDelivery.waitingToCheck;
    }
    final revision = _submission.draftRevision;
    if (!_submission._hasContent) return null;
    if (_submission._draftInTimeline) {
      return DraftDelivery.sending;
    }
    if (_firstPromptRevision == revision ||
        _submission._sendingRevision == revision) {
      return DraftDelivery.waiting;
    }
    if (_submission._failedRevision == revision) {
      return _submission._checkDelivery
          ? DraftDelivery.unconfirmed
          : DraftDelivery.failed;
    }
    return _link.offline && !_submission.sending && !_submission._checkDelivery
        ? DraftDelivery.offlineDraft
        : null;
  }

  void _retryDraft() {
    final delivery = _deliveryStatus;
    if ((delivery != DraftDelivery.failed &&
            delivery != DraftDelivery.unconfirmed) ||
        _submission.sending ||
        _submission.unknown ||
        _submission.queueOutcomeUnknown) {
      return;
    }
    if (!_caughtUp) {
      if (_link.blocked != null || !_active) {
        _showOfflineSend();
        return;
      }
      setState(() => _firstPromptRevision = _submission.draftRevision);
      if (_canRefresh && !_loading) unawaited(_manualSync());
      return;
    }
    if (_draftAction != DraftAction.send) {
      showWorkNotice(
        context,
        context.tr(
          '当前会话暂时无法发送，请稍后重试。',
          'This session cannot send yet. Try again later.',
        ),
      );
      return;
    }
    _firstPromptRevision = _submission.draftRevision;
    _finishEntry();
  }

  void _finishEntry() {
    if (!_caughtUp) return;
    final revision = _firstPromptRevision;
    if (revision == null) return;
    _firstPromptRevision = null;
    if (!_sameFirstDraft(revision) || _draftAction != DraftAction.send) {
      _submission._failedRevision = revision;
      return;
    }
    if (_submission._defaultsRevision == revision) {
      unawaited(_sendFirstPrompt(revision));
    } else {
      unawaited(_send());
    }
  }

  Future<void> _syncConfirmedDefaults(
    WorkNode node,
    RuntimeSummary summary,
    RuntimeDefaults selection, {
    RuntimeDefaults? saved,
  }) async {
    if (selection.isEmpty) return;
    final submission = _submission;
    try {
      final overrides = saved ?? await RuntimeDefaults.load(node);
      await overrides.syncOverrides(node, summary, selection);
    } on Exception {
      submission._runtimeNotice = (
        '会话设置已生效，本机默认设置未能同步。',
        'Session settings applied. Could not sync the defaults on this device.',
      );
    }
  }

  Future<void> _sendFirstPrompt(int revision) async {
    final generation = _generation;
    final submission = _submission;
    final node = widget.node;
    bool current() =>
        _current(generation) && _sameFirstDraft(revision) && _canChangeRuntime;
    final selection = submission._welcomeSelection;
    submission._sendingRevision = revision;
    submission._runtimeNotice = null;
    submission._writingRuntimeChoice = true;
    submission.refresh();
    try {
      final saved = await RuntimeDefaults.load(node);
      final defaults = saved.overlay(selection);
      if (!_current(generation)) return;
      if (!defaults.isEmpty) {
        _runtimeRevision++;
        final summary = await defaults.apply(
          node,
          _id,
          _access?.commands ?? const {},
          current,
          selection: selection,
        );
        if (!current()) return;
        _runtimeSummary = summary;
        await _syncConfirmedDefaults(node, summary, selection, saved: saved);
      }
    } on Exception catch (error) {
      submission._runtimeNotice = (
        '未能确认默认模型或思考等级。草稿未发送，请核对会话设置后再发送。',
        'Could not verify the default model or thinking level. Draft unsent. Check session settings before sending.',
      );
      if (_current(generation) &&
          error is NodeException &&
          error.authorizationLost) {
        widget.authorizationLost();
      }
      return;
    } finally {
      submission._sendingRevision = null;
      // Keep the retry available if verification stopped before dispatch.
      submission._failedRevision = revision;
      submission._writingRuntimeChoice = false;
      submission.refresh();
    }
    if (_current(generation) && _sameFirstDraft(revision) && _canSend) {
      submission._defaultsRevision = null;
      submission._welcomeSelection = const RuntimeDefaults();
      await _send();
    }
  }

  String? _preparePrompt(String input, List<DraftAttachment> files) {
    final images = files.where((file) => file.mime != null);
    if (images.isNotEmpty && _access?.imagePrompts != true) {
      setState(
        () => _actionError = (
          '当前会话不支持发送图片。请移除图片或切换会话。',
          'This session does not support sending images. Remove the images or switch sessions.',
        ),
      );
      return null;
    }
    final String text;
    try {
      text = DraftAttachment.promptText(input, files);
    } on FormatException catch (error) {
      setState(() => _actionError = _attachmentError(error));
      return null;
    }
    return text;
  }

  Future<void> _dispatch(
    _PendingPrompt pending,
    String text,
    Iterable<DraftAttachment> images,
  ) async {
    if (images.isEmpty) {
      await widget.node.prompt(_id, text);
    } else {
      final node = widget.node;
      final generation = _generation;
      final id = _id;
      final List<Json> blocks;
      try {
        blocks = await DraftAttachment.imageBlocks(images);
      } on DraftAttachmentException catch (error) {
        throw NodeException(
          mounted
              ? context.tr(error.message, error.englishMessage)
              : error.message,
        );
      }
      // An echo may have resolved this submission during image preparation.
      if (pending.accepted) return;
      if (!_current(generation) || !_caughtUp) {
        throw const NodeException('Request cancelled.');
      }
      await node.promptWithImages(id, text, blocks);
    }
  }

  Future<void> _send({bool continueRun = false}) async {
    final submission = _submission;
    if (!_canSend ||
        (!continueRun && _draftAction != DraftAction.send) ||
        submission._readingAttachments) {
      return;
    }
    if (submission._needsConfirmation &&
        (!await _confirmResend() || _draftAction != DraftAction.send)) {
      return;
    }
    final files = List.of(submission._attachments);
    final text = continueRun ? '请继续。' : _preparePrompt(_draft.text, files);
    if (text == null) return;
    final images = files.where((file) => file.mime != null);
    final revision = submission.draftRevision;
    final generation = _generation;
    if (!continueRun) {
      submission._failedRevision = null;
      submission._sendingRevision = revision;
    }
    final pending = _showSentPrompt(text, images)
      ..draftRevision = revision
      ..draftFiles = files
      ..consumeDraft = () => submission._consume(revision, files);
    _syncDraftEditor();
    try {
      if (!continueRun && submission._writer != null) {
        await submission._beforeDelivery();
        if (pending.accepted) return;
        if (!_current(generation) ||
            !_caughtUp ||
            _cancelling ||
            !_canReadState ||
            _submission._runtimeBlocksSend ||
            _access?.commands.contains('prompt') != true ||
            _transcript?.running != false ||
            _transcript!.dialogs.isNotEmpty) {
          submission._localPrompts.remove(pending);
          if (identical(submission._activePrompt, pending)) _settled();
          return;
        }
      }
      // A matching live echo or fresh snapshot may beat the HTTP response.
      // Only the first result owns cleanup, even if a later send has started.
      await Future.any<void>([
        _dispatch(pending, text, images),
        pending.receipt.future.then<void>((_) {}),
      ]);
      pending.confirm();
    } on NodeException catch (error) {
      _promptFailed(submission, pending, error);
      if (mounted && !pending.accepted && !error.outcomeUnknown) {
        _actionFailed(error);
      }
    } finally {
      if (!continueRun) {
        submission._sendingRevision = null;
        if (!pending.accepted && !submission.unknown) {
          submission._failedRevision = revision;
        }
      }
      _submissionFinished(submission);
    }
  }

  bool _checkingPriorQueue = false;
  bool get _canSendPriority =>
      _active &&
      _canSend &&
      !_checkingPriorQueue &&
      _submission._priorityQueue.firstOrNull?.stage ==
          PriorityMessageStage.waiting;

  void _schedulePendingWork() {
    _scheduleDeliveryCheck();
    if (_canApplyRuntime && _submission._runtimeChoices.isNotEmpty) {
      scheduleMicrotask(_applyRuntimeChoice);
    } else if (_canSendPriority) {
      scheduleMicrotask(_sendPriority);
    }
  }

  Future<void> _sendPriority() async {
    if (!mounted || !_canSendPriority) return;
    final submission = _submission;
    final message = submission._priorityQueue.first;
    if (message.local != null && !message.prioritized) {
      // Ordinary follow-ups yield to pending node work. Never retry a failed
      // queue read as a prompt. The user can explicitly move this item first.
      if (_pendingResume) return;
      if (_access?.commands.contains('get_queue') == true) {
        final generation = _generation;
        _checkingPriorQueue = true;
        bool pending;
        try {
          pending = (await widget.node.getQueue(_id))
              .any((item) => item.isPending);
        } on NodeException catch (error) {
          if (_current(generation)) {
            if (error is TransportFailure &&
                error.reason != LinkFailure.protocol) {
              // Only the read failed. Reconnect and recheck the queue before
              // sending anything. A failed or uncertain write stays paused.
              _liveFailed(generation, error);
            } else {
              message.stage = PriorityMessageStage.paused;
              _actionFailed(error);
              submission.refresh();
            }
          }
          return;
        } finally {
          _checkingPriorQueue = false;
          if (mounted && generation != _generation && _caughtUp) {
            _schedulePendingWork();
          }
        }
        if (!_current(generation) ||
            !_canSendPriority ||
            _pendingResume ||
            !identical(submission._priorityQueue.firstOrNull, message)) {
          if (mounted) _schedulePendingWork();
          return;
        }
        if (pending && !message.prioritized) {
          message.stage = PriorityMessageStage.paused;
          submission.refresh();
          return;
        }
      }
    }
    final files = message.local?.files ?? const <DraftAttachment>[];
    final text = message.local == null
        ? message.text
        : _preparePrompt(message.text, files);
    if (text == null || message.local?.missingFiles == true) {
      message.stage = PriorityMessageStage.paused;
      submission.refresh();
      return;
    }
    final images = files.where((file) => file.mime != null);
    message.stage = PriorityMessageStage.sending;
    final pending = _showSentPrompt(text, images);
    try {
      await _dispatch(pending, text, images);
      pending.confirm();
    } on NodeException catch (error) {
      _promptFailed(submission, pending, error);
      if (!pending.accepted && !error.outcomeUnknown) {
        pending.finishWithoutConfirmation();
        if (mounted) _actionFailed(error);
      }
    } finally {
      _submissionFinished(submission);
    }
    if (await pending.receipt.future) {
      submission._removePriority(message);
      if (message.local != null) await submission.flushDraft();
    } else {
      message.stage = PriorityMessageStage.paused;
      submission.refresh();
    }
  }

  void _promptFailed(
    SessionSubmission submission,
    _PendingPrompt pending,
    NodeException error,
  ) {
    if (pending.accepted) return;
    if (!error.outcomeUnknown) submission._localPrompts.remove(pending);
    if (identical(submission._activePrompt, pending)) {
      submission.unknown = error.outcomeUnknown;
      if (!error.outcomeUnknown) {
        submission.cursor = null;
        submission._activePrompt = null;
      }
    } else if (error.outcomeUnknown) {
      // A fast settlement may arrive before the failed HTTP response.
      submission
        ..cursor = pending.cursor
        ..unknown = true
        .._activePrompt = pending;
    }
  }

  void _submissionFinished(SessionSubmission submission) {
    submission.sending = false;
    submission._submittingDraft = false;
    if ((submission.unknown &&
            submission._activePrompt?.consumeDraft != null) ||
        submission._queuedPrompt?.consumeDraft != null) {
      submission._checkDelivery = true;
    }
    submission.refresh();
    unawaited(submission.flushDraft());
    if (mounted) _scheduleReadback();
  }

  _PendingPrompt _showSentPrompt(
    String text,
    Iterable<DraftAttachment> images,
  ) {
    final transcript = _transcript!;
    _readbackGeneration = null;
    final pending = _PendingPrompt(
      ChatMessage.pendingPrompt(text, images: images),
      transcript,
    );
    setState(() {
      _actionError = null;
      _submission
        ..sending = true
        ..cursor = transcript.cursor
        ..unknown = false
        .._activePrompt = pending
        .._localPrompts.add(pending);
    });
    _scrollToEnd();
    return pending;
  }

  void _reconcilePrompts(Transcript transcript) {
    final submission = _submission;
    final claimed = <ChatMessage>{};
    final queued = submission._queuedPrompt;
    if (queued != null &&
        transcript.cursor > queued.cursor &&
        queued.takeEcho(transcript, claimed)) {
      _finishQueueReceipt(queued, confirmed: true);
    }
    final prompts = submission._localPrompts;
    // Prefer the latest submission when several prompts have the same text.
    for (var index = prompts.length - 1; index >= 0; index--) {
      final prompt = prompts[index];
      if (transcript.cursor > prompt.cursor &&
          prompt.takeEcho(transcript, claimed)) {
        prompts.removeAt(index);
        prompt.confirm();
        if (identical(submission._activePrompt, prompt)) {
          submission.unknown = false;
        }
      }
    }
  }

  bool get _waitingForReceipt =>
      !_submission.sending &&
      (_submission.cursor != null || _submission.queueOutcomeUnknown);

  bool get _canReadReceipt =>
      _waitingForReceipt &&
      (_transcript?.running != true || _submission.queueOutcomeUnknown);

  void _scheduleReadback() {
    if (!_active ||
        !_caughtUp ||
        !_canReadReceipt ||
        _receiptTimer?.isActive == true) {
      return;
    }
    _receiptTimer = Timer(const Duration(seconds: 1), () {
      if (mounted && _active && _canReadReceipt && _caughtUp) {
        unawaited(_sync());
      }
    });
  }

  bool get _idleForReadback =>
      _canReadState &&
      _transcript?.running == false &&
      _transcript!.dialogs.isEmpty &&
      activeSessionStatusLabel(_runtimeStatus) == null;

  void _checkReadback() {
    if (!_caughtUp || !_waitingForReceipt) return;
    if (_readbackGeneration != _generation) {
      _scheduleReadback();
      return;
    }
    final idle = _idleForReadback;
    final start = _submission.cursor;
    // The session may have restarted with a lower cursor. A fresh, idle
    // snapshot cannot confirm the old prompt, so keep the draft for review.
    if (idle && start != null) {
      setState(() {
        final pending = _submission._activePrompt;
        if (_submission.unknown && pending != null && !pending.accepted) {
          _submission._localPrompts.remove(pending);
          if (pending.consumeDraft != null &&
              pending.draftRevision == _submission.draftRevision) {
            _submission._failedRevision = pending.draftRevision;
          }
          pending.finishWithoutConfirmation();
          _syncDraftEditor();
          _actionError = (
            '会话记录中未找到这条消息，草稿已保留。',
            'The message was not found in the conversation. Your draft was kept.',
          );
        }
        _settled();
      });
    }
    final queued = _submission._queuedPrompt;
    if (queued == null || _readingQueueReceipt) return;
    if (_access?.commands.contains('get_queue') == true) {
      unawaited(_readQueueReceipt(queued, _generation));
    } else if (idle) {
      setState(() => _finishQueueReceipt(queued, confirmed: false));
    }
  }

  Future<void> _readQueueReceipt(_PendingPrompt queued, int generation) async {
    _readingQueueReceipt = true;
    try {
      final items = await widget.node.getQueue(_id);
      if (!_current(generation) ||
          !identical(_submission._queuedPrompt, queued)) {
        return;
      }
      final prior = _submission._priorQueueIds;
      final confirmed =
          prior != null &&
          items.any(
            (item) =>
                !prior.contains(item.entryId) &&
                item.queue == (queued.steer ? 'steer' : 'followUp') &&
                item.editableText?.trim() == queued.message.text.trim(),
          );
      // A running node can consume an item between the snapshot and this read.
      // Wait for its turn to settle so a user-message echo can still confirm it.
      if (confirmed || (_caughtUp && _idleForReadback)) {
        setState(() => _finishQueueReceipt(queued, confirmed: confirmed));
      }
    } on NodeException catch (error) {
      if (!_current(generation)) return;
      if (error.authorizationLost ||
          error is TransportFailure ||
          error is NodeCertificateException) {
        _liveFailed(generation, error);
      } else {
        setState(() => _finishQueueReceipt(queued, confirmed: false));
      }
    } finally {
      _readingQueueReceipt = false;
      if (mounted && generation != _generation) _checkReadback();
    }
  }

  void _finishQueueReceipt(_PendingPrompt queued, {required bool confirmed}) {
    _submission
      .._queuedPrompt = null
      .._priorQueueIds = null;
    if (confirmed) {
      queued.confirm();
    } else {
      final hasDraft = queued.consumeDraft != null;
      queued.finishWithoutConfirmation();
      if (hasDraft) {
        _actionError = (
          '未找到这条排队消息，草稿已保留。',
          'The queued message was not found. Your draft was kept.',
        );
      }
    }
    _queueUpdates.value++;
    _schedulePendingWork();
  }

  bool get _canAbort => !_submission._changingGoal && _actions.abort;

  Future<void> _abort() async {
    if (!_canAbort || _submission._hasContent) return;
    setState(() => _actionError = null);
    try {
      await _submission.stopRun(
        widget.node,
        _id,
        recoverQueue: _access?.commands.contains('get_queue') == true,
      );
    } on NodeException catch (error) {
      _actionFailed(error);
      if (mounted && error.outcomeUnknown) unawaited(_sync());
    }
  }

  // Attempt each batch once. Failed images remain available for manual retry.
  ReclaimedQueueImage? _lastRecovery;
  void _scheduleImageRecovery() {
    final image = _submission._reclaimedImages.lastOrNull;
    if (image == null) {
      _lastRecovery = null;
      return;
    }
    if (identical(image, _lastRecovery) ||
        _submission._readingAttachments ||
        _submission.sending) {
      return;
    }
    scheduleMicrotask(() {
      if (!mounted ||
          _submission._readingAttachments ||
          _submission.sending ||
          identical(image, _lastRecovery) ||
          image != _submission._reclaimedImages.lastOrNull) {
        return;
      }
      _lastRecovery = image;
      unawaited(_restoreReclaimedImages());
    });
  }

  Future<void> _restoreReclaimedImages() async {
    final submission = _submission;
    if (submission._readingAttachments || submission._reclaimedImages.isEmpty) {
      return;
    }
    final previousCount = submission._reclaimedImages.length;
    await _loadAttachments(() async {
      final attachments = <DraftAttachment>[];
      final recovered = submission._reclaimedImages
          .take(previousCount)
          .toList();
      for (final (index, image) in recovered.indexed) {
        final extension = switch (image.mediaType) {
          'image/png' => 'png',
          'image/jpeg' => 'jpg',
          _ => throw const DraftAttachmentException(
            '此设备无法将退回的图片加入附件。',
            'This device could not attach the returned image.',
          ),
        };
        final attachment = await DraftAttachment.fromBytes(
          '退回的图片 ${index + 1}.$extension',
          base64Decode(image.data),
          englishName: 'Returned image ${index + 1}.$extension',
        );
        if (attachment.mime != image.mediaType) {
          throw const DraftAttachmentException(
            '退回的图片格式有误。',
            'The returned image has an invalid format.',
          );
        }
        attachments.add(attachment);
      }
      DraftAttachment.validateCount([
        ...submission._attachments,
        ...attachments,
      ]);
      submission._reclaimedImages.removeRange(0, previousCount);
      return attachments;
    });
  }

  Future<void> _respond(
    PendingDialog dialog, {
    Object? value,
    bool cancelled = false,
  }) async {
    if (_dialogRequest != null ||
        !_caughtUp ||
        _access?.dialogReply != true ||
        _transcript?.dialogs.any((item) => item.id == dialog.id) != true) {
      return;
    }
    setState(() {
      _dialogRequest = dialog.id;
      _actionError = null;
    });
    try {
      await widget.node.respondToDialog(
        _id,
        dialog.id,
        value: value,
        cancelled: cancelled,
      );
      if (mounted) await _sync();
    } on NodeException catch (error) {
      _actionFailed(error);
      if (mounted && error.outcomeUnknown) await _sync();
    } finally {
      if (mounted) setState(() => _dialogRequest = null);
    }
  }

  void _actionFailed(NodeException error) {
    if (!mounted) return;
    if (error.authorizationLost) {
      _link.fail(error);
      widget.authorizationLost();
    } else {
      setState(
        () => _actionError = error.outcomeUnknown
            ? (
                '操作结果未知。正在重新读取会话状态。',
                'The operation outcome is unknown. Refreshing the session state.',
              )
            : workNodeErrorTranslation(error),
      );
    }
  }

  bool get _awayFromLatest {
    if (_historyAnchor != null) return true;
    return _scroll.hasClients &&
        _scroll.position.extentBefore >= _latestDistance;
  }

  void _updateLatestShortcut() {
    if (!mounted) return;
    final showLatest = _awayFromLatest;
    if (showLatest != _showLatest) setState(() => _showLatest = showLatest);
  }

  void _scrollToEnd() {
    if (_scrollScheduled || _pendingExpansion != null) return;
    _scrollScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _scrollScheduled = false;
      if (_pendingExpansion == null) _jumpToLatest();
    });
  }

  void _jumpToLatest() {
    if (!mounted || !_scroll.hasClients) return;
    _pendingExpansion = null;
    if (_historyAnchor != null) {
      setState(() {
        _historyAnchor = null;
        _showLatest = false;
      });
    } else {
      _scroll.jumpTo(_scroll.position.minScrollExtent);
    }
  }

  void _returnToLatest() {
    if (!mounted) return;
    setState(() => _historyLatestRevision++);
    _jumpToLatest();
  }

  void _enterReading() {
    final route = ModalRoute.of(context);
    if (_reading || route == null) return;
    FocusManager.instance.primaryFocus?.unfocus();
    final entry = LocalHistoryEntry(
      impliesAppBarDismissal: false,
      onRemove: () {
        if (!mounted || !_reading) return;
        setState(() => _readingEntry = null);
        unawaited(_setReadingSystemUi(false));
      },
    );
    route.addLocalHistoryEntry(entry);
    setState(() => _readingEntry = entry);
    unawaited(_setReadingSystemUi(true));
  }

  Future<void> _setReadingSystemUi(bool enabled) async {
    try {
      if (Platform.isAndroid) {
        await _readingChannel.invokeMethod<void>('set', enabled);
      } else if (Platform.isIOS) {
        await SystemChrome.setEnabledSystemUIMode(
          enabled ? SystemUiMode.immersiveSticky : SystemUiMode.edgeToEdge,
        );
      }
    } on MissingPluginException {
      // The in-app reading layout also works without a native channel.
    } on PlatformException {
      // Keep reading available when system overlays cannot be changed.
    }
  }

  Future<void> _searchMessages() async {
    final transcript = _transcript;
    if (transcript == null) return;
    final liveGoal = _visibleGoal(transcript);
    final messages = transcript.messages.reversed
        .where(
          (message) =>
              !message.isTool &&
              (!message.isAutoGoal || identical(message, liveGoal)),
        )
        .toList();
    String query = '';
    String matchedQuery = '';
    final matches = <(ChatMessage, String)>[];
    ChatMessage? selected;
    await showWorkPanel<void>(
      context,
      title: '搜索消息',
      englishTitle: 'Search messages',
      avoidKeyboard: true,
      builder: (context) => StatefulBuilder(
        builder: (context, setPanelState) {
          // The search uses a fixed snapshot. Opening a result and returning
          // or resizing the keyboard should not search the messages again.
          if (matchedQuery != query) {
            // A longer literal can only narrow a complete result set. A capped
            // search may have skipped older matches. Completing a surrogate
            // pair also changes the previous pattern's last Unicode character.
            final narrow =
                matchedQuery.isNotEmpty &&
                matches.length <= 30 &&
                query.startsWith(matchedQuery) &&
                matchedQuery.codeUnitAt(matchedQuery.length - 1) & 0xfc00 !=
                    0xd800;
            final candidates = narrow
                ? [for (final (message, _) in matches) message]
                : messages;
            matchedQuery = query;
            matches.clear();
            if (query.isNotEmpty) {
              final pattern = RegExp(
                RegExp.escape(query),
                caseSensitive: false,
                unicode: true,
              );
              for (final message in candidates) {
                final text = message.text;
                final match = pattern.firstMatch(text);
                if (match == null) continue;
                matches.add((message, _messageExcerpt(text, match.start)));
                if (matches.length == 31) break;
              }
            }
          }
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              TextField(
                autofocus: true,
                contextMenuBuilder: workEditableMenu,
                decoration: InputDecoration(
                  labelText: context.tr('关键词', 'Keyword'),
                ),
                onChanged: (value) => setPanelState(() {
                  query = value.trim();
                  selected = null;
                }),
              ),
              const SizedBox(height: 8),
              if (selected case final message?) ...[
                Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: TextButton.icon(
                    onPressed: () => setPanelState(() => selected = null),
                    icon: const Icon(LucideIcons300.arrowLeftDir, size: 16),
                    label: Text(context.tr('返回搜索结果', 'Back to search results')),
                  ),
                ),
                ChatMessageTile(
                  message: message,
                  synthesizeReply: widget.node.synthesizeReply,
                  openProjectLink: widget.openProjectLink,
                ),
              ] else ...[
                Semantics(
                  liveRegion: true,
                  child: Text(
                    query.isNotEmpty && matches.isEmpty
                        ? context.tr(
                            '已加载的消息中没有匹配结果。',
                            'No matches in the loaded messages.',
                          )
                        : context.tr('搜索已加载的消息', 'Search loaded messages'),
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
                ),
                for (final (message, excerpt) in matches.take(30))
                  WorkPanelAction(
                    icon: LucideIcons300.messageSquare,
                    label: excerpt,
                    description: switch (message.role) {
                      'goal' => 'Goal',
                      'user' => context.tr('你', 'You'),
                      _ => context.tr('回复', 'Reply'),
                    },
                    onPressed: () {
                      FocusScope.of(context).unfocus();
                      setPanelState(() => selected = message);
                      Scrollable.maybeOf(context)?.position.jumpTo(0);
                    },
                  ),
                if (matches.length > 30)
                  Text(
                    context.tr(
                      '仅显示最近 30 条结果，请缩小搜索范围。',
                      'Only the 30 most recent results are shown. Narrow your search for more specific results.',
                    ),
                  ),
              ],
            ],
          );
        },
      ),
    );
  }

  static final _whitespace = RegExp(r'\s+');

  String _historyPreview(ChatMessage message, BuildContext context) {
    final language = WorkLanguageScope.maybeOf(context)?.language;
    final cached = _historyPreviews[message];
    if (cached != null && cached.$1 == language) return cached.$2;
    final text = message
        .textFor(context: context)
        .replaceAll(_whitespace, ' ')
        .trim();
    final preview = text.isEmpty
        ? context.tr('用户消息', 'User message')
        : _messageExcerpt(text, 0);
    _historyPreviews[message] = (language, preview);
    return preview;
  }

  String _messageExcerpt(String text, int matchStart) {
    var start = (matchStart - 32).clamp(0, text.length - 1);
    if (text.codeUnitAt(start) & 0xfc00 == 0xdc00) start++;
    final runes = RuneIterator.at(text, start);
    var end = start;
    for (var i = 0; i < 150 && runes.moveNext(); i++) {
      end = runes.rawIndex + runes.currentSize;
    }
    final excerpt = text
        .substring(start, end)
        .replaceAll(_whitespace, ' ')
        .trim();
    return '${start == 0 ? '' : '…'}$excerpt${end < text.length ? '…' : ''}';
  }

  bool get _hasNativeHistory =>
      _access?.commands.containsAll(const {
        'get_message_summaries',
        'get_message_window',
      }) ==
      true;

  bool get _canOpenEarlierMessages =>
      !_loading &&
      _limit < 2000 &&
      _access?.snapshotLimit == true &&
      _transcript?.hasMore == true;

  bool _onTimelineScroll(ScrollNotification notification) {
    if (notification.depth != 0 || _correctingExpansion) return false;
    if (notification is UserScrollNotification &&
        notification.direction != ScrollDirection.idle) {
      _link.liveActivity(_id, running: _transcript?.running == true);
      _pendingExpansion = null;
    }
    if (_earlierScheduled || !_canOpenEarlierMessages) {
      return false;
    }
    final delta = switch (notification) {
      ScrollUpdateNotification(:final scrollDelta) => scrollDelta ?? 0.0,
      OverscrollNotification(:final overscroll) => overscroll,
      _ => 0.0,
    };
    final metrics = notification.metrics;
    // The latest-first list is reversed. A timeline centered on a selected
    // question uses the opposite scroll direction for older messages.
    final approachingHistory = switch (metrics.axisDirection) {
      AxisDirection.up => delta > 0 && metrics.extentAfter <= 48,
      AxisDirection.down => delta < 0 && metrics.extentBefore <= 48,
      _ => false,
    };
    if (approachingHistory) {
      _earlierScheduled = true;
      final generation = _generation;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _earlierScheduled = false;
        if (_current(generation)) unawaited(_openEarlierMessages());
      });
    }
    return false;
  }

  void _adjustExpansion(ScrollPosition position, double offset) {
    final next = offset.clamp(
      position.minScrollExtent,
      position.maxScrollExtent,
    );
    if ((next - position.pixels).abs() <= 0.5) return;
    _correctingExpansion = true;
    try {
      position.jumpTo(next);
    } finally {
      _correctingExpansion = false;
    }
  }

  void _revealExpansion(
    BuildContext tileContext,
    bool expanded, {
    int groupRows = 0,
  }) {
    if (!_scroll.hasClients) return;
    final tile = tileContext.findRenderObject();
    final viewport = RenderAbstractViewport.maybeOf(tile);
    if (tile is! RenderBox || viewport == null) return;
    final position = _scroll.position;
    final top = tile.localToGlobal(Offset.zero, ancestor: viewport).dy;
    final reversed = position.axisDirection == AxisDirection.up;
    final expansion = _pendingExpansion = Object();
    // A long row can be recycled before the next frame when collapsing in
    // reverse. Bring its trailing edge into the viewport before it shrinks.
    final overflow = top + tile.size.height - position.viewportDimension;
    if (!expanded && reversed && overflow > 0) {
      _adjustExpansion(position, position.pixels - overflow);
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _pendingExpansion != expansion) return;
      _pendingExpansion = null;
      if (!tile.attached ||
          !viewport.attached ||
          !_scroll.hasClients ||
          _scroll.position != position) {
        return;
      }
      final current = tile.localToGlobal(Offset.zero, ancestor: viewport).dy;
      double offsetFor(double target) =>
          position.pixels + (reversed ? target - current : current - target);

      // Measure after layout. Keep the header still when possible and show
      // the start of details that are taller than the timeline. Group rows
      // are siblings, so their height is not part of the header box.
      var target = top;
      if (expanded) {
        final groupHeight = groupRows == 0
            ? 0.0
            : reversed
            ? top - current
            : groupRows * 48.0;
        final height = tile.size.height + groupHeight;
        final room = position.viewportDimension - height;
        target = top.clamp(0.0, room > 8 ? room - 8 : 0.0);
        if (_historyAnchor != null ||
            offsetFor(target) - position.minScrollExtent >= _latestDistance) {
          // Leave the floating shortcut below the expanded panel.
          const clearance = ToolDetailBounds.shortcutClearance;
          target = top.clamp(0.0, room > clearance ? room - clearance : 0.0);
        }
      }
      _adjustExpansion(position, offsetFor(target));
    });
  }

  Future<void> _openEarlierMessages() async {
    if (!_canOpenEarlierMessages) return;
    _limit = (_limit + 100).clamp(80, 2000);
    await _sync(forceSnapshot: true);
  }

  Future<void> _loadHistoryMarks(String? oldestLoaded) async {
    if (_loading || _loadingHistoryMarks) return;
    if (!_hasNativeHistory || _historyUnavailable) {
      await _openEarlierMessages();
      return;
    }
    _loadingHistoryMarks = true;
    try {
      var leaf = _historyLeaf;
      var before = _historyBefore;
      var latestQuestions = const <QuestionSummary>[];
      if (leaf == null) {
        final latest = await widget.node.questionSummaries(_id);
        if (!mounted) return;
        leaf = latest.leafId;
        if (leaf == null || latest.nextBeforeId == null) {
          setState(() {
            _olderQuestions.addAll(latest.questions);
            _historyLeaf = leaf;
            _historyEnd = true;
          });
          return;
        }
        final known = latest.questions.any(
          (question) => question.entryId == oldestLoaded,
        );
        if (oldestLoaded == null || known) {
          latestQuestions = latest.questions;
        }
        before = oldestLoaded ?? latest.nextBeforeId;
      }
      final page = await widget.node.questionSummaries(
        _id,
        leafId: leaf,
        beforeId: before,
      );
      if (!mounted) return;
      setState(() {
        _olderQuestions.addAll(latestQuestions);
        final seen = _olderQuestions
            .map((question) => question.entryId)
            .toSet();
        _olderQuestions.insertAll(
          0,
          page.questions.where((question) => seen.add(question.entryId)),
        );
        _historyLeaf = leaf;
        _historyBefore = page.nextBeforeId;
        _historyEnd = page.nextBeforeId == null;
      });
    } on NodeException catch (error) {
      if (!mounted) return;
      if (error.status == 404 || error.status == 501) {
        _historyUnavailable = true;
        await _openEarlierMessages();
        if (mounted) setState(() {});
      } else {
        if (error.status == 409) {
          setState(() {
            _olderQuestions.clear();
            _historyLeaf = _historyBefore = null;
            _historyEnd = false;
          });
        }
        _actionFailed(error);
      }
    } finally {
      _loadingHistoryMarks = false;
    }
  }

  Future<void> _readForkCapability(int generation) async {
    try {
      final actions = await widget.node.sessionManagementCapabilities();
      if (_current(generation)) {
        setState(() => _nodeSupportsFork = actions.contains('fork'));
      }
    } on NodeException {
      // Optional node management actions require an advertised capability.
    }
  }

  bool get _canForkQuestion =>
      _nodeSupportsFork && _caughtUp && widget.forkFromQuestion != null;

  Future<void> _branchFromTimeline(String entryId) async {
    if (!_canForkQuestion) return;
    try {
      await widget.forkFromQuestion!(entryId);
    } on QuestionHistoryForkCancelled {
      return;
    } on NodeException catch (error) {
      _actionFailed(error);
    } catch (_) {
      if (!mounted) return;
      setState(
        () => _actionError = (
          '无法从此提问创建分支。',
          'Could not branch from this question.',
        ),
      );
    }
  }

  void _quoteInComposer(String quote) {
    if (!mounted || _submission.sending) return;
    final draft = _draft.text;
    _writeComposer(
      draft.isEmpty || draft.endsWith('\n')
          ? '$draft$quote'
          : '$draft\n\n$quote',
    );
  }

  Future<void> _restoreInComposer(ChatMessage message) async {
    if (!mounted) return;
    final submission = _submission;
    final revision = submission.draftRevision;
    try {
      final restored = await message.restoreDraft();
      if (!mounted ||
          submission != _submission ||
          revision != submission.draftRevision) {
        return;
      }
      await _editInComposer(restored.text, attachments: restored.attachments);
    } on FormatException catch (error) {
      if (mounted && submission == _submission) {
        setState(() => _actionError = _attachmentError(error));
      }
    }
  }

  Future<void> _editInComposer(
    String text, {
    List<DraftAttachment> attachments = const [],
  }) async {
    if (!mounted) return;
    final submission = _submission;
    if (submission._readingAttachments || submission.sending) return;
    if (_draft.text.isNotEmpty || submission.hasDraft) {
      final files = List.of(submission._attachments);
      final images = List.of(submission._reclaimedImages);
      final draftRevision = submission.draftRevision;
      final replace = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(context.tr('替换当前草稿？', 'Replace the current draft?')),
          content: Text(
            context.tr(
              '此消息将替换草稿文字并移除草稿附件。',
              'This message will replace the draft text and remove its attachments.',
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: Text(context.tr('保留草稿', 'Keep draft')),
            ),
            TextButton(
              onPressed: () => Navigator.pop(context, true),
              child: Text(context.tr('替换草稿', 'Replace draft')),
            ),
          ],
        ),
      );
      if (replace != true ||
          !mounted ||
          submission != _submission ||
          draftRevision != submission.draftRevision ||
          !listEquals(files, submission._attachments) ||
          !listEquals(images, submission._reclaimedImages) ||
          submission._readingAttachments ||
          submission.sending) {
        return;
      }
      submission._attachments.clear();
      submission._reclaimedImages.clear();
    }
    submission._attachments.addAll(attachments);
    _writeComposer(text);
  }

  void _writeComposer(String text) {
    _readingEntry?.remove();
    _draft.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
    setState(() => _actionError = null);
    _draftFocus.requestFocus();
  }

  Future<void> _showQuestionHistory({
    ({String entryId, String leafId})? initialQuestion,
  }) => showQuestionHistory(
    context,
    node: widget.node,
    sessionId: _id,
    nativeHistory: _hasNativeHistory,
    initialQuestion: initialQuestion,
    onReturnToLatest: initialQuestion == null ? null : _returnToLatest,
    messages: _transcript?.messages ?? const [],
    authorizationLost: widget.authorizationLost,
    openProjectLink: widget.openProjectLink,
    forkFromQuestion: _canForkQuestion ? widget.forkFromQuestion : null,
  );

  bool get _canMutateQueue => mounted && _actions.mutateQueue;

  Future<void> _sendNow(
    SessionSubmission submission,
    PriorityMessage message,
    bool Function() sameTurn,
  ) async {
    // Withdrawal already succeeded. Retain the full text on its original
    // session even if the user navigated away or the run ended meanwhile.
    message.stage = PriorityMessageStage.paused;
    if (!submission._priorityQueue.contains(message)) {
      submission._priorityQueue.add(message);
    }
    if (!sameTurn() ||
        !_canFinishEnqueue ||
        submission.sending ||
        submission.unknown ||
        submission.queueOutcomeUnknown) {
      submission.refresh();
      if (mounted) {
        showWorkNotice(
          context,
          context.tr(
            '任务状态已变化，消息已保留。',
            'The task changed. Your message was kept.',
          ),
        );
      }
      return;
    }
    message.stage = PriorityMessageStage.sending;
    submission.refresh();
    var accepted = false;
    try {
      accepted = await _submitQueued(message.text, sameTurn: sameTurn);
    } on NodeException catch (error) {
      if (mounted) _actionFailed(error);
    } finally {
      if (accepted) {
        submission._removePriority(message);
      } else {
        message.stage = PriorityMessageStage.paused;
        submission.refresh();
      }
    }
    if (!mounted) return;
    showWorkNotice(
      context,
      accepted
          ? context.tr(
              '已发送给当前任务，正在执行的工具可能会先完成。',
              'Sent to the current task. A running tool may finish first.',
            )
          : context.tr(
              '未确认立即发送，消息已暂停，请核对。',
              'Delivery was not confirmed. Check the paused message.',
            ),
    );
  }

  bool get _goalAvailable =>
      !_isAcp &&
      _access?.commands.containsAll(const {
            'get_session_branch',
            'execute_command',
          }) ==
          true;

  Widget _goalStrip() {
    final submission = _submission;
    final generation = _generation;
    return _GoalStrip(
      key: ValueKey((widget.node, _id)),
      node: widget.node,
      id: _id,
      online: _caughtUp && _active && !_hidden,
      generation: generation,
      current: () =>
          _current(generation) && _caughtUp && !_hidden && _goalAvailable,
      updates: _goalUpdates,
      canChange: () =>
          _canMutateQueue &&
          !_checkingPriorQueue &&
          !_submission._runtimeBlocksSend,
      onBusy: (busy) {
        submission._setChangingGoal(busy);
        if (mounted && !busy) _queueUpdates.value++;
      },
      onError: (error) {
        if (_current(generation)) _link.fail(error);
        if (error.authorizationLost) widget.authorizationLost();
      },
    );
  }

  Widget _queuePanel(double maxListHeight) {
    final submission = _submission;
    final commands = _access?.commands ?? const <String>{};
    final generation = _generation;
    final settled = submission._settlements;
    bool sameTurn() =>
        _current(generation) && submission._settlements == settled;
    return MessageQueuePanel(
      key: ValueKey((widget.node, _id, 'queue')),
      node: widget.node,
      sessionId: _id,
      commands: commands,
      canMutate: () => _canMutateQueue,
      prioritize: submission._prioritize,
      running: _transcript?.running == true,
      sendNow: _canFinishEnqueue && _canMutateQueue
          ? (message) => unawaited(_sendNow(submission, message, sameTurn))
          : null,
      onPriorityTransfer: (active) {
        submission._transferringPriority = active;
        if (mounted) {
          setState(() {});
          _updateDeliveryWindow();
          if (!active) _schedulePendingWork();
        }
      },
      removePriority: submission._removePriority,
      keepCopy: submission._keepQueueCopy,
      priority: submission._priorityQueue,
      prioritySending: submission.sending,
      restoreDraft: submission._restoreQueuedDraft,
      restoreLocal: (entry) {
        final local = entry.local!;
        try {
          DraftAttachment.validateCount([
            ...submission._attachments,
            ...local.files,
          ]);
        } on FormatException catch (error) {
          setState(() => _actionError = _attachmentError(error));
          return;
        }
        if (!submission._priorityQueue.remove(entry)) return;
        submission._attachments.addAll(local.files);
        submission._missingFiles |= local.missingFiles;
        if (local.text.isNotEmpty) submission._restoreQueuedDraft(local.text);
        submission.refresh();
        unawaited(submission.flushDraft());
      },
      authorizationLost: widget.authorizationLost,
      updates: _queueUpdates,
      maxListHeight: maxListHeight,
      pendingResume: _pendingResume && commands.contains('resume_pending'),
      resume: _canResumeQueue ? _resumeQueue : null,
    );
  }

  bool get _isAcp => _access?.protocol == 'acp';
  bool get _hasRuntime =>
      !_isAcp && _access?.commands.contains('get_state') == true;

  Future<void> _refreshRuntimeSummary() async {
    if (_isAcp) {
      final generation = _generation;
      final revision = ++_runtimeRevision;
      bool current() => _current(generation) && revision == _runtimeRevision;
      try {
        if (_backend == 'rpi' || _backend == 'ACP') {
          try {
            final backend = await widget.node.sessionBackend(_id);
            if (!current()) return;
            if (backend.trim().isNotEmpty && backend != 'rpi') {
              setState(() => _backend = backend);
            }
          } on NodeException catch (error) {
            if (error.authorizationLost) rethrow;
          }
        }
        if (!current()) return;
        final config = await widget.node.runtimeConfiguration(_id);
        if (current() && config.protocol == 'acp') {
          setState(() => _agentConfig = config);
        }
      } on NodeException catch (error) {
        if (current() && error.authorizationLost) {
          widget.authorizationLost();
        }
      }
      return;
    }
    if (!_hasRuntime || _submission._writingRuntimeChoice) return;
    final generation = _generation;
    final revision = ++_runtimeRevision;
    try {
      final summary = await widget.node.runtimeSummary(_id);
      if (_current(generation) && revision == _runtimeRevision) {
        setState(() => _runtimeSummary = summary);
      }
    } on NodeException catch (error) {
      if (_current(generation) && error.authorizationLost) {
        widget.authorizationLost();
      }
    }
  }

  Future<void> _refreshRuntimeModels(int generation) async {
    try {
      final models = await widget.node.runtimeModels(_id);
      if (!_current(generation)) return;
      setState(() {
        _runtimeModels = {
          for (final model in models) (model.provider, model.id): model,
        };
      });
    } on NodeException catch (error) {
      if (_current(generation) && error.authorizationLost) {
        widget.authorizationLost();
      }
    }
  }

  bool get _canChooseRuntime =>
      mounted &&
      _caughtUp &&
      _hasRuntime &&
      !_submission._writingRuntimeChoice &&
      _submission._unverifiedRuntimeChoice == null;

  bool get _canChangeRuntime =>
      mounted &&
      _caughtUp &&
      !_cancelling &&
      !_submission._savingFollowUp &&
      !_submission._changingGoal &&
      _idleForReadback &&
      !_submission.sending &&
      !_submission.queueOutcomeUnknown &&
      _submission.cursor == null;

  bool get _canApplyRuntime => _canChooseRuntime && _canChangeRuntime;

  void _chooseRuntime(RuntimeChoice choice) {
    if (!_canChooseRuntime || !choice.picker.supportedBy(_access?.commands)) {
      return;
    }
    // A setting chosen in the session supersedes the failed welcome preset.
    _submission._defaultsRevision = null;
    _submission._welcomeSelection = const RuntimeDefaults();
    final choices = _submission._runtimeChoices;
    final modelPending =
        choice is ThinkingChoice && choices.containsKey(RuntimePicker.model);
    if (!modelPending && choice.matches(_runtimeSummary)) {
      choices.remove(choice.picker);
    } else {
      choices[choice.picker] = choice;
    }
    _submission._runtimeNotice = null;
    _submission.refresh();
  }

  void _discardRuntimeChoices() {
    if (_submission._writingRuntimeChoice) return;
    _submission._runtimeChoices.clear();
    _submission._unverifiedRuntimeChoice = null;
    _submission._runtimeNotice = null;
    _submission.refresh();
  }

  Future<void> _applyRuntimeChoice() async {
    if (!_canApplyRuntime) return;
    final choices = _submission._runtimeChoices;
    final choice =
        choices[RuntimePicker.model] ?? choices[RuntimePicker.thinking];
    if (choice == null) return;
    if (!choice.picker.supportedBy(_access?.commands)) {
      _rejectRuntimeChoice((
        '节点已不支持所选设置。',
        'The node no longer supports the selected setting.',
      ));
      _submission.refresh();
      return;
    }
    if (choice.matches(_runtimeSummary)) {
      choices.remove(choice.picker);
      _submission.refresh();
      return;
    }
    await _updateRuntimeChoice(choice, write: true);
  }

  void _rejectRuntimeChoice((String, String) notice) {
    final submission = _submission;
    submission._runtimeChoices.clear();
    submission._runtimeNotice = notice;
    for (final message in submission._priorityQueue) {
      if (message.stage == PriorityMessageStage.waiting) {
        message.stage = PriorityMessageStage.paused;
      }
    }
  }

  Future<void> _updateRuntimeChoice(
    RuntimeChoice choice, {
    required bool write,
  }) async {
    final submission = _submission;
    if (submission._writingRuntimeChoice) return;
    final node = widget.node;
    final id = _id;
    submission._writingRuntimeChoice = true;
    submission._runtimeNotice = null;
    _runtimeRevision++;
    submission.refresh();
    try {
      if (write) {
        try {
          await choice.apply(node, id);
        } on NodeException catch (error) {
          if (!error.outcomeUnknown) {
            _rejectRuntimeChoice(workNodeErrorTranslation(error));
            if (mounted && error.authorizationLost) widget.authorizationLost();
            return;
          }
        }
        submission._runtimeChoices.remove(choice.picker);
        submission._unverifiedRuntimeChoice = choice;
      }
      final summary = await node.runtimeSummary(id);
      if (mounted) setState(() => _runtimeSummary = summary);
      if (choice.matches(summary)) {
        submission._unverifiedRuntimeChoice = null;
        final selected = switch (choice) {
          ModelChoice(:final model) => RuntimeDefaults(
            model: (model.provider, model.id),
          ),
          ThinkingChoice(:final level) => RuntimeDefaults(thinking: level),
        };
        await _syncConfirmedDefaults(node, summary, selected);
      }
    } on NodeException catch (error) {
      if (mounted && error.authorizationLost) widget.authorizationLost();
    } finally {
      submission._writingRuntimeChoice = false;
      submission.refresh();
    }
  }

  Future<void> _showRuntime([RuntimePicker? picker]) {
    stopAutoRead(sessionId: _id);
    return showRuntimePanel(
      context,
      node: widget.node,
      sessionId: _id,
      commands: _access?.commands ?? const {},
      canWrite: () => _canChangeRuntime && !_submission._runtimeBlocksSend,
      canChoose: () => _canChooseRuntime,
      choose: _chooseRuntime,
      pendingChoices: _submission._runtimeChoices,
      updates: _submission,
      currentSummary: () => _runtimeSummary,
      discardPending: _discardRuntimeChoices,
      authorizationLost: widget.authorizationLost,
      changed: () => unawaited(_refreshRuntimeSummary()),
      messageUsage: _transcript?.usage,
      lastCompactionSummary: _transcript?.latestCompactionSummary,
      backend: _backend,
      startAgent: widget.startAgent,
      picker: picker,
    );
  }

  Future<Uint8List> _projectImage(String path) async {
    try {
      return await widget.node.projectImage(widget.session.projectId!, path);
    } on NodeException catch (error) {
      if (mounted && error.authorizationLost) widget.authorizationLost();
      rethrow;
    }
  }

  Future<void> _showTrace() => showExecutionTrace(context, _trace);

  Future<void> _showTools() async {
    // The panel hears both trace and transcript events. Keep only the current
    // page and reuse a card while its immutable message and timing agree.
    var cards = <_ToolCardKey, ChatMessageTile>{};
    await showWorkPanel<void>(
      context,
      title: '工具记录',
      englishTitle: 'Tool history',
      builder: (context) => ListenableBuilder(
        listenable: Listenable.merge([_toolUpdates, _trace]),
        builder: (context, _) {
          final transcript = _transcript!;
          final language = WorkLanguageScope.maybeOf(context)?.language;
          final previous = cards;
          cards = <_ToolCardKey, ChatMessageTile>{};
          for (final tool in transcript.toolsNewestFirst.take(50)) {
            final duration = _trace.toolDuration(tool.id);
            final key = (tool, duration, language);
            cards[key] =
                previous[key] ??
                ChatMessageTile(
                  key: ValueKey(tool.id),
                  message: tool,
                  durationLabel: duration?.labelFor(context: context),
                  compactDurationLabel: duration?.elapsed.compactToolTime,
                );
          }
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              ...cards.values,
              if (cards.isEmpty)
                Padding(
                  padding: const EdgeInsets.all(12),
                  child: Text(
                    context.tr(
                      '当前加载的会话记录暂无工具调用。',
                      'There are no tool calls in the loaded conversation history.',
                    ),
                  ),
                ),
              if (transcript.toolCount > 50)
                Padding(
                  padding: const EdgeInsets.all(12),
                  child: Text(
                    context.tr(
                      '这里显示最近 50 条工具记录，更早的记录可在会话中查看。',
                      'Showing the 50 most recent tool calls. See the conversation for earlier calls.',
                    ),
                  ),
                ),
            ],
          );
        },
      ),
    );
  }

  Future<void> _showSessionNode() => showDialog<void>(
    context: context,
    barrierColor: Colors.transparent,
    builder: (context) => Dialog(
      alignment: AlignmentDirectional.topEnd,
      insetPadding: const EdgeInsets.fromLTRB(12, 56, 12, 12),
      constraints: const BoxConstraints(maxWidth: 340),
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              context.tr('会话节点', 'Session node'),
              style: Theme.of(context).textTheme.titleMedium,
            ),
            const SizedBox(height: 12),
            Text(context.tr('节点地址', 'Node address')),
            SelectableText(
              widget.node.origin.toString(),
              contextMenuBuilder: workEditableMenu,
            ),
            const SizedBox(height: 12),
            Text(context.tr('节点 ID', 'Node ID')),
            SelectableText(
              widget.node.nodeId,
              contextMenuBuilder: workEditableMenu,
            ),
          ],
        ),
      ),
    ),
  );

  Widget _footer(List<_StatusAction> actions) {
    final summary = _runtimeSummary;
    final usage = RuntimeUsage(
      summary,
      messages: _transcript?.usage,
      modelWindow:
          _runtimeModels[(summary?.provider, summary?.modelId)]?.contextWindow,
    );
    final theme = Theme.of(context);
    final color = theme.colorScheme.onSurfaceVariant;
    final style = theme.textTheme.labelSmall?.copyWith(color: color);
    final scope = usage.scope.label(context);
    final cache = usage.cachePercent == null
        ? '—'
        : '${usage.cachePercent!.round()}%';
    final percent = usage.percent == null
        ? '—'
        : '${usage.percent!.toStringAsFixed(1)}%';
    final estimate = usage.estimated && usage.tokens != null ? '≈' : '';
    final contextLabel = usage.estimated
        ? context.tr('当前上下文占用（估算）', 'Current context usage (estimated)')
        : context.tr('当前上下文占用', 'Current context usage');

    Widget metric(
      IconData icon,
      String detail, {
      String? value,
      VoidCallback? onTap,
    }) {
      final content = Padding(
        padding: const EdgeInsets.symmetric(vertical: 4),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          spacing: 4,
          children: [
            Icon(icon, size: 14),
            if (value != null) Text(value, style: style, maxLines: 1),
          ],
        ),
      );
      return Tooltip(
        message: detail,
        excludeFromSemantics: true,
        child: Semantics(
          label: detail,
          button: onTap != null,
          onTap: onTap,
          excludeSemantics: true,
          child: onTap == null
              ? content
              : InkWell(
                  onTap: onTap,
                  borderRadius: workControlRadius,
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(
                      minWidth: 44,
                      minHeight: 32,
                    ),
                    child: Center(child: content),
                  ),
                ),
        ),
      );
    }

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Row(
        children: [
          for (final action in actions) _statusButton(action),
          Expanded(
            child: SingleChildScrollView(
              primary: false,
              scrollDirection: Axis.horizontal,
              child: IconTheme.merge(
                data: IconThemeData(color: color),
                child: Row(
                  spacing: 12,
                  children: [
                    for (final (icon, label, count) in [
                      (
                        LucideIcons300.arrowUp,
                        context.tr('输入', 'Input'),
                        usage.input,
                      ),
                      (
                        LucideIcons300.arrowDown,
                        context.tr('输出', 'Output'),
                        usage.output,
                      ),
                    ])
                      metric(
                        icon,
                        '$scope · $label ${formatRuntimeNumber(count)} Token',
                        value: _compactTokens(count),
                      ),
                    metric(
                      LucideIcons300.database,
                      '$scope · ${context.tr('缓存命中', 'Cache hit')} $cache\n${context.tr('缓存读取 / 含缓存的总输入', 'Cache reads / Total input including cache')}',
                      value: cache,
                    ),
                    if (WorkPreferences.of(context).showContextUsage)
                      metric(
                        LucideIcons300.gauge,
                        '$contextLabel ${formatRuntimeNumber(usage.tokens)} / ${formatRuntimeNumber(usage.window)} Token ($percent)',
                        value:
                            '$estimate${_compactTokens(usage.tokens)} / ${_compactTokens(usage.window)} ($percent)',
                        onTap: _hasRuntime ? _showRuntime : null,
                      ),
                    _TurnClock(
                      trace: _trace,
                      running: _online && _trace.runningDuration != null,
                      finished: _transcript?.running == false
                          ? _submission._turnTiming.finishedFor(
                              _transcript?.latestReplyEntry,
                            )
                          : null,
                      metric: (detail, value) =>
                          metric(LucideIcons300.timer, detail, value: value),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _statusButton(_StatusAction action) => Semantics(
    liveRegion: true,
    child: IconButton(
      tooltip: action.label,
      onPressed: action.run,
      icon: Icon(action.icon, size: 18),
    ),
  );

  Future<void> _showNotices(List<String> notices) => showDialog<void>(
    context: context,
    builder: (context) => WorkDialog(
      title: context.tr('会话提示', 'Conversation notices'),
      content: SelectableText(
        notices.join('\n\n'),
        contextMenuBuilder: workEditableMenu,
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(context.tr('关闭', 'Close')),
        ),
      ],
    ),
  );

  Future<void> _showShortcuts(List<_SessionShortcut> shortcuts) async {
    FocusScope.of(context).unfocus();
    final action = await showWorkPanel<VoidCallback>(
      context,
      title: '会话操作',
      englishTitle: 'Session actions',
      builder: (context) => LayoutBuilder(
        builder: (context, constraints) {
          final large = MediaQuery.textScalerOf(context).scale(12) > 16;
          final columns = (constraints.maxWidth / (large ? 132 : 92))
              .floor()
              .clamp(1, 4);
          return Wrap(
            runSpacing: 8,
            children: [
              for (final item in shortcuts)
                SizedBox(
                  width: constraints.maxWidth / columns,
                  child: TextButton(
                    onPressed: item.open == null
                        ? null
                        : () => Navigator.pop(context, item.open),
                    style: TextButton.styleFrom(
                      shape: const RoundedRectangleBorder(
                        borderRadius: workControlRadius,
                      ),
                      foregroundColor: Theme.of(context).colorScheme.onSurface,
                      padding: const EdgeInsets.symmetric(
                        horizontal: 4,
                        vertical: 10,
                      ),
                    ),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(item.icon, size: 22),
                        const SizedBox(height: 6),
                        Text(
                          item.label,
                          textAlign: TextAlign.center,
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                          style: const TextStyle(fontSize: 12),
                        ),
                      ],
                    ),
                  ),
                ),
            ],
          );
        },
      ),
    );
    if (mounted) action?.call();
  }

  @override
  Widget build(BuildContext context) {
    final transcript = _transcript;
    final dialogs = transcript?.dialogs ?? const <PendingDialog>[];
    final running = transcript?.running == true;
    final stopping = running && _cancelling;
    final pending = _submission.cursor != null;
    final theme = Theme.of(context);
    final scaler = MediaQuery.textScalerOf(context);
    final title = Text(
      widget.session.title,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
    );
    final viewport = MediaQuery.sizeOf(context);
    final width = viewport.width - MediaQuery.paddingOf(context).horizontal;
    final compactActions = width < 680 || scaler.scale(14) > 20;
    final toggle = widget.toggleSidebar;
    final leadingCount =
        1 + (widget.drawer == null ? 0 : 1) + (toggle == null ? 0 : 1);
    final nodeInMenu = width < 460 && leadingCount > 1;
    final narrow = width < 235 + leadingCount * 48;
    final sessionNodeLabel = context.tr(
      '会话节点 ${widget.node.origin.authority}',
      'Session node ${widget.node.origin.authority}',
    );
    final canSearch =
        transcript != null && transcript.messages.length > transcript.toolCount;
    final hasTools = transcript != null && transcript.toolCount > 0;
    final hasQuestions =
        _hasNativeHistory || transcript?.hasUserMessages == true;
    _SessionShortcut shortcut(
      IconData icon,
      String label,
      VoidCallback open, {
      bool enabled = true,
    }) => (icon: icon, label: label, open: enabled ? open : null);
    final shortcuts = [
      if (nodeInMenu)
        shortcut(workNodeIcon, sessionNodeLabel, _showSessionNode),
      if (compactActions)
        shortcut(
          LucideIcons300.search,
          context.tr('搜索消息', 'Search messages'),
          _searchMessages,
          enabled: canSearch,
        ),
      if (widget.openProject case final openProject?)
        shortcut(
          LucideIcons300.folderOpen,
          context.tr('项目文件和变更', 'Project files and changes'),
          openProject,
        ),
      if (hasQuestions)
        shortcut(
          LucideIcons300.history,
          context.tr('提问历史', 'Question history'),
          _showQuestionHistory,
        ),
      if (transcript != null)
        shortcut(
          LucideIcons300.activity,
          context.tr('执行轨迹', 'Execution trace'),
          _showTrace,
        ),
      if (widget.aggregateTools && hasTools)
        for (final expand in [true, false])
          shortcut(
            expand ? Icons.unfold_more : Icons.unfold_less,
            expand
                ? context.tr('展开全部工具过程', 'Expand all tool groups')
                : context.tr('折叠全部工具过程', 'Collapse all tool groups'),
            () => setState(() => _submission._setActivities(expand)),
          ),
      if (compactActions)
        shortcut(
          LucideIcons300.terminal,
          context.tr('工具记录', 'Tool history'),
          _showTools,
          enabled: hasTools,
        ),
      if (compactActions)
        shortcut(
          LucideIcons300.refreshCw,
          context.tr('重新同步', 'Resync'),
          _manualSync,
          enabled: _canRefresh,
        ),
      shortcut(
        LucideIcons300.settings,
        context.tr('设置', 'Settings'),
        widget.showSettings ?? () => showWorkSettings(context),
      ),
    ];
    final sessionStatus = _sessionStatus;
    final sessionLabel = sessionStatusLabel(sessionStatus, context: context);
    final stoppingLabel = context.tr('正在停止…', 'Stopping…');
    final runningLabel = context.tr('执行中', 'Running');
    final issue = _connectionIssue;
    final connectionLabel = switch (issue) {
      final problem? => problem.label(context),
      _ when !_online && _syncStep != null => context.tr(
        _syncStep!.$1,
        _syncStep!.$2,
      ),
      _ when _connectionError != null => WorkConnectionIssue.disconnected.label(
        context,
      ),
      _ when _online && !_caughtUp => context.tr(
        '正在补齐消息…',
        'Catching up on messages…',
      ),
      _ => null,
    };
    final showConnection =
        connectionLabel != null &&
        (issue != null ||
            _connectionError != null ||
            _showSyncProgress ||
            _online);
    final showRestored = _restoredNotice?.isActive == true;
    Widget mark(IconData icon) => Icon(
      icon,
      size: 19,
      color: icon == LucideIcons300.circleAlert
          ? theme.colorScheme.error
          : null,
    );
    final linkLabel =
        connectionLabel ??
        (switch ((_loading, _online, _active)) {
          (true, _, _) => context.tr('正在同步…', 'Syncing…'),
          (_, false, true) => context.tr('正在连接…', 'Connecting…'),
          (_, false, false) => context.tr('实时连接已暂停', 'Live connection paused'),
          _ => context.tr('已连接', 'Connected'),
        });
    final linkBlocked =
        issue == WorkConnectionIssue.signIn ||
        issue == WorkConnectionIssue.certificate;
    final linkConnected = _caughtUp && connectionLabel == null;
    final showLinkInHeader =
        _reading || !narrow || width >= leadingCount * 48 + 192;
    final linkAction = IconButton(
      key: const ValueKey('conversation-link-signal'),
      tooltip: linkLabel,
      onPressed: _showConnectionLatency,
      constraints: const BoxConstraints.tightFor(width: 38, height: 48),
      padding: EdgeInsets.zero,
      icon: linkBlocked
          ? mark(LucideIcons300.unplug)
          : ValueListenableBuilder<Duration?>(
              valueListenable: _latency,
              builder: (_, latency, _) => WorkReconnectIndicator(
                connected: linkConnected,
                latency: latency,
              ),
            ),
    );
    final isActiveSession =
        running || stopping || activeSessionStatusLabel(sessionStatus) != null;
    final (sessionMarkLabel, sessionMark) = switch (sessionStatus) {
      _ when isActiveSession && !_caughtUp => (null, null),
      _ when stopping => (stoppingLabel, mark(LucideIcons300.circleStop)),
      'awaiting_input' ||
      'waiting_for_input' => (sessionLabel!, mark(LucideIcons300.circlePause)),
      'running' => (sessionLabel!, const WorkRunningDot()),
      'starting' => (sessionLabel!, mark(LucideIcons300.clock)),
      'cancelling' ||
      'stopping' => (sessionLabel!, mark(LucideIcons300.circleStop)),
      'offline' => (null, null),
      'closed' => (sessionLabel!, mark(LucideIcons300.circleX)),
      _ when _pendingResume => (
        SessionIssue.needsResume.localizedLabel(context: context),
        mark(LucideIcons300.circlePause),
      ),
      _
          when _settlementOutcome == 'aborted' ||
              _settlementOutcome == 'cancelled' =>
        (context.tr('本轮已停止', 'Turn stopped'), mark(LucideIcons300.circleStop)),
      _ when _canContinueRun => (
        SessionIssue.interrupted.localizedLabel(context: context),
        mark(LucideIcons300.circleAlert),
      ),
      _ when running => (runningLabel, const WorkRunningDot()),
      _
          when _caughtUp &&
              pending &&
              !_submission.unknown &&
              !_submission.queueOutcomeUnknown =>
        (
          context.tr('等待节点处理', 'Waiting for the node to process the request'),
          mark(LucideIcons300.clock),
        ),
      _ when _settlementOutcome == 'completed' => (
        context.tr('本轮已完成', 'Turn completed'),
        mark(LucideIcons300.circleCheck),
      ),
      _ => (null, null),
    };
    Widget headerMark(String label, Widget child) => SizedBox.square(
      dimension: 22,
      child: Tooltip(
        message: label,
        excludeFromSemantics: true,
        child: Semantics(
          liveRegion: true,
          label: label,
          child: Center(child: child),
        ),
      ),
    );
    final runtimeNotice = switch (_submission) {
      _ when _submission._writingRuntimeChoice => context.tr(
        '正在提交并核对会话配置…',
        'Submitting and verifying session settings…',
      ),
      _ when _submission._unverifiedRuntimeChoice != null => context.tr(
        '配置结果待确认，请核对当前设置。',
        'The setting is unconfirmed. Check the current settings.',
      ),
      _ when _submission._runtimeChoices.isNotEmpty => context.tr(
        '配置待应用 · 会话空闲后生效',
        'Settings pending · Apply when the session is idle',
      ),
      SessionSubmission(_runtimeNotice: (final zh, final en)) => context.tr(
        zh,
        en,
      ),
      _ => null,
    };
    final notices = [
      if (running &&
          _submission._editorAttachments.isNotEmpty &&
          !_canQueue &&
          !_submission._savingFollowUp)
        context.tr(
          '附件已保留在草稿，空闲后可发送。',
          'Attachments kept in your draft. Send when idle.',
        ),
      if (_submission._missingFiles)
        context.tr(
          '部分草稿附件未能恢复，请重新添加。',
          'Some draft attachments are missing. Please add them again.',
        ),
      if (_submission._checkDelivery &&
          !_submission.unknown &&
          !_submission.queueOutcomeUnknown)
        context.tr(
          '上次发送结果未确认，请先核对会话和消息队列。',
          'Check the conversation and queue before resending.',
        ),
      ?runtimeNotice,
      if (!running && _runError != null) _runError!,
      if (_connectionError case final error? when !widget.node.keepsHistory)
        context.tr(error.$1, error.$2),
      if (_actionError case final error?) context.tr(error.$1, error.$2),
    ];
    final noticeLabel = context.tr('会话提示', 'Conversation notices');
    final statusActions = <_StatusAction>[
      if (_submission._unverifiedRuntimeChoice case final choice?
          when !_submission._writingRuntimeChoice) ...[
        if (_caughtUp && _hasRuntime)
          (
            label: context.tr('核对当前配置', 'Check current settings'),
            icon: LucideIcons300.refreshCw,
            run: () => _updateRuntimeChoice(choice, write: false),
          ),
        (
          label: context.tr('取消待应用设置', 'Discard pending settings'),
          icon: LucideIcons300.x,
          run: _discardRuntimeChoices,
        ),
      ],
      if (notices.isNotEmpty)
        (
          label: noticeLabel,
          icon: LucideIcons300.circleAlert,
          run: () => _showNotices(notices),
        ),
    ];
    final readingActions = [
      linkAction,
      IconButton(
        tooltip: context.tr('退出全屏阅读', 'Exit fullscreen reading'),
        onPressed: _readingEntry?.remove,
        icon: const Icon(LucideIcons300.minimize2),
      ),
      const SizedBox(width: 4),
    ];
    return Scaffold(
      key: _scaffold,
      onDrawerChanged: (open) {
        if (open) stopAutoRead(sessionId: _id);
      },
      drawer: _reading ? null : widget.drawer,
      appBar: AppBar(
        leadingWidth: _reading ? null : leadingCount * 48.0,
        automaticallyImplyLeading: false,
        leading: _reading
            ? null
            : Row(
                children: [
                  if (widget.drawer != null)
                    IconButton(
                      tooltip: context.tr('打开会话侧栏', 'Open session sidebar'),
                      onPressed: () => _scaffold.currentState?.openDrawer(),
                      icon: const Icon(LucideIcons300.panelLeft, size: 20),
                    ),
                  if (toggle != null)
                    IconButton(
                      tooltip: context.tr('切换会话侧栏', 'Toggle session sidebar'),
                      onPressed: toggle,
                      icon: const Icon(Icons.view_sidebar_outlined, size: 20),
                    ),
                  IconButton(
                    tooltip: MaterialLocalizations.of(context)
                        .backButtonTooltip,
                    onPressed: widget.close,
                    icon: const Icon(LucideIcons300.arrowLeftDir),
                  ),
                ],
              ),
        titleSpacing: _reading ? 16 : 0,
        title: _reading || narrow || widget.switchSession == null
            ? title
            : Tooltip(
                message: context.tr('切换会话', 'Switch sessions'),
                child: Semantics(
                  button: true,
                  child: InkWell(
                    onTap: widget.switchSession,
                    borderRadius: workControlRadius,
                    child: Padding(
                      padding: const EdgeInsetsDirectional.only(
                        end: 10,
                        top: 2,
                        bottom: 2,
                      ),
                      child: Row(
                        children: [
                          Flexible(child: title),
                          const SizedBox(width: 4),
                          Icon(
                            LucideIcons300.chevronsUpDown,
                            size: 15,
                            color: theme.colorScheme.onSurfaceVariant,
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
        actions: _reading
            ? readingActions
            : <Widget>[
                if (!nodeInMenu)
                  IconButton(
                    tooltip: sessionNodeLabel,
                    onPressed: _showSessionNode,
                    icon: const Icon(workNodeIcon, size: 19),
                  ),
                if (showLinkInHeader) ...[
                  linkAction,
                  if (sessionMarkLabel != null && sessionMark != null)
                    headerMark(sessionMarkLabel, sessionMark),
                ],
                if (!compactActions) ...[
                  if (hasTools)
                    IconButton(
                      tooltip: context.tr('工具记录', 'Tool history'),
                      onPressed: _showTools,
                      icon: const Icon(LucideIcons300.terminal, size: 18),
                    ),
                  if (canSearch)
                    IconButton(
                      tooltip: context.tr('搜索消息', 'Search messages'),
                      onPressed: _searchMessages,
                      icon: const Icon(LucideIcons300.search, size: 18),
                    ),
                  IconButton(
                    tooltip: context.tr('重新同步', 'Resync'),
                    onPressed: _canRefresh ? _manualSync : null,
                    icon: const Icon(LucideIcons300.refreshCw, size: 18),
                  ),
                ],
                IconButton(
                  tooltip: context.tr('全屏阅读', 'Fullscreen reading'),
                  onPressed: _enterReading,
                  icon: const Icon(LucideIcons300.maximize2),
                ),
                IconButton(
                  tooltip: _showHistoryRail
                      ? context.tr(
                          '隐藏历史消息导航',
                          'Hide message history navigation',
                        )
                      : context.tr(
                          '显示历史消息导航',
                          'Show message history navigation',
                        ),
                  isSelected: _showHistoryRail,
                  style: IconButton.styleFrom(
                    backgroundColor: _showHistoryRail
                        ? theme.colorScheme.surfaceContainerHighest
                        : null,
                  ),
                  onPressed: () =>
                      setState(() => _showHistoryRail = !_showHistoryRail),
                  icon: const Icon(LucideIcons300.listOrdered, size: 18),
                ),
                IconButton(
                  tooltip: context.tr('会话操作', 'Session actions'),
                  icon: const Icon(LucideIcons300.layoutGrid, size: 19),
                  onPressed: () => _showShortcuts(shortcuts),
                ),
                const SizedBox(width: 4),
              ],
      ),
      body: _sessionLayout(
        connectionNotice: showConnection || showRestored
            ? (compact) => _connectionNotice(
                showConnection
                    ? connectionLabel
                    : context.tr('连接已恢复', 'Connection restored'),
                issue,
                compact: compact,
                restored: !showConnection,
                showIndicator: !showLinkInHeader,
              )
            : null,
        child: Center(
          child: ConstrainedBox(
            constraints: BoxConstraints(
              maxWidth: WorkPreferences.of(context).messageWidth,
            ),
            child: LayoutBuilder(
              builder: (context, constraints) {
                final tight = constraints.maxHeight < 180;
                return Column(
                  children: [
                    if (!showConnection && _loading && transcript != null)
                      const LinearProgressIndicator(),
                    ..._timelineWithQueue(
                      timeline: Stack(
                        fit: StackFit.expand,
                        children: [
                          NotificationListener<ScrollMetricsNotification>(
                            onNotification: (notification) {
                              if (notification.depth == 0) {
                                _updateLatestShortcut();
                              }
                              return false;
                            },
                            child: _timeline(transcript, dialogs, tight: tight),
                          ),
                          if (_showLatest &&
                              (_submission._localPrompts.isNotEmpty ||
                                  transcript?.messages.isNotEmpty == true ||
                                  dialogs.isNotEmpty ||
                                  transcript?.hasMore == true))
                            PositionedDirectional(
                              end: 18,
                              bottom: 8,
                              child: IconButton.filledTonal(
                                tooltip: context.tr(
                                  '回到最新消息',
                                  'Jump to latest messages',
                                ),
                                onPressed: _returnToLatest,
                                icon: const Icon(
                                  LucideIcons300.arrowDown,
                                  size: 18,
                                ),
                              ),
                            ),
                        ],
                      ),
                      below: [
                        if (!tight &&
                            !_reading &&
                            _connectionError == null &&
                            (stopping || running && dialogs.isEmpty))
                          Padding(
                            padding: const EdgeInsetsDirectional.only(
                              start: 18,
                              bottom: 4,
                            ),
                            child: Align(
                              alignment: AlignmentDirectional.centerStart,
                              child: _ExecutionWaiting(
                                label: stopping ? stoppingLabel : runningLabel,
                                stopping: stopping,
                              ),
                            ),
                          ),
                        if (!_reading &&
                            !tight &&
                            _submission._runtimeBlocksSend &&
                            runtimeNotice != null)
                          Padding(
                            padding: const EdgeInsetsDirectional.fromSTEB(
                              18,
                              0,
                              18,
                              4,
                            ),
                            child: Semantics(
                              liveRegion: true,
                              child: Text(
                                runtimeNotice,
                                style: theme.textTheme.labelSmall,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                              ),
                            ),
                          ),
                      ],
                      showQueue: !_reading && !tight,
                      queueHeight: (constraints.maxHeight * 0.22).clamp(
                        48.0,
                        132.0,
                      ),
                    ),
                    if (!_reading &&
                        _goalAvailable &&
                        constraints.maxHeight >= 150)
                      _goalStrip(),
                    if (!_reading)
                      _composer(
                        running,
                        constraints.maxHeight,
                        statusActions: tight ? statusActions : const [],
                      ),
                    if (!tight && !_reading)
                      ConstrainedBox(
                        constraints: BoxConstraints(
                          minHeight: workComposerFooterHeight(context),
                        ),
                        child: _footer(statusActions),
                      ),
                  ],
                );
              },
            ),
          ),
        ),
      ),
    );
  }

  // Give the editor and Goal their space first. With the keyboard open,
  // a tall queue can scroll without pushing either control off screen.
  List<Widget> _timelineWithQueue({
    required Widget timeline,
    required List<Widget> below,
    required bool showQueue,
    required double queueHeight,
  }) {
    final history = Expanded(child: timeline);
    if (!_goalAvailable || !showQueue) {
      return [history, ...below, if (showQueue) _queuePanel(queueHeight)];
    }
    return [
      Expanded(
        child: LayoutBuilder(
          builder: (context, available) => Column(
            children: [
              history,
              if (available.maxHeight >= 90) ...below,
              ConstrainedBox(
                constraints: BoxConstraints(
                  maxHeight:
                      (available.maxHeight -
                              (available.maxHeight >= 90 ? 48 : 0))
                          .clamp(0.0, double.infinity),
                ),
                child: _queuePanel(queueHeight),
              ),
            ],
          ),
        ),
      ),
    ];
  }

  Widget _sessionLayout({
    required Widget child,
    Widget Function(bool compact)? connectionNotice,
  }) => SafeArea(
    child: LayoutBuilder(
      builder: (_, bounds) => Column(
        children: [
          if (connectionNotice != null)
            connectionNotice(bounds.maxHeight < 180),
          if (!_reading && widget.sessionTabs != null) widget.sessionTabs!,
          Expanded(
            child: WorkSplitView(
              projectPane: _reading ? null : widget.projectPane,
              sidebar: _reading ? null : widget.sidebar,
              child: ExternalAttachmentDrop(
                enabled: !_reading && _canAddAttachments,
                onDrop: (read) async {
                  await _loadAttachments(read);
                },
                child: child,
              ),
            ),
          ),
        ],
      ),
    ),
  );

  Listenable _toolRowUpdatesFor(ChatMessage message) {
    final id = message.id;
    if (message.toolStatus != 'Running' || id == null) {
      return const AlwaysStoppedAnimation(0);
    }
    return _toolRowUpdates.putIfAbsent(id, () => ValueNotifier(0));
  }

  ChatMessage? _visibleGoal(Transcript transcript) =>
      _caughtUp && !_cancelling && _submission._activePrompt == null
      ? transcript.liveGoal
      : null;

  _TimelineItems _timelineItems(
    Transcript transcript,
    List<PendingDialog> dialogs, {
    required bool tight,
    required bool railVisible,
  }) {
    // Local echoes can move as receipts arrive. Build transient layouts fresh.
    final streamingReply = transcript.streamingReply;
    final liveGoal = _visibleGoal(transcript);
    final key = _submission._localPrompts.isEmpty && dialogs.isEmpty
        ? (
            transcript,
            transcript.messageRevision,
            liveGoal,
            streamingReply,
            widget.aggregateTools,
            _submission._activityRevision,
            tight,
            railVisible,
          )
        : null;
    final cached = _cachedTimeline;
    if (cached != null && cached.key == key) return cached.layout;

    final rows = transcript.timelineRows;
    // A cached echo may hide the local bubble, but cannot acknowledge a write,
    // consume the draft or claim the echo before a live snapshot confirms it.
    final cachedEchoes = _showingCache ? <ChatMessage>{} : null;
    for (final pending in _submission._localPrompts.reversed) {
      if (cachedEchoes != null &&
          transcript.cursor > pending.cursor &&
          pending.takeEcho(transcript, cachedEchoes, preview: true)) {
        continue;
      }
      final position = pending.positionIn(
        rows,
        hasMore: transcript.hasMore,
        active: identical(pending, _submission._activePrompt),
      );
      if (position == null) continue;
      rows.insert(position, (
        message: pending.message,
        previousTodoUpdates: [],
      ));
    }
    final hasMore = transcript.hasMore;
    final layout = _TimelineItems();
    void addRow(TranscriptRow row, {bool nested = false}) {
      final message = row.message;
      if (message.isAutoGoal && !identical(message, liveGoal)) return;
      final key = ValueKey((
        message.role,
        message.role == 'compaction' ? message : message.id ?? message,
      ));
      if (railVisible && message.role == 'user') {
        if (message.id case final id?) layout.loadedIds.add(id);
        layout.questions.add((
          id: key,
          preview: (context) => _historyPreview(message, context),
        ));
      }
      final streaming = identical(message, streamingReply);
      Widget buildTile(BuildContext context, ChatMessage message) {
        final tile = ChatMessageTile(
          message: message,
          compact: tight,
          onQuoteInComposer: _submission.sending ? null : _quoteInComposer,
          onRestoreInComposer:
              _submission.sending || _submission._readingAttachments
              ? null
              : _restoreInComposer,
          onEditInComposer:
              _submission.sending || _submission._readingAttachments
              ? null
              : _editInComposer,
          onBranchFromQuestion: _canForkQuestion ? _branchFromTimeline : null,
          synthesizeReply: widget.node.synthesizeReply,
          openProjectLink: widget.openProjectLink,
          loadProjectImage: _loadProjectImage,
          durationLabel: _trace.toolDurationLabel(message.id, context: context),
          compactDurationLabel: _trace
              .toolDuration(message.id)
              ?.elapsed
              .compactToolTime,
          earlierTodoUpdates: row.previousTodoUpdates,
          onToolExpansionChanged: _revealExpansion,
        );
        return nested
            ? Padding(
                padding: const EdgeInsetsDirectional.only(start: 12),
                child: tile,
              )
            : tile;
      }

      Widget buildRow(BuildContext context) {
        if (streaming) {
          return ListenableBuilder(
            listenable: _replyUpdates,
            builder: (context, _) =>
                buildTile(context, transcript.streamingReply ?? message),
          );
        }
        if (!message.isTool) return buildTile(context, message);
        // Keep the same widget tree on completion to preserve expansion state.
        final running = message.toolStatus == 'Running';
        return ListenableBuilder(
          listenable: _toolRowUpdatesFor(message),
          builder: (context, _) => buildTile(
            context,
            running ? transcript.runningTool(message.id) ?? message : message,
          ),
        );
      }

      layout.add(key, buildRow);
    }

    if (hasMore) {
      layout.add(
        const ValueKey('earlier-messages'),
        (context) => Align(
          child: TextButton.icon(
            onPressed: _canOpenEarlierMessages ? _openEarlierMessages : null,
            icon: const Icon(LucideIcons300.history),
            label: Text(
              _limit >= 2000
                  ? context.tr(
                      '已达可加载的历史上限',
                      'Reached the conversation history limit',
                    )
                  : context.tr('加载更早的消息', 'Load earlier messages'),
            ),
          ),
        ),
      );
    }
    if (widget.aggregateTools) {
      for (final group in transcriptActivityGroups(rows)) {
        if (!group.first.message.groupWithTools) {
          addRow(group.single);
          continue;
        }
        final first = group.first;
        final id = (first.previousTodoUpdates.firstOrNull ?? first.message).id!;
        final calls = <ChatMessage>[];
        for (final row in group) {
          calls.addAll(row.previousTodoUpdates);
          calls.add(row.message);
        }
        final open =
            _submission._activityOverrides[id] ??
            _submission._expandActivities ??
            calls.any((tool) => tool.opensToolGroup);
        layout.add(
          ValueKey(('activity', id)),
          (_) => Builder(
            builder: (context) => _activityHeader(
              transcript: transcript,
              tools: calls,
              open: open,
              onTap: () {
                _revealExpansion(context, !open, groupRows: group.length);
                setState(() => _submission._setActivities(!open, id: id));
              },
            ),
          ),
        );
        if (open) {
          for (final row in group) {
            addRow(row, nested: true);
          }
        }
      }
    } else {
      for (final row in rows) {
        addRow(row);
      }
    }
    for (final dialog in dialogs) {
      layout.add(
        ValueKey(('dialog', dialog.id)),
        (_) => _QuestionCard(
          dialog: dialog,
          enabled:
              _caughtUp &&
              _access?.dialogReply == true &&
              _dialogRequest == null,
          answer: (value) => _respond(dialog, value: value),
          cancel: () => _respond(dialog, cancelled: true),
        ),
      );
    }
    _cachedTimeline = key == null ? null : (key: key, layout: layout);
    return layout;
  }

  Widget _timeline(
    Transcript? transcript,
    List<PendingDialog> dialogs, {
    required bool tight,
  }) {
    _toolRowUpdates.removeWhere((id, updates) {
      if (transcript?.runningTool(id) != null) return false;
      updates.dispose();
      return true;
    });
    if (transcript == null) {
      return Center(
        child: _loading
            ? const CircularProgressIndicator()
            : Text(
                context.tr(
                  '会话记录暂时无法读取。',
                  'Conversation history is temporarily unavailable.',
                ),
              ),
      );
    }
    final railVisible = !_reading && _showHistoryRail;
    final layout = _timelineItems(
      transcript,
      dialogs,
      tight: tight,
      railVisible: railVisible,
    );
    final items = layout.items;
    if (items.isEmpty) {
      return Center(
        child: Text(
          context.tr('此会话暂无消息', 'There are no messages in this session'),
        ),
      );
    }
    final hasMore = transcript.hasMore;
    final questions = layout.questions;
    final loadedIds = layout.loadedIds;
    final indices = layout.indices;
    final anchor = indices[_historyAnchor];
    final marks = !railVisible || _olderQuestions.isEmpty
        ? questions
        : [
            for (final question in _olderQuestions)
              if (!loadedIds.contains(question.entryId) &&
                  !transcript.isGoalEntry(question.entryId))
                (
                  id: question.entryId,
                  preview: (BuildContext context) => question.preview.isEmpty
                      ? context.tr('图片附件', 'Image attachment')
                      : skillPreview(question.preview),
                ),
            ...questions,
          ];
    final canLoadEarlier =
        hasMore &&
        (_hasNativeHistory && !_historyUnavailable
            ? !_historyEnd
            : _limit < 2000 && _access?.snapshotLimit == true);
    final showRail = railVisible && (marks.isNotEmpty || canLoadEarlier);
    final padding = EdgeInsetsDirectional.fromSTEB(
      showRail ? ConversationHistoryRail.width : 18,
      tight ? 4 : 18,
      18,
      tight ? 4 : 12,
    );
    Widget row(BuildContext context, int index) {
      final item = items[index];
      return KeyedSubtree(key: item.key, child: item.builder(context));
    }

    const center = ValueKey('conversation-history-anchor');
    final historyPhysics = hasMore
        ? const AlwaysScrollableScrollPhysics()
        : null;
    final timeline = anchor == null
        ? ListView.builder(
            controller: _scroll,
            reverse: true,
            shrinkWrap: !hasMore,
            physics: historyPhysics,
            keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
            padding: padding,
            itemCount: items.length,
            findChildIndexCallback: (key) => switch (indices[key]) {
              final index? => items.length - 1 - index,
              null => null,
            },
            itemBuilder: (context, index) =>
                row(context, items.length - 1 - index),
          )
        : CustomScrollView(
            controller: _scroll,
            center: center,
            physics: historyPhysics,
            keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
            slivers: [
              SliverPadding(
                padding: padding.copyWith(bottom: 0),
                sliver: SliverList.builder(
                  itemCount: anchor,
                  findChildIndexCallback: (key) => switch (indices[key]) {
                    final index? when index < anchor => anchor - 1 - index,
                    _ => null,
                  },
                  itemBuilder: (context, index) =>
                      row(context, anchor - 1 - index),
                ),
              ),
              SliverPadding(
                key: center,
                padding: padding.copyWith(top: 0),
                sliver: SliverList.builder(
                  itemCount: items.length - anchor,
                  findChildIndexCallback: (key) => switch (indices[key]) {
                    final index? when index >= anchor => index - anchor,
                    _ => null,
                  },
                  itemBuilder: (context, index) => row(context, anchor + index),
                ),
              ),
            ],
          );
    return Stack(
      fit: StackFit.expand,
      children: [
        Align(
          alignment: Alignment.topCenter,
          child: NotificationListener<ScrollNotification>(
            onNotification: _onTimelineScroll,
            child: LayoutBuilder(
              builder: (_, bounds) => ToolDetailBounds(
                timelineHeight: bounds.maxHeight,
                showLatest: _showLatest,
                child: timeline,
              ),
            ),
          ),
        ),
        if (showRail)
          ConversationHistoryRail(
            marks: marks,
            active: anchor == null ? questions.lastOrNull?.id : _historyAnchor,
            followingLatest: anchor == null,
            latestRevision: _historyLatestRevision,
            loadEarlier: canLoadEarlier
                ? () => _loadHistoryMarks(loadedIds.firstOrNull)
                : null,
            onSelect: (mark) {
              if (mark.id case final Key key) {
                if (_scroll.hasClients) _scroll.jumpTo(0);
                setState(() {
                  _historyAnchor = key;
                  _showLatest = true;
                });
              } else if (_historyLeaf case final leaf?) {
                unawaited(
                  _showQuestionHistory(
                    initialQuestion: (entryId: mark.id as String, leafId: leaf),
                  ),
                );
              }
            },
          ),
      ],
    );
  }

  Widget _activityHeader({
    required Transcript transcript,
    required List<ChatMessage> tools,
    required bool open,
    required VoidCallback onTap,
  }) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final label = toolGroupSummary(context, tools.map((tool) => tool.toolName));
    final states = tools.map((tool) => tool.toolStatus).toSet();
    final delegated = tools.any(
      (tool) => normalizeToolName(tool.toolName) == 'delegate_task',
    );
    final status = switch (states) {
      _ when states.contains('Failed') => (
        'Failed',
        context.tr('有未成功的工具', 'Some tools failed'),
      ),
      _ when states.contains('Cancelled') => (
        'Cancelled',
        context.tr('有已取消的工具', 'Some tools were cancelled'),
      ),
      _ when states.contains('Unknown') => (
        'Unknown',
        context.tr('结果未观察', 'Result unavailable'),
      ),
      _
          when !open &&
              delegated &&
              states.length == 1 &&
              states.contains('Completed') =>
        ('Completed', context.tr('工具全部完成', 'All tools completed')),
      _ => null,
    };
    final active = tools.where(
      (tool) => tool.toolStatus == 'Running' || tool.toolStatus == 'Pending',
    );
    final running =
        _caughtUp && _transcript?.running == true && active.isNotEmpty;
    final delegate = running && !open && delegated && active.length == 1
        ? active.first
        : null;
    Widget runningIcon() => Tooltip(
      message: context.tr('工具运行中', 'Tools running'),
      child: const SizedBox.square(dimension: 14, child: WorkRunningDot()),
    );
    final ids = [for (final tool in tools) tool.id!];
    final muted = colors.onSurfaceVariant;
    return Semantics(
      expanded: open,
      button: true,
      child: InkWell(
        borderRadius: workControlRadius,
        onTap: onTap,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8),
            child: IconTheme.merge(
              data: IconThemeData(size: 15, color: muted),
              child: Row(
                spacing: 6,
                children: [
                  const Icon(LucideIcons300.layers),
                  Expanded(
                    child: Tooltip(
                      message: label,
                      excludeFromSemantics: true,
                      child: Text(
                        label,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: muted,
                        ),
                      ),
                    ),
                  ),
                  if (status != null)
                    Tooltip(
                      message: status.$2,
                      child: ToolStatusIcon(
                        kind: LucideIcons300.circleHelp,
                        status: status.$1,
                      ),
                    ),
                  if (delegate != null)
                    ListenableBuilder(
                      listenable: _toolRowUpdatesFor(delegate),
                      builder: (context, _) {
                        final current =
                            transcript.runningTool(delegate.id) ?? delegate;
                        final percent = current.delegatePercent;
                        if (percent == null) return runningIcon();
                        return Tooltip(
                          message: context.tr('委派任务进度', 'Delegate progress'),
                          child: Text(
                            '$percent%',
                            style: theme.textTheme.labelSmall,
                          ),
                        );
                      },
                    )
                  else if (running)
                    runningIcon(),
                  _ActivityElapsed(trace: _trace, ids: ids, running: running),
                  WorkDisclosureChevron(expanded: open),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  bool get _canBrowseRuntime => _canChooseRuntime || (_isAcp && _caughtUp);
  Widget _composerRuntimeButton(RuntimePicker picker, {bool showArrow = true}) {
    final isModel = picker == RuntimePicker.model;
    final summary = _runtimeSummary;
    final pending =
        _submission._runtimeChoices[picker] ??
        (_submission._unverifiedRuntimeChoice?.picker == picker
            ? _submission._unverifiedRuntimeChoice
            : null);
    final label = switch (pending) {
      ModelChoice(:final model) => model.name,
      ThinkingChoice(:final level) => runtimeThinkingLabel(
        level,
        context: context,
      ),
      null =>
        isModel
            ? _runtimeModels[(summary?.provider, summary?.modelId)]?.name ??
                  summary?.modelId
            : switch (summary?.thinkingLevel) {
                final String level => runtimeThinkingLabel(
                  level,
                  context: context,
                ),
                null => null,
              },
    };
    return RuntimeComposerButton(
      picker: picker,
      label: _agentConfig?.agentLabelFor(picker) ?? label,
      backend: _backend,
      showArrow: showArrow,
      pending: pending != null,
      onPressed: _canBrowseRuntime ? () => _showRuntime(picker) : null,
    );
  }

  Widget _composer(
    bool running,
    double availableHeight, {
    required List<_StatusAction> statusActions,
  }) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final offline = widget.node.keepsHistory && !_caughtUp;
    final hasContent = _submission._hasContent;
    final showQueue =
        !offline &&
        running &&
        !_cancelling &&
        _access?.commands.contains('queue_message') == true &&
        hasContent &&
        (_submission._attachments.isEmpty || _draftAction == DraftAction.defer);
    final showAbort =
        !offline &&
        _connectionError == null &&
        running &&
        !hasContent &&
        _access?.commands.contains('abort') == true;
    final stopping = showAbort && _cancelling;
    final showContinue =
        !offline &&
        !running &&
        !_submission.hasDraft &&
        (_pendingResume || _canContinueRun);
    final delivery = _deliveryStatus;
    final VoidCallback? action =
        delivery == DraftDelivery.failed &&
            !running &&
            !_cancelling &&
            (_draftAction == DraftAction.send || !_caughtUp)
        ? _retryDraft
        : offline && _submission.hasDraft && !_submission.sending
        ? _showOfflineSend
        : showQueue
        ? (_canQueue ? _enqueue : null)
        : showAbort
        ? (_canAbort ? _abort : null)
        : showContinue
        ? (_canContinue ? _continue : null)
        : (_draftAction == DraftAction.send ? _send : null);
    final primary = action != null && !showAbort;
    final compact = availableHeight < 300;
    final commands = _access?.commands;
    final showModel = RuntimePicker.model.supportedBy(commands) || _isAcp;
    final showThinking =
        RuntimePicker.thinking.supportedBy(commands) ||
        _agentConfig?.agentOption(RuntimePicker.thinking) != null;
    final hasRuntimeControls = showModel || showThinking;
    final inline = compact && (!hasRuntimeControls || availableHeight < 205);
    final combineRuntime =
        inline &&
        hasRuntimeControls &&
        statusActions.isNotEmpty &&
        MediaQuery.sizeOf(context).width < 380;
    final menuActions = [
      ...statusActions,
      if (combineRuntime)
        (
          label: RuntimePicker.model.titleFor(context),
          icon: LucideIcons300.cpu,
          run: () => _showRuntime(RuntimePicker.model),
        ),
    ];
    final files = _submission._editorAttachments;
    const paperclip = Icon(LucideIcons300.paperclip, size: 19);
    final attach = IconButton(
      tooltip: context.tr('添加附件', 'Add attachment'),
      onPressed:
          _canAddAttachments ||
              files.isNotEmpty ||
              _submission._reclaimedImages.isNotEmpty
          ? _showAttachments
          : null,
      icon: compact && files.isNotEmpty
          ? Badge.count(
              count: files.length,
              backgroundColor: colors.onSurface,
              textColor: colors.surface,
              child: paperclip,
            )
          : paperclip,
    );
    return WorkComposerLayout(
      focused: _composerFocused,
      availableHeight: availableHeight,
      inline: inline,
      delivery: switch (delivery) {
        final status? => WorkDraftStatus(
          status,
          inline: inline,
          retry: _retryDraft,
        ),
        null => null,
      },
      attach: attach,
      attachments: [
        if (!compact)
          for (final file in files) _attachmentTile(file),
      ],
      editor: WorkComposerKeyboard(
        controller: _draft,
        onSend: !showAbort && !showContinue ? action : null,
        onFocusChange: (focused) => setState(() => _composerFocused = focused),
        child: Actions(
          actions: {PasteTextIntent: _AttachmentPasteAction(_paste)},
          child: TextField(
            controller: _draft,
            readOnly: _submission._restoring,
            focusNode: _draftFocus,
            contextMenuBuilder: _pasteMenu,
            minLines: 1,
            maxLines: availableHeight < 180 ? 1 : (compact ? 2 : 4),
            textInputAction: TextInputAction.newline,
            style: theme.textTheme.bodyLarge,
            keyboardType: TextInputType.multiline,
            decoration: workComposerDecoration(
              context,
              _access != null && !_access!.commands.contains('prompt')
                  ? context.tr('当前会话仅供查看', 'This session is read-only')
                  : context.tr('输入消息', 'Enter a message'),
            ),
          ),
        ),
      ),
      runtime: Row(
        children: [
          if (showModel)
            Flexible(
              child: _composerRuntimeButton(
                RuntimePicker.model,
                showArrow: !showThinking,
              ),
            ),
          if (showThinking)
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 88),
              child: _composerRuntimeButton(RuntimePicker.thinking),
            ),
        ],
      ),
      actions: [
        if (inline && !combineRuntime && hasRuntimeControls)
          IconButton(
            tooltip: RuntimePicker.model.titleFor(context),
            onPressed: _canBrowseRuntime
                ? () => _showRuntime(RuntimePicker.model)
                : null,
            icon: _submission._runtimeChoices.isNotEmpty
                ? const Icon(LucideIcons300.clock, size: 17)
                : AgentIcon(_backend),
          ),
        if (menuActions.length == 1)
          _statusButton(menuActions.single)
        else if (menuActions.isNotEmpty)
          PopupMenuButton<VoidCallback>(
            tooltip: context.tr('会话提示和操作', 'Conversation notices and actions'),
            icon: const Icon(LucideIcons300.circleAlert, size: 18),
            onSelected: (run) => run(),
            itemBuilder: (context) => [
              for (final action in menuActions)
                PopupMenuItem(
                  value: action.run,
                  enabled: statusActions.contains(action) || _canChooseRuntime,
                  child: Text(action.label),
                ),
            ],
          ),
        WorkComposerAction(
          tooltip: showQueue
              ? _draftAction == DraftAction.defer
                    ? context.tr(
                        '保存在本机，空闲后发送',
                        'Save on this device and send when idle',
                      )
                    : context.tr('加入消息队列', 'Add to message queue')
              : stopping
              ? context.tr('正在停止…', 'Stopping…')
              : showAbort
              ? context.tr('停止生成', 'Stop generation')
              : showContinue
              ? context.tr('继续', 'Continue')
              : context.tr('发送消息', 'Send message'),
          onPressed: action,
          primary: primary,
          loading: !showAbort && _submission.sending,
          stopping: stopping,
          icon: showAbort
              ? LucideIcons300.square
              : showContinue
              ? LucideIcons300.play
              : LucideIcons300.arrowUp,
        ),
      ],
    );
  }

  Widget _attachmentTile(DraftAttachment file) => AttachmentTile(
    file: file,
    onRemove: _submission.sending
        ? null
        : () {
            _submission._attachments.remove(file);
            _submission.draftRevision++;
            _actionError = null;
            _submission.refresh();
          },
  );

  Future<void> _showAttachments() => showWorkPanel<void>(
    context,
    title: '附件',
    englishTitle: 'Attachments',
    builder: (context) => ListenableBuilder(
      listenable: _submission,
      builder: (context, _) {
        final theme = Theme.of(context);
        final files = _submission._editorAttachments;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            WorkPanelAction(
              icon: LucideIcons300.folderOpen,
              label: _submission._readingAttachments
                  ? context.tr('正在读取附件…', 'Reading attachments…')
                  : context.tr('选择文件', 'Choose files'),
              description: context.tr(
                'PNG、JPEG 或 UTF-8 文本文件',
                'PNG, JPEG, or UTF-8 text files',
              ),
              onPressed: _canAddAttachments
                  ? () => _pickAttachments(context)
                  : null,
            ),
            if (_submission._reclaimedImages.isNotEmpty)
              WorkPanelAction(
                icon: LucideIcons300.image,
                label: context.tr(
                  '恢复 ${_submission._reclaimedImages.length} 张退回的图片',
                  'Restore returned images (${_submission._reclaimedImages.length})',
                ),
                description: context.tr(
                  '退回的图片保留在此会话，恢复后会加入草稿附件。',
                  'Restoring these images will add them to the draft attachments.',
                ),
                onPressed: _canAddAttachments ? _restoreReclaimedImages : null,
              ),
            if (_actionError case final error?)
              Padding(
                padding: const EdgeInsets.all(8),
                child: Semantics(
                  liveRegion: true,
                  child: Text(
                    context.tr(error.$1, error.$2),
                    style: TextStyle(color: theme.colorScheme.error),
                  ),
                ),
              ),
            if (files.isNotEmpty) ...[
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 8),
                child: Divider(),
              ),
              for (final file in files)
                Padding(
                  padding: const EdgeInsets.only(bottom: 6),
                  child: _attachmentTile(file),
                ),
            ],
          ],
        );
      },
    ),
  );
}

class _ActivityElapsed extends StatelessWidget {
  const _ActivityElapsed({
    required this.trace,
    required this.ids,
    required this.running,
  });
  final ExecutionTrace trace;
  final List<String> ids;
  final bool running;

  @override
  Widget build(BuildContext context) => _ElapsedLabel(
    running: running,
    elapsed: () => trace.groupDuration(ids, live: running),
    tenthsUntil: 1,
    label: (context, duration) {
      if (duration == null) return const SizedBox.shrink();
      return Tooltip(
        message: context.tr('本组耗时', 'Group elapsed time'),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          spacing: 4,
          children: [
            const Icon(LucideIcons300.clock, size: 13),
            Text(
              duration.compactToolTime,
              style: Theme.of(context).textTheme.labelSmall?.copyWith(
                color: Theme.of(context).colorScheme.onSurfaceVariant,
              ),
            ),
          ],
        ),
      );
    },
  );
}

class _TurnClock extends StatelessWidget {
  const _TurnClock({
    required this.trace,
    required this.running,
    required this.finished,
    required this.metric,
  });
  final ExecutionTrace trace;
  final bool running;
  final ExecutionDuration? finished;
  final Widget Function(String, String) metric;

  @override
  Widget build(BuildContext context) => _ElapsedLabel(
    running: running,
    elapsed: () => running ? trace.runningDuration : null,
    tenthsUntil: 60,
    label: (context, live) {
      final elapsed = live ?? finished?.elapsed;
      final detail = switch (elapsed) {
        null => context.tr('暂无本轮计时记录', 'No timing for this turn'),
        _ when live != null && trace.joinedInProgress => context.tr(
          '本轮耗时（从手机看到任务运行起）',
          'Current turn duration (since first seen running)',
        ),
        _ when live != null => context.tr(
          '本轮耗时（本机观测）',
          'Current turn duration (observed locally)',
        ),
        _ when finished?.source == ExecutionDurationSource.recorded =>
          context.tr('最近一轮耗时（节点记录）', 'Latest turn duration (recorded by node)'),
        _ => context.tr(
          '最近一轮耗时（本机观测）',
          'Latest turn duration (observed locally)',
        ),
      };
      final value = elapsed == null
          ? '—'
          : elapsed.inSeconds < 60
          ? '${elapsed.inSeconds}.${elapsed.inMilliseconds ~/ 100 % 10} s'
          : elapsed.compactToolTime;
      return metric('$detail · $value', value);
    },
  );
}

/// Only wake when the displayed precision can change. Retain the pending
/// boundary across unrelated rebuilds and suspend it in inactive tabs.
class _ElapsedLabel extends StatefulWidget {
  const _ElapsedLabel({
    required this.running,
    required this.elapsed,
    required this.tenthsUntil,
    required this.label,
  });
  final bool running;
  final Duration? Function() elapsed;
  final int tenthsUntil;
  final Widget Function(BuildContext, Duration?) label;

  @override
  State<_ElapsedLabel> createState() => _ElapsedLabelState();
}

class _ElapsedLabelState extends State<_ElapsedLabel> {
  Timer? _timer;
  int? _bucket;

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final elapsed = widget.elapsed();
    if (elapsed == null ||
        !widget.running ||
        !TickerMode.valuesOf(context).enabled) {
      _timer?.cancel();
      _timer = null;
    } else {
      final step = elapsed.inSeconds < widget.tenthsUntil ? 100 : 1000;
      final ms = elapsed.inMilliseconds;
      final bucket = ms - ms % step;
      if (_timer == null || _bucket != bucket) {
        _timer?.cancel();
        _bucket = bucket;
        _timer = Timer(Duration(milliseconds: bucket + step - ms), () {
          setState(() => _timer = null);
        });
      }
    }
    return widget.label(context, elapsed);
  }
}

String _compactTokens(num? tokens) {
  if (tokens == null) return '—';
  if (tokens >= 1000000) return '${(tokens / 1000000).toStringAsFixed(1)}M';
  if (tokens >= 1000) {
    return '${(tokens / 1000).toStringAsFixed(tokens >= 10000 ? 0 : 1)}k';
  }
  return formatRuntimeNumber(tokens);
}

class _AttachmentPasteAction extends Action<PasteTextIntent> {
  _AttachmentPasteAction(this.paste);

  final Future<void> Function(VoidCallback) paste;

  @override
  Object? invoke(PasteTextIntent intent) {
    final defaultAction = callingAction;
    if (defaultAction != null) {
      unawaited(paste(() => defaultAction.invoke(intent)));
    }
    return null;
  }
}

class _QuestionCard extends StatefulWidget {
  const _QuestionCard({
    required this.dialog,
    required this.enabled,
    required this.answer,
    required this.cancel,
  });
  final PendingDialog dialog;
  final bool enabled;
  final ValueChanged<Object?> answer;
  final VoidCallback cancel;

  @override
  State<_QuestionCard> createState() => _QuestionCardState();
}

class _QuestionCardState extends State<_QuestionCard> {
  final _input = TextEditingController();

  @override
  void dispose() {
    _input.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final dialog = widget.dialog;
    final enabled = widget.enabled;
    final typed =
        dialog.structured == null &&
        (dialog.method == 'input' || dialog.method == 'editor');
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (dialog.structured?.header == null)
              Text(
                dialog.title ??
                    context.tr('节点请求回答', 'The node is requesting an answer'),
                style: Theme.of(context).textTheme.titleMedium,
              ),
            if (dialog.structured case final structured?)
              StructuredQuestionFields(
                dialog: structured,
                enabled: enabled,
                answer: widget.answer,
              )
            else if (dialog.message.isNotEmpty) ...[
              const SizedBox(height: 8),
              SelectableText(
                dialog.message,
                contextMenuBuilder: workEditableMenu,
              ),
            ],
            if (dialog.structured == null &&
                dialog.method == 'unsupported') ...[
              const SizedBox(height: 8),
              Text(
                context.tr(
                  '请在电脑上处理此请求。',
                  'Respond to this request on your computer.',
                ),
              ),
            ],
            if (typed) ...[
              const SizedBox(height: 10),
              TextField(
                controller: _input,
                contextMenuBuilder: workEditableMenu,
                enabled: enabled,
                onChanged: (_) => setState(() {}),
                maxLines: dialog.method == 'editor' ? 4 : 1,
                decoration: InputDecoration(
                  labelText: context.tr('回答', 'Answer'),
                ),
              ),
            ],
            const SizedBox(height: 8),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                if (typed && _input.text.trim().isNotEmpty)
                  FilledButton(
                    onPressed: !enabled
                        ? null
                        : () {
                            final text = _input.text;
                            widget.answer({
                              'kind': 'input',
                              'text': text,
                              'value': text,
                              'values': [text],
                            });
                          },
                    child: Text(context.tr('提交回答', 'Submit answer')),
                  ),
                if (dialog.structured == null)
                  for (final choice in dialog.choices)
                    OutlinedButton(
                      onPressed: !enabled
                          ? null
                          : () => widget.answer(choice.value),
                      child: Text(choice.label),
                    ),
                if (dialog.method == 'confirm') ...[
                  OutlinedButton(
                    onPressed: !enabled ? null : () => widget.answer(true),
                    child: Text(context.tr('确认', 'Confirm')),
                  ),
                  OutlinedButton(
                    onPressed: !enabled ? null : () => widget.answer(false),
                    child: Text(context.tr('拒绝', 'Decline')),
                  ),
                ],
                TextButton(
                  onPressed: enabled ? widget.cancel : null,
                  child: Text(context.tr('取消请求', 'Cancel request')),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

class _ExecutionWaiting extends StatefulWidget {
  const _ExecutionWaiting({required this.label, required this.stopping});

  final String label;
  final bool stopping;

  @override
  State<_ExecutionWaiting> createState() => _ExecutionWaitingState();
}

class _ExecutionWaitingState extends State<_ExecutionWaiting> {
  Timer? _pulse;
  int _activeDot = 0;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (MediaQuery.disableAnimationsOf(context) ||
        !TickerMode.valuesOf(context).enabled) {
      _pulse?.cancel();
      _pulse = null;
    } else {
      _pulse ??= Timer.periodic(const Duration(milliseconds: 240), (_) {
        setState(() => _activeDot = (_activeDot + 1) % 3);
      });
    }
  }

  @override
  void dispose() {
    _pulse?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final color = theme.colorScheme.onSurfaceVariant;
    return Tooltip(
      message: widget.label,
      excludeFromSemantics: true,
      child: Semantics(
        label: widget.label,
        liveRegion: true,
        child: Row(
          mainAxisSize: MainAxisSize.min,
          spacing: 3,
          children: [
            if (widget.stopping) const Icon(LucideIcons300.square, size: 14),
            for (var dot = 0; dot < 3; dot++)
              DecoratedBox(
                key: ValueKey('waiting-dot-$dot'),
                decoration: BoxDecoration(
                  color: _pulse == null || dot == _activeDot
                      ? color
                      : color.withValues(alpha: 0.25),
                  shape: BoxShape.circle,
                ),
                child: const SizedBox.square(dimension: 4),
              ),
          ],
        ),
      ),
    );
  }
}
