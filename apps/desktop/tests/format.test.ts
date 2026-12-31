import { describe, expect, it } from 'vitest';
import {
  formatBytes,
  formatDuration,
  formatEta,
  formatSpeed,
  percent,
  shortChecksum,
} from '../src/lib/format';

describe('formatBytes', () => {
  it('keeps small values in bytes', () => {
    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(999)).toBe('999 B');
  });

  it('uses IEC binary units and labels them', () => {
    expect(formatBytes(1024)).toBe('1.0 KiB');
    expect(formatBytes(1024 * 1024)).toBe('1.0 MiB');
    expect(formatBytes(5 * 1024 * 1024 * 1024)).toBe('5.0 GiB');
    expect(formatBytes(2.5 * 1024 * 1024)).toBe('2.5 MiB');
  });

  it('drops the decimal for large three digit values', () => {
    expect(formatBytes(150 * 1024)).toBe('150 KiB');
  });

  it('handles nonsense input', () => {
    expect(formatBytes(Number.NaN)).toBe('—');
    expect(formatBytes(-1)).toBe('—');
  });
});

describe('formatSpeed', () => {
  it('shows a measured speed with an explicit per-second unit', () => {
    expect(formatSpeed(0)).toBe('—');
    expect(formatSpeed(1)).toBe('—');
    expect(formatSpeed(1024 * 1024)).toBe('1.0 MiB/s');
    expect(formatSpeed(12.5 * 1024 * 1024)).toBe('12.5 MiB/s');
  });
});

describe('formatDuration / formatEta', () => {
  it('formats seconds, minutes and hours', () => {
    expect(formatDuration(45)).toBe('45 s');
    expect(formatDuration(125)).toBe('2 min 05 s');
    expect(formatDuration(3600 + 12 * 60)).toBe('1 h 12 min');
  });

  it('labels unknown ETAs instead of guessing', () => {
    expect(formatEta(null)).toBe('calculating…');
    expect(formatEta(undefined)).toBe('calculating…');
    expect(formatEta(0)).toBe('—');
    expect(formatEta(95)).toBe('≈ 1 min 35 s left');
  });
});

describe('percent', () => {
  it('clamps to 0..100', () => {
    expect(percent(0, 100)).toBe(0);
    expect(percent(50, 100)).toBe(50);
    expect(percent(200, 100)).toBe(100);
    expect(percent(5, 0)).toBe(0);
  });
});

describe('shortChecksum', () => {
  it('truncates long digests', () => {
    expect(shortChecksum('abcdef0123456789abcdef', 8)).toBe('abcdef01…');
    expect(shortChecksum('abc', 8)).toBe('abc');
  });
});
