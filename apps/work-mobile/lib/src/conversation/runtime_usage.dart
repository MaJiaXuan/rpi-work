import '../node/work_node.dart';

// Keep counters consistent with work-viewmodel's observability/metrics.rs.
num? _number(Json source, List<String> keys) {
  final usage = source['usage'];
  for (final key in keys) {
    final value = source[key];
    if (value is num && value.isFinite && value >= 0) return value;
    final nested = usage is Json ? usage[key] : null;
    if (nested is num && nested.isFinite && nested >= 0) return nested;
  }
  return null;
}

num? _sum(num? a, num? b) => a == null || b == null ? null : a + b;

class _Counters {
  _Counters();

  _Counters.parse(Json data, {required bool session}) {
    num? get(List<String> keys) => _number(data, keys);
    output = get([
      'outputTokens',
      'output_tokens',
      'output',
      'completionTokens',
    ]);
    read = get([
      'cachedTokens',
      'cacheReadTokens',
      'cache_read_tokens',
      'cacheRead',
      'cache_read',
    ]);
    written = get([
      'cacheWriteTokens',
      'cache_write_tokens',
      'cacheWrite',
      'cache_write',
    ]);
    total = get(['totalTokens', 'total_tokens']);
    final raw = get(['input']);
    if (session) {
      // Session input normally includes both cache counters. Some hosts
      // instead embed a native three-way split in stats.usage.
      input =
          get(['inputTokens', 'input_tokens', 'promptTokens']) ??
          _sum(read, get(['uncachedTokens', 'uncached_tokens']));
      final split = _sum(_sum(raw, get(['cacheRead', 'cache_read'])), written);
      if (split != null &&
          (total == null ||
              output == null ||
              (split + output! - total!).abs() < 0.5)) {
        input ??= split;
      }
      input ??= raw;
    } else {
      final base = get([
        'inputTokens',
        'input_tokens',
        'input',
        'promptTokens',
      ]);
      input = _sum(_sum(base, read), written);
    }
    if (total != null && output != null && total! - output! >= (read ?? 0)) {
      input ??= total! - output!;
    }
    if (total != null && input != null && total! >= input!) {
      output ??= total! - input!;
    }
    total ??= _sum(input, output);
    final ratio = get(['cacheHitRatio', 'cache_hit_ratio']);
    cachePercent = ratio != null && ratio <= 1 ? ratio * 100 : hitRate;
  }

  num? input, output, read, written, total, cachePercent;
  bool get hasUsage =>
      [input, output, read, written, total].any((v) => (v ?? 0) > 0);
  num? get hitRate =>
      read != null && input != null && input! > 0 && read! <= input!
      ? read! / input! * 100
      : null;

  bool undercounts(_Counters loaded) {
    bool less(num? a, num? b) => a != null && b != null && a < b;
    if (!hasUsage) return loaded.hasUsage;
    if (less(output, loaded.output)) return true;
    if (total != null && loaded.total != null && total != loaded.total) {
      return total! < loaded.total!;
    }
    return less(input, loaded.input) ||
        less(read, loaded.read) ||
        less(written, loaded.written);
  }

  void fillMatching(_Counters loaded) {
    if (total == null ||
        total! <= 0 ||
        loaded.total == null ||
        (total! - loaded.total!).abs() >= 0.5) {
      return;
    }
    input ??= loaded.input;
    output ??= loaded.output;
    read ??= loaded.read;
    written ??= loaded.written;
    cachePercent ??= loaded.cachePercent;
  }
}

/// Accumulated from completed assistant messages in transcript order.
class MessageUsage {
  MessageUsage({required this.partial});
  final bool partial;
  final _sumCounters = _Counters();
  bool _missingInput = false;
  num? _lastMeasured;
  num? _lastInput;

  void compact() => _lastMeasured = null;

  void add(Json data, {required bool successful}) {
    final turn = _Counters.parse(data, session: false);
    num? add(num? sum, num? value) => value == null ? sum : (sum ?? 0) + value;
    final sum = _sumCounters;
    sum.input = add(sum.input, turn.input);
    sum.output = add(sum.output, turn.output);
    sum.read = add(sum.read, turn.read);
    sum.written = add(sum.written, turn.written);
    sum.total = add(sum.total, turn.total);
    _missingInput |= turn.input == null || turn.read == null;
    sum.cachePercent = _missingInput ? null : sum.hitRate;
    if (successful) {
      final measured = (turn.total ?? 0) > 0
          ? turn.total
          : _sum(turn.input, turn.output);
      if (measured != null && measured.isFinite && measured > 0) {
        _lastMeasured = measured;
      }
    }
    if (!sum.hasUsage) {
      final input = _number(data, [
        'input',
        'inputTokens',
        'input_tokens',
        'promptTokens',
      ]);
      if (input != null && input > 0) _lastInput = input;
    }
  }
}

enum UsageScope { session, loaded, lastRequest }

class RuntimeUsage {
  RuntimeUsage(
    RuntimeSummary? summary, {
    MessageUsage? messages,
    num? modelWindow,
  }) {
    final context = summary?.context ?? const <String, Object?>{};
    final reportedWindow = _number(context, [
      'window',
      'contextWindow',
      'context_window',
    ]);
    window = reportedWindow != null && reportedWindow > 0
        ? reportedWindow
        : modelWindow;
    threshold = _number(context, ['threshold']);
    final reportedTokens = _number(context, ['tokens']);
    final reportedPercent = reportedWindow == 0
        ? null
        : _number(context, ['percent']);
    tokens =
        reportedTokens ??
        (reportedPercent == null ? messages?._lastMeasured : null);
    estimated =
        context['estimated'] == true ||
        (_number(context, ['trailingTokens']) ?? 0) > 0 ||
        (tokens != null && reportedTokens == null);
    final computed = tokens != null && window != null && window! > 0
        ? tokens! / window! * 100
        : null;
    percent = computed != null && computed.isFinite
        ? computed
        : reportedPercent;

    final reported = _Counters.parse(summary?.stats ?? const {}, session: true);
    final loaded = messages?._sumCounters;
    if (messages != null && loaded != null && reported.undercounts(loaded)) {
      _counts = loaded;
      scope = messages.partial ? UsageScope.loaded : UsageScope.session;
    } else if (!reported.hasUsage && messages?._lastInput != null) {
      // Only a raw input was available. This fallback belongs to one request.
      _counts = _Counters()..input = messages!._lastInput;
      scope = UsageScope.lastRequest;
    } else {
      if (loaded != null) reported.fillMatching(loaded);
      _counts = reported;
      scope = UsageScope.session;
    }
  }

  late final UsageScope scope;
  late final _Counters _counts;
  late final num? tokens, window, threshold, percent;
  late final bool estimated;
  num? get input => _counts.input;
  num? get output => _counts.output;
  num? get read => _counts.read;
  num? get written => _counts.written;
  num? get total => _counts.total;
  num? get cachePercent => _counts.cachePercent;
}
