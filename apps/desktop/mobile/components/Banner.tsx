import type { ReactNode } from 'react';

type Tone = 'info' | 'warning' | 'error' | 'success';

const TONES: Record<Tone, string> = {
  info: 'border-ink-200 bg-white text-ink-700',
  warning: 'border-amber-300 bg-amber-50 text-amber-900',
  error: 'border-red-300 bg-red-50 text-red-900',
  success: 'border-brand-300 bg-brand-50 text-brand-900',
};

interface BannerProps {
  tone?: Tone;
  title?: string;
  children?: ReactNode;
  /** Announced by screen readers when set. */
  live?: 'polite' | 'assertive';
}

export function Banner({ tone = 'info', title, children, live }: BannerProps) {
  return (
    <div
      className={`rounded-2xl border p-3 text-sm ${TONES[tone]}`}
      role={live ? 'status' : undefined}
      aria-live={live}
    >
      {title ? <p className="font-semibold">{title}</p> : null}
      {children ? <div className={title ? 'mt-1' : ''}>{children}</div> : null}
    </div>
  );
}
