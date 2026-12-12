import 'dart:convert';
import 'dart:io';

// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:path_provider/path_provider.dart';

@immutable
class WorkPreferences {
  const WorkPreferences({
    this.themeMode = ThemeMode.system,
    this.messageWidth = 760,
    this.messageFontSize = 16,
    this.messageLineHeight = 1.65,
    this.showContextUsage = true,
    this.showCodeLineNumbers = true,
    this.taskAlerts = true,
    this.themeScheme = 'codex',
    this.accentColor = 'default',
    this.showMessageTime = false,
    this.readingLayout = false,
    this.userAvatar = 'none',
    this.assistantAvatar = 'none',
    this.wrapCode = false,
    this.codeFontSize = 14,
    this.recentLimit = 5,
    this.sidebarWidth = 280,
    this.sidebarCollapsed = false,
    this.restoreLastSession = false,
    this.completionAlerts = true,
    this.failureAlerts = true,
    this.approvalAlerts = true,
    this.notificationSound = true,
    this.notificationVibration = true,
    this.enterToSend = false,
    this.projectOrder = 'default',
  });

  final ThemeMode themeMode;
  final double messageWidth;
  final double messageFontSize;
  final double messageLineHeight;
  final bool showContextUsage;
  final bool showCodeLineNumbers;
  final bool taskAlerts;
  final String themeScheme;
  final String accentColor;
  final bool showMessageTime;
  final bool readingLayout;
  final String userAvatar;
  final String assistantAvatar;
  final bool wrapCode;
  final double codeFontSize;
  final int recentLimit;
  final double sidebarWidth;
  final bool sidebarCollapsed;
  final bool restoreLastSession;
  final bool completionAlerts;
  final bool failureAlerts;
  final bool approvalAlerts;
  final bool notificationSound;
  final bool notificationVibration;
  final bool enterToSend;
  final String projectOrder;

  static const themeSchemes = ['codex', 'ocean', 'sand', 'forest'];
  static const accentColors = ['default', 'blue', 'green', 'purple', 'orange'];
  static const avatars = [
    'none',
    'person',
    'bot',
    'star',
    'terminal',
    'sparkles',
  ];
  static const codeFontSizes = <double>[12, 14, 16, 18, 20];
  static const recentLimits = [5, 10, 20];
  static const sidebarWidths = <double>[240, 280, 320, 360];
  static const widths = <double>[600, 760, 960];
  static const fontSizes = <double>[14, 16, 18, 20];
  static const lineHeights = <double>[1.4, 1.65, 1.9];
  static const projectOrders = ['default', 'name', 'recent'];

  static WorkPreferences of(BuildContext context) =>
      WorkPreferencesScope.maybeOf(context)?.preferences ??
      const WorkPreferences();

  WorkPreferences copyWith({
    ThemeMode? themeMode,
    double? messageWidth,
    double? messageFontSize,
    double? messageLineHeight,
    bool? showContextUsage,
    bool? showCodeLineNumbers,
    bool? taskAlerts,
    String? themeScheme,
    String? accentColor,
    bool? showMessageTime,
    bool? readingLayout,
    String? userAvatar,
    String? assistantAvatar,
    bool? wrapCode,
    double? codeFontSize,
    int? recentLimit,
    double? sidebarWidth,
    bool? sidebarCollapsed,
    bool? restoreLastSession,
    bool? completionAlerts,
    bool? failureAlerts,
    bool? approvalAlerts,
    bool? notificationSound,
    bool? notificationVibration,
    bool? enterToSend,
    String? projectOrder,
  }) => WorkPreferences(
    themeMode: themeMode ?? this.themeMode,
    messageWidth: messageWidth ?? this.messageWidth,
    messageFontSize: messageFontSize ?? this.messageFontSize,
    messageLineHeight: messageLineHeight ?? this.messageLineHeight,
    showContextUsage: showContextUsage ?? this.showContextUsage,
    showCodeLineNumbers: showCodeLineNumbers ?? this.showCodeLineNumbers,
    taskAlerts: taskAlerts ?? this.taskAlerts,
    themeScheme: themeScheme ?? this.themeScheme,
    accentColor: accentColor ?? this.accentColor,
    showMessageTime: showMessageTime ?? this.showMessageTime,
    readingLayout: readingLayout ?? this.readingLayout,
    userAvatar: userAvatar ?? this.userAvatar,
    assistantAvatar: assistantAvatar ?? this.assistantAvatar,
    wrapCode: wrapCode ?? this.wrapCode,
    codeFontSize: codeFontSize ?? this.codeFontSize,
    recentLimit: recentLimit ?? this.recentLimit,
    sidebarWidth: sidebarWidth ?? this.sidebarWidth,
    sidebarCollapsed: sidebarCollapsed ?? this.sidebarCollapsed,
    restoreLastSession: restoreLastSession ?? this.restoreLastSession,
    completionAlerts: completionAlerts ?? this.completionAlerts,
    failureAlerts: failureAlerts ?? this.failureAlerts,
    approvalAlerts: approvalAlerts ?? this.approvalAlerts,
    notificationSound: notificationSound ?? this.notificationSound,
    notificationVibration: notificationVibration ?? this.notificationVibration,
    enterToSend: enterToSend ?? this.enterToSend,
    projectOrder: projectOrder ?? this.projectOrder,
  );

  factory WorkPreferences._fromJson(Map<String, dynamic> json) {
    T? choice<T>(String key, Iterable<T> values) =>
        values.where((value) => value == json[key]).firstOrNull;
    bool? flag(String key) => json[key] is bool ? json[key] as bool : null;
    return const WorkPreferences().copyWith(
      themeMode: ThemeMode.values
          .where((mode) => mode.name == json['themeMode'])
          .firstOrNull,
      messageWidth: choice('messageWidth', widths),
      messageFontSize: choice('messageFontSize', fontSizes),
      messageLineHeight: choice('messageLineHeight', lineHeights),
      showContextUsage: flag('showContextUsage'),
      showCodeLineNumbers: flag('showCodeLineNumbers'),
      taskAlerts: flag('taskAlerts'),
      themeScheme: choice('themeScheme', themeSchemes),
      accentColor: choice('accentColor', accentColors),
      showMessageTime: flag('showMessageTime'),
      readingLayout: flag('readingLayout'),
      userAvatar: choice('userAvatar', avatars),
      assistantAvatar: choice('assistantAvatar', avatars),
      wrapCode: flag('wrapCode'),
      codeFontSize: choice('codeFontSize', codeFontSizes),
      recentLimit: choice('recentLimit', recentLimits),
      sidebarWidth: switch (json['sidebarWidth']) {
        final num n when n >= 240 && n <= 360 => n.toDouble(),
        _ => null,
      },
      sidebarCollapsed: flag('sidebarCollapsed'),
      restoreLastSession: flag('restoreLastSession'),
      completionAlerts: flag('completionAlerts'),
      failureAlerts: flag('failureAlerts'),
      approvalAlerts: flag('approvalAlerts'),
      notificationSound: flag('notificationSound'),
      notificationVibration: flag('notificationVibration'),
      enterToSend: flag('enterToSend'),
      projectOrder: choice('projectOrder', projectOrders),
    );
  }

  Map<String, dynamic> _toJson() => {
    'themeMode': themeMode.name,
    'messageWidth': messageWidth,
    'messageFontSize': messageFontSize,
    'messageLineHeight': messageLineHeight,
    'showContextUsage': showContextUsage,
    'showCodeLineNumbers': showCodeLineNumbers,
    'taskAlerts': taskAlerts,
    'themeScheme': themeScheme,
    'accentColor': accentColor,
    'showMessageTime': showMessageTime,
    'readingLayout': readingLayout,
    'userAvatar': userAvatar,
    'assistantAvatar': assistantAvatar,
    'wrapCode': wrapCode,
    'codeFontSize': codeFontSize,
    'recentLimit': recentLimit,
    'sidebarWidth': sidebarWidth,
    'sidebarCollapsed': sidebarCollapsed,
    'restoreLastSession': restoreLastSession,
    'completionAlerts': completionAlerts,
    'failureAlerts': failureAlerts,
    'approvalAlerts': approvalAlerts,
    'notificationSound': notificationSound,
    'notificationVibration': notificationVibration,
    'enterToSend': enterToSend,
    'projectOrder': projectOrder,
  };
}

typedef WorkPreferenceChange = WorkPreferences Function(
  WorkPreferences current,
);

class WorkPreferencesScope extends InheritedWidget {
  const WorkPreferencesScope({
    super.key,
    required this.preferences,
    this.update,
    this.ready = true,
    required super.child,
  });

  final bool ready;
  final WorkPreferences preferences;
  final Future<bool> Function(WorkPreferenceChange)? update;

  static WorkPreferencesScope? maybeOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<WorkPreferencesScope>();

  @override
  bool updateShouldNotify(WorkPreferencesScope oldWidget) =>
      ready != oldWidget.ready ||
      preferences != oldWidget.preferences ||
      update != oldWidget.update;
}

class WorkPreferenceStore {
  const WorkPreferenceStore({this.directory = getApplicationSupportDirectory});

  final Future<Directory> Function() directory;

  Future<File> _file() async =>
      File('${(await directory()).path}/work-preferences.json');

  Future<WorkPreferences> load() async {
    try {
      final json = jsonDecode(await (await _file()).readAsString());
      if (json is Map<String, dynamic>) return WorkPreferences._fromJson(json);
    } on Exception {
      // A new installation or an unreadable file uses the shipped defaults.
    }
    return const WorkPreferences();
  }

  Future<void> save(WorkPreferences value) async {
    final file = await _file();
    await file.parent.create(recursive: true);
    final staging = File('${file.path}.tmp');
    await staging.writeAsString(jsonEncode(value._toJson()), flush: true);
    await staging.rename(file.path);
  }
}
