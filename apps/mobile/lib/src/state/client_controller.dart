import 'dart:async';
import 'dart:ffi';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:path_provider/path_provider.dart';

import '../bridge/bindings.dart';
import '../platform/background_transfer.dart';
import '../platform/file_access.dart';

/// Poll interval for pairing phases and transfer progress.
///
/// The Rust side refreshes its snapshot at most every 150 ms, so polling at
/// 200 ms never shows stale data twice and never animates faster than the bytes
/// actually move.
const Duration progressPollInterval = Duration(milliseconds: 200);

/// Owns the Rust client pointer and the polling loop.
///
/// Nothing here reads or writes file contents: it hands paths, descriptors and
/// ids to Rust and copies small progress structs back.
class ClientController extends ChangeNotifier {
  ClientController({
    BitfastBridge? bridge,
    FileAccess? fileAccess,
    BackgroundTransfer? background,
    this.deviceName = 'Bit-Fast phone',
  })  : _bridge = bridge,
        _fileAccess = fileAccess ?? FileAccess(),
        _background = background ?? BackgroundTransfer();

  final BitfastBridge? _bridge;
  final FileAccess _fileAccess;
  final BackgroundTransfer _background;
  final String deviceName;

  Pointer<Void>? _client;
  Timer? _poll;
  String? _startupError;

  int _phase = PairPhase.idle;
  String? _hostName;
  String? _address;
  String? _fingerprint;
  String? _lastError;
  List<RemoteFile> _files = const <RemoteFile>[];
  final Map<int, TransferSnapshot> _transfers = <int, TransferSnapshot>{};
  final BackgroundTransferPolicy _backgroundPolicy = BackgroundTransferPolicy();
  final Stopwatch _clock = Stopwatch()..start();
  bool _keepingAwake = false;
  bool _askedForNotifications = false;

  BitfastBridge? get bridge => _bridge;
  bool get isBridgeAvailable => _bridge != null;
  String? get startupError => _startupError;
  int get phase => _phase;
  String? get hostName => _hostName;
  String? get address => _address;
  String? get fingerprint => _fingerprint;
  String? get lastError => _lastError;
  List<RemoteFile> get files => _files;
  bool get isPaired => _phase == PairPhase.paired;
  bool get isWaiting => _phase == PairPhase.waitingForApproval;
  bool get isBusy => _phase == PairPhase.connecting || _phase == PairPhase.waitingForApproval;

  /// Transfers, newest first, so a freshly started one is on screen.
  List<TransferSnapshot> get transfers {
    final list = _transfers.values.toList()
      ..sort((a, b) => b.transferId.compareTo(a.transferId));
    return list;
  }

  /// Load the Rust library once.
  ///
  /// A missing library is shown in the UI rather than crashing the app: a debug
  /// build without the native core is a realistic state for a new contributor,
  /// and the message tells them how to fix it.
  factory ClientController.create({
    FileAccess? fileAccess,
    BackgroundTransfer? background,
    String deviceName = 'Bit-Fast phone',
  }) {
    try {
      return ClientController(
        bridge: BitfastBridge.open(),
        fileAccess: fileAccess,
        background: background,
        deviceName: deviceName,
      );
    } on BitfastException catch (error) {
      return ClientController._broken(
        error.message,
        fileAccess: fileAccess,
        background: background,
        deviceName: deviceName,
      );
    } on ArgumentError {
      return ClientController._broken(
        'The Rust bridge library is not bundled in this build. Build it with '
        'scripts/prepare_platforms.sh (see docs/MOBILE.md) and reinstall.',
        fileAccess: fileAccess,
        background: background,
        deviceName: deviceName,
      );
    }
  }

  ClientController._broken(
    String message, {
    FileAccess? fileAccess,
    BackgroundTransfer? background,
    this.deviceName = 'Bit-Fast phone',
  })  : _bridge = null,
        _fileAccess = fileAccess ?? FileAccess(),
        _background = background ?? BackgroundTransfer(),
        _startupError = message;

  /// Pair with the host described by a QR link.
  Future<void> pair(String link) async {
    final bridge = _bridge;
    if (bridge == null) {
      _startupError = 'The Rust bridge library is not available.';
      notifyListeners();
      return;
    }
    _stopPolling();
    _closeClient();
    _lastError = null;
    _files = const <RemoteFile>[];
    _transfers.clear();
    try {
      final client = bridge.create(link, deviceName, Platform.operatingSystem);
      _client = client;
      _address = bridge.address(client);
      _fingerprint = bridge.fingerprint(client);
      bridge.startPairing(client);
      _startPolling();
    } on BitfastException catch (error) {
      _lastError = error.message;
      _phase = PairPhase.failed;
    }
    notifyListeners();
  }

  /// Re-read the host's file list (pull to refresh).
  void refreshFiles() {
    final client = _client;
    final bridge = _bridge;
    if (client == null || bridge == null) {
      return;
    }
    bridge.refreshFiles(client);
  }

  /// Download a shared file into the app's download folder.
  ///
  /// The path is chosen here, written by Rust: no bytes cross the boundary.
  Future<void> download(RemoteFile file) async {
    final client = _client;
    final bridge = _bridge;
    if (client == null || bridge == null) {
      return;
    }
    try {
      final directory = await _downloadsDirectory();
      final destination = '${directory.path}/${_safeName(file.name)}';
      final id = bridge.download(client, file.id, destination);
      _transfers[id] = TransferSnapshot(
        transferId: id,
        name: file.name,
        kind: TransferKind.download,
        status: TransferStatus.queued,
        transferredBytes: 0,
        totalBytes: file.sizeBytes,
        bytesPerSec: 0,
        etaSeconds: -1,
      );
      _ensurePolling();
      await _syncPlatformState();
      notifyListeners();
    } on BitfastException catch (error) {
      _lastError = error.message;
      notifyListeners();
    }
  }

  /// Send a file chosen through the OS picker.
  ///
  /// The descriptor is handed to Rust, which owns it from that moment on.
  Future<void> sendPicked() async {
    final client = _client;
    final bridge = _bridge;
    if (client == null || bridge == null) {
      return;
    }
    try {
      final picked = await _fileAccess.pickFile();
      if (picked == null) {
        return;
      }
      final id = bridge.sendFd(client, picked.fd, picked.name, picked.sizeBytes);
      _transfers[id] = TransferSnapshot(
        transferId: id,
        name: picked.name,
        kind: TransferKind.upload,
        status: TransferStatus.queued,
        transferredBytes: 0,
        totalBytes: picked.sizeBytes,
        bytesPerSec: 0,
        etaSeconds: -1,
      );
      _ensurePolling();
      await _syncPlatformState();
      notifyListeners();
    } on PlatformException catch (error) {
      _lastError = error.message ?? 'The file could not be opened.';
      notifyListeners();
    } on BitfastException catch (error) {
      _lastError = error.message;
      notifyListeners();
    }
  }

  Future<void> pause(int transferId) => _control(transferId, TransferAction.pause);

  Future<void> resume(int transferId) => _control(transferId, TransferAction.resume);

  Future<void> cancel(int transferId) => _control(transferId, TransferAction.cancel);

  Future<void> _control(int transferId, int action) async {
    final client = _client;
    final bridge = _bridge;
    if (client == null || bridge == null) {
      return;
    }
    try {
      bridge.control(client, transferId, action);
      _refreshProgress();
      notifyListeners();
    } on BitfastException catch (error) {
      _lastError = error.message;
      notifyListeners();
    }
  }

  /// Unpair and drop the client.
  void disconnect() {
    _stopPolling();
    _closeClient();
    _releaseBackgroundService();
    _phase = PairPhase.idle;
    _hostName = null;
    _files = const <RemoteFile>[];
    _transfers.clear();
    // Nothing is moving any more: release the screen and the notification.
    unawaited(_syncPlatformState());
    notifyListeners();
  }

  void _startPolling() {
    _poll = Timer.periodic(progressPollInterval, (_) => _tick());
  }

  void _ensurePolling() {
    if (_poll == null && _client != null) {
      _startPolling();
    }
  }

  void _stopPolling() {
    _poll?.cancel();
    _poll = null;
  }

  void _tick() {
    final client = _client;
    final bridge = _bridge;
    if (client == null || bridge == null) {
      _stopPolling();
      return;
    }
    final phase = bridge.phase(client);
    final hostName = bridge.hostName(client);
    var changed = phase != _phase || hostName != _hostName;
    _phase = phase;
    _hostName = hostName;

    if (phase == PairPhase.paired) {
      // Ask once, at the moment the user is clearly about to transfer
      // something. Without the permission the service still runs; the phone
      // just does not show the ongoing notification (Android 13+).
      if (!_askedForNotifications) {
        _askedForNotifications = true;
        unawaited(_background.requestNotificationPermission());
      }
      final files = bridge.files(client);
      if (files.length != _files.length || !_sameFiles(files, _files)) {
        _files = files;
        changed = true;
      }
    }
    if (phase == PairPhase.failed || phase == PairPhase.denied) {
      final error = bridge.lastError(client);
      if (error != null && error != _lastError) {
        _lastError = error;
        changed = true;
      }
    }

    changed = _refreshProgress() || changed;
    unawaited(_syncPlatformState());
    if (changed) {
      notifyListeners();
    }
  }

  /// Copy the Rust progress structs into view models. Returns true if anything
  /// the UI draws has changed.
  bool _refreshProgress() {
    final client = _client;
    final bridge = _bridge;
    if (client == null || bridge == null || _transfers.isEmpty) {
      return false;
    }
    var changed = false;
    for (final id in _transfers.keys.toList()) {
      final snapshot = bridge.progress(client, id);
      if (snapshot == null) {
        continue;
      }
      final previous = _transfers[id];
      if (previous == null || !_sameProgress(previous, snapshot)) {
        _transfers[id] = snapshot;
        changed = true;
      }
    }
    return changed;
  }

  /// Keep a running transfer alive across the app being backgrounded.
  ///
  /// Two mechanisms, because the platforms differ:
  ///
  /// * Android runs a foreground service with an ongoing notification. That is
  ///   what keeps the process - and with it the Rust sockets - alive while the
  ///   screen is off, so the screen no longer has to stay on.
  /// * Everywhere else (iOS included) there is no service from Dart, so the old
  ///   behaviour stays: hold the screen on while bytes move. iOS additionally
  ///   asks for its ~30 s background window in the app delegate.
  Future<void> _syncPlatformState() async {
    final command = _backgroundPolicy.apply(_transfers.values.toList(), _clock.elapsed);
    if (command != null) {
      switch (command.call) {
        case BackgroundTransferCall.start:
          final started = await _background.start(
            label: command.label,
            totalBytes: command.totalBytes,
          );
          if (!started) {
            // No service on this device or in this build; the screen-on fallback
            // takes over and we stop asking.
            _backgroundPolicy.disable();
          }
          break;
        case BackgroundTransferCall.update:
          await _background.update(
            transferredBytes: command.transferredBytes,
            totalBytes: command.totalBytes,
          );
          break;
        case BackgroundTransferCall.stop:
          await _background.stop();
          break;
      }
    }

    final active = _transfers.values.any(
      (snapshot) =>
          snapshot.status == TransferStatus.running || snapshot.status == TransferStatus.queued,
    );
    // With the service running the screen may sleep; without it, keep it on.
    final wake = active && !_backgroundPolicy.serviceRunning;
    if (wake == _keepingAwake) {
      return;
    }
    _keepingAwake = wake;
    await _fileAccess.keepAwake(wake);
  }

  /// Stop the service and forget its bookkeeping without waiting for a poll.
  void _releaseBackgroundService() {
    if (!_backgroundPolicy.serviceRunning) {
      _backgroundPolicy.reset();
      return;
    }
    _backgroundPolicy.reset();
    unawaited(_background.stop());
  }

  Future<Directory> _downloadsDirectory() async {
    final base = await getApplicationDocumentsDirectory();
    final directory = Directory('${base.path}/Bit-Fast');
    if (!await directory.exists()) {
      await directory.create(recursive: true);
    }
    return directory;
  }

  String _safeName(String name) {
    final cleaned = name.replaceAll(RegExp(r'[\\/:*?"<>|]'), '_').trim();
    return cleaned.isEmpty ? 'download' : cleaned;
  }

  static bool _sameFiles(List<RemoteFile> a, List<RemoteFile> b) {
    for (var index = 0; index < a.length; index++) {
      if (a[index].id != b[index].id ||
          a[index].name != b[index].name ||
          a[index].sizeBytes != b[index].sizeBytes) {
        return false;
      }
    }
    return true;
  }

  static bool _sameProgress(TransferSnapshot a, TransferSnapshot b) =>
      a.status == b.status &&
      a.transferredBytes == b.transferredBytes &&
      a.totalBytes == b.totalBytes &&
      a.bytesPerSec == b.bytesPerSec &&
      a.etaSeconds == b.etaSeconds &&
      a.checksum == b.checksum &&
      a.error == b.error;

  void _closeClient() {
    final client = _client;
    final bridge = _bridge;
    _client = null;
    if (client != null && bridge != null) {
      bridge.close(client);
    }
  }

  @override
  void dispose() {
    _stopPolling();
    _closeClient();
    // The service must not outlive the app's transfer list: a lingering
    // notification with no transfers behind it is worse than none.
    _releaseBackgroundService();
    super.dispose();
  }
}
