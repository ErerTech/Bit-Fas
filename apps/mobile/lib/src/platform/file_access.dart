import 'dart:io';

import 'package:flutter/services.dart';

/// A file the user selected, described by an OS file descriptor.
///
/// The Android side opens a SAF `content://` URI and detaches a descriptor, the
/// iOS side opens a security-scoped URL. Either way the bytes never pass through
/// Dart: the descriptor number goes straight to Rust, which reads it.
class PickedFile {
  const PickedFile({
    required this.fd,
    required this.name,
    required this.sizeBytes,
  });

  final int fd;
  final String name;
  final int sizeBytes;
}

/// Thin wrapper over the platform channel the Kotlin/Swift glue implements.
class FileAccess {
  FileAccess({MethodChannel? channel})
      : _channel = channel ?? const MethodChannel('bitfast/files');

  final MethodChannel _channel;

  /// Ask the user for a file and get its descriptor back.
  ///
  /// Returns `null` when the user cancels. Throws [PlatformException] when the
  /// picker or the provider fails; the UI turns that into a message.
  Future<PickedFile?> pickFile() async {
    if (!Platform.isAndroid && !Platform.isIOS) {
      return null;
    }
    final result = await _channel.invokeMapMethod<String, Object?>('pickFile');
    if (result == null) {
      return null;
    }
    final fd = result['fd'];
    final name = result['name'];
    final size = result['sizeBytes'];
    if (fd is! int || name is! String || size is! int) {
      throw PlatformException(
        code: 'bad_selection',
        message: 'The system file picker returned an incomplete selection.',
      );
    }
    return PickedFile(fd: fd, name: name, sizeBytes: size);
  }

  /// Keep the screen on while a foreground transfer runs.
  ///
  /// This is the whole promise: the socket is not guaranteed to survive the app
  /// being backgrounded. Transfers resume from the last completed chunk when the
  /// app comes back, which is what the resumable design buys us.
  Future<void> keepAwake(bool enabled) async {
    if (!Platform.isAndroid && !Platform.isIOS) {
      return;
    }
    try {
      await _channel.invokeMethod<void>('keepAwake', <String, Object?>{
        'enabled': enabled,
      });
    } on PlatformException {
      // A missing implementation must never break a transfer.
    }
  }
}
