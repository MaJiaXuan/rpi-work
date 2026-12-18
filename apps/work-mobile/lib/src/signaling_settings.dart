// Use the same Material controls as Settings.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';

import 'node/relay_access.dart';
import 'work_controls.dart';
import 'work_language.dart';
import 'work_notice.dart';

Future<void> showSignalingSettings(BuildContext context) => showWorkPanel<void>(
  context,
  title: '信令服务器',
  englishTitle: 'Signaling server',
  avoidKeyboard: true,
  builder: (_) => const _SignalingSettings(),
);

class _SignalingSettings extends StatefulWidget {
  const _SignalingSettings();

  @override
  State<_SignalingSettings> createState() => _SignalingSettingsState();
}

class _SignalingSettingsState extends State<_SignalingSettings> {
  static const _store = SignalingServerStore();
  final _form = GlobalKey<FormState>();
  final _endpoint = TextEditingController();
  final _key = TextEditingController();
  bool _busy = true;
  bool _loadFailed = false;
  bool _saveFailed = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    try {
      final server = await _store.load();
      if (!mounted) return;
      _endpoint.text = server?.endpoint.toString() ?? '';
      _key.text = server?.accessKey ?? '';
    } on Object {
      if (mounted) _loadFailed = true;
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  void dispose() {
    _endpoint.dispose();
    _key.dispose();
    super.dispose();
  }

  Future<void> _save({bool useNode = false}) async {
    if (!useNode && !_form.currentState!.validate()) return;
    final server = useNode
        ? null
        : SignalingServer.parse(_endpoint.text, _key.text);
    setState(() {
      _busy = true;
      _saveFailed = false;
    });
    try {
      await _store.save(server);
      if (!mounted) return;
      showWorkNotice(
        context,
        context.tr(
          '信令设置将在新连接时生效。',
          'Signaling settings apply to new connections.',
        ),
      );
      Navigator.of(context).pop();
    } on Object {
      if (mounted) setState(() => _saveFailed = true);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final tr = context.tr;
    final canEdit = !_busy && !_loadFailed;
    return Form(
      key: _form,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 12,
        children: [
          Text(
            tr(
              '所有新建的配对桥连接都会使用此服务器。电脑必须在同一服务器上提供配对桥。',
              'New pairing bridge connections use this server. Your computer must register with the same bridge.',
            ),
          ),
          if (_busy) const LinearProgressIndicator(),
          TextFormField(
            controller: _endpoint,
            enabled: canEdit,
            keyboardType: TextInputType.url,
            autocorrect: false,
            decoration: InputDecoration(
              labelText: tr('域名或 WSS 地址', 'Domain or WSS address'),
              hintText: 'bridge.example.com',
            ),
            validator: (value) =>
                SignalingServer.parseEndpoint(value ?? '') != null
                ? null
                : tr(
                    '请输入有效域名或 WSS 地址。',
                    'Enter a valid domain or WSS address.',
                  ),
          ),
          TextFormField(
            controller: _key,
            enabled: canEdit,
            obscureText: true,
            enableSuggestions: false,
            autocorrect: false,
            decoration: InputDecoration(
              labelText: tr('接入密钥（可选）', 'Access key (optional)'),
            ),
            validator: (value) => SignalingServer.isAccessKeyValid(value ?? '')
                ? null
                : tr(
                    '密钥须为 64 位小写十六进制字符。',
                    'Enter a 64-character lowercase hexadecimal key.',
                  ),
          ),
          if (_loadFailed || _saveFailed)
            Semantics(
              liveRegion: true,
              child: Text(
                _saveFailed
                    ? tr(
                        '无法保存信令设置，请重试。',
                        'Could not save signaling settings. Try again.',
                      )
                    : tr('无法读取已保存的设置。', 'Could not load saved settings.'),
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          Wrap(
            alignment: WrapAlignment.end,
            spacing: 8,
            runSpacing: 8,
            children: [
              TextButton(
                onPressed: _busy ? null : () => _save(useNode: true),
                child: Text(tr('使用节点提供的地址', 'Use address from node')),
              ),
              FilledButton(
                onPressed: canEdit ? () => _save() : null,
                child: Text(tr('保存', 'Save')),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
