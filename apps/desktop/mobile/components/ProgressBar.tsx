import { percent } from '../../src/lib/format';

interface ProgressBarProps {
  transferred: number;
  total: number;
  /** Accessible description, e.g. "Uploading holiday.jpg". */
  label: string;
  tone?: 'brand' | 'danger';
  /** A zero-byte upload is "complete" without ever moving a byte. */
  completed?: boolean;
}

export function ProgressBar({
  transferred,
  total,
  label,
  tone = 'brand',
  completed = false,
}: ProgressBarProps) {
  // `percent` already refuses to divide by zero; an empty file shows 0% while it
  // is being verified and 100% once the host has confirmed it.
  const value = total <= 0 ? (completed ? 100 : 0) : percent(transferred, total);
  return (
    <div
      className="progress-track"
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(value)}
      aria-valuetext={`${Math.round(value)} percent`}
    >
      <div
        className={`h-full rounded-full transition-[width] duration-200 ease-out ${
          tone === 'danger' ? 'bg-red-500' : 'bg-brand-500'
        }`}
        style={{ width: `${value}%` }}
      />
    </div>
  );
}
