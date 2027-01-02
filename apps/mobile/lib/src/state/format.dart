/// Formatting helpers. Pure functions only, so `flutter test` can cover them
/// without a device or a Rust library.
library;

/// Human readable size in binary units, the way file managers show it.
String formatBytes(int bytes) {
  if (bytes < 0) {
    return '—';
  }
  if (bytes < 1024) {
    return '$bytes B';
  }
  const units = <String>['KiB', 'MiB', 'GiB', 'TiB'];
  var value = bytes / 1024;
  var unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  final digits = value >= 100 ? 0 : (value >= 10 ? 1 : 2);
  return '${value.toStringAsFixed(digits)} ${units[unit]}';
}

/// Throughput with the same unit scale as [formatBytes], per second.
String formatSpeed(double bytesPerSec) {
  if (bytesPerSec <= 0) {
    return '—';
  }
  return '${formatBytes(bytesPerSec.round())}/s';
}

/// Remaining time. `null` and negative values mean "not known yet".
String formatEta(double? seconds) {
  if (seconds == null || seconds.isNaN || seconds.isInfinite || seconds < 0) {
    return '—';
  }
  final total = seconds.round();
  if (total < 60) {
    return '${total}s left';
  }
  final minutes = total ~/ 60;
  final rest = total % 60;
  if (minutes < 60) {
    return '${minutes}m ${rest}s left';
  }
  final hours = minutes ~/ 60;
  return '${hours}h ${minutes % 60}m left';
}

/// Percentage for a progress bar, clamped to 0-100.
int percentOf(int transferred, int total) {
  if (total <= 0) {
    return 0;
  }
  final value = (transferred * 100) ~/ total;
  return value.clamp(0, 100);
}

/// A 64 character hex digest in groups of eight, for the UI only.
String groupFingerprint(String hex) {
  if (hex.length != 64) {
    return hex;
  }
  final buffer = StringBuffer();
  for (var index = 0; index < hex.length; index += 8) {
    if (index > 0) {
      buffer.write(' ');
    }
    buffer.write(hex.substring(index, index + 8));
  }
  return buffer.toString();
}

/// A 12 character pairing code with separators, e.g. `ABCD-EFGH-JKMN`.
String groupPairingCode(String code) {
  final cleaned = code.replaceAll(RegExp('[^A-Za-z0-9]'), '').toUpperCase();
  if (cleaned.length != 12) {
    return code;
  }
  return '${cleaned.substring(0, 4)}-${cleaned.substring(4, 8)}-${cleaned.substring(8)}';
}

/// What kind of pairing link this is, without trusting it yet.
///
/// The real validation happens in Rust: only the `bitfast://` form carries a
/// certificate fingerprint, and this helper exists so the UI can say so before
/// the app hands the string over.
String pairingLinkKind(String raw) {
  final link = raw.trim();
  if (link.startsWith('bitfast://pair')) {
    return 'encrypted';
  }
  if (link.startsWith('http://')) {
    return 'browser';
  }
  return 'unknown';
}
