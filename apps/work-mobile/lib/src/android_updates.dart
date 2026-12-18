import 'dart:async';

// Keep the same Material controls and theme as the workspace.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'work_changelog.dart';
import 'work_controls.dart';
import 'work_language.dart';

enum _UpdatePhase {
  idle,
  checking,
  current,
  unpublished,
  available,
  downloading,
  ready,
  installing,
}

class AndroidUpdates extends ChangeNotifier with WidgetsBindingObserver {
  AndroidUpdates({this.onAutomaticallyPrepared});

  static const _channel = MethodChannel('rpi_work/android_updates');
  static const _interval = Duration(hours: 6);
  static int _nextRequest = 0;
  int? _request;
  String _stage = 'preparing';
  int _received = 0;
  int _total = 0;
  final VoidCallback? onAutomaticallyPrepared;
  Timer? _timer;
  DateTime? _lastCheck;
  bool _disposed = false;
  bool _initializing = false;
  bool _saving = false;
  bool? _supported;
  bool _automatic = false;
  final Map<String, String> _sources = {};
  static const _sourceLabels = {
    'metadata': ('版本元数据', 'Release metadata'),
    'releases': ('发布目录', 'Release directory'),
    'cdn': ('国内镜像根地址', 'Domestic mirror base'),
    'accelerator': ('GitHub 加速地址', 'GitHub accelerator'),
  };
  String? _installed;
  String? _version;
  String? _releaseNotes;
  (String, String)? _feedback;
  _UpdatePhase _phase = _UpdatePhase.idle;

  bool get _busy =>
      _initializing ||
      _saving ||
      switch (_phase) {
        _UpdatePhase.checking ||
        _UpdatePhase.downloading ||
        _UpdatePhase.installing => true,
        _ => false,
      };

  void start() {
    WidgetsBinding.instance.addObserver(this);
    _timer = Timer.periodic(_interval, (_) => unawaited(_automaticCheck()));
    unawaited(_initialize());
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) unawaited(_automaticCheck());
  }

  @override
  void dispose() {
    _disposed = true;
    _stopProgress();
    _timer?.cancel();
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  void _refresh() {
    if (!_disposed) notifyListeners();
  }

  Future<void> _initialize() async {
    if (_busy || _disposed || _supported != null) return;
    _initializing = true;
    _feedback = null;
    _refresh();
    try {
      final settings = await _channel.invokeMapMethod<String, Object?>(
        'settings',
      );
      _supported = settings?['supported'] == true;
      _installed = settings?['version'] as String?;
      _automatic = settings?['automatic'] == true;
      final sources = settings?['sources'];
      if (sources is Map) {
        for (final key in _sourceLabels.keys) {
          final value = sources[key];
          if (value is String) _sources[key] = value;
        }
      }
    } on PlatformException catch (error) {
      _feedback = _updateFeedback(error, (
        '无法读取更新设置，请重试。',
        'Could not read update settings. Try again.',
      ));
    } on MissingPluginException {
      _supported = false;
    } finally {
      _initializing = false;
      _refresh();
    }
    await _automaticCheck();
  }

  Future<void> _setAutomatic(bool enabled) async {
    if (_busy || _disposed) return;
    _saving = true;
    _feedback = null;
    _refresh();
    try {
      await _channel.invokeMethod<void>('setAutomatic', enabled);
      _automatic = enabled;
    } on PlatformException catch (error) {
      _feedback = _updateFeedback(error, (
        '保存设置失败，请重试。',
        'Could not save the settings. Try again.',
      ));
    } finally {
      _saving = false;
      _refresh();
    }
    if (_automatic && enabled) {
      _lastCheck = null;
      await _automaticCheck();
    }
  }

  Future<void> _automaticCheck() async {
    final lifecycle = WidgetsBinding.instance.lifecycleState;
    if (_disposed ||
        _supported != true ||
        !_automatic ||
        _busy ||
        (lifecycle != null && lifecycle != AppLifecycleState.resumed)) {
      return;
    }
    final previous = _lastCheck;
    if (previous != null && DateTime.now().difference(previous) < _interval) {
      return;
    }
    await _check(automatic: true);
  }

  Future<void> _check({bool automatic = false}) async {
    if (_busy || _disposed || _supported != true) return;
    final previous = _phase;
    _phase = _UpdatePhase.checking;
    _feedback = null;
    _lastCheck = DateTime.now();
    _refresh();
    try {
      final update = await _channel.invokeMapMethod<String, Object?>('check');
      final phase = switch (update?['status']) {
        'available' when update?['ready'] == true => _UpdatePhase.ready,
        'available' => _UpdatePhase.available,
        'unpublished' => _UpdatePhase.unpublished,
        'current' => _UpdatePhase.current,
        _ => throw PlatformException(code: 'update', message: '无法识别更新状态。'),
      };
      _phase = phase;
      _version = update?['version'] as String?;
      _releaseNotes = update?['notes'] as String?;
    } on PlatformException catch (error) {
      _phase = previous;
      _feedback = _updateFeedback(error, (
        '检查更新失败，请重试。',
        'Could not check for updates. Try again.',
      ));
    } finally {
      _refresh();
    }
    if (automatic && _feedback == null && _phase == _UpdatePhase.available) {
      await _download();
      if (!_disposed && _phase == _UpdatePhase.ready) {
        onAutomaticallyPrepared?.call();
      }
    }
  }

  void _stopProgress() {
    if (_request == null) return;
    _request = null;
    _channel.setMethodCallHandler(null);
  }

  Future<void> _onProgress(MethodCall call) async {
    if (_disposed ||
        _phase != _UpdatePhase.downloading ||
        call.method != 'downloadProgress') {
      return;
    }
    if (call.arguments case {
      'request': final int request,
      'stage': final String stage,
      'received': final int received,
      'total': final int total,
    }) {
      if (request != _request ||
          total <= 0 ||
          received < 0 ||
          received > total ||
          !const {
            'preparing',
            'retrying',
            'downloading',
            'verifying',
          }.contains(stage)) {
        return;
      }
      _stage = stage;
      _received = received;
      _total = total;
      _refresh();
    }
  }

  double? get _fraction =>
      _phase == _UpdatePhase.downloading &&
          _stage == 'downloading' &&
          _total > 0
      ? _received / _total
      : null;

  String _downloadLabel(BuildContext context) {
    if (_stage == 'verifying') {
      return context.tr('正在校验安装包…', 'Verifying update…');
    }
    if (_stage == 'retrying') {
      return context.tr('正在尝试其他下载地址…', 'Trying another download source…');
    }
    final fraction = _fraction;
    if (fraction == null) {
      return context.tr(
        '正在准备下载 $_version…',
        'Preparing to download $_version…',
      );
    }
    final percent = _received * 100 ~/ _total;
    String size(int bytes) => (bytes / 1000000).toStringAsFixed(1);
    final amount = '${size(_received)} / ${size(_total)} MB';
    return context.tr(
      '正在下载 $_version · $percent%\n$amount',
      'Downloading $_version · $percent%\n$amount',
    );
  }

  Future<void> _download() async {
    if (_busy || _disposed || _phase != _UpdatePhase.available) return;
    _phase = _UpdatePhase.downloading;
    _stage = 'preparing';
    _received = _total = 0;
    _request = ++_nextRequest;
    _channel.setMethodCallHandler(_onProgress);
    _feedback = null;
    _refresh();
    try {
      await _channel.invokeMethod<void>('download', _request);
      _phase = _UpdatePhase.ready;
    } on PlatformException catch (error) {
      _phase = _UpdatePhase.available;
      _feedback = _updateFeedback(error, (
        '下载更新失败，请重试。',
        'Could not download the update. Try again.',
      ));
    } finally {
      _stopProgress();
      _refresh();
    }
  }

  Future<void> _install() async {
    if (_busy || _disposed || _phase != _UpdatePhase.ready) return;
    _phase = _UpdatePhase.installing;
    _feedback = null;
    _refresh();
    try {
      final result = await _channel.invokeMethod<String>('install');
      _feedback = result == 'permission'
          ? (
              '在系统设置中允许 WorkrPi 安装应用，返回后再点「安装更新」。',
              'In system settings, allow WorkrPi to install apps. Then return and tap Install update again.',
            )
          : null;
    } on PlatformException catch (error) {
      _feedback = _updateFeedback(error, (
        '无法打开 Android 安装程序，请重试。',
        'Could not open the Android installer. Try again.',
      ));
    } finally {
      _phase = _UpdatePhase.ready;
      _refresh();
    }
  }

  Future<void> _editSources(BuildContext context) async {
    final draft = Map<String, String>.of(_sources);
    final values = await showDialog<Map<String, String>>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(context.tr('更新地址', 'Update URLs')),
        content: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              for (final entry in _sourceLabels.entries)
                TextFormField(
                  initialValue: draft[entry.key],
                  keyboardType: TextInputType.url,
                  autocorrect: false,
                  decoration: InputDecoration(
                    labelText: context.tr(entry.value.$1, entry.value.$2),
                    hintText: context.tr(
                      '留空使用默认地址',
                      'Leave blank for the default',
                    ),
                  ),
                  onChanged: (value) => draft[entry.key] = value,
                ),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(context.tr('取消', 'Cancel')),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context, {
              for (final key in _sourceLabels.keys)
                key: draft[key]?.trim() ?? '',
            }),
            child: Text(context.tr('保存', 'Save')),
          ),
        ],
      ),
    );
    if (values == null || _busy || _disposed) return;
    _saving = true;
    _feedback = null;
    _refresh();
    try {
      await _channel.invokeMethod<void>('setSources', values);
      _sources.addAll(values);
      _phase = _UpdatePhase.idle;
      _lastCheck = null;
      _version = null;
      _releaseNotes = null;
    } on PlatformException catch (error) {
      _feedback = _updateFeedback(error, (
        '无法保存更新地址。',
        'Could not save update URLs.',
      ));
    } finally {
      _saving = false;
      _refresh();
    }
  }

  Future<void> showPanel(BuildContext context) {
    if (_supported == null) unawaited(_initialize());
    return showWorkPanel<void>(
      context,
      title: '应用更新',
      englishTitle: 'App updates',
      builder: (context) => ListenableBuilder(
        listenable: this,
        builder: (context, _) => _panel(context),
      ),
    );
  }

  Widget _panel(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      if (_installed case final version? when version.isNotEmpty)
        Padding(
          padding: const EdgeInsets.all(10),
          child: Text(context.tr('当前版本 $version', 'Current version $version')),
        ),
      ListTile(
        leading: const Icon(Icons.history),
        title: Text(context.tr('更新日志', 'Changelog')),
        trailing: const Icon(Icons.chevron_right),
        onTap: () => showWorkChangelog(context),
      ),
      if (_supported == true)
        SwitchListTile(
          title: Text(context.tr('自动更新', 'Automatic updates')),
          subtitle: Text(
            context.tr(
              '自动检查并下载正式版本，安装时由你确认。',
              'Automatically check for and download official releases. You confirm installation.',
            ),
          ),
          value: _automatic,
          onChanged: _busy ? null : _setAutomatic,
        ),
      if (_supported == true)
        ListTile(
          title: Text(context.tr('更新地址', 'Update URLs')),
          trailing: const Icon(Icons.chevron_right),
          onTap: _busy ? null : () => _editSources(context),
        ),
      if (_busy) LinearProgressIndicator(value: _fraction),
      Padding(
        padding: const EdgeInsets.all(10),
        child: Semantics(
          liveRegion: _fraction == null,
          child: Text(switch (_supported) {
            null => context.tr('正在读取更新设置…', 'Loading update settings…'),
            false => context.tr(
              '此设备无法使用 Android ARM64 在线更新。',
              'Online updates for Android ARM64 are unavailable on this device.',
            ),
            true => switch (_phase) {
              _UpdatePhase.idle => context.tr(
                '尚未检查更新。',
                'Updates haven’t been checked yet.',
              ),
              _UpdatePhase.checking => context.tr(
                '正在检查 GitHub 正式版本…',
                'Checking official GitHub releases…',
              ),
              _UpdatePhase.current => context.tr(
                '当前已是最新版本。',
                'You’re on the latest version.',
              ),
              _UpdatePhase.unpublished => context.tr(
                '最新发布尚未提供正式 Android 更新包。',
                'The latest release has no official Android update package yet.',
              ),
              _UpdatePhase.available => context.tr(
                '发现新版本 $_version。',
                'Version $_version is available.',
              ),
              _UpdatePhase.downloading => _downloadLabel(context),
              _UpdatePhase.ready => context.tr(
                '$_version 已校验，可以安装。安装会重启应用。',
                '$_version is verified and ready to install. Installation restarts the app.',
              ),
              _UpdatePhase.installing => context.tr(
                '正在打开 Android 安装程序…',
                'Opening the Android installer…',
              ),
            },
          }),
        ),
      ),
      if ((_version, _releaseNotes) case (final version?, final notes?)
          when notes.isNotEmpty &&
              (_phase == _UpdatePhase.available ||
                  _phase == _UpdatePhase.ready))
        Align(
          alignment: AlignmentDirectional.centerStart,
          child: TextButton(
            onPressed: () =>
                showWorkChangelog(context, version: version, notes: notes),
            child: Text(context.tr('查看新版说明', 'What’s new')),
          ),
        ),
      if (_feedback case (final chinese, final english))
        Padding(
          padding: const EdgeInsets.fromLTRB(10, 0, 10, 10),
          child: Semantics(
            liveRegion: true,
            child: Text(context.tr(chinese, english)),
          ),
        ),
      if (_supported != false)
        OverflowBar(
          alignment: MainAxisAlignment.end,
          overflowAlignment: OverflowBarAlignment.end,
          spacing: 8,
          children: [
            OutlinedButton(
              onPressed: _busy
                  ? null
                  : (_supported == null ? _initialize : _check),
              child: Text(
                _supported == null
                    ? context.tr('重试', 'Retry')
                    : context.tr('检查更新', 'Check for updates'),
              ),
            ),
            if (_phase == _UpdatePhase.available)
              FilledButton(
                onPressed: _busy ? null : _download,
                child: Text(context.tr('下载更新', 'Download update')),
              ),
            if (_phase == _UpdatePhase.ready)
              FilledButton(
                onPressed: _busy ? null : _install,
                child: Text(context.tr('安装更新', 'Install update')),
              ),
          ],
        ),
    ],
  );
}

(String, String) _updateFeedback(
  PlatformException error,
  (String, String) fallback,
) {
  final message = error.message;
  if (message == null) return fallback;
  // The Android updater currently reports its own errors as Chinese text.
  final english = switch (message) {
    '无法识别更新状态。' => 'Unrecognized update status.',
    '无效的自动更新设置。' => 'Invalid automatic update setting.',
    '请先检查更新。' => 'Check for updates first.',
    '请先下载更新。' => 'Download the update first.',
    '已有更新操作正在进行。' => 'An update operation is already in progress.',
    '更新失败，请检查网络或设备存储后重试。' =>
      'Update failed. Check your connection or device storage and try again.',
    '正式更新包仅支持 ARM64 设备。' =>
      'Official update packages support ARM64 devices only.',
    '无法识别 GitHub 上的正式版本。' => 'Could not identify the official GitHub release.',
    '发布文件缺少有效的 SHA-256 校验值。' =>
      'The release file has no valid SHA-256 checksum.',
    '更新包的大小或 SHA-256 校验失败。' => 'The update failed its size or SHA-256 check.',
    '无法读取更新包，需重新下载。' => 'Could not read the update package. Download it again.',
    '更新包与当前应用不匹配，或版本号偏低。' =>
      'The update package does not match this app or its version is too old.',
    '更新包签名与当前安装不一致。请使用同一签名的正式版本。' => 'The update signature does not match the installed app. Use an official release with the same signature.',
    '请返回 WorkrPi 后重试安装。' => 'Return to WorkrPi and try installing again.',
    '下载超出发布文件大小。' => 'The download exceeded the published file size.',
    '更新来源配置无效。' => 'The configured update source is invalid.',
    '已拒绝非官方更新地址。' => 'An unofficial update address was rejected.',
    _ => message,
  };
  return (message, english);
}
