import 'dart:async';
import 'dart:convert';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:image_picker/image_picker.dart';
import 'package:mobile_scanner/mobile_scanner.dart';
import 'package:work_mobile/main.dart';
import 'package:work_mobile/src/connect.dart';
import 'package:work_mobile/src/node/nearby_nodes.dart';
import 'package:work_mobile/src/node/work_node.dart';
import 'package:work_mobile/src/work_controls.dart';

const _origin = 'https://studio-node.example:13031';
const _expired = '授权码已过期，请在电脑上生成新二维码。';
const _scanner = MethodChannel('dev.steenbakker.mobile_scanner/scanner/method');

String _code(int seconds) => jsonEncode({
  'v': 2,
  'type': 'rpi-work-node-auth',
  'address': _origin,
  'ticket': 'ab' * 32,
  'expiresAt': DateTime.now().millisecondsSinceEpoch ~/ 1000 + seconds,
  'nodeId': 'studio-01',
  'certSha256': '12' * 32,
});

class _Pairing {
  _Pairing(this.tester);

  final WidgetTester tester;
  var connects = 0;
  Completer<void>? request;
  PairingCode? submitted;
  XFile? image;

  Future<void> open() async {
    await tester.pumpWidget(
      WorkMobileApp(
        home: ConnectScreen(
          pickImage: () async => image,
          connect: (code, isCurrent) async {
            expect(isCurrent(), isTrue);
            connects++;
            submitted = code;
            await request?.future;
          },
        ),
      ),
    );
    await tester.pumpAndSettle();
  }

  void mock(
    MethodChannel channel,
    Future<Object?> Function(MethodCall) handle,
  ) {
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, handle);
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
  }

  Future<void> select(List<String>? barcodes) async {
    image = XFile.fromData(Uint8List.fromList([0]), name: 'photo.png');
    MethodCall? analyzed;
    mock(_scanner, (call) async {
      if (call.method != 'analyzeImage') return null;
      analyzed = call;
      return barcodes == null
          ? null
          : {
              'data': [
                for (final raw in barcodes) {'rawValue': raw},
              ],
            };
    });
    await tester.tap(find.text('从相册选取'));
    await tester.pumpAndSettle();
    expect(analyzed?.arguments['formats'], [256]);
  }

  Future<void> confirm() async {
    await tester.tap(find.text('授权并打开'));
    await tester.pump();
  }
}

String _invitation() {
  final data = jsonDecode(_code(90)) as Map<String, dynamic>;
  data.addAll({
    'v': 1,
    'type': 'workrpi-invitation',
    'expiresAt': null,
    'bridge': {'url': 'wss://bridge.example/session', 'channel': 'ab' * 32},
  });
  final encoded = base64Url
      .encode(utf8.encode(jsonEncode(data)))
      .replaceAll('=', '');
  return '${PairingCode.invitationPrefix}$encoded';
}

void main() {
  testWidgets('a pasted invitation requires confirmation', (tester) async {
    final flow = _Pairing(tester);
    await flow.open();
    await tester.tap(find.text('粘贴邀请链接'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), _invitation());
    await tester.tap(find.text('核对邀请'));
    await tester.pumpAndSettle();
    expect(find.text(_origin), findsOneWidget);
    expect(flow.connects, 0);
    await tester.tap(find.text('接受邀请'));
    await tester.pumpAndSettle();
    expect(flow.connects, 1);
    expect(flow.submitted?.isInvitation, isTrue);
  });

  testWidgets('initial and warm links open invitation confirmation', (
    tester,
  ) async {
    final links = StreamController<String>();
    addTearDown(links.close);
    links.add(_invitation());
    await tester.pumpWidget(
      WorkMobileApp(
        home: WorkHome(invitationLinks: links.stream, discover: () async => []),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('接受邀请'), findsOneWidget);
    tester.state<NavigatorState>(find.byType(Navigator).first).pop();
    await tester.pumpAndSettle();
    links.add(_invitation());
    await tester.pumpAndSettle();
    expect(find.text('接受邀请'), findsOneWidget);
  });

  testWidgets('v5 needs one explicit confirmation for persistent access', (
    tester,
  ) async {
    final flow = _Pairing(tester);
    await flow.open();
    final remote = jsonDecode(_code(90)) as Map<String, dynamic>;
    remote.addAll({
      'v': 5,
      'allowRelay': true,
      'bridge': {'url': 'wss://bridge.example/session', 'channel': 'ab' * 32},
    });
    await flow.select([jsonEncode(remote)]);
    expect(find.textContaining('自动续登'), findsOneWidget);
    expect(flow.connects, 0);
    await tester.tap(find.text('确认绑定并登录'));
    await tester.pump();
    expect(flow.connects, 1);
    expect(flow.submitted?.longTerm, isTrue);
  });

  testWidgets('a remote grant shows the scope before redeeming', (
    tester,
  ) async {
    final flow = _Pairing(tester);
    await flow.open();
    final remote = jsonDecode(_code(90)) as Map<String, dynamic>;
    remote['v'] = 4;
    remote['allowRelay'] = true;
    await flow.select([jsonEncode(remote)]);
    final parsed = PairingCode.parse(jsonEncode(remote));
    expect(
      find.textContaining(parsed.bindsDevice ? '30 天' : '仅 Android'),
      findsOneWidget,
    );
    expect(flow.connects, 0);
  });

  testWidgets(
    'nearby login can switch to QR authorization for the selected node',
    (tester) async {
      final node = NearbyNode(
        Uri.parse('http://192.0.2.20:13031'),
        'studio-01',
        deviceName: 'Studio Mac',
      );
      final pairing = _Pairing(tester);
      var scans = 0;
      await tester.pumpWidget(
        WorkMobileApp(
          home: ConnectScreen(
            pickImage: () async => pairing.image,
            connect: (code, isCurrent) async {
              expect(isCurrent(), isTrue);
              pairing.submitted = code;
            },
            login: (_, _, _, _, _, {expectedNodeId, certificatePin}) async =>
                fail('Unexpected credential login.'),
            discover: () async {
              scans++;
              return [node];
            },
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(scans, 1);
      expect(find.text(node.origin.authority), findsOneWidget);
      expect(find.byTooltip('节点未连接'), findsOneWidget);
      await tester.tap(find.text('Studio Mac'));
      await tester.pumpAndSettle();
      expect(find.text('登录 Studio Mac'), findsOneWidget);
      expect(find.widgetWithText(TextFormField, '共享密码'), findsOneWidget);
      await tester.tap(find.text('改用扫码授权'));
      await tester.pumpAndSettle();
      final wrong = _code(60).replaceFirst('studio-01', 'other-node');
      await pairing.select([wrong]);
      expect(find.text('此二维码属于其他节点，请扫描所选节点的授权码。'), findsOneWidget);
      expect(pairing.submitted, isNull);
      await pairing.select([_code(60)]);
      await pairing.confirm();
      expect(pairing.submitted?.nodeId, node.nodeId);
      expect(pairing.submitted?.origin.scheme, 'https');
    },
  );

  test('manual login completes IP addresses without changing explicit HTTPS endpoints', () {
    for (final (input, expected) in [
      (' 192.0.2.20 ', 'https://192.0.2.20:13033'),
      ('192.0.2.20:14000', 'https://192.0.2.20:14000'),
      ('[2001:db8::2]', 'https://[2001:db8::2]:13033'),
      ('2001:db8::2', 'https://[2001:db8::2]:13033'),
      ('[2001:db8::2]:15000', 'https://[2001:db8::2]:15000'),
      ('node.example.org', 'https://node.example.org'),
      ('https://192.0.2.20', 'https://192.0.2.20'),
      ('https://work.example.org:12345/', 'https://work.example.org:12345'),
    ]) {
      expect(WorkNode.loginOrigin(input).toString(), expected);
    }
    for (final input in [
      'http://192.0.2.20',
      '127.0.0.1',
      '::1',
      '192.0.2.500',
      'node:0',
      'user@work.example',
      'work.example/other',
      'work.example?test',
    ]) {
      expect(
        () => WorkNode.loginOrigin(input),
        throwsFormatException,
        reason: input,
      );
    }
  });

  testWidgets(
    'manual IP sign-in offers two fields, completes HTTPS on blur and skips 2FA without a challenge',
    (t) async {
      final attempts = <String>[];
      await t.pumpWidget(
        WorkMobileApp(
          home: ConnectScreen(
            connect: (_, _) async => fail('Unexpected QR login'),
            login:
                (
                  address,
                  user,
                  secret,
                  code,
                  current, {
                  expectedNodeId,
                  certificatePin,
                }) async {
                  expect(user, WorkNode.sharedUsername);
                  expect(code, isNull);
                  expect(current(), isTrue);
                  attempts.add(address);
                },
          ),
        ),
      );
      await t.tap(find.text('密码登录'));
      await t.pumpAndSettle();
      expect(find.byType(TextFormField), findsNWidgets(2));
      final address = find.widgetWithText(TextFormField, '节点地址');
      final secret = find.widgetWithText(TextFormField, '共享密码');
      await t.enterText(address, 'http://192.0.2.20');
      await t.enterText(secret, 'example');
      await t.tap(find.text('登录并打开'));
      await t.pumpAndSettle();
      expect(attempts, isEmpty);
      expect(find.text('请输入有效的 IP 或 HTTPS 地址。'), findsOneWidget);
      await t.enterText(address, '192.0.2.20');
      await t.showKeyboard(secret);
      await t.pumpAndSettle();
      expect(find.text('https://192.0.2.20:13033'), findsOneWidget);
      await t.testTextInput.receiveAction(TextInputAction.done);
      await t.pumpAndSettle();
      expect(attempts, ['https://192.0.2.20:13033']);
      expect(find.text('两步验证'), findsNothing);
    },
  );

  for (final size in [const Size(390, 844), const Size(1280, 800)]) {
    testWidgets('only a node challenge reveals the code field at $size', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = size;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final received = <String?>[];
      await tester.pumpWidget(
        WorkMobileApp(
          home: ConnectScreen(
            connect: (_, _) async => fail('Unexpected QR login.'),
            login:
                (
                  address,
                  _,
                  _,
                  code,
                  _, {
                  expectedNodeId,
                  certificatePin,
                }) async {
                  received.add(code);
                  if (address == _origin) {
                    throw const NodeException(
                      'Enter a fresh code from your authenticator.',
                      status: 428,
                    );
                  }
                },
          ),
        ),
      );
      await tester.tap(find.text('密码登录'));
      await tester.pumpAndSettle();
      final address = find.widgetWithText(TextFormField, '节点地址');
      final code = find.widgetWithText(TextFormField, '动态验证码');
      final submit = find.text('登录并打开');
      Future<void> login() async {
        final button = find.text('验证').evaluate().isEmpty
            ? submit
            : find.text('验证');
        await tester.ensureVisible(button);
        await tester.tap(button);
        await tester.pumpAndSettle();
      }

      expect(code, findsNothing);
      await tester.enterText(address, _origin);
      await tester.enterText(
        find.widgetWithText(TextFormField, '共享密码'),
        'example',
      );
      await login();
      expect(received, [null]);
      expect(find.text('两步验证'), findsOneWidget);
      expect(
        find.descendant(of: find.byType(Dialog), matching: code),
        findsOneWidget,
      );
      expect(find.textContaining('此节点已开启两步验证'), findsOneWidget);
      expect(find.text('请输入验证器上的有效验证码。'), findsNothing);
      await tester.enterText(code, '1234');
      await login();
      expect(find.text('请输入 6 位验证码。'), findsOneWidget);
      expect(received, hasLength(1));
      await tester.enterText(code, '043218');
      await login();
      expect(received, [null, '043218']);
      expect(find.text('043218'), findsNothing);
      expect(find.text('请输入验证器上的有效验证码。'), findsOneWidget);
      await tester.enterText(code, '005612');
      await tester.tap(find.text('取消'));
      await tester.pumpAndSettle();
      expect(received, [null, '043218']);
      await tester.enterText(address, 'https://other.example:13033');
      await tester.pumpAndSettle();
      expect(code, findsNothing);
      await login();
      expect(received, [null, '043218', null]);
      expect(code, findsNothing);
    });
  }

  testWidgets(
    'nearby login compares the certificate without typing and preserves 2FA',
    (tester) async {
      final node = NearbyNode(
        Uri.parse('http://192.0.2.20:13031'),
        'studio-01',
      );
      final pin = 'ab' * 32;
      var attempts = 0;
      var connected = false;
      await tester.pumpWidget(
        WorkMobileApp(
          home: ConnectScreen(
            connect: (_, _) async => fail('Unexpected QR login.'),
            discover: () async => [node],
            onConnected: () => connected = true,
            login:
                (
                  address,
                  username,
                  secret,
                  code,
                  current, {
                  expectedNodeId,
                  certificatePin,
                }) async {
                  expect(address, 'https://192.0.2.20:13033');
                  expect(expectedNodeId, node.nodeId);
                  expect((username, secret), ('work', 'example'));
                  expect(current(), isTrue);
                  if (++attempts == 1) {
                    expect(certificatePin, isNull);
                    throw NodeCertificateException(
                      'The node certificate could not be verified.',
                      offeredFingerprint: pin,
                    );
                  }
                  expect(certificatePin, pin);
                  if (attempts == 2) {
                    expect(code, isNull);
                    throw const NodeException(
                      'Enter a fresh code from your authenticator.',
                      status: 428,
                    );
                  }
                  expect(code, '043218');
                },
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text(node.origin.authority));
      await tester.pumpAndSettle();
      final submit = find.text('登录并打开');
      Future<void> login() async {
        final button = find.text('验证').evaluate().isEmpty
            ? submit
            : find.text('验证');
        await tester.ensureVisible(button);
        await tester.tap(button);
        await tester.pumpAndSettle();
      }

      await tester.enterText(
        find.widgetWithText(TextFormField, '共享密码'),
        'example',
      );
      await login();
      expect(find.widgetWithText(TextFormField, '证书指纹'), findsNothing);
      expect(find.text('核对这台电脑'), findsOneWidget);
      expect(find.text('abababab'), findsNWidgets(2));
      expect(attempts, 1);
      await tester.tap(find.text('完整指纹'));
      await tester.pumpAndSettle();
      expect(find.text(List.filled(8, 'abababab').join(' ')), findsOneWidget);
      await tester.tap(find.text('一致，继续登录'));
      await tester.pumpAndSettle();
      final code = find.widgetWithText(TextFormField, '动态验证码');
      await tester.ensureVisible(code);
      await tester.enterText(code, '043218');
      await login();
      expect(attempts, 3);
      expect(connected, isTrue);
      expect(find.text('打开相机'), findsOneWidget);
    },
  );

  testWidgets(
    'cancelling certificate review never retries and changing address clears confirmed trust',
    (tester) async {
      final pins = <String?>[];
      await tester.pumpWidget(
        WorkMobileApp(
          home: ConnectScreen(
            connect: (_, _) async => fail('Unexpected QR login'),
            login: (_, _, _, _, _, {expectedNodeId, certificatePin}) async {
              pins.add(certificatePin);
              if (certificatePin != null) {
                throw const NodeCertificateException('Certificate changed');
              }
              throw NodeCertificateException(
                'Untrusted',
                offeredFingerprint: '12' * 32,
              );
            },
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('密码登录'));
      await tester.pumpAndSettle();
      final address = find.widgetWithText(TextFormField, '节点地址');
      await tester.enterText(address, 'https://example.org');
      await tester.enterText(
        find.widgetWithText(TextFormField, '共享密码'),
        'example',
      );
      Future<void> press(String text) async {
        final button = find.text(text).last;
        await tester.ensureVisible(button);
        await tester.tap(button);
        await tester.pumpAndSettle();
      }

      await press('登录并打开');
      await press('取消');
      expect(pins, [null]);
      await press('登录并打开');
      await press('一致，继续登录');
      expect(pins, [null, null, '12' * 32]);
      expect(find.textContaining('无法核验电脑证书'), findsOneWidget);
      expect(find.text('核对这台电脑'), findsNothing);
      await tester.enterText(address, 'https://other.example.org');
      await press('登录并打开');
      expect(pins.last, isNull);
      expect(find.text('核对这台电脑'), findsOneWidget);
      await press('取消');
    },
  );

  testWidgets(
    'manual login validates credentials and stays usable above the keyboard',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(320, 568);
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetViewInsets);
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      var logins = 0;
      await tester.pumpWidget(
        WorkMobileApp(
          home: ConnectScreen(
            connect: (_, _) async => fail('Unexpected QR login.'),
            login:
                (
                  address,
                  username,
                  secret,
                  verificationCode,
                  isCurrent, {
                  expectedNodeId,
                  certificatePin,
                }) async {
                  expect(
                    (address, username, secret),
                    (_origin, 'work', ' example '),
                  );
                  expect(isCurrent(), isTrue);
                  if (++logins == 1) {
                    expect(verificationCode, isNull);
                    throw const NodeException('请检查共享密码。', status: 401);
                  }
                  if (logins == 2) {
                    expect(verificationCode, isNull);
                    throw const NodeException(
                      'Enter a fresh code from your authenticator.',
                      status: 428,
                    );
                  }
                  expect(verificationCode, '043218');
                },
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('打开相机'), findsOneWidget);
      final open = find.text('密码登录');
      await tester.ensureVisible(open);
      await tester.tap(open);
      await tester.pumpAndSettle();
      final address = find.widgetWithText(TextFormField, '节点地址');
      final username = find.widgetWithText(TextFormField, '用户名');
      final secret = find.widgetWithText(TextFormField, '共享密码');
      final submit = find.text('登录并打开');
      await tester.ensureVisible(submit);
      await tester.tap(submit);
      await tester.pumpAndSettle();
      expect(find.text('请输入共享密码。'), findsOneWidget);
      expect(logins, 0);
      void autofill(Finder field, String hint, String value) {
        final group = AutofillGroup.of(tester.element(field));
        final client = group.autofillClients.singleWhere(
          (client) => client
              .textInputConfiguration
              .autofillConfiguration
              .autofillHints
              .contains(hint),
        );
        client.autofill(TextEditingValue(text: value));
      }

      await tester.enterText(address, _origin);
      await tester.showKeyboard(secret);
      expect(username, findsNothing);
      autofill(secret, AutofillHints.password, ' example ');
      expect(
        tester
            .widget<EditableText>(
              find.descendant(of: secret, matching: find.byType(EditableText)),
            )
            .obscureText,
        isTrue,
      );
      tester.view.viewInsets = const FakeViewPadding(bottom: 282);
      await tester.pumpAndSettle();
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(find.text('请检查共享密码。'), findsOneWidget);
      expect(tester.takeException(), isNull);
      tester.view.resetViewInsets();
      await tester.pumpAndSettle();
      await tester.ensureVisible(submit);
      await tester.tap(submit);
      await tester.pumpAndSettle();
      expect(logins, 2);
      final code = find.widgetWithText(TextFormField, '动态验证码');
      expect(
        tester
            .widget<EditableText>(
              find.descendant(of: code, matching: find.byType(EditableText)),
            )
            .focusNode
            .hasFocus,
        isTrue,
      );
      tester.view.viewInsets = const FakeViewPadding(bottom: 282);
      await tester.pumpAndSettle();
      await tester.ensureVisible(code);
      expect(find.text('验证').hitTestable(), findsOneWidget);
      expect(tester.takeException(), isNull);
      autofill(code, AutofillHints.oneTimeCode, '043218');
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(logins, 3);
      expect(address, findsNothing);
    },
  );

  testWidgets('dismissing a pending login invalidates the connection attempt', (
    tester,
  ) async {
    final request = Completer<void>();
    bool Function()? current;
    await tester.pumpWidget(
      WorkMobileApp(
        home: ConnectScreen(
          connect: (_, _) async => fail('Unexpected QR login.'),
          login:
              (_, _, _, _, isCurrent, {expectedNodeId, certificatePin}) async {
                current = isCurrent;
                await request.future;
              },
        ),
      ),
    );
    await tester.tap(find.text('密码登录'));
    await tester.pumpAndSettle();
    await tester.enterText(find.widgetWithText(TextFormField, '节点地址'), _origin);
    await tester.enterText(
      find.widgetWithText(TextFormField, '共享密码'),
      'example',
    );
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    expect(current?.call(), isTrue);
    final progress = find.byType(LinearProgressIndicator);
    expect(progress, findsOneWidget);
    final address = find.widgetWithText(TextFormField, '节点地址');
    expect(
      tester.getRect(progress).bottom,
      lessThan(tester.getRect(address).top),
    );
    await tester.tap(find.byTooltip('关闭'));
    expect(current?.call(), isFalse);
    request.complete();
    await tester.pumpAndSettle();
    expect(find.text('打开相机'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('the camera fills the screen and returns QR for confirmation', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(320, 568);
    tester.view.padding = const FakeViewPadding(top: 27, bottom: 16);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetPadding);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    final flow = _Pairing(tester);
    final calls = <String>[];
    flow.mock(_scanner, (call) async {
      calls.add(call.method);
      if (call.method == 'start') expect(call.arguments['formats'], [256]);
      return switch (call.method) {
        'state' => 1,
        'start' => {
          'textureId': 1,
          'cameraDirection': 1,
          'size': {'width': 1280.0, 'height': 720.0},
          'handlesCropAndRotation': true,
          'naturalDeviceOrientation': 'PORTRAIT_UP',
          'sensorOrientation': 90,
        },
        _ => null,
      };
    });
    for (final channel in ['event', 'deviceOrientation']) {
      flow.mock(
        MethodChannel('dev.steenbakker.mobile_scanner/scanner/$channel'),
        (_) async => null,
      );
    }
    await flow.open();
    final scanner = find.byType(MobileScanner);
    final close = find.byTooltip('关闭相机');
    await tester.tap(find.text('打开相机'));
    await tester.pumpAndSettle();
    expect(tester.getRect(scanner), const Rect.fromLTWH(0, 0, 320, 568));
    expect(tester.getTopLeft(close).dy, greaterThanOrEqualTo(27));
    expect(
      tester.widget<MobileScanner>(scanner).controller!.value.isRunning,
      isTrue,
    );
    final stopsBeforeBackground = calls.where((call) => call == 'stop').length;
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    await tester.pumpAndSettle();
    expect(
      calls.where((call) => call == 'stop').length,
      stopsBeforeBackground + 1,
    );
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(calls.where((call) => call == 'start'), hasLength(2));
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(scanner, findsNothing);
    expect(find.text('打开相机').hitTestable(), findsOneWidget);

    await tester.tap(find.text('打开相机'));
    await tester.pumpAndSettle();
    final detect = tester.widget<MobileScanner>(scanner).onDetect!;
    detect(BarcodeCapture(barcodes: [Barcode(rawValue: _code(90))]));
    detect(BarcodeCapture(barcodes: [Barcode(rawValue: _code(90))]));
    await tester.pumpAndSettle();
    expect(scanner, findsNothing);
    expect(find.text('确认一次性授权'), findsOneWidget);
    expect(find.text(_origin), findsOneWidget);
    expect(flow.connects, 0);
    await flow.confirm();
    expect(flow.connects, 1);
  });

  final scenarios = <String, Future<void> Function(_Pairing)>{
    '013 gallery cancel restores the two entry actions': (flow) async {
      await flow.tester.tap(find.text('从相册选取'));
      await flow.tester.pumpAndSettle();
      expect(find.text('打开相机').hitTestable(), findsOneWidget);
      expect(find.text('从相册选取').hitTestable(), findsOneWidget);
      expect(find.text('正在读取…'), findsNothing);
    },
    '014 an unrecognized image offers a retry': (flow) async {
      await flow.select(null);
      expect(find.text('图片中没有可识别的二维码。'), findsOneWidget);
      expect(find.text('从相册选取').hitTestable(), findsOneWidget);
    },
    '015 a malformed authorization gives localized feedback': (flow) async {
      await flow.select(['a generic QR value']);
      expect(find.text('请使用电脑生成的有效 WorkrPi 授权二维码。'), findsOneWidget);
      expect(find.text('授权并打开'), findsNothing);
    },
    '016 multiple codes require an unambiguous retry': (flow) async {
      await flow.select([_code(80), _code(90)]);
      expect(find.text('请选择只包含一个授权二维码的图片，或重新扫码。'), findsOneWidget);
      expect(find.text(_origin), findsNothing);
    },
    '017 expired authorization asks for a new code when scanned': (flow) async {
      await flow.select([_code(-1)]);
      expect(find.text(_expired), findsOneWidget);
      expect(find.text('授权并打开'), findsNothing);
    },
    '018 a code that expires on the confirmation screen is cleared':
        (flow) async {
          await flow.select([_code(15)]);
          expect(find.text(_origin), findsOneWidget);
          await flow.tester.pump(const Duration(seconds: 16));
          expect(find.text(_expired), findsOneWidget);
          expect(find.text(_origin), findsNothing);
        },
    '019 the confirmation displays an accessible address before sending':
        (flow) async {
          final semantics = flow.tester.ensureSemantics();
          try {
            await flow.select([_code(90)]);
            expect(find.text('确认一次性授权'), findsOneWidget);
            expect(find.bySemanticsLabel('节点地址 $_origin'), findsOneWidget);
            expect(flow.connects, 0);
          } finally {
            semantics.dispose();
          }
        },
    '020 explicit cancel restores scan and gallery without connecting':
        (flow) async {
          await flow.select([_code(90)]);
          await flow.tester.tap(find.text('取消'));
          await flow.tester.pumpAndSettle();
          expect(find.text(_origin), findsNothing);
          expect(find.text('打开相机').hitTestable(), findsOneWidget);
          expect(find.text('从相册选取').hitTestable(), findsOneWidget);
          expect(flow.connects, 0);
        },
    '021 pending authorization retains the address and prevents duplicate actions':
        (flow) async {
          await flow.select([_code(90)]);
          flow.request = Completer<void>();
          await flow.confirm();
          expect(flow.submitted?.origin.toString(), _origin);
          expect(find.text('正在授权…'), findsOneWidget);
          final progress = find.descendant(
            of: find.widgetWithText(FilledButton, '正在授权…'),
            matching: find.byType(WorkReconnectIndicator),
          );
          expect(progress, findsOneWidget);
          expect(flow.tester.binding.hasScheduledFrame, isTrue);
          expect(find.text(_origin), findsOneWidget);
          await flow.tester.tap(find.text('正在授权…'));
          await flow.tester.tap(find.text('取消'));
          expect(flow.connects, 1);
          flow.request!.complete();
          await flow.tester.pumpAndSettle();
        },
    '022 a rejected connection returns to pairing with the node error':
        (flow) async {
          await flow.select([_code(90)]);
          flow.request = Completer<void>();
          await flow.confirm();
          flow.request!.completeError(const NodeException('节点地址不可达。'));
          await flow.tester.pumpAndSettle();
          expect(find.text('连接失败。节点地址不可达。'), findsOneWidget);
          expect(find.text('打开相机').hitTestable(), findsOneWidget);
        },
    '023 an uncertain authorization requests a fresh code instead of retrying':
        (flow) async {
          await flow.select([_code(90)]);
          flow.request = Completer<void>();
          await flow.confirm();
          flow.request!.completeError(
            const NodeException('timeout', outcomeUnknown: true),
          );
          await flow.tester.pumpAndSettle();
          expect(find.text('授权结果未知，请在电脑上生成新二维码后重试。'), findsOneWidget);
          expect(find.text('授权并打开'), findsNothing);
        },
    '024 denied camera permission leaves the gallery available': (flow) async {
      flow.mock(
        _scanner,
        (call) async => switch (call.method) {
          'state' => 0,
          'request' => false,
          _ => null,
        },
      );
      await flow.tester.tap(find.text('打开相机'));
      await flow.tester.pumpAndSettle();
      expect(find.textContaining('无法使用相机。请检查系统权限'), findsOneWidget);
      expect(find.text('从相册选取'), findsNothing);
      expect(find.text('连接到电脑'), findsNothing);
      await flow.tester.tap(find.byTooltip('关闭相机'));
      await flow.tester.pumpAndSettle();
      expect(find.text('打开相机').hitTestable(), findsOneWidget);
      expect(find.text('从相册选取').hitTestable(), findsOneWidget);
    },
  };
  for (final MapEntry(key: label, value: check) in scenarios.entries) {
    testWidgets(label, (tester) async {
      final flow = _Pairing(tester);
      await flow.open();
      await check(flow);
      await tester.pumpWidget(const WorkMobileApp());
      expect(tester.takeException(), isNull);
    });
  }
}
