import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/main.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_controls.dart';
import 'package:work_mobile/src/workspace.dart';

class _Entry extends Fake implements RecentNode {
  @override
  bool get usesPairing => true;
  @override
  String? get bindingProblem => null;
  @override
  bool get hasSavedBinding => false;
  _Entry(this.nodeId);
  @override
  final String nodeId;
  @override
  String get key => nodeId;
  @override
  Uri get origin => Uri.https('$nodeId.example');
}

class _Node extends Fake implements WorkNode {
  _Node(String id) : recentNode = _Entry(id);
  @override
  final RecentNode recentNode;
  @override
  String get nodeId => recentNode.nodeId;
  @override
  Uri get origin => recentNode.origin;
  @override
  bool get keepsHistory => false;
  @override
  Future<WorkspaceCatalog> catalog({void Function()? onProjectsLoaded}) async =>
      WorkspaceCatalog(projects: const [], sessions: const []);
  final check = Completer<void>();
  int checks = 0;
  @override
  Future<void> checkConnection() async {
    if (++checks == 1) await check.future;
  }

  int closes = 0;
  @override
  void close() => closes++;
}

class _Store extends Fake implements RecentNodes {
  final active = _Node('alpha');
  final next = _Node('beta');
  final removed = <RecentNode>[];
  final remembered = <WorkNode>[];
  bool fail = false;
  @override
  Future<List<RecentNode>> load() async => [
    active.recentNode,
    next.recentNode,
  ].where((entry) => !removed.contains(entry)).toList();
  @override
  WorkNode open(RecentNode entry) => entry == active.recentNode ? active : next;
  @override
  Future<void> remember(WorkNode node) async => remembered.add(node);
  @override
  Future<void> forget(RecentNode entry) async {
    if (fail) throw Exception('private-error');
    removed.add(entry);
  }
}

void main() {
  testWidgets(
    'forget cancels, retries and detaches active node despite late switches',
    (tester) async {
      final store = _Store();
      await tester.pumpWidget(
        WorkMobileApp(
          home: WorkHome(recentNodes: store, discover: () async => []),
        ),
      );
      await tester.pumpAndSettle();
      WorkspaceScreen workspace() =>
          tester.widget<WorkspaceScreen>(find.byType(WorkspaceScreen));
      final stale = workspace().openRecentNode!;
      final pending = stale(store.next.recentNode);
      final status = ValueNotifier(WorkNodeConnectionStatus.connected);
      addTearDown(status.dispose);
      final disconnect = workspace().disconnect;
      disconnect(status);
      await tester.pumpAndSettle();
      final row = find.widgetWithText(WorkPanelAction, 'alpha.example');
      Future<void> confirm(String action) async {
        await tester.longPress(row);
        await tester.pumpAndSettle();
        expect(find.text('连接诊断'), findsOneWidget);
        await tester.tap(find.text('忘记节点'));
        await tester.pumpAndSettle();
        expect(find.textContaining('另行在节点端操作'), findsOneWidget);
        await tester.tap(find.text(action));
        await tester.pumpAndSettle();
      }

      await confirm('取消');
      expect(store.removed, isEmpty);
      store.fail = true;
      await confirm('忘记');
      expect(find.textContaining('未能删除全部本地数据'), findsOneWidget);
      expect(store.active.closes, 0);
      store.fail = false;
      await confirm('忘记');
      expect(store.removed, [store.active.recentNode]);
      expect(row, findsNothing);
      expect(store.active.closes, 1);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      store.next.check.complete();
      await pending;
      disconnect(status);
      await stale(store.active.recentNode);
      await workspace().openRecentNode!(store.active.recentNode);
      await tester.pumpAndSettle();
      expect(workspace().node, isNull);
      expect(store.active.checks, 0);
      expect(store.remembered, isEmpty);
      await workspace().openRecentNode!(store.next.recentNode);
      await tester.pumpAndSettle();
      expect(workspace().node, store.next);
    },
  );
}
