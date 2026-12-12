// Shared scenarios live in tests/fixtures/session-interactions.json.
// Only synchronized observations can unlock a write. A reply is not settlement.
enum DraftAction { blocked, send, queue, defer }

class SessionActions {
  const SessionActions({
    required this.online,
    required this.commands,
    required this.running,
    required this.dialogs,
    required this.cancelling,
    required this.submitting,
    required this.awaiting,
    required this.uncertain,
    required this.configuring,
    required this.pendingModel,
  });

  final bool online;
  final Set<String> commands;
  final bool running;
  final bool dialogs;
  final bool cancelling;
  final bool submitting;
  final bool awaiting;
  final bool uncertain;
  final bool configuring;
  final bool pendingModel;

  bool get mutateQueue =>
      online && !cancelling && !submitting && !uncertain && !configuring;

  bool get send =>
      mutateQueue &&
      !running &&
      !awaiting &&
      !dialogs &&
      !pendingModel &&
      commands.contains('prompt');

  bool get abort =>
      online &&
      running &&
      !cancelling &&
      !uncertain &&
      commands.contains('abort');

  bool get queue =>
      mutateQueue && running && !dialogs && commands.contains('queue_message');

  DraftAction draftAction({
    required bool ready,
    required bool files,
    required bool local,
    required bool backlog,
  }) {
    if (!ready) return DraftAction.blocked;
    if (send) return DraftAction.send;
    if (queue) {
      if (!files && !pendingModel && !backlog) return DraftAction.queue;
      if (local && commands.contains('prompt')) return DraftAction.defer;
    }
    return DraftAction.blocked;
  }
}
