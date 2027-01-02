import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../bridge/bindings.dart';

/// What the platform should do next about the transfers that are running.
enum BackgroundTransferCall {
  /// A transfer started: put up the ongoing notification and hold the process.
  start,

  /// Progress moved enough to be worth redrawing the notification.
  update,

  /// Nothing is moving any more: drop the notification.
  stop,
}

/// One decision from [BackgroundTransferPolicy].
@immutable
class BackgroundTransferCommand {
  const BackgroundTransferCommand(
    this.call, {
    this.label = '',
    this.transferredBytes = 0,
    this.totalBytes = 0,
  });

  final BackgroundTransferCall call;
  final String label;
  final int transferredBytes;
  final int totalBytes;
}

/// Decides when the Android foreground service should be started, updated and
/// stopped.
///
/// This is deliberately a pure object with an injected clock: the notification
/// must not be redrawn on every poll (Dart polls every 200 ms, Rust refreshes
/// every 150 ms), and "is a transfer running" is a question worth testing
/// without a phone in hand.
class BackgroundTransferPolicy {
  BackgroundTransferPolicy({
    this.minimumInterval = const Duration(milliseconds: 500),
    this.minimumPercentStep = 1,
  });

  /// Never redraw the notification more often than this.
  final Duration minimumInterval;

  /// ...and never for less than this percentage of the file.
  final int minimumPercentStep;

  bool _running = false;
  bool _disabled = false;
  int _lastTransferred = 0;
  int _lastTotal = 0;
  Duration _lastSentAt = Duration.zero;

  /// True once [apply] has asked for the service and has not asked to stop it.
  bool get serviceRunning => _running;

  /// True when the platform refused the service; the caller falls back to
  /// keeping the screen on.
  bool get isDisabled => _disabled;

  /// Give up on the service for this session (missing plugin, old Android).
  void disable() {
    _disabled = true;
    _running = false;
  }

  /// Forget the current transfer without telling the platform (used on
  /// disconnect, where the caller stops the service itself).
  void reset() {
    _running = false;
    _lastTransferred = 0;
    _lastTotal = 0;
    _lastSentAt = Duration.zero;
  }

  /// Look at the current transfers and return the platform call to make, if any.
  ///
  /// [now] must be monotonic; the controller passes a [Stopwatch] reading.
  BackgroundTransferCommand? apply(List<TransferSnapshot> transfers, Duration now) {
    if (_disabled) {
      return null;
    }
    TransferSnapshot? active;
    for (final transfer in transfers) {
      if (transfer.status == TransferStatus.running || transfer.status == TransferStatus.queued) {
        active = transfer;
        break;
      }
    }

    if (active == null) {
      if (!_running) {
        return null;
      }
      reset();
      return const BackgroundTransferCommand(BackgroundTransferCall.stop);
    }

    if (!_running) {
      _running = true;
      _lastTransferred = active.transferredBytes;
      _lastTotal = active.totalBytes;
      _lastSentAt = now;
      return BackgroundTransferCommand(
        BackgroundTransferCall.start,
        label: active.name,
        transferredBytes: active.transferredBytes,
        totalBytes: active.totalBytes,
      );
    }

    if (active.totalBytes != _lastTotal) {
      _lastTotal = active.totalBytes;
      _lastTransferred = active.transferredBytes;
      _lastSentAt = now;
      return BackgroundTransferCommand(
        BackgroundTransferCall.update,
        label: active.name,
        transferredBytes: active.transferredBytes,
        totalBytes: active.totalBytes,
      );
    }

    final moved = active.transferredBytes - _lastTransferred;
    if (moved <= 0 || now - _lastSentAt < minimumInterval) {
      return null;
    }
    if (active.totalBytes > 0 && moved * 100 < active.totalBytes * minimumPercentStep) {
      return null;
    }
    _lastTransferred = active.transferredBytes;
    _lastSentAt = now;
    return BackgroundTransferCommand(
      BackgroundTransferCall.update,
      label: active.name,
      transferredBytes: active.transferredBytes,
      totalBytes: active.totalBytes,
    );
  }
}

/// The platform channel that carries transfers through the app being
/// backgrounded.
///
/// Android runs a foreground service with an ongoing notification, which is the
/// only configuration where the OS keeps a process (and therefore the Rust
/// sockets inside it) alive with the screen off. iOS gets no equivalent: the app
/// delegate asks for the ~30 s of extra time the system grants, and a transfer
/// that outlives it resumes from the last chunk on the next launch. Both sides
/// are documented in `docs/MOBILE.md`.
class BackgroundTransfer {
  BackgroundTransfer({
    MethodChannel? channel,
    bool? isAndroid,
  })  : _channel = channel ?? const MethodChannel(channelName),
        _isAndroid = isAndroid ?? Platform.isAndroid;

  static const String channelName = 'bitfast/background';

  final MethodChannel _channel;
  final bool _isAndroid;

  /// The service only exists on Android; iOS handles its window in the app
  /// delegate without asking Dart.
  bool get isSupported => _isAndroid;

  /// Ask the OS to run the transfer as a foreground service.
  ///
  /// Returns false when the phone cannot (older Android without the service,
  /// a build without the glue) so the caller can fall back to keeping the
  /// screen on. Never throws: a transfer must not fail because a notification
  /// could not be drawn.
  Future<bool> start({required String label, required int totalBytes}) async {
    if (!_isAndroid) {
      return false;
    }
    try {
      final started = await _channel.invokeMethod<bool>('start', <String, Object?>{
        'label': label,
        'totalBytes': totalBytes,
      });
      return started ?? false;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }

  /// Redraw the ongoing notification with the current progress.
  Future<void> update({required int transferredBytes, required int totalBytes}) async {
    if (!_isAndroid) {
      return;
    }
    try {
      await _channel.invokeMethod<void>('update', <String, Object?>{
        'transferredBytes': transferredBytes,
        'totalBytes': totalBytes,
      });
    } on PlatformException {
      // A failed redraw must never break the transfer.
    } on MissingPluginException {
      // Same.
    }
  }

  /// Remove the notification and let the process be collected again.
  Future<void> stop() async {
    if (!_isAndroid) {
      return;
    }
    try {
      await _channel.invokeMethod<void>('stop');
    } on PlatformException {
      // Nothing to do: the service is going away either way.
    } on MissingPluginException {
      // Same.
    }
  }

  /// Ask for POST_NOTIFICATIONS (Android 13+), which the ongoing notification
  /// needs in order to be visible.
  ///
  /// The service still runs without it; the user simply cannot see progress.
  /// Returns whether permission is granted *now*.
  Future<bool> requestNotificationPermission() async {
    if (!_isAndroid) {
      return false;
    }
    try {
      final granted = await _channel.invokeMethod<bool>('requestNotificationPermission');
      return granted ?? false;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }
}
