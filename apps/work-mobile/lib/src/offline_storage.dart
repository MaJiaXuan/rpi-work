// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'node/work_node.dart';
import 'work_controls.dart';
import 'work_language.dart';

Future<void> showOfflineStorage(BuildContext context, RecentNodes store) =>
    Navigator.of(context).push<void>(
      MaterialPageRoute<void>(builder: (_) => _OfflineStorage(store)),
    );

String _size(int bytes) {
  if (bytes < 1024) return '$bytes B';
  if (bytes < 1024 * 1024) return '${(bytes / 1024).toStringAsFixed(1)} KiB';
  return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MiB';
}

class _OfflineStorage extends StatefulWidget {
  const _OfflineStorage(this.store);
  final RecentNodes store;

  @override
  State<_OfflineStorage> createState() => _OfflineStorageState();
}

class _OfflineStorageState extends State<_OfflineStorage> {
  late Future<List<OfflineStorageInfo>> _records = _load();
  bool _busy = false;

  Future<List<OfflineStorageInfo>> _load() async => Future.wait(
    (await widget.store.load()).map(widget.store.inspectOfflineStorage),
  );

  Future<void> _clear(RecentNode node) async {
    final tr = context.tr;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => WorkDialog(
        title: tr('清除离线缓存？', 'Clear offline cache?'),
        content: Text(
          '${node.nodeId}\n${node.origin}\n\n${tr('将移除此节点在本机的会话快照和目录，保留登录信息和节点上的数据。下次同步时会重新缓存。', 'Remove local snapshots and the catalog for this node. Your login and data on the node will stay intact. Syncing can cache them again.')}',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(tr('取消', 'Cancel')),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context, true),
            child: Text(
              tr('清除', 'Clear'),
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
          ),
        ],
      ),
    );
    if (!mounted || confirmed != true) return;
    setState(() => _busy = true);
    try {
      await widget.store.clearOfflineStorage(node);
    } on Exception {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(tr('未能清除全部缓存。', 'Could not clear all cached files.')),
          ),
        );
      }
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
          _records = _load();
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final tr = context.tr;
    return Scaffold(
      appBar: AppBar(
        title: Text(tr('离线存储', 'Offline storage')),
        actions: [
          TextButton(
            onPressed: _busy ? null : () => setState(() => _records = _load()),
            child: Text(tr('刷新', 'Refresh')),
          ),
        ],
      ),
      body: SafeArea(
        child: Align(
          alignment: Alignment.topCenter,
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 720),
            child: FutureBuilder<List<OfflineStorageInfo>>(
              future: _records,
              builder: (context, snapshot) {
                if (_busy || snapshot.connectionState != ConnectionState.done) {
                  return const Center(child: CircularProgressIndicator());
                }
                if (snapshot.hasError) {
                  return Center(
                    child: Text(
                      tr(
                        '无法读取离线存储，请刷新重试。',
                        'Cannot read offline storage. Refresh to retry.',
                      ),
                    ),
                  );
                }
                final records = snapshot.requireData;
                if (records.isEmpty) {
                  return Center(child: Text(tr('暂无最近连接', 'No recent nodes')));
                }
                final total = records.fold<int>(
                  0,
                  (sum, item) => sum + item.bytes,
                );
                return ListView(
                  children: [
                    ListTile(
                      title: Text(tr('缓存总大小', 'Total cache size')),
                      trailing: Text(_size(total)),
                    ),
                    for (final info in records)
                      ExpansionTile(
                        key: PageStorageKey(info.node.key),
                        title: Text(info.node.nodeId),
                        subtitle: Text(
                          '${info.node.origin}\n${_size(info.bytes)} · ${tr('${info.snapshots.length} 个快照', '${info.snapshots.length} snapshots')}',
                        ),
                        children: [
                          ListTile(
                            title: Text(
                              tr('项目和会话目录', 'Project and session catalog'),
                            ),
                            trailing: Text(
                              info.catalogBytes == null
                                  ? tr('未缓存', 'Not cached')
                                  : _size(info.catalogBytes!),
                            ),
                          ),
                          for (final item in info.snapshots)
                            ListTile(
                              title: Text(
                                item.title ??
                                    tr('未列入目录的快照', 'Unlisted snapshot'),
                                maxLines: 2,
                                overflow: TextOverflow.ellipsis,
                              ),
                              trailing: Text(_size(item.bytes)),
                            ),
                          TextButton(
                            onPressed:
                                info.catalogBytes == null &&
                                    info.snapshots.isEmpty
                                ? null
                                : () => _clear(info.node),
                            child: Text(
                              tr('清除此节点的缓存', 'Clear cache for this node'),
                            ),
                          ),
                        ],
                      ),
                  ],
                );
              },
            ),
          ),
        ),
      ),
    );
  }
}
