import { describe, expect, it } from 'vitest';
import { pairingCodeFromHash } from '../src/lib/device';

describe('pairingCodeFromHash', () => {
  it('reads the code from the fragment', () => {
    expect(pairingCodeFromHash('#p=ABCD-EFGH-JKMN')).toBe('ABCD-EFGH-JKMN');
    expect(pairingCodeFromHash('#p=abcdefgh')).toBe('ABCDEFGH');
  });

  it('accepts the long form key', () => {
    expect(pairingCodeFromHash('#code=12345678')).toBe('12345678');
  });

  it('ignores empty or too-short fragments', () => {
    expect(pairingCodeFromHash('')).toBeNull();
    expect(pairingCodeFromHash('#')).toBeNull();
    expect(pairingCodeFromHash('#p=abc')).toBeNull();
    expect(pairingCodeFromHash('#p=')).toBeNull();
  });

  it('ignores unrelated fragments', () => {
    expect(pairingCodeFromHash('#section-2')).toBeNull();
  });
});
