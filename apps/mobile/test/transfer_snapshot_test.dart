import 'package:bitfast_mobile/src/bridge/bindings.dart';
import 'package:flutter_test/flutter_test.dart';

TransferSnapshot snapshot({
  int status = TransferStatus.running,
  int transferred = 0,
  int total = 0,
  int kind = TransferKind.download,
  double bytesPerSec = 0,
  double eta = -1,
  String? checksum,
  String? error,
}) {
  return TransferSnapshot(
    transferId: 1,
    name: 'file.bin',
    kind: kind,
    status: status,
    transferredBytes: transferred,
    totalBytes: total,
    bytesPerSec: bytesPerSec,
    etaSeconds: eta,
    checksum: checksum,
    error: error,
  );
}

void main() {
  group('fraction', () {
    test('is zero until the size is known', () {
      expect(snapshot(transferred: 10, total: 0).fraction, 0);
    });

    test('never exceeds one even if the host over-reports', () {
      expect(snapshot(transferred: 200, total: 100).fraction, 1.0);
    });

    test('is proportional otherwise', () {
      expect(snapshot(transferred: 25, total: 100).fraction, 0.25);
    });
  });

  group('states', () {
    test('terminal states are the three that will not move again', () {
      for (final int status in <int>[
        TransferStatus.completed,
        TransferStatus.failed,
        TransferStatus.cancelled,
      ]) {
        expect(snapshot(status: status).isTerminal, isTrue);
      }
      for (final int status in <int>[
        TransferStatus.queued,
        TransferStatus.running,
        TransferStatus.paused,
      ]) {
        expect(snapshot(status: status).isTerminal, isFalse);
      }
    });

    test('every status has a label, and unknown codes stay honest', () {
      expect(TransferStatus.label(TransferStatus.running), 'Transferring');
      expect(TransferStatus.label(TransferStatus.paused), 'Paused');
      expect(TransferStatus.label(99), 'Unknown');
    });

    test('direction comes from the kind', () {
      expect(snapshot(kind: TransferKind.upload).isUpload, isTrue);
      expect(snapshot(kind: TransferKind.download).isUpload, isFalse);
    });
  });
}
