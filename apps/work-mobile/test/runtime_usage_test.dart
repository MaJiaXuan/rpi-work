import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/conversation/runtime_usage.dart';
import 'package:work_mobile/src/conversation/transcript.dart';
import 'package:work_mobile/src/node/work_node.dart';

class _Summary extends Fake implements RuntimeSummary {
  _Summary({this.stats = const {}, this.context = const {}});
  @override
  final Json stats;
  @override
  final Json context;
}

void main() {
  const reply = {'input': 10, 'cacheRead': 60, 'cacheWrite': 10, 'output': 20};
  test('inclusive session input and native split usage count cache once', () {
    for (final stats in <Json>[
      {
        'inputTokens': 80,
        'cacheReadTokens': 60,
        'cacheWriteTokens': 10,
        'output': 20,
      },
      {'usage': reply},
      {
        'input': 80,
        'cacheRead': 60,
        'cacheWrite': 10,
        'output': 20,
        'totalTokens': 100,
      },
      {'cachedTokens': 60, 'uncachedTokens': 20, 'total_tokens': 100},
      {'totalTokens': 100, 'output_tokens': 20, 'cacheRead': 60},
    ]) {
      final usage = RuntimeUsage(_Summary(stats: stats));
      expect(usage.input, 80);
      expect(usage.output, 20);
      expect(usage.cachePercent, 75);
    }
  });

  test('reconciles totals without mixing different populations', () {
    final messages = MessageUsage(partial: true)..add(reply, successful: true);
    RuntimeUsage read(Json stats) =>
        RuntimeUsage(_Summary(stats: stats), messages: messages);
    expect(read({'totalTokens': 100}).cachePercent, 75);
    expect(read({'totalTokens': 101}).cachePercent, isNull);
    expect(read({'totalTokens': 101}).scope, UsageScope.session);
    expect(read({'totalTokens': 101, 'output': 10}).scope, UsageScope.loaded);
    expect(read({'totalTokens': 90}).input, 80);
    messages.add({'input': 15, 'output': 3}, successful: true);
    expect(read({}).cachePercent, isNull);
    expect(read({}).output, 23);
    final sparse = MessageUsage(partial: false)
      ..add({'input': 7}, successful: true)
      ..add({'input': 8}, successful: true);
    final last = RuntimeUsage(null, messages: sparse);
    expect(last.input, 8);
    expect(last.scope, UsageScope.lastRequest);
  });

  test(
    'uses explicit context, then model window and last successful measurement',
    () {
      final messages = MessageUsage(partial: false)
        ..add(reply, successful: true)
        ..add({'totalTokens': 999}, successful: false);
      RuntimeUsage read(Json data, [int? window]) => RuntimeUsage(
        _Summary(context: data),
        messages: messages,
        modelWindow: window,
      );
      expect(
        read({'context_window': 200, 'percent': 88, 'tokens': 10}).percent,
        5,
      );
      expect(
        read({'contextWindow': 200, 'tokens': 10, 'trailingTokens': 2})
            .estimated,
        isTrue,
      );
      expect(read({'window': 0, 'tokens': 12, 'percent': 90}).percent, isNull);
      expect(read({'percent': 90}, 1000).tokens, isNull);
      expect(read({}, 1000).percent, 10);
      expect(read({}, 1000).estimated, isTrue);
      messages.compact();
      expect(read({}, 1000).tokens, isNull);
    },
  );

  test(
    'transcript refreshes completed usage and stops estimates at compaction',
    () {
      final transcript = Transcript.fromSnapshot(
        SessionSnapshot(
          sessionId: 's',
          status: 'idle',
          lastSeq: 0,
          messages: const [],
          events: const [],
          pendingDialogs: const [],
          hasMore: false,
        ),
      );
      RuntimeUsage read() => RuntimeUsage(null, messages: transcript.usage);
      expect(read().input, isNull);
      void emit(int seq, String type, Json data) =>
          transcript.apply(WireEvent(seq: seq, type: type, data: data));
      emit(1, 'message_end', {
        'message': {
          'role': 'assistant',
          'entryId': 'a',
          'content': 'done',
          'usage': reply,
        },
      });
      expect(read().tokens, 100);
      emit(2, 'message_end', {
        'message': {
          'role': 'assistant',
          'entryId': 'b',
          'content': 'oops',
          'usage': {'totalTokens': 22},
          'stopReason': 'error',
        },
      });
      expect(read().tokens, 100);
      emit(3, 'agent_settled', {'outcome': 'compacted'});
      expect(read().tokens, isNull);
      expect(read().total, 122);
    },
  );
}
