import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';

/// Status codes the Rust bridge uses. They are part of the C ABI, not an enum
/// in Dart, because the values cross the boundary as plain integers.
class TransferStatus {
  static const int queued = 0;
  static const int running = 1;
  static const int paused = 2;
  static const int completed = 3;
  static const int failed = 4;
  static const int cancelled = 5;

  static String label(int status) {
    switch (status) {
      case queued:
        return 'Queued';
      case running:
        return 'Transferring';
      case paused:
        return 'Paused';
      case completed:
        return 'Done';
      case failed:
        return 'Failed';
      case cancelled:
        return 'Cancelled';
      default:
        return 'Unknown';
    }
  }

  static bool isTerminal(int status) =>
      status == completed || status == failed || status == cancelled;
}

/// Pairing phases, mirroring `PairPhase` in the Rust bridge.
class PairPhase {
  static const int idle = 0;
  static const int connecting = 1;
  static const int waitingForApproval = 2;
  static const int paired = 3;
  static const int denied = 4;
  static const int failed = 5;
  static const int stopped = 6;
}

/// Direction of a transfer.
class TransferKind {
  static const int download = 0;
  static const int upload = 1;
}

/// Control actions accepted by `bf_client_control`.
class TransferAction {
  static const int pause = 1;
  static const int resume = 2;
  static const int cancel = 3;
}

/// `BfFile` from the Rust bridge.
final class BfFile extends Struct {
  external Pointer<Utf8> id;
  external Pointer<Utf8> name;

  @Uint64()
  external int sizeBytes;

  external Pointer<Utf8> mime;
}

/// `BfFileList` from the Rust bridge.
final class BfFileList extends Struct {
  external Pointer<BfFile> files;

  @Size()
  external int count;
}

/// `BfProgress` from the Rust bridge.
///
/// This is the whole progress contract: small integers, a measured speed, the
/// BLAKE3 the Rust side computed. No file contents and no paths.
final class BfProgress extends Struct {
  @Uint64()
  external int transferId;

  external Pointer<Utf8> name;

  @Int32()
  external int kind;

  @Int32()
  external int status;

  @Uint64()
  external int transferredBytes;

  @Uint64()
  external int totalBytes;

  @Double()
  external double bytesPerSec;

  @Double()
  external double etaSeconds;

  external Pointer<Utf8> checksum;

  external Pointer<Utf8> error;
}

/// One shared file on the host, copied out of Rust-owned memory.
class RemoteFile {
  const RemoteFile({
    required this.id,
    required this.name,
    required this.sizeBytes,
    required this.mime,
  });

  final String id;
  final String name;
  final int sizeBytes;
  final String mime;
}

/// One progress sample, copied out of Rust-owned memory.
class TransferSnapshot {
  const TransferSnapshot({
    required this.transferId,
    required this.name,
    required this.kind,
    required this.status,
    required this.transferredBytes,
    required this.totalBytes,
    required this.bytesPerSec,
    required this.etaSeconds,
    this.checksum,
    this.error,
  });

  final int transferId;
  final String name;
  final int kind;
  final int status;
  final int transferredBytes;
  final int totalBytes;
  final double bytesPerSec;

  /// Negative when the bridge does not know yet.
  final double etaSeconds;
  final String? checksum;
  final String? error;

  bool get isTerminal => TransferStatus.isTerminal(status);
  bool get isUpload => kind == TransferKind.upload;

  double get fraction {
    if (totalBytes <= 0) {
      return 0;
    }
    final value = transferredBytes / totalBytes;
    return value.clamp(0.0, 1.0);
  }
}

/// Thrown when the Rust bridge reports a failure.
class BitfastException implements Exception {
  BitfastException(this.code, this.message);

  final int code;
  final String message;

  @override
  String toString() => message;
}

// ---------------------------------------------------------------------------
// Native signatures
// ---------------------------------------------------------------------------

typedef _ClientNewNative = Pointer<Void> Function(
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Pointer<Utf8>>,
);
typedef _ClientVoidNative = Void Function(Pointer<Void>);
typedef _ClientIntNative = Int32 Function(Pointer<Void>);
typedef _ClientStringNative = Pointer<Utf8> Function(Pointer<Void>);
typedef _ClientControlNative = Int32 Function(Pointer<Void>, Uint64, Int32);
typedef _ClientProgressNative = Pointer<BfProgress> Function(
  Pointer<Void>,
  Uint64,
);
typedef _ClientFilesNative = Pointer<BfFileList> Function(Pointer<Void>);
typedef _ClientSendPathNative = Uint64 Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Pointer<Pointer<Utf8>>,
);
typedef _ClientSendFdNative = Uint64 Function(
  Pointer<Void>,
  Int32,
  Pointer<Utf8>,
  Uint64,
  Pointer<Pointer<Utf8>>,
);
typedef _ClientDownloadNative = Uint64 Function(
  Pointer<Void>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Pointer<Utf8>>,
);
typedef _FreeNative = Void Function(Pointer<Utf8>);
typedef _FreeFilesNative = Void Function(Pointer<BfFileList>);
typedef _FreeProgressNative = Void Function(Pointer<BfProgress>);
typedef _AbiVersionNative = Uint32 Function();

/// The Dart side of the C ABI.
///
/// Every string that comes back is copied into Dart and the Rust allocation is
/// freed immediately; the app never keeps a pointer to Rust memory.
class BitfastBridge {
  BitfastBridge._(DynamicLibrary library)
      : _clientNew = library
            .lookupFunction<_ClientNewNative, _ClientNewDart>('bf_client_new'),
        _clientFree = library.lookupFunction<_ClientVoidNative, void Function(Pointer<Void>)>(
          'bf_client_free',
        ),
        _startPairing = library
            .lookupFunction<_ClientIntNative, int Function(Pointer<Void>)>(
              'bf_client_start_pairing',
            ),
        _phase = library.lookupFunction<_ClientIntNative, int Function(Pointer<Void>)>(
          'bf_client_phase',
        ),
        _refreshFiles = library.lookupFunction<_ClientIntNative, int Function(Pointer<Void>)>(
          'bf_client_refresh_files',
        ),
        _files = library
            .lookupFunction<_ClientFilesNative, Pointer<BfFileList> Function(Pointer<Void>)>(
              'bf_client_files',
            ),
        _progress = library
            .lookupFunction<_ClientProgressNative, Pointer<BfProgress> Function(Pointer<Void>, int)>(
              'bf_client_progress',
            ),
        _control = library
            .lookupFunction<_ClientControlNative, int Function(Pointer<Void>, int, int)>(
              'bf_client_control',
            ),
        _sendPath = library
            .lookupFunction<_ClientSendPathNative, int Function(Pointer<Void>, Pointer<Utf8>, Pointer<Pointer<Utf8>>)>(
              'bf_client_send_path',
            ),
        _sendFd = library
            .lookupFunction<_ClientSendFdNative, int Function(Pointer<Void>, int, Pointer<Utf8>, int, Pointer<Pointer<Utf8>>)>(
              'bf_client_send_fd',
            ),
        _download = library
            .lookupFunction<_ClientDownloadNative, int Function(Pointer<Void>, Pointer<Utf8>, Pointer<Utf8>, Pointer<Pointer<Utf8>>)>(
              'bf_client_download',
            ),
        _hostName = library
            .lookupFunction<_ClientStringNative, Pointer<Utf8> Function(Pointer<Void>)>(
              'bf_client_host_name',
            ),
        _address = library
            .lookupFunction<_ClientStringNative, Pointer<Utf8> Function(Pointer<Void>)>(
              'bf_client_address',
            ),
        _fingerprint = library
            .lookupFunction<_ClientStringNative, Pointer<Utf8> Function(Pointer<Void>)>(
              'bf_client_fingerprint',
            ),
        _lastError = library
            .lookupFunction<_ClientStringNative, Pointer<Utf8> Function(Pointer<Void>)>(
              'bf_client_last_error',
            ),
        _stringFree = library.lookupFunction<_FreeNative, void Function(Pointer<Utf8>)>(
          'bf_string_free',
        ),
        _filesFree = library
            .lookupFunction<_FreeFilesNative, void Function(Pointer<BfFileList>)>(
              'bf_file_list_free',
            ),
        _progressFree = library
            .lookupFunction<_FreeProgressNative, void Function(Pointer<BfProgress>)>(
              'bf_progress_free',
            ),
        _abiVersion = library.lookupFunction<_AbiVersionNative, int Function()>(
          'bf_abi_version',
        );

  /// Open the bridge library. Throws when the Rust library is not packaged for
  /// this build, which the UI turns into a clear "rebuild with the Rust core"
  /// message instead of a crash.
  factory BitfastBridge.open() {
    final library = _openLibrary();
    final bridge = BitfastBridge._(library);
    final version = bridge._abiVersion();
    if (version != supportedAbiVersion) {
      throw BitfastException(
        7,
        'This app was built against bridge ABI $supportedAbiVersion but the '
        'bundled Rust library speaks ABI $version.',
      );
    }
    return bridge;
  }

  /// ABI version this Dart code expects.
  static const int supportedAbiVersion = 1;

  static DynamicLibrary _openLibrary() {
    if (Platform.isAndroid) {
      return DynamicLibrary.open('libbitfast_ffi.so');
    }
    if (Platform.isIOS) {
      // Statically linked into the app bundle.
      return DynamicLibrary.process();
    }
    if (Platform.isMacOS) {
      return DynamicLibrary.open('libbitfast_ffi.dylib');
    }
    if (Platform.isLinux) {
      return DynamicLibrary.open('libbitfast_ffi.so');
    }
    if (Platform.isWindows) {
      return DynamicLibrary.open('bitfast_ffi.dll');
    }
    throw BitfastException(7, 'Unsupported platform for the Bit-Fast bridge.');
  }

  final Pointer<Void> Function(Pointer<Utf8>, Pointer<Utf8>, Pointer<Utf8>, Pointer<Pointer<Utf8>>)
      _clientNew;
  final void Function(Pointer<Void>) _clientFree;
  final int Function(Pointer<Void>) _startPairing;
  final int Function(Pointer<Void>) _phase;
  final int Function(Pointer<Void>) _refreshFiles;
  final Pointer<BfFileList> Function(Pointer<Void>) _files;
  final Pointer<BfProgress> Function(Pointer<Void>, int) _progress;
  final int Function(Pointer<Void>, int, int) _control;
  final int Function(Pointer<Void>, Pointer<Utf8>, Pointer<Pointer<Utf8>>) _sendPath;
  final int Function(Pointer<Void>, int, Pointer<Utf8>, int, Pointer<Pointer<Utf8>>) _sendFd;
  final int Function(Pointer<Void>, Pointer<Utf8>, Pointer<Utf8>, Pointer<Pointer<Utf8>>) _download;
  final Pointer<Utf8> Function(Pointer<Void>) _hostName;
  final Pointer<Utf8> Function(Pointer<Void>) _address;
  final Pointer<Utf8> Function(Pointer<Void>) _fingerprint;
  final Pointer<Utf8> Function(Pointer<Void>) _lastError;
  final void Function(Pointer<Utf8>) _stringFree;
  final void Function(Pointer<BfFileList>) _filesFree;
  final void Function(Pointer<BfProgress>) _progressFree;
  final int Function() _abiVersion;

  /// Create a client from a `bitfast://pair?...` link.
  ///
  /// A plain `http://` browser link is refused by the Rust side: it carries no
  /// certificate fingerprint, so there would be nothing to pin.
  Pointer<Void> create(String link, String deviceName, String platform) {
    final errorSlot = calloc<Pointer<Utf8>>();
    final linkPtr = link.toNativeUtf8();
    final namePtr = deviceName.toNativeUtf8();
    final platformPtr = platform.toNativeUtf8();
    try {
      final client = _clientNew(linkPtr, namePtr, platformPtr, errorSlot);
      if (client == nullptr) {
        throw BitfastException(1, _takeError(errorSlot));
      }
      return client;
    } finally {
      calloc.free(linkPtr);
      calloc.free(namePtr);
      calloc.free(platformPtr);
      calloc.free(errorSlot);
    }
  }

  /// Begin the TLS pairing handshake. Returns immediately.
  void startPairing(Pointer<Void> client) => _startPairing(client);

  /// `0` idle … `3` paired.
  int phase(Pointer<Void> client) => _phase(client);

  void refreshFiles(Pointer<Void> client) => _refreshFiles(client);

  List<RemoteFile> files(Pointer<Void> client) {
    final list = _files(client);
    if (list == nullptr) {
      return const <RemoteFile>[];
    }
    try {
      final count = list.ref.count;
      final files = <RemoteFile>[];
      final entries = list.ref.files;
      for (var index = 0; index < count; index++) {
        final entry = entries.elementAt(index).ref;
        files.add(
          RemoteFile(
            id: _take(entry.id),
            name: _take(entry.name),
            sizeBytes: entry.sizeBytes,
            mime: _take(entry.mime),
          ),
        );
      }
      return files;
    } finally {
      _filesFree(list);
    }
  }

  TransferSnapshot? progress(Pointer<Void> client, int transferId) {
    final progress = _progress(client, transferId);
    if (progress == nullptr) {
      return null;
    }
    try {
      final sample = progress.ref;
      return TransferSnapshot(
        transferId: sample.transferId,
        name: _peek(sample.name),
        kind: sample.kind,
        status: sample.status,
        transferredBytes: sample.transferredBytes,
        totalBytes: sample.totalBytes,
        bytesPerSec: sample.bytesPerSec,
        etaSeconds: sample.etaSeconds,
        checksum: _peekOptional(sample.checksum),
        error: _peekOptional(sample.error),
      );
    } finally {
      _progressFree(progress);
    }
  }

  void control(Pointer<Void> client, int transferId, int action) {
    final result = _control(client, transferId, action);
    if (result != 0) {
      throw BitfastException(result, 'The transfer is no longer available.');
    }
  }

  int sendPath(Pointer<Void> client, String path) {
    final errorSlot = calloc<Pointer<Utf8>>();
    final pathPtr = path.toNativeUtf8();
    try {
      final id = _sendPath(client, pathPtr, errorSlot);
      if (id == 0) {
        throw BitfastException(5, _takeError(errorSlot));
      }
      return id;
    } finally {
      calloc.free(pathPtr);
      calloc.free(errorSlot);
    }
  }

  int sendFd(Pointer<Void> client, int fd, String name, int sizeBytes) {
    final errorSlot = calloc<Pointer<Utf8>>();
    final namePtr = name.toNativeUtf8();
    try {
      final id = _sendFd(client, fd, namePtr, sizeBytes, errorSlot);
      if (id == 0) {
        throw BitfastException(5, _takeError(errorSlot));
      }
      return id;
    } finally {
      calloc.free(namePtr);
      calloc.free(errorSlot);
    }
  }

  int download(Pointer<Void> client, String fileId, String destinationPath) {
    final errorSlot = calloc<Pointer<Utf8>>();
    final idPtr = fileId.toNativeUtf8();
    final destinationPtr = destinationPath.toNativeUtf8();
    try {
      final id = _download(client, idPtr, destinationPtr, errorSlot);
      if (id == 0) {
        throw BitfastException(5, _takeError(errorSlot));
      }
      return id;
    } finally {
      calloc.free(idPtr);
      calloc.free(destinationPtr);
      calloc.free(errorSlot);
    }
  }

  String? hostName(Pointer<Void> client) => _peekOptional(_hostName(client));

  String address(Pointer<Void> client) => _peek(_address(client));

  String fingerprint(Pointer<Void> client) => _peek(_fingerprint(client));

  String? lastError(Pointer<Void> client) => _peekOptional(_lastError(client));

  void close(Pointer<Void> client) => _clientFree(client);

  /// Copy a Rust string into Dart and free the Rust allocation.
  String _take(Pointer<Utf8> pointer) {
    if (pointer == nullptr) {
      return '';
    }
    try {
      return pointer.toDartString();
    } finally {
      _stringFree(pointer);
    }
  }

  /// Read a Rust string without freeing it (the owning struct frees it).
  String _peek(Pointer<Utf8> pointer) =>
      pointer == nullptr ? '' : pointer.toDartString();

  String? _peekOptional(Pointer<Utf8> pointer) =>
      pointer == nullptr ? null : pointer.toDartString();

  String _takeError(Pointer<Pointer<Utf8>> slot) {
    final message = slot.value;
    if (message == nullptr) {
      return 'The transfer could not be started.';
    }
    try {
      return message.toDartString();
    } finally {
      _stringFree(message);
    }
  }
}

// ---------------------------------------------------------------------------
// Dart-side typedefs (identical to the native ones; kept for readability)
// ---------------------------------------------------------------------------

typedef _ClientNewDart = Pointer<Void> Function(
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Utf8>,
  Pointer<Pointer<Utf8>>,
);
