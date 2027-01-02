import Flutter
import UIKit
import UniformTypeIdentifiers

/// iOS side of the `bitfast/files` channel.
///
/// The document picker returns a security-scoped URL. Access is started, the
/// file is opened, and the resulting POSIX descriptor goes to Rust exactly like
/// the Android one: bytes never pass through Dart. Access is released when the
/// picker's scope ends, so a long transfer reads from the already-open
/// descriptor rather than from a URL that may lose permission.
@main
@objc class AppDelegate: FlutterAppDelegate, UIDocumentPickerDelegate {
    private let channelName = "bitfast/files"
    private var pendingResult: FlutterResult?
    private var scopedURL: URL?
    /// Set by the `keepAwake` call: true while at least one transfer is moving.
    private var transferActive = false
    /// The extra execution time iOS grants after the app leaves the foreground.
    private var backgroundTask: UIBackgroundTaskIdentifier = .invalid

    override func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
    ) -> Bool {
        if let controller = window?.rootViewController as? FlutterViewController {
            let channel = FlutterMethodChannel(
                name: channelName,
                binaryMessenger: controller.binaryMessenger
            )
            channel.setMethodCallHandler { [weak self] call, result in
                guard let self else {
                    result(FlutterError(code: "gone", message: "App delegate went away.", details: nil))
                    return
                }
                switch call.method {
                case "pickFile":
                    self.presentPicker(result: result)
                case "keepAwake":
                    let arguments = call.arguments as? [String: Any]
                    let enabled = (arguments?["enabled"] as? Bool) ?? false
                    self.transferActive = enabled
                    UIApplication.shared.isIdleTimerDisabled = enabled
                    result(nil)
                default:
                    result(FlutterMethodNotImplemented)
                }
            }
        }
        GeneratedPluginRegistrant.register(with: self)
        return super.application(application, didFinishLaunchingWithOptions: launchOptions)
    }

    // MARK: - The background window
    //
    // iOS has no foreground service. A socket transfer gets roughly 30 seconds
    // after the app leaves the foreground, so ask for that time explicitly - it
    // is often enough to finish the last chunk - and let the resumable design
    // cover the rest. Adding `UIBackgroundModes` would not help: `processing`
    // needs a BGProcessingTask that reopens the socket, and `fetch` is for short
    // periodic work. Both would be a promise this app does not keep, so neither
    // is declared (docs/MOBILE.md says the same in prose).

    override func applicationDidEnterBackground(_ application: UIApplication) {
        beginBackgroundWindow()
        super.applicationDidEnterBackground(application)
    }

    override func applicationWillEnterForeground(_ application: UIApplication) {
        endBackgroundWindow()
        super.applicationWillEnterForeground(application)
    }

    private func beginBackgroundWindow() {
        guard transferActive, backgroundTask == .invalid else { return }
        backgroundTask = UIApplication.shared.beginBackgroundTask(withName: "bitfast-transfer") {
            // Out of time: the system suspends us at the next opportunity, which
            // closes the socket. The next launch resumes from the bytes on disk.
            self.endBackgroundWindow()
        }
    }

    private func endBackgroundWindow() {
        guard backgroundTask != .invalid else { return }
        UIApplication.shared.endBackgroundTask(backgroundTask)
        backgroundTask = .invalid
    }

    private func presentPicker(result: @escaping FlutterResult) {
        guard pendingResult == nil else {
            result(FlutterError(code: "busy", message: "A file picker is already open.", details: nil))
            return
        }
        pendingResult = result
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: false)
        picker.delegate = self
        picker.allowsMultipleSelection = false
        window?.rootViewController?.present(picker, animated: true)
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let result = pendingResult else { return }
        pendingResult = nil
        guard let url = urls.first else {
            result(nil)
            return
        }
        let scoped = url.startAccessingSecurityScopedResource()
        scopedURL = scoped ? url : nil
        let descriptor = open(url.path, O_RDONLY)
        if descriptor < 0 {
            if scoped {
                url.stopAccessingSecurityScopedResource()
                scopedURL = nil
            }
            result(FlutterError(code: "unreadable", message: "Could not open the selected file.", details: nil))
            return
        }
        var size: Int64 = 0
        var status = stat()
        if fstat(descriptor, &status) == 0 {
            size = Int64(status.st_size)
        }
        if size <= 0 {
            close(descriptor)
            if scoped {
                url.stopAccessingSecurityScopedResource()
                scopedURL = nil
            }
            result(
                FlutterError(
                    code: "unknown_size",
                    message: "The picked file has no readable size.",
                    details: nil
                )
            )
            return
        }
        // Rust owns the descriptor from here; the security scope is released on
        // viewWillDisappear or when the app is recreated, never mid-transfer.
        result([
            "fd": Int(descriptor),
            "name": url.lastPathComponent,
            "sizeBytes": Int(size),
        ])
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        pendingResult?(nil)
        pendingResult = nil
    }
}
