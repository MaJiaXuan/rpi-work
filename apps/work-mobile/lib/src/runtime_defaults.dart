import 'dart:convert';

import 'package:crypto/crypto.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';

import 'conversation/runtime_panel.dart';
import 'node/work_node.dart';

class RuntimeDefaults {
  const RuntimeDefaults({this.model, this.thinking});

  final (String, String)? model;
  final String? thinking;
  bool get isEmpty => model == null && thinking == null;

  static const _storage = FlutterSecureStorage();
  static const _timeout = Duration(seconds: 3);
  static String _key(WorkNode node) =>
      'runtime-defaults-v1-${sha256.convert(utf8.encode('${node.origin}\n${node.nodeId}'))}';

  // Keep preferences for unremembered connections in memory only.
  static final _temporary = <String, RuntimeDefaults>{};

  static Future<RuntimeDefaults> load(WorkNode node) async {
    final key = _key(node);
    if (!node.keepsHistory) return _temporary[key] ?? const RuntimeDefaults();
    final raw = await _storage.read(key: key).timeout(_timeout);
    if (raw == null) return const RuntimeDefaults();
    if (jsonDecode(raw) case {
      'provider': final String? provider,
      'id': final String? id,
      'thinking': final String? level,
    }) {
      if ((provider == null) == (id == null)) {
        return RuntimeDefaults(
          model: provider == null ? null : (provider, id!),
          thinking: level,
        );
      }
    }
    throw const FormatException('Invalid runtime defaults');
  }

  Future<void> save(WorkNode node) async {
    final key = _key(node);
    if (!node.keepsHistory) {
      if (isEmpty) {
        _temporary.remove(key);
      } else {
        _temporary[key] = this;
      }
      return;
    }
    await _storage
        .write(
          key: key,
          value: isEmpty
              ? null
              : jsonEncode({
                  'provider': model?.$1,
                  'id': model?.$2,
                  'thinking': thinking,
                }),
        )
        .timeout(_timeout);
  }

  // Only selections made by the user are sent with rememberDefault.
  // Following a node default must not write a stale preview back to it.
  RuntimeDefaults overlay(RuntimeDefaults selection) => RuntimeDefaults(
    model: selection.model ?? model,
    thinking:
        selection.thinking ??
        (selection.model == null || selection.model == model ? thinking : null),
  );

  // Keep an existing phone override aligned with an explicit, confirmed
  // change. Fields set to follow the node must continue to follow it.
  Future<void> syncOverrides(
    WorkNode node,
    RuntimeSummary state,
    RuntimeDefaults selection,
  ) async {
    if (isEmpty || selection.isEmpty) return;
    final next = RuntimeDefaults(
      model: model == null ? null : selection.model ?? model,
      thinking: thinking == null
          ? null
          : selection.thinking ??
                (selection.model == null ? thinking : state.thinkingLevel),
    );
    if (next.model != model || next.thinking != thinking) {
      await next.save(node);
    }
  }

  static Future<RuntimeCatalog> catalog(WorkNode node) async {
    try {
      return await node.runtimeCatalog();
    } on NodeException catch (error) {
      if (error.authorizationLost) rethrow;
      // Older nodes and some non-native backends only offer session queries.
      return const RuntimeCatalog();
    }
  }

  // Discovery is read-only. Never create or open a session for settings.
  static Future<List<RuntimeChoice>> available(
    WorkNode node,
    RuntimePicker picker, {
    RuntimeCatalog? catalog,
    (String, String)? model,
  }) async {
    final options = catalog ?? await RuntimeDefaults.catalog(node);
    final target = model ?? options.model;
    if (picker == RuntimePicker.model && options.models.isNotEmpty) {
      return options.models.map(ModelChoice.new).toList();
    }
    final levels = options.levels[target];
    if (picker == RuntimePicker.thinking && levels != null) {
      return levels.map(ThinkingChoice.new).toList();
    }
    final sessions =
        (await node.catalog()).sessions.where((s) => !s.archived).toList()
          ..sort((a, b) => b.updatedAt.compareTo(a.updatedAt));
    for (final session in sessions.take(5)) {
      final id = session.id;
      try {
        final commands = (await node.access(id)).commands;
        if (!commands.contains('get_state') || !picker.supportedBy(commands)) {
          continue;
        }
        if (picker == RuntimePicker.thinking && target != null) {
          final state = await node.runtimeSummary(id);
          if ((state.provider, state.modelId) != target) continue;
        }
        final choices = switch (picker) {
          RuntimePicker.model => (await node.runtimeModels(
            id,
          )).map(ModelChoice.new).toList(),
          RuntimePicker.thinking => (await node.runtimeThinkingLevels(
            id,
          )).map(ThinkingChoice.new).toList(),
        };
        if (choices.isNotEmpty) return choices;
      } on NodeException catch (error) {
        if (error.authorizationLost || error.status != 404) rethrow;
      }
    }
    return const [];
  }

  Future<RuntimeSummary> apply(
    WorkNode node,
    String id,
    Set<String> commands,
    bool Function() current, {
    RuntimeDefaults selection = const RuntimeDefaults(),
  }) async {
    void require(bool valid) {
      if (!valid || !current()) {
        throw const NodeException('Cannot verify runtime defaults');
      }
    }

    require(
      commands.contains('get_state') &&
          (model == null || RuntimePicker.model.supportedBy(commands)) &&
          (thinking == null || RuntimePicker.thinking.supportedBy(commands)),
    );
    var summary = await node.runtimeSummary(id);
    require(!summary.busy);
    bool matchesModel() =>
        model == null || model == (summary.provider, summary.modelId);
    if (model != null) {
      final models = await node.runtimeModels(id);
      final target = models
          .where((m) => (m.provider, m.id) == model)
          .firstOrNull;
      require(target != null);
      if (!matchesModel() || selection.model != null) {
        await node.setRuntimeModel(
          id,
          target!,
          rememberDefault: selection.model != null,
        );
        summary = await node.runtimeSummary(id);
        require(!summary.busy && matchesModel());
      }
    }
    // The available levels can change after switching models.
    if (thinking case final level?) {
      require((await node.runtimeThinkingLevels(id)).contains(level));
      if (summary.thinkingLevel != level || selection.thinking != null) {
        await node.setRuntimeThinking(
          id,
          level,
          rememberDefault: selection.thinking != null,
        );
        summary = await node.runtimeSummary(id);
      }
    }
    require(
      !summary.busy &&
          matchesModel() &&
          (thinking == null || summary.thinkingLevel == thinking),
    );
    return summary;
  }
}

/// Node defaults are hints for the focused welcome composer. The session
/// itself is authoritative when sending the first message.
class WelcomeOptions {
  const WelcomeOptions(this.catalog, this.defaults);

  final RuntimeCatalog catalog;
  final RuntimeDefaults defaults;

  static Future<WelcomeOptions> load(WorkNode node) async {
    final saved = await RuntimeDefaults.load(node);
    final catalog = await RuntimeDefaults.catalog(node);
    return WelcomeOptions(
      catalog,
      RuntimeDefaults(
        model: catalog.model,
        thinking: catalog.thinking,
      ).overlay(saved),
    );
  }

  String? modelLabel((String, String)? model) {
    if (model == null) return null;
    return catalog.models
            .where((m) => (m.provider, m.id) == model)
            .firstOrNull
            ?.name ??
        model.$2;
  }
}
