// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/offline_storage.dart';

class _Entry extends Fake implements RecentNode {
  @override
  String get nodeId => 'test-node';
  @override
  String get key => nodeId;
  @override
  Uri get origin => Uri.parse('https://example.com');
}

class _Store extends Fake implements RecentNodes {
  final entry = _Entry();
  RecentNode? cleared;

  @override
  Future<List<RecentNode>> load() async => [entry];

  @override
  Future<OfflineStorageInfo> inspectOfflineStorage(RecentNode entry) async =>
      cleared == null
      ? OfflineStorageInfo(entry, 23, [(title: 'First session', bytes: 105)])
      : OfflineStorageInfo(entry, null, []);

  @override
  Future<void> clearOfflineStorage(RecentNode entry) async => cleared = entry;
}

void main() {
  testWidgets('inspect and confirm clearing only the selected cache', (
    tester,
  ) async {
    final store = _Store();
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => Scaffold(
            body: TextButton(
              onPressed: () => showOfflineStorage(context, store),
              child: const Text('open'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    expect(find.text('128 B'), findsOneWidget);
    await tester.tap(find.text('test-node'));
    await tester.pumpAndSettle();
    expect(find.text('First session'), findsOneWidget);
    expect(find.text('23 B'), findsOneWidget);
    for (final action in ['取消', '清除']) {
      await tester.tap(find.text('清除此节点的缓存'));
      await tester.pumpAndSettle();
      expect(store.cleared, isNull);
      await tester.tap(find.text(action));
      await tester.pumpAndSettle();
    }
    expect(store.cleared, same(store.entry));
    expect(find.text('0 B'), findsOneWidget);
    expect(find.text('First session'), findsNothing);
  });
}
