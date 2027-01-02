import 'package:bitfast_mobile/src/state/format.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('formatBytes', () {
    test('keeps small sizes in bytes', () {
      expect(formatBytes(0), '0 B');
      expect(formatBytes(999), '999 B');
    });

    test('scales through binary units', () {
      expect(formatBytes(1024), '1.00 KiB');
      expect(formatBytes(1536), '1.50 KiB');
      expect(formatBytes(1024 * 1024), '1.00 MiB');
      expect(formatBytes(5 * 1024 * 1024 * 1024), '5.00 GiB');
    });

    test('drops decimals once the number is big enough to not need them', () {
      expect(formatBytes(150 * 1024 * 1024), '150 MiB');
    });

    test('negative values are shown as unknown', () {
      expect(formatBytes(-1), '—');
    });
  });

  group('formatSpeed', () {
    test('is empty until a speed can be measured', () {
      expect(formatSpeed(0), '—');
      expect(formatSpeed(-5), '—');
    });

    test('uses the same units as sizes, per second', () {
      expect(formatSpeed(1024 * 1024), '1.00 MiB/s');
      expect(formatSpeed(42.5 * 1024 * 1024), '42.5 MiB/s');
    });
  });

  group('formatEta', () {
    test('is empty when the estimate is unknown', () {
      expect(formatEta(null), '—');
      expect(formatEta(-1), '—');
      expect(formatEta(double.nan), '—');
    });

    test('reads as seconds, minutes and hours', () {
      expect(formatEta(9), '9s left');
      expect(formatEta(61), '1m 1s left');
      expect(formatEta(3700), '1h 1m left');
    });
  });

  group('percentOf', () {
    test('clamps to the bar it describes', () {
      expect(percentOf(0, 100), 0);
      expect(percentOf(50, 100), 50);
      expect(percentOf(100, 100), 100);
      expect(percentOf(150, 100), 100);
      expect(percentOf(10, 0), 0);
    });
  });

  group('fingerprints and codes', () {
    test('a fingerprint is grouped for reading but not altered', () {
      final hex = 'a' * 64;
      final grouped = groupFingerprint(hex);
      expect(grouped.split(' ').length, 8);
      expect(grouped.replaceAll(' ', ''), hex);
    });

    test('a short fingerprint is left alone', () {
      expect(groupFingerprint('abc'), 'abc');
    });

    test('a pairing code gets its separators back', () {
      expect(groupPairingCode('ABCDEFGHJKMN'), 'ABCD-EFGH-JKMN');
      expect(groupPairingCode('abcd-efgh-jkmn'), 'ABCD-EFGH-JKMN');
      expect(groupPairingCode('nope'), 'nope');
    });
  });

  group('pairingLinkKind', () {
    test('recognises the encrypted native link', () {
      expect(pairingLinkKind('bitfast://pair?ip=192.168.1.5&port=47823'), 'encrypted');
    });

    test('recognises the unencrypted browser link', () {
      expect(pairingLinkKind('http://192.168.1.5:47823/#p=ABCD-EFGH-JKMN'), 'browser');
    });

    test('refuses anything else', () {
      expect(pairingLinkKind('https://example.com'), 'unknown');
      expect(pairingLinkKind('hello'), 'unknown');
    });
  });
}
