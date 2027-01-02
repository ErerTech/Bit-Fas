import 'package:bitfast_mobile/src/bridge/bindings.dart';
import 'package:bitfast_mobile/src/platform/background_transfer.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

TransferSnapshot snapshot({
  int id = 1,
  int status = TransferStatus.running,
  int transferred = 0,
  int total = 1000,
  String name = 'video.mp4',
}) {
  return TransferSnapshot(
    transferId: id,
    name: name,
    kind: TransferKind.download,
    status: status,
    transferredBytes: transferred,
    totalBytes: total,
    bytesPerSec: 0,
    etaSeconds: -1,
  );
}

void main() {
  group('BackgroundTransferPolicy', () {
    test('says nothing while no transfer is running', () {
      final policy = BackgroundTransferPolicy();
      expect(policy.apply(const <TransferSnapshot>[], Duration.zero), isNull);
      expect(
        policy.apply(<TransferSnapshot>[snapshot(status: TransferStatus.completed)], Duration.zero),
        isNull,
      );
    });

    test('starts the service for a queued transfer', () {
      final policy = BackgroundTransferPolicy();
      final command = policy.apply(
        <TransferSnapshot>[snapshot(status: TransferStatus.queued, total: 4096)],
        Duration.zero,
      );
      expect(command, isNotNull);
      expect(command!.call, BackgroundTransferCall.start);
      expect(command.label, 'video.mp4');
      expect(command.totalBytes, 4096);
      expect(policy.serviceRunning, isTrue);
    });

    test('redraws only after both the interval and the percentage step', () {
      final policy = BackgroundTransferPolicy(
        minimumInterval: const Duration(milliseconds: 500),
        minimumPercentStep: 1,
      );
      expect(policy.apply(<TransferSnapshot>[snapshot(total: 1000)], Duration.zero)!.call,
          BackgroundTransferCall.start);

      // 1% but too soon.
      expect(policy.apply(<TransferSnapshot>[snapshot(transferred: 10, total: 1000)],
          const Duration(milliseconds: 200)), isNull);
      // Late enough, but nothing moved.
      expect(policy.apply(<TransferSnapshot>[snapshot(total: 1000)],
          const Duration(milliseconds: 900)), isNull);
      // 1% and 900 ms in: redraw.
      final command = policy.apply(<TransferSnapshot>[snapshot(transferred: 10, total: 1000)],
          const Duration(milliseconds: 900));
      expect(command, isNotNull);
      expect(command!.call, BackgroundTransferCall.update);
      expect(command.transferredBytes, 10);
      // Immediately after a redraw, 1% more is still too soon.
      expect(policy.apply(<TransferSnapshot>[snapshot(transferred: 20, total: 1000)],
          const Duration(milliseconds: 1000)), isNull);
    });

    test('ignores sub-percent movement however long it waits', () {
      final policy = BackgroundTransferPolicy(minimumInterval: Duration.zero);
      policy.apply(<TransferSnapshot>[snapshot(total: 1_000_000)], Duration.zero);
      expect(
        policy.apply(<TransferSnapshot>[snapshot(transferred: 5000, total: 1_000_000)],
            const Duration(seconds: 30)),
        isNull,
      );
      final command = policy.apply(
        <TransferSnapshot>[snapshot(transferred: 20000, total: 1_000_000)],
        const Duration(seconds: 31),
      );
      expect(command?.call, BackgroundTransferCall.update);
    });

    test('stops the service when the last transfer ends', () {
      final policy = BackgroundTransferPolicy();
      policy.apply(<TransferSnapshot>[snapshot()], Duration.zero);
      final command = policy.apply(
        <TransferSnapshot>[snapshot(status: TransferStatus.completed, transferred: 1000)],
        const Duration(seconds: 1),
      );
      expect(command?.call, BackgroundTransferCall.stop);
      expect(policy.serviceRunning, isFalse);
      // And nothing more afterwards.
      expect(
        policy.apply(<TransferSnapshot>[snapshot(status: TransferStatus.completed)],
            const Duration(seconds: 2)),
        isNull,
      );
    });

    test('a paused transfer releases the service', () {
      final policy = BackgroundTransferPolicy();
      policy.apply(<TransferSnapshot>[snapshot()], Duration.zero);
      final command = policy.apply(
        <TransferSnapshot>[snapshot(status: TransferStatus.paused, transferred: 400)],
        const Duration(seconds: 1),
      );
      expect(command?.call, BackgroundTransferCall.stop);
    });

    test('a refused service is never asked for again', () {
      final policy = BackgroundTransferPolicy()..disable();
      expect(policy.apply(<TransferSnapshot>[snapshot()], Duration.zero), isNull);
      expect(policy.isDisabled, isTrue);
      expect(policy.serviceRunning, isFalse);
    });
  });

  group('BackgroundTransfer channel', () {
    TestWidgetsFlutterBinding.ensureInitialized();

    const channel = MethodChannel(BackgroundTransfer.channelName);
    final calls = <MethodCall>[];
    var granted = true;

    setUp(() {
      calls.clear();
      granted = true;
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, (call) async {
        calls.add(call);
        if (call.method == 'requestNotificationPermission') {
          return granted;
        }
        if (call.method == 'start') {
          return true;
        }
        return null;
      });
    });

    tearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null);
    });

    test('does nothing on a platform without the service', () async {
      final transfer = BackgroundTransfer(channel: channel, isAndroid: false);
      expect(transfer.isSupported, isFalse);
      expect(await transfer.start(label: 'a', totalBytes: 1), isFalse);
      await transfer.update(transferredBytes: 1, totalBytes: 2);
      await transfer.stop();
      expect(calls, isEmpty);
    });

    test('forwards start, update and stop with their arguments', () async {
      final transfer = BackgroundTransfer(channel: channel, isAndroid: true);
      expect(await transfer.start(label: 'photo.jpg', totalBytes: 2048), isTrue);
      await transfer.update(transferredBytes: 1024, totalBytes: 2048);
      await transfer.stop();
      expect(calls.map((call) => call.method).toList(), <String>['start', 'update', 'stop']);
      expect(call_argument(calls[0]), <String, Object?>{'label': 'photo.jpg', 'totalBytes': 2048});
      expect(call_argument(calls[1]),
          <String, Object?>{'transferredBytes': 1024, 'totalBytes': 2048});
    });

    test('a missing glue is not an error', () async {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null);
      final transfer = BackgroundTransfer(channel: channel, isAndroid: true);
      expect(await transfer.start(label: 'a', totalBytes: 1), isFalse);
      await transfer.stop();
    });

    test('a platform error is swallowed', () async {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, (call) async {
        throw PlatformException(code: 'boom');
      });
      final transfer = BackgroundTransfer(channel: channel, isAndroid: true);
      expect(await transfer.start(label: 'a', totalBytes: 1), isFalse);
      await transfer.update(transferredBytes: 0, totalBytes: 1);
      await transfer.stop();
    });

    test('reports whether notifications are visible', () async {
      final transfer = BackgroundTransfer(channel: channel, isAndroid: true);
      expect(await transfer.requestNotificationPermission(), isTrue);
      granted = false;
      expect(await transfer.requestNotificationPermission(), isFalse);
    });
  });
}

Map<String, Object?> call_argument(MethodCall call) =>
    (call.arguments as Map<Object?, Object?>).cast<String, Object?>();
