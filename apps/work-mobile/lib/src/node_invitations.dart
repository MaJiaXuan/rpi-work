import 'dart:async';

// Match the Material controls used by the workspace.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';
import 'package:qr_flutter/qr_flutter.dart';

import 'node/work_node.dart';
import 'work_controls.dart';
import 'work_language.dart';
import 'work_notice.dart';

Future<void> showNodeInvitations(BuildContext context, WorkNode node) =>
    showWorkPanel<void>(
      context,
      title: '分享电脑',
      englishTitle: 'Share computer',
      avoidKeyboard: true,
      builder: (_) => _NodeInvitations(node: node),
    );

class _DurationInput {
  _DurationInput(this.amount, this.unit);
  String amount;
  int unit;

  int? get seconds => unit == 0 ? null : int.parse(amount) * unit;
}

class _NodeInvitations extends StatefulWidget {
  const _NodeInvitations({required this.node});
  final WorkNode node;

  @override
  State<_NodeInvitations> createState() => _NodeInvitationsState();
}

class _NodeInvitationsState extends State<_NodeInvitations> {
  final _form = GlobalKey<FormState>();
  final _invite = _DurationInput('1', 3600);
  final _access = _DurationInput('7', 86400);
  InvitationInventory? _inventory;
  InvitationLink? _link;
  Timer? _linkExpiry;
  NodeException? _error;
  bool _busy = true;
  bool _showQr = false;

  @override
  void initState() {
    super.initState();
    _run(_refresh);
  }

  @override
  void dispose() {
    _linkExpiry?.cancel();
    super.dispose();
  }

  Future<void> _refresh() async {
    final inventory = await widget.node.listInvitations();
    if (!mounted) return;
    setState(() {
      _inventory = inventory;
      if (inventory.accessExpiresAt != null) {
        if (_invite.unit == 0) _invite.unit = 3600;
        if (_access.unit == 0) _access.unit = 86400;
      }
      if (_link case final link?
          when !inventory.invitations.any((item) => item.id == link.id)) {
        _clearLink();
      }
    });
  }

  void _clearLink() {
    _linkExpiry?.cancel();
    _link = null;
    _showQr = false;
  }

  Future<void> _run(Future<void> Function() operation) async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await operation();
    } on NodeException catch (error) {
      if (mounted) setState(() => _error = error);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _create() async {
    if (!_form.currentState!.validate()) return;
    FocusScope.of(context).unfocus();
    await _run(() async {
      final link = await widget.node.createInvitation(
        inviteSeconds: _invite.seconds,
        accessSeconds: _access.seconds,
      );
      if (!mounted) return;
      setState(() {
        _clearLink();
        _link = link;
        if (link.inviteExpiresAt case final expires?) {
          _linkExpiry = Timer(expires.difference(DateTime.now()), () {
            if (mounted) setState(_clearLink);
          });
        }
      });
      await _refresh();
    });
  }

  Future<void> _revoke({required String id, String? deviceName}) async {
    final tr = context.tr;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialog) => WorkDialog(
        title: deviceName == null
            ? tr('撤销邀请？', 'Revoke invitation?')
            : tr('撤销设备访问？', 'Revoke device access?'),
        content: Text(
          deviceName == null
              ? tr('此链接和二维码将失效。', 'This link and QR code will stop working.')
              : tr(
                  '$deviceName 将失去工作空间访问权限。',
                  '$deviceName will lose access to the workspace.',
                ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(dialog),
            child: Text(tr('取消', 'Cancel')),
          ),
          TextButton(
            onPressed: () => Navigator.pop(dialog, true),
            child: Text(tr('撤销', 'Revoke')),
          ),
        ],
      ),
    );
    if (!mounted || confirmed != true || _busy) return;
    await _run(() async {
      if (deviceName == null) {
        try {
          await widget.node.revokeInvitation(id);
        } on NodeException catch (error) {
          if (error.outcomeUnknown && mounted && _link?.id == id) {
            setState(_clearLink);
          }
          rethrow;
        }
        if (mounted && _link?.id == id) setState(_clearLink);
      } else {
        await widget.node.revokeInvitedDevice(id);
      }
      if (mounted) await _refresh();
    });
  }

  String _expiry(DateTime? date) {
    if (date == null) return context.tr('永久', 'Permanent');
    final local = date.toLocal();
    final formats = MaterialLocalizations.of(context);
    final day = formats.formatCompactDate(local);
    final time = formats.formatTimeOfDay(TimeOfDay.fromDateTime(local));
    return '$day $time';
  }

  String _duration(int? seconds) {
    if (seconds == null) return context.tr('永久', 'Permanent');
    for (final (unit, zh, en) in [
      (86400, '天', 'd'),
      (3600, '小时', 'h'),
      (60, '分钟', 'min'),
      (1, '秒', 's'),
    ]) {
      if (seconds % unit == 0) {
        final amount = seconds ~/ unit;
        return context.tr('$amount $zh', '$amount $en');
      }
    }
    return '';
  }

  Widget _durationInput(String label, _DurationInput duration) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    spacing: 6,
    children: [
      Text(label, style: Theme.of(context).textTheme.titleSmall),
      Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: 12,
        children: [
          if (duration.unit != 0)
            Expanded(
              child: TextFormField(
                initialValue: duration.amount,
                keyboardType: TextInputType.number,
                inputFormatters: [
                  FilteringTextInputFormatter.digitsOnly,
                  LengthLimitingTextInputFormatter(8),
                ],
                enabled: !_busy,
                decoration: InputDecoration(
                  labelText: context.tr('时长', 'Duration'),
                ),
                onChanged: (value) => duration.amount = value,
                validator: (value) => (int.tryParse(value ?? '') ?? 0) > 0
                    ? null
                    : context.tr('请输入正整数。', 'Enter a positive whole number.'),
              ),
            ),
          Expanded(
            child: DropdownButtonFormField<int>(
              initialValue: duration.unit,
              decoration: InputDecoration(labelText: context.tr('单位', 'Unit')),
              items: [
                DropdownMenuItem(
                  value: 60,
                  child: Text(context.tr('分钟', 'Minutes')),
                ),
                DropdownMenuItem(
                  value: 3600,
                  child: Text(context.tr('小时', 'Hours')),
                ),
                DropdownMenuItem(
                  value: 86400,
                  child: Text(context.tr('天', 'Days')),
                ),
                if (_inventory?.accessExpiresAt == null)
                  DropdownMenuItem(
                    value: 0,
                    child: Text(context.tr('永久', 'Permanent')),
                  ),
              ],
              onChanged: _busy
                  ? null
                  : (unit) => setState(() => duration.unit = unit!),
            ),
          ),
        ],
      ),
    ],
  );

  Widget _linkActions(InvitationLink invitation) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    spacing: 8,
    children: [
      Text(
        context.tr(
          '邀请有效期至 ${_expiry(invitation.inviteExpiresAt)}',
          'Invitation expiry · ${_expiry(invitation.inviteExpiresAt)}',
        ),
      ),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          OutlinedButton.icon(
            icon: const Icon(LucideIcons300.copy),
            label: Text(context.tr('复制链接', 'Copy link')),
            onPressed: _busy
                ? null
                : () async {
                    await Clipboard.setData(
                      ClipboardData(text: invitation.link),
                    );
                    if (mounted) {
                      showWorkNotice(
                        context,
                        context.tr('已复制邀请链接。', 'Invitation link copied.'),
                      );
                    }
                  },
          ),
          OutlinedButton.icon(
            icon: const Icon(LucideIcons300.qrCode),
            label: Text(
              _showQr
                  ? context.tr('隐藏二维码', 'Hide QR code')
                  : context.tr('显示二维码', 'Show QR code'),
            ),
            onPressed: _busy ? null : () => setState(() => _showQr = !_showQr),
          ),
        ],
      ),
      if (_showQr)
        Center(
          child: QrImageView(
            data: invitation.link,
            size: 290,
            gapless: true,
            backgroundColor: Colors.white,
            semanticsLabel: context.tr('邀请二维码', 'Invitation QR code'),
            errorStateBuilder: (context, _) => Center(
              child: Text(
                context.tr(
                  '无法显示二维码，请复制链接。',
                  'QR code unavailable. Copy the invitation link.',
                ),
              ),
            ),
          ),
        ),
    ],
  );

  @override
  Widget build(BuildContext context) {
    final inventory = _inventory;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 10,
      children: [
        if (_busy) const LinearProgressIndicator(),
        if (_error case final error?)
          Semantics(
            liveRegion: true,
            child: Text(
              workNodeErrorLabel(context, error),
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
          ),
        if (inventory != null) ...[
          Text(
            context.tr(
              '受邀设备可以访问此电脑的工作空间。',
              'Invited devices can access this computer’s workspace.',
            ),
          ),
          if (inventory.accessExpiresAt case final expiry?)
            Text(
              context.tr(
                '你的授权有效期至 ${_expiry(expiry)}。邀请和受邀设备的权限最晚在此时结束。',
                'Your access expires ${_expiry(expiry)}. Invitation and device access end by this time.',
              ),
            ),
          Form(
            key: _form,
            child: Column(
              spacing: 10,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                _durationInput(
                  context.tr('邀请有效时长', 'Invitation lifetime'),
                  _invite,
                ),
                _durationInput(
                  context.tr('受邀设备访问时长', 'Recipient access duration'),
                  _access,
                ),
                FilledButton(
                  onPressed: _busy ? null : _create,
                  child: Text(context.tr('创建邀请', 'Create invitation')),
                ),
              ],
            ),
          ),
          if (_link case final link?) _linkActions(link),
          const Divider(),
          Text(
            context.tr('待接受的邀请', 'Pending invitations'),
            style: Theme.of(context).textTheme.titleSmall,
          ),
          if (inventory.invitations.isEmpty)
            Text(context.tr('暂无邀请', 'No pending invitations')),
          for (final invitation in inventory.invitations)
            ListTile(
              contentPadding: EdgeInsets.zero,
              title: Text(
                context.tr(
                  '邀请有效期 · ${_expiry(invitation.inviteExpiresAt)}',
                  'Invitation expiry · ${_expiry(invitation.inviteExpiresAt)}',
                ),
              ),
              subtitle: Text(
                context.tr(
                  '设备访问 · ${_duration(invitation.accessSeconds)}',
                  'Device access · ${_duration(invitation.accessSeconds)}',
                ),
              ),
              trailing: TextButton(
                onPressed: _busy ? null : () => _revoke(id: invitation.id),
                child: Text(context.tr('撤销', 'Revoke')),
              ),
            ),
          Text(
            context.tr('受邀设备', 'Invited devices'),
            style: Theme.of(context).textTheme.titleSmall,
          ),
          if (inventory.devices.isEmpty)
            Text(context.tr('暂无受邀设备', 'No invited devices')),
          for (final device in inventory.devices)
            ListTile(
              contentPadding: EdgeInsets.zero,
              title: Text(device.deviceName),
              subtitle: Text(_expiry(device.expiresAt)),
              trailing: TextButton(
                onPressed: _busy
                    ? null
                    : () =>
                          _revoke(id: device.id, deviceName: device.deviceName),
                child: Text(context.tr('撤销', 'Revoke')),
              ),
            ),
        ],
        TextButton.icon(
          onPressed: _busy ? null : () => _run(_refresh),
          icon: const Icon(LucideIcons300.refreshCw),
          label: Text(context.tr('刷新', 'Refresh')),
        ),
      ],
    );
  }
}
