part of 'workspace.dart';

enum _ProjectSource { existing, create }

Future<_ProjectSource?> _chooseProjectSource(BuildContext context) =>
    showWorkPanel<_ProjectSource>(
      context,
      title: '添加项目',
      englishTitle: 'Add project',
      builder: (context) => Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          WorkPanelAction(
            icon: LucideIcons300.folderOpen,
            label: context.tr('添加已有目录', 'Add existing folder'),
            description: context.tr(
              '浏览电脑上的项目目录',
              'Browse folders on the computer',
            ),
            onPressed: () => Navigator.pop(context, _ProjectSource.existing),
          ),
          WorkPanelAction(
            icon: LucideIcons300.folderPlus,
            label: context.tr('新建项目', 'New project'),
            description: context.tr(
              '选择电脑上的保存位置，再创建文件夹',
              'Choose where to create a folder on the computer',
            ),
            onPressed: () => Navigator.pop(context, _ProjectSource.create),
          ),
        ],
      ),
    );

// Use the node's path syntax, independent of the phone's operating system.
String? _parentFolder(String path) {
  if (path.startsWith('/')) {
    if (path == '/') return null;
    final index = path.lastIndexOf('/');
    return index == 0 ? '/' : path.substring(0, index);
  }
  // Windows canonical paths may include a verbatim drive or UNC prefix.
  final root = RegExp(
    r'^(?:\\\\\?\\)?[A-Za-z]:\\|^\\\\(?:\?\\UNC\\)?[^\\]+\\[^\\]+\\?',
  ).firstMatch(path);
  if (root == null || path.length <= root.end) return null;
  final index = path.lastIndexOf(r'\');
  return path.substring(0, index < root.end ? root.end : index);
}

String _projectDestination(String parent, String name) {
  final separator = parent.startsWith('/') ? '/' : r'\';
  return parent.endsWith(separator) ? '$parent$name' : '$parent$separator$name';
}

class _ProjectPicker extends StatefulWidget {
  const _ProjectPicker({
    required this.node,
    required this.initialPath,
    required this.creating,
    required this.current,
    required this.authorizationLost,
  });
  final WorkNode node;
  final String initialPath;
  final bool creating;
  final bool Function() current;
  final VoidCallback authorizationLost;

  @override
  State<_ProjectPicker> createState() => _ProjectPickerState();
}

class _ProjectPickerState extends State<_ProjectPicker> {
  final _path = TextEditingController();
  ProjectFolders? _listing;
  NodeException? _error;
  bool _loading = false;

  @override
  void initState() {
    super.initState();
    _browse(widget.initialPath);
  }

  @override
  void dispose() {
    _path.dispose();
    super.dispose();
  }

  Future<void> _browse(String path) async {
    if (_loading || !widget.current()) return;
    FocusManager.instance.primaryFocus?.unfocus();
    setState(() {
      _path.text = path;
      _loading = true;
      _error = null;
    });
    try {
      final listing = await widget.node.projectFolders(path);
      if (!mounted || !widget.current()) return;
      setState(() {
        _listing = listing;
        _path.text = listing.path;
        _loading = false;
      });
    } on NodeException catch (error) {
      if (!mounted || !widget.current()) return;
      if (error.authorizationLost) {
        Navigator.pop(context);
        widget.authorizationLost();
        return;
      }
      setState(() {
        _loading = false;
        _error = error;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final listing = _listing;
    final parent = listing == null ? null : _parentFolder(listing.path);
    final changed = _path.text != listing?.path;
    final ready = !_loading && _error == null && !changed && listing != null;
    return WorkDialog(
      title: widget.creating
          ? context.tr('选择保存位置', 'Choose parent folder')
          : context.tr('浏览电脑目录', 'Browse computer folders'),
      content: SizedBox(
        height: (MediaQuery.sizeOf(context).height * .52).clamp(240.0, 460.0),
        child: Column(
          children: [
            TextField(
              controller: _path,
              contextMenuBuilder: workEditableMenu,
              readOnly: _loading,
              autocorrect: false,
              enableSuggestions: false,
              textInputAction: TextInputAction.go,
              onChanged: (_) => setState(() => _error = null),
              onSubmitted: (value) => _browse(value),
              decoration: InputDecoration(
                labelText: context.tr('电脑上的目录路径', 'Folder path on computer'),
                suffixIcon: IconButton(
                  tooltip: context.tr('前往目录', 'Go to folder'),
                  onPressed: _loading ? null : () => _browse(_path.text),
                  icon: const Icon(LucideIcons300.arrowRight, size: 18),
                ),
              ),
            ),
            Row(
              children: [
                TextButton.icon(
                  onPressed: _loading || parent == null
                      ? null
                      : () => _browse(parent),
                  icon: const Icon(LucideIcons300.arrowUp, size: 16),
                  label: Text(context.tr('上一级', 'Up')),
                ),
                const Spacer(),
                TextButton(
                  onPressed: _loading ? null : () => _browse(''),
                  child: Text(context.tr('默认目录', 'Default folder')),
                ),
              ],
            ),
            const Divider(),
            Expanded(child: _contents(context, ready ? listing : null)),
            if (ready && widget.creating && listing.canCreate != true)
              Text(
                listing.canCreate == null
                    ? context.tr(
                        '请更新电脑端以选择新建项目的位置。',
                        'Update the computer app to choose a project location.',
                      )
                    : context.tr(
                        '电脑未允许在这里新建项目。请选择已授权的位置，或点「默认目录」。',
                        'Choose an allowed location or tap Default folder.',
                      ),
              ),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(context.tr('取消', 'Cancel')),
        ),
        FilledButton(
          onPressed: !ready || (widget.creating && listing.canCreate != true)
              ? null
              : () {
                  final path = listing.path;
                  final name = path
                      .split(path.startsWith('/') ? '/' : r'\')
                      .last;
                  Navigator.pop(context, (path: path, name: name));
                },
          child: Text(
            widget.creating
                ? context.tr('选择此位置', 'Choose location')
                : context.tr('使用此目录', 'Use this folder'),
          ),
        ),
      ],
    );
  }

  Widget _contents(BuildContext context, ProjectFolders? listing) {
    if (_loading) {
      return Center(child: Text(context.tr('正在读取电脑目录…', 'Reading folders…')));
    }
    if (_error case final error?) {
      return Center(
        child: SingleChildScrollView(
          child: Column(
            children: [
              Text(
                error.status == 413
                    ? context.tr(
                        '目录过大，请直接输入子目录路径。',
                        'Folder too large. Enter a subfolder path.',
                      )
                    : error.status == null
                    ? workNodeErrorLabel(context, error)
                    : context.tr(
                        '无法读取此目录，请检查路径和电脑上的访问权限。',
                        'Cannot read this folder. Check the path and permissions on the computer.',
                      ),
              ),
              TextButton(
                onPressed: () => _browse(_path.text),
                child: Text(context.tr('重试', 'Retry')),
              ),
            ],
          ),
        ),
      );
    }
    if (listing == null) {
      return Center(
        child: Text(
          context.tr('点击箭头前往输入的目录', 'Tap the arrow to open this path'),
        ),
      );
    }
    if (listing.folders.isEmpty) {
      return Center(child: Text(context.tr('没有子目录', 'No subfolders')));
    }
    return ListView.builder(
      key: ValueKey(listing.path),
      primary: false,
      itemCount: listing.folders.length,
      itemBuilder: (context, index) {
        final folder = listing.folders[index];
        return ListTile(
          contentPadding: EdgeInsets.zero,
          leading: const Icon(LucideIcons300.folder, size: 18),
          title: Text(folder.name),
          trailing: const Icon(LucideIcons300.chevronRight, size: 16),
          onTap: () => _browse(folder.path),
        );
      },
    );
  }
}
