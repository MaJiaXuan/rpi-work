part of 'work_node.dart';

class QueuedMessage {
  const QueuedMessage._(
    this.entryId,
    this.queue,
    this.text,
    this.status,
    this._message,
  );

  final String entryId;
  final String queue;
  final String text;
  final String? status;
  final Object? _message;

  bool get isPending => switch (status?.toLowerCase()) {
    null || 'queued' || 'pending' => true,
    _ => false,
  };

  Object? get _payload => switch (_message) {
    {'message': Json message} => message,
    _ => _message,
  };

  // Extensions share the node queue with user messages. Their pending work
  // still affects dispatch, but it must not appear in the user's draft list.
  bool get isUserMessage {
    final message = _payload;
    if (message is! Json) return true;
    final role = message['role'] ?? message['kind'];
    return role == null || role == 'user';
  }

  // A queue preview may be truncated. Preserve the original message and
  // never withdraw a mixed-content item to send just its visible text.
  String? get editableText {
    if (!isUserMessage) return null;
    Object? value = _payload;
    if (value is Json && value.containsKey('content')) value = value['content'];
    final original = switch (value) {
      null => text,
      String body => body,
      {'type': 'text', 'text': String body} => body,
      [{'type': 'text', 'text': String body}] => body,
      _ => null,
    };
    return original != null && original.trim().isNotEmpty ? original : null;
  }

  bool get canEdit => editableText != null;
}

enum QueueCancellation { cancelled, alreadyCleared, alreadyConsumed }

class ReclaimedQueueImage {
  const ReclaimedQueueImage._(this.mediaType, this.data);

  final String mediaType;
  final String data;

  factory ReclaimedQueueImage._fromJson(Json image) => ReclaimedQueueImage._(
    _string(image['mediaType']),
    _string(image['data']),
  );
}

class ReclaimedQueueMessage {
  const ReclaimedQueueMessage._(this.text, this.images);

  final String text;
  final List<ReclaimedQueueImage> images;

  factory ReclaimedQueueMessage._fromJson(Json message) =>
      ReclaimedQueueMessage._(
        _string(message['text']),
        _array(message['images'] ?? const [], (value) {
          return ReclaimedQueueImage._fromJson(_object(value));
        }),
      );
}

/// Messages explicitly handed back by the node in this stop acknowledgement.
/// A pending resume or a changed queue snapshot supplies no draft content.
class QueueStopRecovery {
  QueueStopRecovery._(Iterable<ReclaimedQueueMessage> messages)
    : messages = List.unmodifiable(messages);

  factory QueueStopRecovery._fromAbort(Json data) => QueueStopRecovery._([
    for (final queue in ['steer', 'followUp'])
      ..._array(data[queue] ?? const [], (value) {
        return ReclaimedQueueMessage._fromJson(_object(value));
      }),
  ]);

  final List<ReclaimedQueueMessage> messages;

  String prependTo(String draft) => [
    for (final message in messages)
      if (message.text.isNotEmpty) message.text,
    if (draft.isNotEmpty) draft,
  ].join('\n\n');
}

extension WorkNodeQueueCommands on WorkNode {
  /// Use in place of [WorkNode.abort] to receive the reclaimed messages once.
  /// This acknowledges the stop request. Run settlement still arrives separately.
  Future<QueueStopRecovery> abortWithQueueRecovery(String id) => _queueCommand(
    id,
    'abort',
    const {},
    mutation: true,
    allowMissingData: true,
    decode: (data) {
      if (data['accepted'] == false || data['aborted'] == false) {
        throw const NodeException('节点拒绝了停止操作。');
      }
      return QueueStopRecovery._fromAbort(data);
    },
  );

  Future<bool> resumePending(String id) => _queueCommand(
    id,
    'resume_pending',
    const {},
    mutation: true,
    decode: (data) => switch ((data['accepted'], data['resumed'])) {
      (true, null) => true,
      (null || false, false) => false,
      (false, null) => throw const NodeException('节点拒绝恢复会话。'),
      _ => throw const FormatException(),
    },
  );

  Future<T> _queueCommand<T>(
    String id,
    String command,
    Json fields, {
    required bool mutation,
    required T Function(Json) decode,
    bool allowMissingData = false,
  }) => _request(
    'POST',
    _session(id, 'commands'),
    mutation: mutation,
    body: {
      'type': command,
      ...fields,
      if (command == 'queue_message' && _replyContextSessions.contains(id))
        'replyContext': WorkNode._appReplyContext,
    },
    decode: (value) {
      final reply = _object(value);
      if (reply['type'] != 'response' || reply['command'] != command) {
        throw const FormatException();
      }
      if (!_boolean(reply['success'])) {
        throw const NodeException('节点拒绝了队列操作。');
      }
      final data = reply['data'];
      return decode(
        data == null && allowMissingData ? const {} : _object(data),
      );
    },
  );
}
