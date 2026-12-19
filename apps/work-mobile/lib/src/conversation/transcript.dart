import 'dart:collection';
import 'dart:convert';
import 'dart:math' show min;

// Keep the framework Material theme shared with the Markdown renderer.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:markdown/markdown.dart' as md;

import '../node/work_node.dart';
import '../work_controls.dart';
import '../work_code_view.dart';
import '../work_content_actions.dart';
import '../work_preferences.dart';
import '../work_language.dart';
import '../work_notice.dart';
import '../work_theme.dart';
import 'chat_previews.dart';
import 'draft_attachment.dart';
import 'html_preview.dart';
import 'live_questions.dart';
import 'message_images.dart';
import 'read_aloud.dart';
import 'runtime_usage.dart';
import 'skill_prompt.dart';
import 'tool_icons.dart';

part 'message_goal.dart';
part 'message_reading.dart';
part 'message_thinking.dart';
part 'structured_tools.dart';
part 'tool_diff.dart';

class TranscriptResyncRequired implements Exception {
  const TranscriptResyncRequired(this.cursor, {this.receivedSeq});

  final int cursor;
  final int? receivedSeq;

  @override
  String toString() => 'The conversation needs a fresh snapshot.';
}

typedef TranscriptRow = ({
  ChatMessage message,
  List<ChatMessage> previousTodoUpdates,
});

/// Adjacent public tool cards in display order. Message boundaries are preserved.
Iterable<List<TranscriptRow>> transcriptActivityGroups(
  List<TranscriptRow> rows,
) sync* {
  var tools = <TranscriptRow>[];
  for (final row in rows) {
    if (row.message.groupWithTools) {
      tools.add(row);
    } else {
      if (tools.isNotEmpty) {
        yield tools;
        tools = [];
      }
      yield [row];
    }
  }
  if (tools.isNotEmpty) yield tools;
}

class Transcript {
  Transcript.fromSnapshot(SessionSnapshot snapshot)
    : _sessionId = snapshot.sessionId,
      hasMore = snapshot.hasMore {
    _running = switch (snapshot.status) {
      'running' ||
      'awaiting_input' ||
      'waiting_for_input' ||
      'cancelling' ||
      'stopping' => true,
      _ => false,
    };
    var replayCursor = -1;
    for (final event in snapshot.events) {
      final seq = event.seq;
      if (seq != null && (seq <= replayCursor || seq > snapshot.lastSeq)) {
        continue;
      }
      _project(event, history: true);
      if (seq != null) replayCursor = seq;
    }
    _mergeHistory(snapshot.messages);
    _liveGoal = null;
    if (_running &&
        snapshot.status != 'stopping' &&
        snapshot.status != 'cancelling') {
      for (final message in _messages.reversed) {
        if (message._goal != null ||
            message.role == 'user' ||
            !message._successful) {
          if (message.isAutoGoal) _liveGoal = message;
          break;
        }
      }
    }
    final last = snapshot.latestSettlement;
    if (last?['outcome'] == 'compacted' &&
        !_messages.any((message) => message.role == 'compaction')) {
      _addCompaction(last!);
    }
    _cursor = snapshot.lastSeq;
    _dialogs.clear();
    for (final data in snapshot.pendingDialogs) {
      _addDialog(data);
    }
  }

  final String _sessionId;
  final bool hasMore;
  final _messages = <ChatMessage>[];
  final _messagePositions = <(String, String), int>{};
  final _toolPositions = <String, int>{};
  // Replacements preserve role and history merging only removes duplicates.
  bool _hasUserMessages = false;
  bool get hasUserMessages => _hasUserMessages;
  int get toolCount => _toolPositions.length;

  // The map follows transcript insertion order. Materialize its positions
  // only when tool history opens, and read the latest version of each card.
  List<int>? _toolOrder;
  Iterable<ChatMessage> get toolsNewestFirst =>
      (_toolOrder ??= _toolPositions.values.toList()).reversed.map(
        (index) => _messages[index],
      );

  final _dialogs = <String, PendingDialog>{};
  late final List<ChatMessage> messages = UnmodifiableListView(_messages);
  MessageUsage? _usage;
  MessageUsage get usage => _usage ??= _collectUsage();

  MessageUsage _collectUsage() {
    final usage = MessageUsage(partial: hasMore);
    for (final message in _messages) {
      if (message.role == 'compaction') usage.compact();
      if (message.role == 'assistant' && message._complete) {
        usage.add(message._usage ?? const {}, successful: message._successful);
      }
    }
    return usage;
  }

  String? get latestReplyEntry {
    for (final message in _messages.reversed) {
      if (message.startsTurn || message.role == 'compaction') break;
      if (message.role == 'assistant' &&
          message._complete &&
          message._blocks.hasText &&
          message.text.trim().isNotEmpty) {
        return message.entryId ?? message.id;
      }
    }
    return null;
  }

  /// Only a visible, unfinished reply at the end can change in place without
  /// affecting tool groups, history anchors or the number of displayed rows.
  ChatMessage? get streamingReply {
    if (!_running || _activeAssistant != _messages.length - 1) return null;
    final message = _messages.last;
    return !message._complete &&
            (message._blocks.hasText || message._hasThinking)
        ? message
        : null;
  }

  ChatMessage? runningTool(Object? id) {
    if (!_running || id is! String) return null;
    final index = _toolPositions[id];
    if (index == null) return null;
    final tool = _messages[index];
    return tool.toolStatus == 'Running' ? tool : null;
  }

  // Index prompts on first use, then only inspect newly appended messages.
  // Duplicate and anonymous prompts must stay in transcript order.
  late final _promptPositions = <(bool, String), List<int>>{};
  int _indexedThrough = 0;

  Iterable<(int, ChatMessage)> matchingUserPrompts(ChatMessage prompt) sync* {
    for (var i = _indexedThrough; i < _messages.length; i++) {
      final entry = _messages[i];
      if (entry.role != 'user') continue;
      (_promptPositions[entry._promptKey] ??= []).add(i);
    }
    _indexedThrough = _messages.length;
    final positions = _promptPositions[prompt._promptKey];
    if (positions == null) return;
    for (final index in positions) {
      yield (index, _messages[index]);
    }
  }

  ChatMessage? _liveGoal;
  bool isGoalEntry(String id) => _messagePositions.containsKey(('goal', id));
  ChatMessage? get liveGoal => _running ? _liveGoal : null;

  bool _visible(ChatMessage message) =>
      !message.isAutoGoal || identical(message, liveGoal);

  ChatMessage? get lastDisplayMessage {
    for (final row in _projectedRows.reversed) {
      if (_visible(row.message)) return row.message;
    }
    return null;
  }

  List<ChatMessage> get displayMessages => [
    for (final row in _projectedRows)
      if (_visible(row.message)) row.message,
  ];

  List<TranscriptRow> get displayRows => [
    for (final row in _projectedRows)
      if (_visible(row.message)) row,
  ];

  // Retain hidden turn boundaries while grouping tools and placing local echoes.
  List<TranscriptRow> get timelineRows => List.of(_projectedRows);

  // One row can cover multiple completed todos and skip tool-only messages.
  // Store the last source index of each row so a late correction can rewind
  // through a collapsed group without replaying the preceding conversation.
  final _rows = <TranscriptRow>[];
  final _rowEnds = <int>[];
  int _projectedCount = 0;
  int _replacements = 0;

  /// Within a snapshot messages are only appended or replaced. Unlike the
  /// event cursor this also changes for updates without a sequence number.
  int get messageRevision => _messages.length + _replacements;

  void _replaceMessage(int position, ChatMessage next) {
    if (position < _indexedThrough && next.role == 'user') {
      _promptPositions.clear();
      _indexedThrough = 0;
    }
    _messages[position] = next;
    _replacements++;
    if (position >= _projectedCount) return;
    while (_rowEnds.isNotEmpty && _rowEnds.last >= position) {
      _rows.removeLast();
      _rowEnds.removeLast();
    }
    _projectedCount = (_rowEnds.lastOrNull ?? -1) + 1;
  }

  List<TranscriptRow> get _projectedRows {
    List<ChatMessage>? merging;
    for (var i = _projectedCount; i < _messages.length; i++) {
      final message = _messages[i];
      // Tool-only assistant messages already get their own tool cards.
      if (message.role == 'assistant' &&
          !message._blocks.hasText &&
          !message._hasThinking &&
          message._failure == null) {
        continue;
      }
      final previous = _rows.lastOrNull;
      if (previous != null &&
          previous.message.toolStatus == 'Completed' &&
          message.toolStatus == 'Completed' &&
          isTodoUpdate(previous.message) &&
          isTodoUpdate(message) &&
          structuredToolSummary(message) != null) {
        // Never mutate a group already passed to an earlier widget.
        merging ??= previous.previousTodoUpdates.toList();
        merging.add(previous.message);
        _rows.last = (
          message: message,
          previousTodoUpdates: UnmodifiableListView(merging),
        );
        _rowEnds.last = i;
      } else {
        merging = null;
        _rows.add((message: message, previousTodoUpdates: const []));
        _rowEnds.add(i);
      }
    }
    _projectedCount = _messages.length;
    return _rows;
  }

  ChatMessage? _justCompletedReply;
  ChatMessage? get justCompletedReply => _justCompletedReply;

  String? get latestCompactionSummary {
    for (final message in _messages.reversed) {
      if (message.role == 'compaction' && message.text.isNotEmpty) {
        return message.text;
      }
    }
    return null;
  }

  List<PendingDialog> get dialogs => List.unmodifiable(_dialogs.values);

  static final _previewPrefix = RegExp(r'^[^\r\n]{1,160}', unicode: true);
  static final _lineBreak = RegExp(r'[\r\n]');

  String get latestPreview => latestPreviewFor();

  String latestPreviewFor({BuildContext? context}) {
    for (final message in _messages.reversed) {
      if (message.isTool ||
          message.role == 'compaction' ||
          message._goal != null ||
          !message._complete) {
        continue;
      }
      final text = message.textFor(context: context).trim();
      if (text.isEmpty) continue;
      final prefix = _previewPrefix.stringMatch(text)!;
      final trimmed = prefix.trimRight();
      if (prefix.length == trimmed.length) return prefix;
      // A space at the cutoff belongs in the preview if the line continues
      // with more text. Preserve the original trim-before-truncate order.
      final end = text.indexOf(_lineBreak, prefix.length);
      if (end < 0) return prefix;
      if (end == prefix.length) return trimmed;
      return text.substring(0, end).trimRight().length < prefix.length
          ? trimmed
          : prefix;
    }
    return '';
  }

  int _cursor = 0;
  int get cursor => _cursor;
  bool _running = false;
  bool get running => _running;
  int _settlementCount = 0;
  int get settlementCount => _settlementCount;
  int? _activeAssistant;
  int? _activeUser;

  void _mergeHistory(List<Json> history) {
    if (history.isEmpty) return;
    final replay = _messages.toList();
    final active = _activeAssistant == null ? null : replay[_activeAssistant!];
    final openUser = _activeUser == null ? null : replay[_activeUser!];
    _activeUser = null;
    final replayTools = _toolPositions.map(
      (id, index) => MapEntry(id, replay[index]),
    );
    final historyCalls = <String, Json>{};
    for (final data in history) {
      if (_role(data) != 'assistant') continue;
      final content = data['content'] ?? data['blocks'];
      if (content is! List) continue;
      for (final part in content) {
        if (part is Json &&
            const {
              'toolCall',
              'tool_call',
              'tool_use',
            }.contains(part['type']) &&
            part['redacted'] != true &&
            !part.containsKey('thinking') &&
            !part.containsKey('reasoning')) {
          final id = _string(part['id']) ?? _string(part['toolCallId']);
          if (id != null) historyCalls[id] = part;
        }
      }
    }
    _messages.clear();
    _messagePositions.clear();
    _toolPositions.clear();
    _toolOrder = null;
    _activeAssistant = null;

    final anonymous = <(String, String, Object?), int>{};
    // A snapshot may include both a persisted entry and its anonymous live
    // echo. Match each timestamped user entry at most once, reserving exact IDs.
    final replayUserIds = <String>{};
    final replayUserKeys = <(String, String, Object?)>{};
    for (final message in replay) {
      if (message.role != 'user') continue;
      if (message.id case final id?) replayUserIds.add(id);
      if (message._timestamp is num) replayUserKeys.add(message._historyKey);
    }
    final userHistory = <(String, String, Object?), List<int>>{};
    for (final data in history) {
      final role = _role(data);
      if (role == 'tool' || role == 'toolResult' || role == 'tool_result') {
        final id = data['toolCallId'];
        _applyTool(
          data,
          'tool_execution_end',
          previous: replayTools[id],
          historyCall: historyCalls[id],
        );
      } else if (role == 'compaction' || role == 'compactionSummary') {
        _addCompaction(data);
      } else if (role == 'user' || role == 'assistant' || role == 'custom') {
        final message = _applyMessage({'message': data}, 'message_end');
        if (message == null) continue;
        if (message.role == 'user') {
          if (replayUserKeys.isNotEmpty &&
              message._timestamp is num &&
              !replayUserIds.contains(message.id) &&
              replayUserKeys.contains(message._historyKey)) {
            final index = message.id == null
                ? _messages.length - 1
                : _messagePositions[('user', message.id)]!;
            (userHistory[message._historyKey] ??= []).add(index);
          }
        } else if ((message.id == null || message.isGoal) &&
            message._timestamp is num) {
          anonymous.update(
            message._historyKey,
            (count) => count + 1,
            ifAbsent: () => 1,
          );
        }
      }
    }
    for (final message in replay) {
      if (message.isTool && _toolPositions.containsKey(message.id)) continue;
      final id = message.id;
      final position = id == null
          ? null
          : _messagePositions[(message.role, id)];
      if (position != null) {
        if (identical(message, active)) _activeAssistant = position;
        if (identical(message, openUser)) _activeUser = position;
        continue;
      }
      if (message.role == 'user' && message._timestamp is num) {
        final candidates = userHistory[message._historyKey];
        final match =
            candidates?.lastIndexWhere(
              (i) =>
                  (id == null || _messages[i].id == null) &&
                  message._hasImage == _messages[i]._hasImage &&
                  (!message._hasImage ||
                      (id == null && _messages[i].id == null)),
            ) ??
            -1;
        if (match >= 0) {
          final index = candidates!.removeAt(match);
          if (id != null) {
            _messages[index] = message;
            _messagePositions[('user', id)] = index;
          }
          if (identical(message, openUser)) _activeUser = index;
          continue;
        }
      } else if (id == null && message._complete && anonymous.isNotEmpty) {
        final key = message._historyKey;
        if ((anonymous[key] ?? 0) > 0) {
          anonymous.update(key, (count) => count - 1);
          continue;
        }
      }
      // An older anonymous row can precede the active one in this replay.
      final index = _messages.length;
      _messages.add(message);
      if (id != null) {
        if (message.isTool) {
          _toolPositions[id] = index;
        } else {
          _messagePositions[(message.role, id)] = index;
        }
      }
      if (identical(message, active)) _activeAssistant = index;
      if (identical(message, openUser)) _activeUser = index;
    }
  }

  void apply(WireEvent event) {
    _justCompletedReply = null;
    final seq = event.seq;
    if (event.type == 'resync_required') {
      throw TranscriptResyncRequired(cursor, receivedSeq: seq);
    }
    if (seq != null) {
      if (seq <= cursor) return;
      if (seq != cursor + 1) {
        throw TranscriptResyncRequired(cursor, receivedSeq: seq);
      }
    }
    _project(event);
    if (seq != null) _cursor = seq;
  }

  void _project(WireEvent event, {bool history = false}) {
    final data = event.data;
    if (const {
      'agent_start',
      'operation_accepted',
      'agent_end',
      'agent_settled',
    }.contains(event.type)) {
      _activeUser = null;
    }
    switch (event.type) {
      case 'operation_accepted':
      case 'agent_start':
        if (!_running) _activeAssistant = null;
        _running = true;
      case 'agent_end':
        _running = true;
      case 'agent_settled':
        _liveGoal = null;
        _running = false;
        _activeAssistant = null;
        if (!history) {
          _settlementCount++;
          if (data['outcome'] == 'compacted') {
            _addCompaction(data, seq: event.seq);
          }
        }
      case 'message_start':
      case 'message_update':
      case 'message_end':
        final message = data['message'];
        if (event.type == 'message_update' &&
            !(message is Json && _role(message) == 'custom')) {
          _running = true;
        }
        _applyMessage(data, event.type, seq: event.seq);
      case 'tool_execution_start':
      case 'tool_execution_update':
      case 'tool_execution_end':
        _running = true;
        _applyTool(data, event.type);
      case 'ui_dialog_request':
        _running = true;
        _addDialog(data);
      case 'ui_dialog_closed':
        _dialogs.remove(data['requestId']);
    }
  }

  void _addCompaction(Json data, {int? seq}) {
    _usage = null;
    final summary = _string(data['summary']);
    final count = data['tokensBefore'];
    _messages.add(
      ChatMessage._(
        id: _messageId(data) ?? (seq == null ? null : 'compaction:$seq'),
        role: 'compaction',
        blocks: _MessageBlocks({0: ?summary}),
        tokensBefore: count is int && count >= 0 ? count : null,
        complete: true,
      ),
    );
  }

  ChatMessage? _applyMessage(Json data, String type, {int? seq}) {
    final update = data['assistantMessageEvent'];
    final delta = update is Json ? update : const <String, Object?>{};
    final kind = data['eventType'] ?? delta['type'];
    final raw = data['message'];
    final partial = delta['partial'];
    final message = raw is Json
        ? raw
        : type == 'message_update' &&
              partial is Json &&
              _role(partial) == 'assistant'
        ? partial
        : const <String, Object?>{};
    // A compact update with no message is assistant-only. A roleless end
    // can finish the user segment, even if its durable ID only arrives now.
    final role =
        _role(message) ??
        (_activeUser != null && raw is Json && type == 'message_end'
            ? 'user'
            : 'assistant');
    if (type == 'message_start' || role != 'user') _activeUser = null;
    if (role == 'custom' || role == 'user') {
      final notice = _goalNotice(message, role);
      if (notice != null) {
        _activeUser = null;
        return _applyGoal(message, data, notice, type);
      }
    }
    if (role != 'user' && role != 'assistant') return null;
    final content = message['content'] ?? message['blocks'] ?? message['text'];
    final stopReason = message['stopReason'] ?? message['stop_reason'];
    final failure =
        role == 'assistant' && type == 'message_end' && stopReason == 'error'
        ? (_string(message['errorMessage']) ??
                  _string(message['error_message']) ??
                  '')
              .trim()
        : null;
    // Some bridges provide only a cumulative partial for a text update.
    // Treat it as a snapshot instead of appending an empty delta.
    final isDelta =
        type == 'message_update' &&
        kind == 'text_delta' &&
        (data['delta'] ?? delta['delta']) != null;
    final thinkingUpdate =
        role == 'assistant' &&
        type == 'message_update' &&
        (kind == 'thinking_delta' || kind == 'thinking_end');
    if (content == null &&
        !isDelta &&
        !thinkingUpdate &&
        (message.isEmpty || type == 'message_update')) {
      return null;
    }

    final id = role == 'user'
        ? _string(data['messageId']) ??
              _string(data['entryId']) ??
              _messageId(message)
        : _messageId(message) ?? _messageId(data);
    final active = role == 'assistant' ? _activeAssistant : null;
    var position = id == null ? null : _messagePositions[(role, id)];
    final index = _activeUser;
    if (position == null && index != null) {
      final prior = _messages[index].id;
      if (prior == null || id == null) position = index;
    }
    if (position == null && active != null && type != 'message_start') {
      final activeId = _messages[active].id;
      final sessionId = _string(data['sessionId']);
      // The ACP journal assigns the final assistant entry an ID at settlement.
      final canonicalEnd =
          type == 'message_end' &&
          sessionId != null &&
          seq != null &&
          id == '$sessionId:assistant:$seq';
      if (id == null || activeId == null || canonicalEnd) position = active;
    }
    final previous = position == null ? null : _messages[position];
    final _MessageBlocks blocks;
    var images = role == 'user'
        ? _historyImages(content)
        : const <_HistoryImage>[];
    var incomplete =
        role == 'user' &&
        (_hiddenPart(message) || _missingDraftContent(content));
    if (incomplete) images = const [];
    if (isDelta) {
      images = previous?._images ?? images;
      incomplete |= previous?._incompleteDraft ?? false;
      final index = data['contentIndex'] ?? delta['contentIndex'];
      final slot = index is int && index >= 0 ? index : 0;
      final text = _publicText(data['delta'] ?? delta['delta']);
      // The first event after a reconnect may be the latest cumulative
      // snapshot plus just its last delta. Seed from the full public block.
      final cumulative =
          previous == null && content is List && slot < content.length
          ? _publicText(content[slot])
          : '';
      blocks = cumulative.isNotEmpty && cumulative.endsWith(text)
          ? _MessageBlocks(_textBlocks(content))
          : _MessageBlocks.append(previous?._blocks, slot, text);
    } else {
      final placeholder = content == '' || (content is List && content.isEmpty);
      if (content == null ||
          (placeholder && (type != 'message_end' || failure != null))) {
        blocks = previous?._blocks ?? _MessageBlocks(const {});
        // A content-less acknowledgement can leave the last burst off screen.
        if (type == 'message_end') blocks.flush();
        images = previous?._images ?? images;
        incomplete |= previous?._incompleteDraft ?? false;
      } else {
        final parts = _textBlocks(content);
        if (role == 'user' && parts.containsKey(0)) {
          parts[0] = displaySkillPrompt(parts[0]!);
        }
        blocks = _MessageBlocks(parts);
      }
    }

    final projected = ChatMessage._(
      id: id ?? previous?.id,
      entryId:
          _string(message['entryId']) ??
          _string(data['entryId']) ??
          previous?.entryId,
      role: role,
      sessionId: _sessionId,
      replyId: role == 'assistant' && type == 'message_end'
          ? id ?? previous?.id ?? (seq == null ? null : 'event:$seq')
          : null,
      blocks: blocks,
      displayIdentity: previous?._displayIdentity ?? id,
      thinking: role == 'assistant'
          ? _Thinking.project(
              previous: previous?._thinking,
              data: data,
              message: message,
              update: delta,
              content: content,
              kind: thinkingUpdate ? kind : null,
            )
          : null,
      hasImage: images.isNotEmpty || (incomplete && _hasImageContent(content)),
      incompleteDraft: incomplete,
      images: images,
      complete: type == 'message_end',
      timestamp: message['timestamp'] ?? previous?._timestamp,
      successful: !const {'error', 'aborted'}.contains(stopReason),
      failure: failure,
      usage: message['usage'] is Json
          ? message['usage'] as Json
          : previous?._usage,
    );
    if (position == null) {
      position = _messages.length;
      _messages.add(projected);
    } else {
      _replaceMessage(position, projected);
    }
    if (role == 'user') {
      _hasUserMessages = true;
      _activeUser = type == 'message_end' ? null : position;
    }
    if (role == 'user' || !projected._successful) _liveGoal = null;
    final projectedId = projected.id;
    if (projectedId != null) _messagePositions[(role, projectedId)] = position;
    if (role == 'assistant') {
      // Release buffered fragments even if the section stayed collapsed.
      if (type == 'message_end') projected._thinking?.blocks.flush();
      if (type == 'message_end' || previous?._complete == true) _usage = null;
      if (type == 'message_end' &&
          previous?._complete != true &&
          projected.text.trim().isNotEmpty) {
        _justCompletedReply = projected;
      }
      if (type != 'message_end') {
        _activeAssistant = position;
      } else if (active == position) {
        _activeAssistant = null;
      }
    }
    return projected;
  }

  ChatMessage? _applyGoal(
    Json message,
    Json data,
    _GoalNotice notice,
    String type,
  ) {
    final timestamp = message['timestamp'];
    final id =
        _messageId(message) ??
        _string(data['messageId']) ??
        _string(data['entryId']);
    // An anonymous start has no reliable identity until its final frame.
    if (id == null && type != 'message_end') return null;
    final position = id == null ? null : _messagePositions[('goal', id)];
    final projected = ChatMessage._(
      role: 'goal',
      id: id,
      entryId: _string(message['entryId']) ?? _string(data['entryId']),
      sessionId: _sessionId,
      goal: notice.phase,
      timestamp: timestamp,
      displayIdentity: id,
      blocks: _MessageBlocks({0: notice.text}),
      complete: type == 'message_end',
    );
    if (position == null) {
      if (id != null) {
        _messagePositions[('goal', id)] = _messages.length;
      }
      _messages.add(projected);
    } else {
      _replaceMessage(position, projected);
    }
    if (position == null || _liveGoal?.id == id) {
      _liveGoal = projected.isAutoGoal ? projected : null;
    }
    return projected;
  }

  void _applyTool(
    Json data,
    String type, {
    ChatMessage? previous,
    Json? historyCall,
  }) {
    final id = _string(data['toolCallId']);
    if (id == null) return;
    final position = _toolPositions[id];
    if (position != null) previous = _messages[position];
    final result = data['result'] ?? data['partialResult'] ?? data['content'];
    final suppliedArguments =
        data['arguments'] ??
        data['args'] ??
        historyCall?['arguments'] ??
        historyCall?['input'] ??
        historyCall?['args'];
    final rawResult = historyCall != null || data.containsKey('role')
        ? data
        : result ?? previous?.rawToolResult;
    final isError = data['isError'];
    final error =
        _string(data['error']) ??
        (isError == false ? null : previous?.toolError);
    final failed =
        error != null ||
        isError == true ||
        (isError != false && previous?.toolStatus == 'Failed');
    final status = type == 'tool_execution_end'
        ? finishedToolStatus(data, failed: failed)
        : 'Running';
    final projected = ChatMessage._(
      id: id,
      role: 'tool',
      sessionId: _sessionId,
      blocks: result == null
          ? previous?._blocks ?? _MessageBlocks(const {})
          : _MessageBlocks({0: _publicText(result)}),
      toolName:
          _string(data['toolName']) ??
          _string(data['name']) ??
          _string(historyCall?['name']) ??
          _string(historyCall?['toolName']) ??
          previous?.toolName,
      // A progress-only event inherits both representations of the arguments.
      toolArguments: suppliedArguments == null
          ? previous?.toolArguments
          : _toolArguments(suppliedArguments),
      rawToolArguments: suppliedArguments ?? previous?.rawToolArguments,
      rawToolResult: rawResult,
      images: _hiddenPart(data)
          ? const []
          : result == null
          ? previous?._images ?? const []
          : _toolImages(result),
      toolPatch: _resultPatch(data) ?? previous?._toolPatch,
      completeToolPatch: status == 'Completed'
          ? _finalResultPatch(data, result)
          : null,
      toolError: error,
      toolStatus: status,
    );
    if (position == null) {
      _toolOrder?.add(_messages.length);
      _toolPositions[id] = _messages.length;
      _messages.add(projected);
    } else {
      _replaceMessage(position, projected);
    }
  }

  void _addDialog(Json data) {
    final dialog = PendingDialog._fromData(data);
    if (dialog != null) _dialogs[dialog.id] = dialog;
  }
}

// Each event gets its own immutable tail. A retained message can still be
// read after later deltas arrive, without keeping older ChatMessages alive.
class _TextDelta {
  const _TextDelta(this.previous, this.slot, this.text);

  final _TextDelta? previous;
  final int slot;
  final String text;
}

class _MessageBlocks {
  _MessageBlocks(this._base);

  _MessageBlocks.append(_MessageBlocks? previous, int slot, String text)
    : _base = previous?._base ?? const {},
      _tail = _TextDelta(previous?._tail, slot, text),
      _hasText = (previous?.hasText ?? false) || text.trim().isNotEmpty;

  Map<int, String> _base;
  _TextDelta? _tail;
  bool? _hasText;
  bool get hasText => _hasText ??= _base.values.any((s) => s.trim().isNotEmpty);

  // Materialize at read time, usually once per frame. A burst may contain
  // interleaved block indices, so restore both block order and arrival order.
  void flush() {
    final tail = _tail;
    if (tail == null) return;
    if (tail.previous == null &&
        (_base.isEmpty ||
            (_base.length == 1 && _base.containsKey(tail.slot)))) {
      _base = {tail.slot: (_base[tail.slot] ?? '') + tail.text};
      _tail = null;
      return;
    }
    final chunks = <int, List<String>>{};
    for (_TextDelta? delta = tail; delta != null; delta = delta.previous) {
      (chunks[delta.slot] ??= []).add(delta.text);
    }
    final merged = SplayTreeMap<int, String>.of(_base);
    chunks.forEach((slot, parts) {
      if (_base[slot] case final prefix?) parts.add(prefix);
      merged[slot] = parts.reversed.join();
    });
    _base = merged;
    _tail = null;
  }

  Map<int, String> get parts {
    flush();
    return _base;
  }

  String join(String separator) {
    final values = parts.values;
    if (values.length == 1) return values.first;
    return values.where((s) => s.isNotEmpty).join(separator);
  }
}

class ChatMessage {
  ChatMessage._({
    required this.id,
    required this.role,
    this.entryId,
    required this._blocks,
    this.toolName,
    this.toolStatus,
    this.toolArguments,
    this.rawToolArguments,
    this.rawToolResult,
    this._toolPatch,
    this._completeToolPatch,
    this.toolError,
    this._sessionId,
    this.replyId,
    this.tokensBefore,
    this._incompleteDraft = false,
    this._images = const [],
    this._hasImage = false,
    this._complete = false,
    this._timestamp,
    this._successful = true,
    this._failure,
    this._usage,
    this._thinking,
    this._goal,
    Object? displayIdentity,
  }) : _displayIdentity = displayIdentity ?? Object();

  ChatMessage.pendingPrompt(
    String text, {
    Iterable<DraftAttachment> images = const [],
  }) : this._(
         id: null,
         role: 'user',
         blocks: _MessageBlocks({0: text}),
         hasImage: images.isNotEmpty,
         images: images.map(_HistoryImage.local).toList(growable: false),
       );

  (bool, String) get _promptKey => (_hasImage, _body.trim());

  bool matchesUserPrompt(ChatMessage prompt) =>
      role == 'user' && _promptKey == prompt._promptKey;

  final String? id;
  final String? entryId;
  final String role;
  final _MessageBlocks _blocks;
  final String? _sessionId;
  final String? replyId;
  final int? tokensBefore;
  final bool _hasImage;
  final bool _incompleteDraft;
  final List<_HistoryImage> _images;

  late final _TextAttachments? _textAttachments =
      role == 'user' && !_incompleteDraft
      ? _splitTextAttachments(_body, _images.length)
      : null;

  /// Recover the original user draft before replacing any composer content.
  /// Throws FormatException if the attachments cannot be recovered in full.
  Future<({String text, List<DraftAttachment> attachments})> restoreDraft() =>
      _restoreDraft(this);
  final bool _complete;
  final Object? _timestamp;
  final bool _successful;
  final String? _failure;
  final Json? _usage;
  final Object _displayIdentity;
  final _GoalPhase? _goal;
  bool get isGoal => _goal != null;
  bool get isAutoGoal => _goal == _GoalPhase.continued;
  bool get startsTurn =>
      role == 'user' || (isGoal && _goal != _GoalPhase.status);
  final _Thinking? _thinking;
  late final String _thinkingText = [
    if (_thinking?.text case final String text when text.isNotEmpty) text,
    if (_tagged case (final note, _)
        when note.isNotEmpty && note != _thinking?.text)
      note,
  ].join('\n\n');
  // Visibility is checked on every event, including between rendered frames.
  bool get _hasThinking =>
      role == 'assistant' &&
      (_thinking?.blocks.hasText == true ||
          (_blocks.hasText && _tagged?.$1.isNotEmpty == true));
  (String, String, Object?) get _historyKey =>
      (_goal?.name ?? role, text, _timestamp);
  final String? toolName;
  final String? toolStatus;
  final String? toolArguments;
  final Object? rawToolArguments;
  final Object? rawToolResult;
  final String? _toolPatch;
  final String? _completeToolPatch;
  late final _StructuredTool? _structuredTool = _parseStructuredTool(this);
  late final _ToolDiff? _diff = _ToolDiff.forMessage(this);
  final String? toolError;
  bool get isTool => role == 'tool';
  late final String? skillName = skillReadName(toolName, rawToolArguments);
  // Skill reads and answered questions have their own place in the timeline.
  late final bool groupWithTools =
      isTool &&
      skillName == null &&
      !(toolKind(toolName) == ToolKind.question &&
          (toolStatus == 'Completed' ||
              toolStatus == 'Unknown' && rawToolResult != null));

  late final bool opensToolGroup =
      (toolKind(toolName) == ToolKind.read &&
          (toolStatus == 'Completed' ||
              toolStatus == 'Unknown' && rawToolResult != null)) ||
      _images.isNotEmpty;

  int? get delegatePercent {
    if (normalizeToolName(toolName) != 'delegate_task') return null;
    for (final layer in _toolResultLayers(rawToolResult)) {
      final record = _toolRecord(layer);
      final value =
          _toolRecord(record?['details'])?['progressPercent'] ??
          record?['progressPercent'];
      if (value is int && value >= 0 && value <= 100) return value;
    }
    return null;
  }

  IconData get toolIcon => toolKindIcon(toolName, rawToolArguments);

  String get toolStatusLabel => toolStatusLabelFor();

  String toolStatusLabelFor({BuildContext? context}) {
    final status = toolStatus ?? '';
    final chinese = switch (status) {
      'Failed' => '失败',
      'Running' => '运行中',
      'Completed' => '已完成',
      'Cancelled' => '已取消',
      'Unknown' => '结果未观察',
      _ => status,
    };
    return context?.tr(chinese, status) ?? chinese;
  }

  // Desktop text attachments and project references carry their own spacing.
  late final String _rawBody = _blocks.join(role == 'assistant' ? '\n\n' : '');

  late final (String, String)? _tagged = role == 'assistant'
      ? _taggedThinking(_rawBody, streaming: !_complete)
      : null;
  String get _body => _tagged?.$2 ?? _rawBody;

  String get text => textFor();

  String textFor({BuildContext? context}) {
    final body = _body;
    if (isTool && body.trim().isEmpty) return toolError ?? '';
    if (!_hasImage) return body;
    final caption = body.trimRight();
    final imageLabel = context?.tr('[图片附件]', '[Image attachment]') ?? '[图片附件]';
    return caption.isEmpty ? imageLabel : '$caption\n\n$imageLabel';
  }
}

class PendingDialog {
  const PendingDialog._({
    required this.id,
    required this.message,
    required this.title,
    required this.method,
    required this.choices,
    required this.structured,
  });

  static PendingDialog? _fromData(Json data) {
    final id = _string(data['requestId']);
    final raw = data['ui'] ?? data;
    if (id == null || raw is! Json) return null;
    final permission = raw['acpPermission'];
    final options = permission is Json ? permission['options'] : raw['options'];
    final kind = raw['method'] ?? raw['kind'];
    final unsupported =
        raw['supported'] == false ||
        raw['unsupported'] == true ||
        raw['unsupported'] is String ||
        raw['allowMultiple'] == true ||
        raw['allow_multiple'] == true ||
        raw['multiple'] == true ||
        (raw['questions'] is List && (raw['questions'] as List).isNotEmpty);
    final method = switch (kind) {
      _ when unsupported => 'unsupported',
      'select' || 'selector' => 'select',
      'confirm' || 'confirmation' => 'confirm',
      'input' => 'input',
      'editor' => 'editor',
      null when options is List || permission is Json => 'select',
      _ => 'unsupported',
    };
    final selectorAnswer = permission is Json || kind == 'selector';
    return PendingDialog._(
      id: id,
      message:
          _string(raw['question']) ??
          _string(raw['message']) ??
          _string(raw['prompt']) ??
          '',
      title: _string(raw['title']) ?? _string(raw['header']),
      method: method,
      structured: parseStructuredQuestionDialog(raw),
      choices: List.unmodifiable([
        if (method == 'select' && options is List)
          for (final option in options)
            if (_dialogChoice(option, selectorAnswer)
                case final DialogChoice choice)
              choice,
      ]),
    );
  }

  final String id;
  final String message;
  final String? title;
  final String method;
  final List<DialogChoice> choices;
  final StructuredQuestionDialog? structured;
}

class DialogChoice {
  const DialogChoice({required this.label, required this.value});

  final String label;
  final Object? value;
}

DialogChoice? _dialogChoice(Object? option, bool selectorAnswer) {
  final fields = option is Json ? option : const <String, Object?>{};
  final label =
      _string(option) ??
      _string(fields['label']) ??
      _string(fields['title']) ??
      _string(fields['name']) ??
      _string(fields['value']);
  if (label == null) return null;
  return DialogChoice(
    label: label,
    value: selectorAnswer
        ? {
            'kind': 'selector',
            'values': [_string(fields['name']) ?? label],
          }
        : fields.containsKey('value')
        ? fields['value']
        : label,
  );
}

class ChatMessageTile extends StatelessWidget {
  const ChatMessageTile({
    super.key,
    required this.message,
    this.compact = false,
    this.onEditInComposer,
    this.onQuoteInComposer,
    this.onRestoreInComposer,
    this.onBranchFromQuestion,
    this.synthesizeReply,
    this.openProjectLink,
    this.loadProjectImage,
    this.durationLabel,
    this.compactDurationLabel,
    this.earlierTodoUpdates = const [],
    this.onToolExpansionChanged,
  });

  final ChatMessage message;
  final bool compact;
  final ValueChanged<String>? onEditInComposer;

  /// Insert this Markdown block quote (including a trailing blank line).
  final ValueChanged<String>? onQuoteInComposer;

  /// Await [ChatMessage.restoreDraft] and confirm replacement before editing.
  /// This action never sends a message automatically.
  final ValueChanged<ChatMessage>? onRestoreInComposer;
  final ValueChanged<String>? onBranchFromQuestion;
  final SynthesizeReply? synthesizeReply;
  final bool Function(String? href)? openProjectLink;
  final Future<Uint8List> Function(String)? loadProjectImage;
  final String? durationLabel;
  final String? compactDurationLabel;
  final List<ChatMessage> earlierTodoUpdates;
  final void Function(BuildContext, bool)? onToolExpansionChanged;

  @override
  Widget build(BuildContext context) {
    final preferences = WorkPreferences.of(context);
    final styles = _MessageTheme.of(Theme.of(context), preferences);
    return Theme(
      data: styles.data,
      child: Builder(
        builder: (context) => _message(context, styles, preferences),
      ),
    );
  }

  Widget _message(
    BuildContext context,
    _MessageTheme styles,
    WorkPreferences preferences,
  ) {
    final theme = styles.data;
    final colors = theme.colorScheme;
    if (message.role == 'compaction') {
      final details = message.text;
      final count = message.tokensBefore;
      final title = Text(context.tr('已压缩会话上下文', 'Session context compacted'));
      final subtitle = count == null
          ? null
          : Text(
              context.tr('压缩前 $count Token', '$count tokens before compaction'),
            );
      return Card(
        child: details.isEmpty
            ? ListTile(title: title, subtitle: subtitle)
            : ExpansionTile(
                trailing: const WorkDisclosureChevron(),
                expansionAnimationStyle: AnimationStyle.noAnimation,
                onExpansionChanged: (open) =>
                    onToolExpansionChanged?.call(context, open),
                title: title,
                subtitle: subtitle,
                expandedCrossAxisAlignment: CrossAxisAlignment.start,
                childrenPadding: const EdgeInsets.fromLTRB(16, 0, 16, 12),
                children: [
                  SelectableText(details, contextMenuBuilder: workEditableMenu),
                ],
              ),
      );
    }
    if (message.isGoal) return _GoalSection(message, onToolExpansionChanged);
    if (message.isTool) return _toolTile(context, theme);
    final text = message.textFor(context: context);
    final thinking = message._hasThinking
        ? _ThinkingSection(
            message: message,
            onExpansionChanged: onToolExpansionChanged,
          )
        : null;
    final failure = message._failure;
    final error = failure == null
        ? null
        : Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: SelectableText(
              failure.isEmpty
                  ? context.tr('模型回复失败', 'Model reply failed')
                  : failure,
              style: theme.textTheme.bodyMedium?.copyWith(color: colors.error),
              contextMenuBuilder: workEditableMenu,
            ),
          );
    if (text.trim().isEmpty) {
      if (error == null) return thinking ?? const SizedBox.shrink();
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [?thinking, error],
      );
    }
    final user = message.role == 'user';
    final copyReply = workCopyItem(
      context,
      context.tr('复制回复 Markdown', 'Copy reply as Markdown'),
      text,
      feedback: context.tr('已复制回复 Markdown', 'Reply copied as Markdown'),
    );
    final entryId = message.entryId;
    final stamp = preferences.showMessageTime
        ? _messageTime(message._timestamp)
        : null;
    final avatar = _avatar(
      user ? preferences.userAvatar : preferences.assistantAvatar,
    );
    final quote =
        message._complete &&
            onQuoteInComposer != null &&
            message._body.isNotEmpty
        ? WorkMenuItem<VoidCallback>(
            label: context.tr('引用到输入框', 'Quote in composer'),
            value: () => onQuoteInComposer!(
              '> ${message._body.replaceAll(RegExp(r'\r\n?|\n'), '\n> ')}\n\n',
            ),
            icon: LucideIcons300.quote,
          )
        : null;
    final primaryActions = <WorkMenuItem<VoidCallback>>[
      if (user) ...[
        workCopyItem(
          context,
          message._hasImage
              ? context.tr('复制消息文字', 'Copy message text')
              : context.tr('复制消息', 'Copy message'),
          message._body,
          enabled: message._body.isNotEmpty,
        ),
        if (onEditInComposer != null)
          WorkMenuItem(
            label: message._hasImage
                ? context.tr(
                    '含图片附件，无法编辑',
                    'Editing unavailable for image attachments',
                  )
                : context.tr('在输入框中编辑', 'Edit in composer'),
            value: () => onEditInComposer!(message._body),
            enabled: !message._hasImage && message._body.isNotEmpty,
            icon: LucideIcons300.pencil,
          ),
        if (onBranchFromQuestion != null &&
            entryId != null &&
            entryId.trim().isNotEmpty)
          WorkMenuItem(
            label: context.tr('从此提问创建分支', 'Branch from this question'),
            value: () => onBranchFromQuestion!(entryId),
            icon: LucideIcons300.gitBranch,
          ),
      ] else if (message._complete) ...[
        copyReply,
      ],
    ];
    final actions = WorkContentActions(
      user
          ? context.tr('消息操作', 'Message actions')
          : context.tr('回复操作', 'Reply actions'),
      [
        ...primaryActions,
        if (user && message._complete && onRestoreInComposer != null)
          WorkMenuItem(
            label: context.tr('重新提问', 'Ask again'),
            value: () => onRestoreInComposer!(message),
            icon: LucideIcons300.rotateCcw,
          ),
        if (!user && message._complete)
          WorkMenuItem(
            label: context.tr('复制纯文本', 'Copy plain text'),
            value: () => copyWorkContent(
              context,
              _plainReply(text),
              feedback: context.tr('已复制纯文本', 'Plain text copied'),
            ),
            icon: LucideIcons300.fileText,
          ),
        ?quote,
      ],
    );
    final reading = theme.textTheme.bodyLarge!;
    final fullWidth = preferences.readingLayout;
    final metadata = Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (avatar != null)
          Padding(
            padding: const EdgeInsetsDirectional.only(end: 6),
            child: Icon(avatar, size: 18, color: colors.primary),
          ),
        if (fullWidth)
          Text(
            user ? context.tr('我', 'You') : context.tr('助手', 'Assistant'),
            style: theme.textTheme.labelLarge,
          ),
        if (stamp != null)
          Flexible(
            child: Padding(
              padding: const EdgeInsetsDirectional.only(start: 6),
              child: Text(
                stamp,
                style: theme.textTheme.labelSmall?.copyWith(
                  color: colors.onSurfaceVariant,
                ),
              ),
            ),
          ),
      ],
    );
    final showMetadata = fullWidth || avatar != null || stamp != null;
    final shortcuts = Wrap(
      alignment: user ? WrapAlignment.end : WrapAlignment.start,
      children: [
        for (final item in primaryActions)
          IconButton(
            tooltip: item.label,
            onPressed: item.enabled ? item.value : null,
            icon: Icon(item.icon, size: 16),
          ),
        if (!user && message._complete && synthesizeReply != null)
          ReplyReadAloud(
            text: text,
            synthesize: synthesizeReply!,
            sessionId: message.replyId == null ? null : message._sessionId,
            replyId: message.replyId,
          ),
      ],
    );
    Widget prompt() {
      final images = message._incompleteDraft
          ? const <_HistoryImage>[]
          : message._images;
      final stored = message._textAttachments;
      final attachments =
          stored != null &&
              stored.files.any((file) => isHtmlAttachment(file.name))
          ? stored
          : null;
      final hasImages = images.any((image) => image.bytes != null);
      final caption =
          attachments?.caption ??
          (hasImages ? message._body.trimRight() : text);
      final label = SelectableText(
        caption,
        style: reading,
        contextMenuBuilder: (context, editor) => actions.selectionMenu(
          context,
          editor.contextMenuAnchors,
          editor.contextMenuButtonItems,
          editor.hideToolbar,
        ),
      );
      final content = attachments == null && !hasImages
          ? label
          : Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: fullWidth
                  ? CrossAxisAlignment.end
                  : CrossAxisAlignment.start,
              children: [
                if (caption.isNotEmpty) ...[label, const SizedBox(height: 8)],
                Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: [
                    if (attachments != null)
                      for (final file in attachments.files)
                        OutlinedButton.icon(
                          icon: Icon(
                            isHtmlAttachment(file.name)
                                ? LucideIcons300.globe
                                : LucideIcons300.fileText,
                            size: 17,
                          ),
                          label: Text(
                            file.name,
                            maxLines: 2,
                            overflow: TextOverflow.ellipsis,
                          ),
                          onPressed: () {
                            if (isHtmlAttachment(file.name)) {
                              showHtmlAttachment(
                                context,
                                file.name,
                                file.source,
                              );
                            } else {
                              showWorkPanel<void>(
                                context,
                                title: file.name,
                                builder: (_) => SelectableText(file.source),
                              );
                            }
                          },
                        ),
                    for (final (index, image)
                        in (hasImages ? images : const <_HistoryImage>[])
                            .indexed)
                      if (image.bytes case final bytes?)
                        MessageImage(
                          bytes: bytes,
                          index: index,
                          multiple: images.length > 1,
                        )
                      else
                        Text(context.tr('[图片附件]', '[Image attachment]')),
                  ],
                ),
              ],
            );
      return actions.region(
        context,
        fullWidth
            ? content
            : DecoratedBox(
                decoration: BoxDecoration(
                  color: colors.surfaceContainer,
                  borderRadius: workPromptRadius,
                ),
                child: Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 16,
                    vertical: 11,
                  ),
                  child: content,
                ),
              ),
      );
    }

    // In a short viewport keep the latest question at the bottom of the
    // timeline, even when the shortcuts and the bubble wrap onto two lines.
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: user
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.end,
              children: [
                if (showMetadata) metadata,
                if (fullWidth) ...[
                  if (compact) shortcuts,
                  prompt(),
                ] else
                  FractionallySizedBox(
                    widthFactor: 0.88,
                    child: Wrap(
                      alignment: WrapAlignment.end,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [if (compact) shortcuts, prompt()],
                    ),
                  ),
                if (!compact) shortcuts,
              ],
            )
          : Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                ?thinking,
                if (showMetadata) metadata,
                _FoldableReply(
                  key: message._complete ? ObjectKey(message) : null,
                  onExpansionChanged: onToolExpansionChanged,
                  message: message,
                  text: text,
                  child:
                      // Keep text selectable without competing with code and table swipes.
                      actions.region(
                        context,
                        TextSelectionTheme(
                          data: TextSelectionTheme.of(context).copyWith(
                            selectionColor: colors.primaryContainer,
                            selectionHandleColor: colors.primary,
                          ),
                          child: SelectionArea(
                            contextMenuBuilder: actions.items.isEmpty
                                ? workReadOnlyMenu
                                : (context, region) => actions.selectionMenu(
                                    context,
                                    region.contextMenuAnchors,
                                    region.contextMenuButtonItems,
                                    region.hideToolbar,
                                  ),
                            child: _ReplyMarkdown(
                              text: text,
                              styleSheet: styles.markdown,
                              preferences: preferences,
                              openProjectLink: openProjectLink,
                              loadProjectImage: loadProjectImage,
                              allowLanImages: message.role == 'assistant',
                            ),
                          ),
                        ),
                      ),
                ),
                ?error,
                if (message._complete) shortcuts,
              ],
            ),
    );
  }

  Widget _toolTile(BuildContext context, ThemeData theme) {
    final colors = theme.colorScheme;
    final diff = message._diff;
    final output = diff?.patch?.trim() == message._body.trim()
        ? ''
        : message._body;
    final arguments = message.toolArguments;
    final error = message.toolError;
    final structured = diff == null
        ? structuredToolDetails(message, theme)
        : null;
    final target = _toolTarget(message);
    final skill = message.skillName;
    final title = skill == null
        ? displayToolName(message.toolName) ?? context.tr('工具', 'Tool')
        : switch (message.toolStatus) {
            'Running' || 'Pending' => context.tr('正在读取技能', 'Reading skill'),
            'Failed' => context.tr('读取技能失败', 'Failed to read skill'),
            'Cancelled' => context.tr('已取消读取技能', 'Skill read cancelled'),
            'Completed' => 'skills',
            _ => context.tr('读取技能', 'Read skill'),
          };
    final summary =
        skill ??
        structuredToolSummary(message, context: context) ??
        target?.label;
    final status = message.toolStatusLabelFor(context: context);
    final observed =
        diff?.code.completePatch != null && message.toolStatus == 'Completed'
        ? diff!.code
        : null;
    final duration = durationLabel;
    final elapsed = duration == null
        ? null
        : context.tr('耗时 $duration', 'Duration: $duration');

    return ListTileTheme.merge(
      minLeadingWidth: 16,
      horizontalTitleGap: 8,
      child: ExpansionTile(
        key: ValueKey((message._sessionId, message.id)),
        onExpansionChanged: onToolExpansionChanged == null
            ? null
            : (expanded) => onToolExpansionChanged!(context, expanded),
        trailing: const WorkDisclosureChevron(),
        expansionAnimationStyle: AnimationStyle.noAnimation,
        minTileHeight: 48,
        tilePadding: const EdgeInsets.symmetric(horizontal: 8),
        childrenPadding: const EdgeInsets.fromLTRB(8, 0, 8, 8),
        expandedCrossAxisAlignment: CrossAxisAlignment.stretch,
        shape: const RoundedRectangleBorder(borderRadius: workControlRadius),
        collapsedShape: const RoundedRectangleBorder(
          borderRadius: workControlRadius,
        ),
        iconColor: colors.onSurfaceVariant,
        collapsedIconColor: colors.onSurfaceVariant,
        leading: ToolStatusIcon(kind: message.toolIcon),
        title: Row(
          spacing: 8,
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: theme.textTheme.bodySmall?.copyWith(
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  if (summary != null)
                    Tooltip(
                      message: target?.detail ?? summary,
                      excludeFromSemantics: true,
                      child: Text(
                        summary,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.labelSmall?.copyWith(
                          color: colors.onSurfaceVariant,
                          fontFamily: structured == null ? 'monospace' : null,
                        ),
                      ),
                    ),
                  if (observed != null)
                    Wrap(
                      spacing: 6,
                      children: [
                        Text(
                          '+${observed.added}',
                          style: theme.textTheme.labelSmall?.copyWith(
                            color: toolSuccessColor(theme.brightness),
                          ),
                        ),
                        Text(
                          '−${observed.removed}',
                          style: theme.textTheme.labelSmall?.copyWith(
                            color: colors.error,
                          ),
                        ),
                      ],
                    ),
                ],
              ),
            ),
            Tooltip(
              message: status,
              excludeFromSemantics: true,
              child: Semantics(
                label: status,
                child: ToolStatusIcon(
                  kind: LucideIcons300.circleHelp,
                  status: message.toolStatus,
                ),
              ),
            ),
            if (elapsed != null)
              Tooltip(
                message: elapsed,
                excludeFromSemantics: true,
                child: switch (compactDurationLabel) {
                  final compact? => Text(
                    compact,
                    style: theme.textTheme.labelSmall,
                    semanticsLabel: elapsed,
                  ),
                  null => Icon(
                    LucideIcons300.timer,
                    size: 16,
                    color: colors.onSurfaceVariant,
                    semanticLabel: elapsed,
                  ),
                },
              ),
          ],
        ),
        children: [
          _ToolDetailViewport(
            child: _toolSections([
              if (elapsed != null) _toolLabel(theme, elapsed),
              ?structured,
              if (message._images.isNotEmpty)
                Builder(
                  builder: (context) => Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: [
                      for (final (index, image) in message._images.indexed)
                        if (image.bytes case final bytes?)
                          MessageImage(
                            bytes: bytes,
                            index: index,
                            multiple: message._images.length > 1,
                          )
                        else
                          Text(context.tr('[图片附件]', '[Image attachment]')),
                    ],
                  ),
                ),
              if (diff != null) _toolDiffPreview(context, theme, diff),
              if (earlierTodoUpdates.isNotEmpty)
                ExpansionTile(
                  trailing: const WorkDisclosureChevron(),
                  expansionAnimationStyle: AnimationStyle.noAnimation,
                  tilePadding: EdgeInsets.zero,
                  title: Text(
                    context.tr(
                      '先前 ${earlierTodoUpdates.length} 次更新',
                      'Earlier updates (${earlierTodoUpdates.length})',
                    ),
                  ),
                  expandedCrossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final (index, update) in earlierTodoUpdates.indexed)
                      ExpansionTile(
                        trailing: const WorkDisclosureChevron(),
                        expansionAnimationStyle: AnimationStyle.noAnimation,
                        key: ValueKey(update.id),
                        leading: ToolStatusIcon(
                          kind: update.toolIcon,
                          status: update.toolStatus,
                        ),
                        tilePadding: const EdgeInsetsDirectional.only(
                          start: 10,
                        ),
                        title: Text(
                          '${context.tr('第 ${index + 1} 次', 'Update ${index + 1}')} · '
                          '${structuredToolSummary(update, context: context) ?? update.toolStatusLabelFor(context: context)}',
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                        ),
                        expandedCrossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          structuredToolDetails(update, theme) ??
                              _toolDetail(
                                theme,
                                context.tr('工具结果', 'Tool result'),
                                update.text,
                              ),
                        ],
                      ),
                  ],
                ),
              if (diff == null ||
                  arguments != null ||
                  output.trim().isNotEmpty ||
                  error != null)
                _ToolRawDetails(
                  structured: structured != null || diff != null,
                  child: _toolSections([
                    if (arguments != null)
                      _toolDetail(
                        theme,
                        context.tr('工具参数', 'Tool arguments'),
                        arguments,
                      ),
                    if (output.trim().isNotEmpty)
                      _toolDetail(
                        theme,
                        context.tr('工具结果', 'Tool result'),
                        output,
                      )
                    else if (error == null &&
                        diff == null &&
                        message._images.isEmpty)
                      _toolLabel(
                        theme,
                        message.toolStatus == 'Running'
                            ? context.tr('暂无输出', 'No output yet')
                            : context.tr('无输出', 'No output'),
                      ),
                    if (error != null)
                      _toolDetail(
                        theme,
                        context.tr('工具错误', 'Tool error'),
                        error,
                      ),
                  ]),
                ),
            ]),
          ),
        ],
      ),
    );
  }

  Widget _toolDetail(ThemeData theme, String label, String text) =>
      _toolSections([
        _toolLabel(theme, label),
        SelectableText(
          text,
          style: theme.textTheme.bodySmall?.copyWith(fontFamily: 'monospace'),
          contextMenuBuilder: workEditableMenu,
        ),
      ], spacing: 4);
}

/// Actual space above the composer, including when the keyboard or queue is open.
class ToolDetailBounds extends InheritedWidget {
  const ToolDetailBounds({
    super.key,
    required this.timelineHeight,
    required this.showLatest,
    required super.child,
  });

  // 48 for the button and 8 on each side.
  static const shortcutClearance = 64.0;
  final double timelineHeight;
  final bool showLatest;

  @override
  bool updateShouldNotify(ToolDetailBounds oldWidget) =>
      timelineHeight != oldWidget.timelineHeight ||
      showLatest != oldWidget.showLatest;
}

class _ToolDetailViewport extends StatefulWidget {
  const _ToolDetailViewport({required this.child});

  final Widget child;

  @override
  State<_ToolDetailViewport> createState() => _ToolDetailViewportState();
}

class _ToolDetailViewportState extends State<_ToolDetailViewport> {
  final _scroll = ScrollController(keepScrollOffset: false);

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final media = MediaQuery.of(context);
    final visibleHeight =
        media.size.height - media.viewInsets.bottom - media.padding.vertical;
    final bounds = context
        .dependOnInheritedWidgetOfExactType<ToolDetailBounds>();
    final timeline = bounds?.timelineHeight ?? visibleHeight;
    // Leave room for the title and padding. On very short timelines put the
    // shortcut beside the panel so the output can still scroll independently.
    final available = (timeline - 80).clamp(48.0, 280.0);
    final maxHeight = min(available, (visibleHeight * 0.4).clamp(88.0, 280.0));
    final beside =
        bounds?.showLatest == true &&
        timeline < maxHeight + 80 + ToolDetailBounds.shortcutClearance;
    final colors = Theme.of(context).colorScheme;
    return Padding(
      padding: EdgeInsetsDirectional.only(
        end: beside ? ToolDetailBounds.shortcutClearance - 8 : 0,
      ),
      child: ConstrainedBox(
        constraints: BoxConstraints(maxHeight: maxHeight),
        child: Material(
          color: colors.surfaceContainerLow,
          shape: RoundedRectangleBorder(
            borderRadius: workControlRadius,
            side: BorderSide(color: colors.outlineVariant),
          ),
          clipBehavior: Clip.antiAlias,
          child: ScrollConfiguration(
            behavior: ScrollConfiguration.of(context)
                .copyWith(scrollbars: false),
            child: Scrollbar(
              controller: _scroll,
              thumbVisibility: true,
              child: SingleChildScrollView(
                controller: _scroll,
                padding: const EdgeInsetsDirectional.fromSTEB(10, 8, 14, 8),
                child: widget.child,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _ToolRawDetails extends StatelessWidget {
  const _ToolRawDetails({required this.structured, required this.child});

  final bool structured;
  final Widget child;

  @override
  Widget build(BuildContext context) => structured
      ? ExpansionTile(
          trailing: const WorkDisclosureChevron(),
          expansionAnimationStyle: AnimationStyle.noAnimation,
          title: Text(context.tr('原始参数和结果', 'Raw arguments and results')),
          tilePadding: EdgeInsets.zero,
          expandedCrossAxisAlignment: CrossAxisAlignment.start,
          children: [child],
        )
      : child;
}

class _MarkdownImagePlaceholder extends MarkdownElementBuilder {
  @override
  Widget visitElementAfterWithContext(
    BuildContext context,
    md.Element element,
    TextStyle? preferredStyle,
    TextStyle? parentStyle,
  ) {
    final theme = Theme.of(context);
    final alt = element.attributes['alt'] ?? '';
    return Text.rich(
      TextSpan(
        text: context.tr('图片（未加载）：$alt', 'Image (not loaded): $alt'),
        style: (parentStyle ?? theme.textTheme.bodyLarge!).copyWith(
          color: theme.colorScheme.onSurfaceVariant,
        ),
      ),
    );
  }
}

String? _toolArguments(Object? value) {
  if (value == null ||
      (value is Map && value.isEmpty) ||
      (value is List && value.isEmpty)) {
    return null;
  }
  if (value is String) return value.trim().isEmpty ? null : value;
  try {
    return const JsonEncoder.withIndent('  ').convert(value);
  } on JsonUnsupportedObjectError {
    return null;
  }
}

String? _string(Object? value) =>
    value is String && value.isNotEmpty ? value : null;

String? _role(Json data) => _string(data['role']) ?? _string(data['kind']);

String? _messageId(Json data) =>
    _string(data['entryId']) ??
    _string(data['messageId']) ??
    _string(data['id']);

Map<int, String> _textBlocks(Object? content) {
  if (content is! List) return {0: _publicText(content)};
  return {
    for (final (index, part) in content.indexed)
      if (_publicText(part) case final text when text.isNotEmpty) index: text,
  };
}

bool _hasImageContent(Object? value) {
  final content = value is Json && !value.containsKey('type')
      ? value['content'] ?? value
      : value;
  bool isImage(Object? block) => block is Json && block['type'] == 'image';
  return content is List ? content.any(isImage) : isImage(content);
}

String _publicText(Object? part) {
  if (part is String) return part;
  if (part is List) return part.map(_publicText).join();
  if (part is Json &&
      !part.containsKey('thinking') &&
      !part.containsKey('reasoning') &&
      part['redacted'] != true) {
    switch (part['type']) {
      case null when !part.containsKey('type'):
      case 'text':
      case 'input_text':
      case 'output_text':
        return _publicText(
          part.containsKey('content') ? part['content'] : part['text'],
        );
    }
  }
  return '';
}
