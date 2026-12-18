import AVFoundation
import Flutter
import Network
import UIKit
import UserNotifications
import UniformTypeIdentifiers
import WebKit

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  private let networkMonitor = WorkNetworkMonitor()
  private let attachmentDrop = AttachmentDrop()
  private let taskNotifications = TaskNotifications()
  private let replySpeech = ReplySpeech()
  private var deliveryTask = UIBackgroundTaskIdentifier.invalid
  private var deliveryToken: Int?
  private var deliveryReply: FlutterResult?

  private func endDelivery() {
    let task = deliveryTask
    let reply = deliveryReply
    deliveryTask = .invalid
    deliveryToken = nil
    deliveryReply = nil
    if task != .invalid { UIApplication.shared.endBackgroundTask(task) }
    reply?(nil)
  }

  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    if let registrar = engineBridge.pluginRegistry.registrar(forPlugin: "WorkHtmlPreview") {
      registrar.register(HtmlPreviewFactory(), withId: "rpi_work/html_preview")
    }
    if let registrar = engineBridge.pluginRegistry.registrar(forPlugin: "WorkAttachmentDrop") {
      attachmentDrop.register(with: registrar)
    }
    let appInfo = FlutterMethodChannel(name: "rpi_work/app_info", binaryMessenger: engineBridge.applicationRegistrar.messenger())
    appInfo.setMethodCallHandler { call, result in
      guard call.method == "version" else { result(FlutterMethodNotImplemented); return }
      result(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)
    }
    FlutterEventChannel(name: "rpi_work/network", binaryMessenger: engineBridge.applicationRegistrar.messenger())
      .setStreamHandler(networkMonitor)
    let delivery = FlutterMethodChannel(name: "rpi_work/follow_up_delivery", binaryMessenger: engineBridge.applicationRegistrar.messenger())
    delivery.setMethodCallHandler { [weak self] call, result in
      guard let self = self, let token = call.arguments as? Int else { result(nil); return }
      switch call.method {
      case "start":
        self.endDelivery()
        self.deliveryToken = token
        self.deliveryReply = result
        self.deliveryTask = UIApplication.shared.beginBackgroundTask(withName: "Send follow-up") { [weak self] in
          if self?.deliveryToken == token { self?.endDelivery() }
        }
        if self.deliveryTask == .invalid { self.endDelivery() }
      case "end":
        if self.deliveryToken == token { self.endDelivery() }
        result(nil)
      default: result(FlutterMethodNotImplemented)
      }
    }
    taskNotifications.register(with: engineBridge.applicationRegistrar.messenger())
    replySpeech.register(with: engineBridge.applicationRegistrar.messenger())
    let language = FlutterMethodChannel(
      name: "rpi_work/language",
      binaryMessenger: engineBridge.applicationRegistrar.messenger()
    )
    language.setMethodCallHandler { call, result in
      let key = "work_language.locale"
      switch call.method {
      case "get":
        result(UserDefaults.standard.string(forKey: key))
      case "set":
        guard let code = call.arguments as? String, ["zh", "en"].contains(code) else {
          result(FlutterError(code: "invalid_language", message: nil, details: nil))
          return
        }
        UserDefaults.standard.set(code, forKey: key)
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
    let presentation = FlutterMethodChannel(
      name: "rpi_work/conversation_presentation",
      binaryMessenger: engineBridge.applicationRegistrar.messenger()
    )
    presentation.setMethodCallHandler { call, result in
      let key = "conversation_presentation.aggregate_activity"
      switch call.method {
      case "getAggregateActivity":
        result(UserDefaults.standard.object(forKey: key) as? Bool ?? true)
      case "setAggregateActivity":
        guard let enabled = call.arguments as? Bool else {
          result(FlutterError(code: "invalid_preference", message: nil, details: nil))
          return
        }
        UserDefaults.standard.set(enabled, forKey: key)
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
    let channel = FlutterMethodChannel(
      name: "rpi_work/clipboard_attachments",
      binaryMessenger: engineBridge.applicationRegistrar.messenger()
    )
    channel.setMethodCallHandler { call, result in
      guard call.method == "read" else {
        result(FlutterMethodNotImplemented)
        return
      }
      do {
        result(try Self.readClipboardAttachments())
      } catch let failure as ClipboardReadError {
        result(FlutterError(code: "clipboard", message: failure.message, details: nil))
      } catch {
        result(FlutterError(code: "clipboard", message: "无法读取剪贴板中的文件。请重新复制后再试。", details: nil))
      }
    }
  }

  private struct ClipboardReadError: Error {
    let message: String
  }

  private static func readClipboardAttachments() throws -> [[String: Any]] {
    let pasteboard = UIPasteboard.general
    let png = "public.png"
    let jpeg = "public.jpeg"
    let fileURL = "public.file-url"
    let types = [png, jpeg, fileURL]
    let itemTypes = pasteboard.types(forItemSet: nil) ?? []
    let indexes = itemTypes.indices.filter { index in
      itemTypes[index].contains(where: types.contains)
    }
    guard indexes.count <= 8 else {
      throw ClipboardReadError(message: "最多可添加 8 个附件。")
    }
    return try indexes.map { index in
      let itemSet = IndexSet(integer: index)
      let name: String
      let data: Data
      if itemTypes[index].contains(fileURL),
        let value = pasteboard.values(forPasteboardType: fileURL, inItemSet: itemSet)?.first,
        let url = (value as? URL) ?? (value as? String).flatMap({ URL(string: $0) }),
        url.isFileURL
      {
        name = url.lastPathComponent
        let opened = url.startAccessingSecurityScopedResource()
        defer { if opened { url.stopAccessingSecurityScopedResource() } }
        guard let bytes = try readAttachment(url) else {
          throw ClipboardReadError(message: "文本附件超过 32 KiB 上限。")
        }
        data = bytes
      } else {
        let imageType = itemTypes[index].contains(png) ? png : jpeg
        guard let bytes = pasteboard.data(forPasteboardType: imageType, inItemSet: itemSet)?.first else {
          throw ClipboardReadError(message: "无法读取剪贴板中的文件。请重新复制后再试。")
        }
        name = imageType == png ? "粘贴图片.png" : "粘贴图片.jpg"
        data = bytes
      }
      return ["name": name, "bytes": FlutterStandardTypedData(bytes: data)]
    }
  }
}

private func readAttachment(_ url: URL) throws -> Data? {
  let file = try FileHandle(forReadingFrom: url)
  defer { try? file.close() }
  let prefix = try file.read(upToCount: 8) ?? Data()
  if prefix.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]) || prefix.starts(with: [255, 216, 255]) {
    return try Data(contentsOf: url, options: .mappedIfSafe)
  }
  var text = prefix
  while let chunk = try file.read(upToCount: 32769 - text.count), !chunk.isEmpty {
    text.append(chunk)
    if text.count > 32768 { return nil }
  }
  return text
}

private final class AttachmentDrop: NSObject, UIDropInteractionDelegate {
  private var channel: FlutterMethodChannel?
  private lazy var interaction = UIDropInteraction(delegate: self)
  private var target: Int?
  private var dragTarget: Int?
  private var pending = false

  func register(with registrar: FlutterPluginRegistrar) {
    let channel = FlutterMethodChannel(name: "rpi_work/external_drop", binaryMessenger: registrar.messenger())
    self.channel = channel
    channel.setMethodCallHandler { [weak self] call, result in
      guard call.method == "target", let self = self else { result(FlutterMethodNotImplemented); return }
      self.target = call.arguments as? Int
      if self.target != nil, let view = registrar.viewController?.view, self.interaction.view !== view {
        view.addInteraction(self.interaction)
      }
      result(nil)
    }
  }

  private func fileType(_ provider: NSItemProvider) -> String? {
    // Read provider-created files only. Never dereference a URL representation.
    provider.registeredTypeIdentifiers.first { identifier in
      guard let type = UTType(identifier), !type.conforms(to: .url) else { return false }
      return type.conforms(to: .text) || type.conforms(to: .png) || type.conforms(to: .jpeg)
        || type == .data || type == .json
    }
  }

  func dropInteraction(_ interaction: UIDropInteraction, canHandle session: UIDropSession) -> Bool {
    target != nil && !pending && session.localDragSession == nil && session.items.count <= 8
      && session.items.allSatisfy { fileType($0.itemProvider) != nil }
  }

  func dropInteraction(_ interaction: UIDropInteraction, sessionDidEnter session: UIDropSession) {
    dragTarget = target
  }

  func dropInteraction(_ interaction: UIDropInteraction, sessionDidUpdate session: UIDropSession) -> UIDropProposal {
    UIDropProposal(operation: target != nil && target == dragTarget && !pending ? .copy : .cancel)
  }

  func dropInteraction(_ interaction: UIDropInteraction, performDrop session: UIDropSession) {
    guard let token = dragTarget, token == target, !pending, session.items.count <= 8,
      let view = interaction.view else { return }
    let point = session.location(in: view)
    let providers = session.items.map { $0.itemProvider }
    pending = true
    // Start every load inside performDrop. Provider URLs expire when their
    // callbacks return, and callbacks may arrive concurrently or out of order.
    let batch = DropBatch()
    let group = DispatchGroup()
    for (index, provider) in providers.enumerated() {
      guard let type = fileType(provider) else { continue }
      let name = provider.suggestedName
      group.enter()
      provider.loadFileRepresentation(forTypeIdentifier: type) { url, _ in
        defer { group.leave() }
        guard let url = url, url.isFileURL else { return }
        try? batch.read(url, name: name, index: index)
      }
    }
    group.notify(queue: .main) { [weak self] in
      guard let self = self else { return }
      self.pending = false
      guard self.target == token else { return }
      var payload: [String: Any] = ["token": token, "x": point.x, "y": point.y]
      if batch.items.count == providers.count {
        payload["items"] = providers.indices.compactMap { batch.items[$0] }
      }
      self.channel?.invokeMethod("drop", arguments: payload)
    }
  }

  private final class DropBatch {
    private let lock = NSLock()
    private(set) var items = [Int: [String: Any]]()

    func read(_ url: URL, name: String?, index: Int) throws {
      lock.lock()
      defer { lock.unlock() }
      guard try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else { return }
      guard let data = try readAttachment(url) else { return }
      items[index] = ["name": name ?? url.lastPathComponent, "bytes": FlutterStandardTypedData(bytes: data)]
    }
  }
}

private final class ReplySpeech: NSObject, AVAudioPlayerDelegate {
  private var pending: (player: AVAudioPlayer, result: FlutterResult)?
  private static let autoReadPreference = "reply_read_aloud.auto_read_enabled"

  func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "rpi_work/reply_read_aloud", binaryMessenger: messenger)
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self = self else {
        result(false)
        return
      }
      switch call.method {
      case "play":
        self.play(call.arguments, result: result)
      case "stop":
        self.stop()
        result(nil)
      case "getAutoReadEnabled":
        result(UserDefaults.standard.bool(forKey: Self.autoReadPreference))
      case "setAutoReadEnabled":
        guard let arguments = call.arguments as? [String: Any],
          let enabled = arguments["enabled"] as? Bool
        else {
          result(FlutterError(code: "invalid_preference", message: nil, details: nil))
          return
        }
        UserDefaults.standard.set(enabled, forKey: Self.autoReadPreference)
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
    NotificationCenter.default.addObserver(
      self, selector: #selector(didEnterBackground(_:)),
      name: UIScene.didEnterBackgroundNotification, object: nil)
  }

  @objc private func didEnterBackground(_ notification: Notification) {
    stop()
  }

  private func play(_ arguments: Any?, result: @escaping FlutterResult) {
    guard let audio = (arguments as? FlutterStandardTypedData)?.data,
      !audio.isEmpty, audio.count <= 2 * 1024 * 1024
    else {
      result(FlutterError(code: "invalid_audio", message: nil, details: nil))
      return
    }
    guard UIApplication.shared.applicationState != .background else {
      result(false)
      return
    }
    stop()
    do {
      let player = try AVAudioPlayer(data: audio, fileTypeHint: AVFileType.mp3.rawValue)
      player.delegate = self
      pending = (player, result)
      if !player.play() { finish(player, completed: false, failed: true) }
    } catch {
      result(FlutterError(code: "playback_failed", message: nil, details: nil))
    }
  }

  private func stop() {
    guard let request = pending else { return }
    pending = nil
    request.player.stop()
    request.result(false)
  }

  private func finish(_ player: AVAudioPlayer, completed: Bool, failed: Bool = false) {
    guard let request = pending, request.player === player else { return }
    pending = nil
    if failed {
      request.result(FlutterError(code: "playback_failed", message: nil, details: nil))
    } else {
      request.result(completed)
    }
  }

  func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
    finish(player, completed: flag, failed: !flag)
  }

  func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: Error?) {
    finish(player, completed: false, failed: true)
  }
}

private final class TaskNotifications: NSObject, UNUserNotificationCenterDelegate {
  private let center = UNUserNotificationCenter.current()
  private let prefix = "work-task-"

  func register(with messenger: FlutterBinaryMessenger) {
    if center.delegate == nil { center.delegate = self }
    let channel = FlutterMethodChannel(name: "rpi_work/task_notifications", binaryMessenger: messenger)
    channel.setMethodCallHandler { [self] call, result in
      // UserNotifications callbacks can run off the main platform thread.
      let finish: (Bool) -> Void = { value in DispatchQueue.main.async { result(value) } }
      switch call.method {
      case "requestPermission":
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
          if granted { self.checkPermission(finish) } else { finish(false) }
        }
      case "post":
        guard let arguments = call.arguments as? [String: Any],
          let kind = arguments["kind"] as? String, ["input", "failed", "completed"].contains(kind),
          let message = arguments["message"] as? String
        else {
          result(false)
          return
        }
        checkPermission { allowed in
          guard allowed else { finish(false); return }
          let content = UNMutableNotificationContent()
          content.title = "WorkrPi"
          content.body = message
          if arguments["sound"] as? Bool == true { content.sound = .default }
          content.userInfo = ["vibration": arguments["vibration"] as? Bool == true]
          let request = UNNotificationRequest(identifier: self.prefix + kind, content: content, trigger: nil)
          self.center.add(request) { error in finish(error == nil) }
        }
      default:
        result(FlutterMethodNotImplemented)
      }
    }
  }

  private func checkPermission(_ completion: @escaping (Bool) -> Void) {
    center.getNotificationSettings { settings in
      let allowed = [.authorized, .provisional, .ephemeral].contains(settings.authorizationStatus)
      completion(allowed && settings.notificationCenterSetting == .enabled)
    }
  }

  func userNotificationCenter(
    _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
    withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
  ) {
    guard notification.request.identifier.hasPrefix(prefix) else { completionHandler([]); return }
    let content = notification.request.content
    // iOS controls background haptics. Offer independent feedback in the foreground.
    if content.userInfo["vibration"] as? Bool == true {
      DispatchQueue.main.async { UINotificationFeedbackGenerator().notificationOccurred(.success) }
    }
    completionHandler(content.sound == nil ? [.list] : [.list, .sound])
  }
}

private final class WorkNetworkMonitor: NSObject, FlutterStreamHandler {
  private var monitor: NWPathMonitor?
  private var last: String?

  func onListen(withArguments arguments: Any?, eventSink events: @escaping FlutterEventSink) -> FlutterError? {
    monitor?.cancel()
    let current = NWPathMonitor()
    monitor = current
    last = nil
    current.pathUpdateHandler = { [weak self, weak current] path in
      guard let self, let current, self.monitor === current else { return }
      let kind: String
      if path.status == .unsatisfied {
        kind = "offline"
      } else if path.usesInterfaceType(.wifi) {
        kind = "wifi"
      } else if path.usesInterfaceType(.wiredEthernet) {
        kind = "ethernet"
      } else if path.usesInterfaceType(.cellular) {
        kind = "mobile"
      } else {
        kind = "other"
      }
      let ids = path.availableInterfaces.filter { path.usesInterfaceType($0.type) }
        .map { String($0.index) }.sorted().joined(separator: ",")
      let value = kind == "offline" ? kind : "\(kind):\(ids)"
      if self.last != value {
        self.last = value
        events(value)
      }
    }
    current.start(queue: .main)
    return nil
  }

  func onCancel(withArguments arguments: Any?) -> FlutterError? {
    monitor?.cancel()
    monitor = nil
    return nil
  }
}

private final class HtmlPreviewFactory: NSObject, FlutterPlatformViewFactory {
  func createArgsCodec() -> FlutterMessageCodec & NSObjectProtocol {
    FlutterStandardMessageCodec.sharedInstance()
  }

  func create(withFrame frame: CGRect, viewIdentifier viewId: Int64, arguments args: Any?) -> FlutterPlatformView {
    HtmlPreview(frame: frame, html: (args as? [String: String])?["html"] ?? "")
  }
}

private final class HtmlPreview: NSObject, FlutterPlatformView, WKNavigationDelegate {
  private let page: WKWebView
  private var allowInitialDocument = false

  init(frame: CGRect, html: String) {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    config.defaultWebpagePreferences.allowsContentJavaScript = false
    config.allowsAirPlayForMediaPlayback = false
    page = WKWebView(frame: frame, configuration: config)
    super.init()
    page.navigationDelegate = self
    // Block subresource loads independently of the document's CSP. The
    // initial about:blank document is provided directly by loadHTMLString.
    let rules = """
    [
      {"trigger":{"url-filter":"^[a-zA-Z][a-zA-Z0-9+.-]*:"},"action":{"type":"block"}},
      {"trigger":{"url-filter":"^about:blank$"},"action":{"type":"ignore-previous-rules"}},
      {"trigger":{"url-filter":"^data:image/"},"action":{"type":"ignore-previous-rules"}},
      {"trigger":{"url-filter":"^data:font/"},"action":{"type":"ignore-previous-rules"}}
    ]
    """
    WKContentRuleListStore.default().compileContentRuleList(
      forIdentifier: "workrpi-offline-html-preview", encodedContentRuleList: rules
    ) { [weak self] rules, _ in
      guard let self else { return }
      guard let rules else {
        self.allowInitialDocument = true
        self.page.loadHTMLString("<p>预览不可用，请查看源码。 · Preview unavailable. View source.</p>", baseURL: nil)
        return
      }
      self.page.configuration.userContentController.add(rules)
      self.allowInitialDocument = true
      self.page.loadHTMLString(html, baseURL: nil)
    }
  }

  func view() -> UIView { page }

  func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
               decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
    let allowed = allowInitialDocument && action.targetFrame?.isMainFrame == true
      && action.navigationType == .other && action.request.url?.absoluteString == "about:blank"
    if allowed { allowInitialDocument = false }
    decisionHandler(allowed ? .allow : .cancel)
  }
}
