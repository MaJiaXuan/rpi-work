part of 'work_node.dart';

typedef PendingInvitation = ({
  String id,
  DateTime? inviteExpiresAt,
  int? accessSeconds,
});
typedef InvitedDevice = ({String id, String deviceName, DateTime? expiresAt});
typedef InvitationInventory = ({
  DateTime? accessExpiresAt,
  List<PendingInvitation> invitations,
  List<InvitedDevice> devices,
});
typedef InvitationLink = ({String id, String link, DateTime? inviteExpiresAt});

DateTime? _invitationDate(Json data, String field) {
  if (!data.containsKey(field)) throw const FormatException();
  final seconds = data[field];
  if (seconds == null) return null;
  if (seconds is! int || seconds <= 0 || seconds > 8640000000000) {
    throw const FormatException();
  }
  return DateTime.fromMillisecondsSinceEpoch(seconds * 1000, isUtc: true);
}

String _invitationId(Object? value) {
  final id = _string(value);
  if (!_validRealtimeId(id) ||
      id == '.' ||
      id == '..' ||
      id.contains('/') ||
      id.contains('\\')) {
    throw const FormatException();
  }
  return id;
}

extension WorkNodeInvitations on WorkNode {
  bool get canManageInvitations =>
      !_closed && !needsAuthorization && usesAppTls && _device != null;

  void _requireInvitationDevice() {
    if (!canManageInvitations) {
      throw const NodeException(
        'Connect to the computer with a paired device.',
      );
    }
  }

  Future<InvitationInventory> listInvitations() {
    _requireInvitationDevice();
    return _request(
      'GET',
      ['auth', 'invitations'],
      markForbiddenAsAuthorizationLost: false,
      decode: (value) {
        final data = _object(value);
        return (
          accessExpiresAt: _invitationDate(data, 'accessExpiresAt'),
          invitations: _array(data['invitations'], (value) {
            final item = _object(value);
            final seconds = item['accessSeconds'];
            if (!item.containsKey('accessSeconds') ||
                (seconds != null && (seconds is! int || seconds <= 0))) {
              throw const FormatException();
            }
            return (
              id: _invitationId(item['id']),
              inviteExpiresAt: _invitationDate(item, 'inviteExpiresAt'),
              accessSeconds: seconds as int?,
            );
          }),
          devices: _array(data['devices'], (value) {
            final item = _object(value);
            return (
              id: _invitationId(item['id']),
              deviceName: _string(item['deviceName']),
              expiresAt: _invitationDate(item, 'expiresAt'),
            );
          }),
        );
      },
    );
  }

  Future<InvitationLink> createInvitation({
    required int? inviteSeconds,
    required int? accessSeconds,
  }) {
    _requireInvitationDevice();
    if ((inviteSeconds != null && inviteSeconds <= 0) ||
        (accessSeconds != null && accessSeconds <= 0)) {
      throw const NodeException(
        'Invitation and access durations must be positive.',
      );
    }
    return _request(
      'POST',
      ['auth', 'invitations'],
      mutation: true,
      markForbiddenAsAuthorizationLost: false,
      body: {'inviteSeconds': inviteSeconds, 'accessSeconds': accessSeconds},
      decode: (value) {
        final data = _object(value);
        final link = _string(data['link']);
        final code = PairingCode.parse(link);
        final expiresAt = _invitationDate(data, 'inviteExpiresAt');
        if (!code.isInvitation ||
            code.nodeId != nodeId ||
            code._certSha256 != _certificatePin ||
            code.expiresAt != expiresAt) {
          throw const FormatException();
        }
        return (
          id: _invitationId(data['id']),
          link: link,
          inviteExpiresAt: expiresAt,
        );
      },
    );
  }

  Future<void> revokeInvitation(String id) =>
      _revokeInvitationAccess('invitations', id);

  Future<void> revokeInvitedDevice(String id) =>
      _revokeInvitationAccess('invited-devices', id);

  Future<void> _revokeInvitationAccess(String collection, String id) async {
    _requireInvitationDevice();
    try {
      await _request(
        'DELETE',
        ['auth', collection, _invitationId(id)],
        mutation: true,
        markForbiddenAsAuthorizationLost: false,
        decode: (_) {},
      );
    } on NodeException catch (error) {
      if (error.status != 404) rethrow;
    }
  }
}
