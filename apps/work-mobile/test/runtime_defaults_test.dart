import 'dart:async';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/main.dart';
import 'package:work_mobile/src/conversation/conversation.dart';
import 'package:work_mobile/src/conversation/runtime_panel.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/runtime_defaults.dart';
import 'package:work_mobile/src/work_settings.dart';

const _defaults = RuntimeDefaults(model: ('b', 'shared'), thinking: 'high');
const _session = SessionSummary(
  id: 'new',
  title: 'New',
  status: 'idle',
  updatedAt: 0,
  lastSeq: 0,
  pinned: false,
  archived: false,
);

void main() {
  setUp(() => FlutterSecureStorage.setMockInitialValues({}));

  test(
    'a new preview never borrows levels from a different provider',
    () async {
      final node = _Node();
      final missing = await RuntimeDefaults.available(
        node,
        RuntimePicker.thinking,
        model: ('b', 'shared'),
        catalog: const RuntimeCatalog(),
      );
      expect(missing, isEmpty);
      expect(node.actions, isEmpty);
      final confirmed = await RuntimeDefaults.available(
        node,
        RuntimePicker.thinking,
        model: ('a', 'shared'),
        catalog: const RuntimeCatalog(),
      );
      expect(confirmed.whereType<ThinkingChoice>().single.level, 'low');
      expect(node.actions, isEmpty);
    },
  );

  test(
    'explicit changes align overrides without replacing follow-node settings',
    () async {
      final node = _Node('sync');
      const saved = RuntimeDefaults(model: ('a', 'shared'));
      await saved.save(node);
      await saved.syncOverrides(node, _Summary('b', 'high'), _defaults);
      final result = await RuntimeDefaults.load(node);
      expect(result.model, _defaults.model);
      expect(result.thinking, isNull);
      expect(
        _defaults
            .overlay(const RuntimeDefaults(model: ('a', 'shared')))
            .thinking,
        isNull,
      );
    },
  );

  test('remembered nodes persist defaults across connections', () async {
    final node = _Node()..keepsHistory = true;
    await _defaults.save(node);
    final restored = await RuntimeDefaults.load(_Node()..keepsHistory = true);
    expect(restored.model, _defaults.model);
    expect(restored.thinking, 'high');
    expect(
      (await RuntimeDefaults.load(_Node('other')..keepsHistory = true)).isEmpty,
      isTrue,
    );
    await const RuntimeDefaults().save(node);
    expect((await RuntimeDefaults.load(node)).isEmpty, isTrue);
  });

  testWidgets('settings save and reset each choice for one node only', (
    t,
  ) async {
    final node = _Node();
    await t.pumpWidget(
      WorkMobileApp(
        home: Builder(
          builder: (context) => Scaffold(
            body: TextButton(
              onPressed: () => showWorkSettings(context, node: node),
              child: const Text('open'),
            ),
          ),
        ),
      ),
    );
    Future<void> tap(String text) async {
      await t.ensureVisible(find.text(text));
      await t.tap(find.text(text));
      await t.pumpAndSettle();
    }

    await t.pumpAndSettle();
    await tap('open');
    await tap('默认模型');
    await tap('Model b');
    await tap('默认思考等级');
    await tap('低');
    expect((await RuntimeDefaults.load(node)).model, _defaults.model);
    expect((await RuntimeDefaults.load(_Node('other'))).isEmpty, isTrue);
    await tap('默认模型');
    await tap('跟随节点');
    expect((await RuntimeDefaults.load(node)).thinking, 'low');
    await tap('默认思考等级');
    await tap('跟随节点');
    expect((await RuntimeDefaults.load(node)).isEmpty, isTrue);
    expect(node.actions, isEmpty);
  });

  Future<SessionSubmission> open(WidgetTester t, _Node node) async {
    await _defaults.save(node);
    final submission = SessionSubmission()..prepareFirstPrompt('draft');
    await t.pumpWidget(
      WorkMobileApp(
        home: ConversationScreen(
          node: node,
          session: _session,
          submission: submission,
          close: () {},
          authorizationLost: () => fail('authorization lost'),
        ),
      ),
    );
    await t.pumpAndSettle();
    return submission;
  }

  testWidgets(
    'welcome verifies provider and model before loading new levels and sending',
    (t) async {
      final node = _Node();
      await open(t, node);
      expect(node.actions, ['model b', 'level high', 'send draft']);
    },
  );
  for (final failure in ['unsupported', 'mismatch', 'missing level']) {
    testWidgets('$failure keeps first draft with notice', (t) async {
      final node = _Node()..failure = failure;
      final submission = await open(t, node);
      expect(node.actions, failure == 'unsupported' ? isEmpty : ['model b']);
      expect(submission.draft, 'draft');
      expect(find.byTooltip('会话提示'), findsOneWidget);
    });
  }
  testWidgets('editing while checking the model prevents first send', (
    t,
  ) async {
    final node = _Node()..gate = Completer<void>();
    final submission = await open(t, node);
    submission.changeDraft('changed');
    node.gate!.complete();
    await t.pumpAndSettle();
    expect(node.actions, ['model b']);
    expect(submission.draft, 'changed');
  });
}

class _Model extends Fake implements RuntimeModel {
  _Model(this.provider);
  @override
  int? get contextWindow => null;
  @override
  final String provider;
  @override
  String get name => 'Model $provider';
  @override
  String get id => 'shared';
}

class _Summary extends Fake implements RuntimeSummary {
  _Summary(this.provider, this.thinkingLevel);
  @override
  final String provider;
  @override
  final String thinkingLevel;
  @override
  String get modelId => 'shared';
  @override
  bool get busy => false;
  @override
  Json get context => const {};
  @override
  Json get stats => const {};
}

class _Node extends Fake implements WorkNode {
  _Node([this.nodeId = 'test']);
  @override
  final String nodeId;
  @override
  final origin = Uri.https('test.example');
  @override
  bool keepsHistory = false;
  final actions = <String>[];
  String provider = 'a';
  String level = 'low';
  String? failure;
  Completer<void>? gate;
  @override
  Future<RuntimeCatalog> runtimeCatalog() async => const RuntimeCatalog(
    levels: {
      ('b', 'shared'): ['low', 'high'],
    },
  );
  @override
  Future<WorkspaceCatalog> catalog({void Function()? onProjectsLoaded}) async =>
      const WorkspaceCatalog(projects: [], sessions: [_session]);
  @override
  Future<SessionSummary> openSession(String id) async => _session;
  @override
  Future<SessionSummary> getSession(String id) async => _session;
  @override
  Future<SessionAccess> access(String id) async => SessionAccess(
    commands: {
      'prompt',
      'get_state',
      'get_available_models',
      'set_model',
      'get_available_thinking_levels',
      if (failure != 'unsupported') 'set_thinking_level',
    },
    snapshotLimit: false,
    dialogReply: false,
  );
  @override
  Future<SessionSnapshot> snapshot(String id, {int? limit}) async =>
      SessionSnapshot(
        sessionId: id,
        status: 'idle',
        lastSeq: 0,
        messages: const [],
        events: const [],
        pendingDialogs: const [],
        hasMore: false,
      );
  @override
  Stream<WireEvent> events(
    String id, {
    required int afterSeq,
    void Function()? onSubscribed,
  }) {
    scheduleMicrotask(onSubscribed!);
    return StreamController<WireEvent>.broadcast().stream;
  }

  @override
  Future<RuntimeSummary> runtimeSummary(String id) async =>
      _Summary(provider, level);
  @override
  Future<List<RuntimeModel>> runtimeModels(String id) async => [
    _Model('a'),
    _Model('b'),
  ];
  @override
  Future<List<String>> runtimeThinkingLevels(String id) async => [
    'low',
    if (provider == 'b' && failure != 'missing level') 'high',
  ];
  @override
  Future<void> setRuntimeModel(
    String id,
    RuntimeModel model, {
    bool rememberDefault = false,
  }) async {
    expect(rememberDefault, isFalse);
    actions.add('model ${model.provider}');
    await gate?.future;
    if (failure != 'mismatch') provider = model.provider;
  }

  @override
  Future<void> setRuntimeThinking(
    String id,
    String value, {
    bool rememberDefault = false,
  }) async {
    expect(rememberDefault, isFalse);
    actions.add('level $value');
    level = value;
  }

  @override
  Future<void> prompt(String id, String text) async =>
      actions.add('send $text');
}
