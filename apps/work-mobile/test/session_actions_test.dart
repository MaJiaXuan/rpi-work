import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/session_actions.dart';

void main() {
  final fixture = jsonDecode(
    File('../../tests/fixtures/session-interactions.json').readAsStringSync(),
  ) as Map<String, dynamic>;
  for (final state
      in (fixture['actions'] as List).cast<Map<String, dynamic>>()) {
    test('Shared composer rules · ${state['name']}', () {
      final actions = SessionActions(
        online: state['online'] != false,
        commands:
            (state['commands'] as List?)?.cast<String>().toSet() ??
            {'prompt', 'queue_message', 'abort'},
        running: state['running'] == true,
        dialogs: state['dialogs'] == true,
        cancelling: state['cancelling'] == true,
        submitting: state['submitting'] == true,
        awaiting: state['awaiting'] == true,
        uncertain: state['uncertain'] == true,
        configuring: state['configuring'] == true,
        pendingModel: state['pendingModel'] == true,
      );
      final route = actions.draftAction(
        ready: state['ready'] != false,
        files: state['files'] == true,
        local: state['local'] != false,
        backlog: state['backlog'] == true,
      );
      expect(route.name, state['action']);
      expect(actions.abort, state['abort']);
    });
  }
}
