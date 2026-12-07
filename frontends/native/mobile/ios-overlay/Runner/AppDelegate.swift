import Flutter
import UIKit

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  private var liveTextures: LiveTextures?

  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    guard let registrar = engineBridge.pluginRegistry.registrar(forPlugin: "KantoApp") else {
      return
    }
    liveTextures?.dispose()
    liveTextures = LiveTextures(registrar: registrar)
    AppFiles.register(with: registrar.messenger())
  }
}

/// The app's private directories and its version, as Android's MainActivity gives them.
enum AppFiles {
  static func register(with messenger: FlutterBinaryMessenger) {
    FlutterMethodChannel(name: "bot.kanto.flutter/files", binaryMessenger: messenger)
      .setMethodCallHandler { call, result in
        switch call.method {
        case "filesDir": result(directory(backup: true))
        case "noBackupFilesDir": result(directory(backup: false))
        default: result(FlutterMethodNotImplemented)
        }
      }
    FlutterMethodChannel(name: "bot.kanto.flutter/app", binaryMessenger: messenger)
      .setMethodCallHandler { call, result in
        if call.method == "version" {
          result(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String)
        } else {
          result(FlutterMethodNotImplemented)
        }
      }
  }

  /// Application Support, or a folder in it kept out of backups.
  private static func directory(backup: Bool) -> Any {
    do {
      var url = try FileManager.default.url(
        for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
      if !backup {
        url.appendPathComponent("no-backup", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try url.setResourceValues(values)
      }
      return url.resolvingSymlinksInPath().path
    } catch {
      return FlutterError(code: "files", message: "The app files directory is unavailable.", details: nil)
    }
  }
}

/// Runs on the decoding thread when a new live picture is ready for texture `context`.
private let liveFrameReady: @convention(c) (UnsafeMutableRawPointer?) -> Void = { context in
  let id = Int64(Int(bitPattern: context))
  DispatchQueue.main.async { LiveTextures.shared?.frameAvailable(id) }
}

/// Textures the live browser picture is drawn on. The Rust bridge decodes into
/// CVPixelBuffers; each texture takes the newest one when Flutter draws it.
final class LiveTextures: NSObject {
  fileprivate static weak var shared: LiveTextures?

  private let registry: FlutterTextureRegistry
  private let channel: FlutterMethodChannel
  private var textures: [Int64: LiveTexture] = [:]

  init(registrar: FlutterPluginRegistrar) {
    registry = registrar.textures()
    channel = FlutterMethodChannel(
      name: "bot.kanto.flutter/browser_live", binaryMessenger: registrar.messenger())
    super.init()
    LiveTextures.shared = self
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self else {
        result(FlutterMethodNotImplemented)
        return
      }
      switch call.method {
      case "create": result(NSNumber(value: self.create()))
      case "release":
        if let id = (call.arguments as? NSNumber)?.int64Value { self.release(id) }
        result(nil)
      default: result(FlutterMethodNotImplemented)
      }
    }
  }

  private func create() -> Int64 {
    let texture = LiveTexture()
    let id = registry.register(texture)
    texture.id = id
    textures[id] = texture
    kanto_live_texture_register(id, liveFrameReady, UnsafeMutableRawPointer(bitPattern: Int(id)))
    return id
  }

  private func release(_ id: Int64) {
    guard textures.removeValue(forKey: id) != nil else { return }
    kanto_live_texture_unregister(id)
    registry.unregisterTexture(id)
  }

  fileprivate func frameAvailable(_ id: Int64) {
    if textures[id] != nil { registry.textureFrameAvailable(id) }
  }

  func dispose() {
    channel.setMethodCallHandler(nil)
    textures.keys.forEach(release)
    if LiveTextures.shared === self { LiveTextures.shared = nil }
  }
}

/// One texture: Flutter takes the newest decoded picture when it draws, and keeps the
/// last one when there is none newer.
final class LiveTexture: NSObject, FlutterTexture {
  var id: Int64 = 0

  func copyPixelBuffer() -> Unmanaged<CVPixelBuffer>? {
    // The bridge hands over a +1 reference, which Flutter releases.
    guard let raw = kanto_live_texture_take(id) else { return nil }
    return Unmanaged<CVPixelBuffer>.fromOpaque(raw)
  }
}
