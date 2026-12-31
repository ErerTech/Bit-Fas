// Human-readable formatting.
//
// Every size uses IEC binary units (KiB, MiB, GiB) and says so, so "MiB/s" can
// never be mistaken for a marketing "megabytes per second" number.

const UNITS = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB'] as const;

/** Format a byte count as `12.3 MiB`. */
export function formatBytes(bytes: number, fractionDigits = 1): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = unit === 1 && value >= 100 ? 0 : fractionDigits;
  return `${value.toFixed(digits)} ${UNITS[unit]}`;
}

/** Format a measured throughput as `4.7 MiB/s` (or `—` when not yet known). */
export function formatSpeed(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 1) return '—';
  return `${formatBytes(bytesPerSecond)}/s`;
}

/** `45 s`, `2 min 05 s`, `1 h 12 min`. */
export function formatDuration(totalSeconds: number): string {
  if (!Number.isFinite(totalSeconds) || totalSeconds < 0) return '—';
  const seconds = Math.round(totalSeconds);
  if (seconds < 60) return `${seconds} s`;
  if (seconds < 3600) {
    const minutes = Math.floor(seconds / 60);
    const rest = seconds % 60;
    return `${minutes} min ${String(rest).padStart(2, '0')} s`;
  }
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.round((seconds % 3600) / 60);
  return `${hours} h ${String(minutes).padStart(2, '0')} min`;
}

/** Remaining time label for a progress row. */
export function formatEta(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined) return 'calculating…';
  if (seconds <= 0) return '—';
  return `≈ ${formatDuration(seconds)} left`;
}

/** Percentage 0-100, clamped. */
export function percent(transferred: number, total: number): number {
  if (!Number.isFinite(transferred) || !Number.isFinite(total) || total <= 0) return 0;
  return Math.min(100, Math.max(0, (transferred / total) * 100));
}

/** Shorten a BLAKE3 hex digest for display. */
export function shortChecksum(checksum: string, take = 16): string {
  if (checksum.length <= take) return checksum;
  return `${checksum.slice(0, take)}…`;
}

/** `3 files · 1.2 GiB` style summary. */
export function formatCount(count: number, singular: string, plural = `${singular}s`): string {
  return `${count} ${count === 1 ? singular : plural}`;
}
