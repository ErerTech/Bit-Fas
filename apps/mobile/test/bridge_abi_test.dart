import 'dart:ffi';

import 'package:bitfast_mobile/src/bridge/bindings.dart';
import 'package:ffi/ffi.dart';
import 'package:flutter_test/flutter_test.dart';

/// Layout tests for the structs that cross the Rust/Dart boundary.
///
/// `bitfast_ffi` declares these with `#[repr(C)]`; if a field is added on one
/// side without the other, these numbers change and the build fails here
/// instead of reading garbage on a phone.
void main() {
  final bool is64Bit = sizeOf<Pointer<Void>>() == 8;

  test('64-bit targets are what the layouts below assume', () {
    // The project targets arm64 Android, arm64 iOS and x86_64 hosts.
    expect(is64Bit, isTrue);
  });

  test('BfFile matches the Rust struct', () {
    // 2 pointers + u64 + pointer
    expect(sizeOf<BfFile>(), 32);
  });

  test('BfFileList matches the Rust struct', () {
    // pointer + usize
    expect(sizeOf<BfFileList>(), 16);
  });

  test('BfProgress matches the Rust struct', () {
    // u64, ptr, i32, i32, u64, u64, f64, f64, ptr, ptr
    expect(sizeOf<BfProgress>(), 80);
    expect(offsetOf<BfProgress>((BfProgress p) => p.transferId), 0);
    expect(offsetOf<BfProgress>((BfProgress p) => p.name), 8);
    expect(offsetOf<BfProgress>((BfProgress p) => p.kind), 16);
    expect(offsetOf<BfProgress>((BfProgress p) => p.status), 20);
    expect(offsetOf<BfProgress>((BfProgress p) => p.transferredBytes), 24);
    expect(offsetOf<BfProgress>((BfProgress p) => p.totalBytes), 32);
    expect(offsetOf<BfProgress>((BfProgress p) => p.bytesPerSec), 40);
    expect(offsetOf<BfProgress>((BfProgress p) => p.etaSeconds), 48);
    expect(offsetOf<BfProgress>((BfProgress p) => p.checksum), 56);
    expect(offsetOf<BfProgress>((BfProgress p) => p.error), 64);
  });

  test('status codes are stable and ordered', () {
    expect(TransferStatus.queued, 0);
    expect(TransferStatus.running, 1);
    expect(TransferStatus.paused, 2);
    expect(TransferStatus.completed, 3);
    expect(TransferStatus.failed, 4);
    expect(TransferStatus.cancelled, 5);
    expect(PairPhase.paired, 3);
    expect(TransferKind.download, 0);
    expect(TransferKind.upload, 1);
    expect(TransferAction.pause, 1);
    expect(TransferAction.resume, 2);
    expect(TransferAction.cancel, 3);
  });

  test('the Dart side expects bridge ABI 1', () {
    expect(BitfastBridge.supportedAbiVersion, 1);
  });
}
