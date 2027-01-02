import { useEffect, useMemo, useState } from 'react';
import type { SessionInfo } from '../lib/desktop';
import { Banner } from './Banner';

interface ActiveSessionProps {
  info: SessionInfo;
  autoAcceptUploads: boolean;
  busy: boolean;
  onRefreshCode: () => void;
  onToggleAutoAccept: (enabled: boolean) => void;
  onOpenFolder: () => void;
  onStop: () => void;
}

export function ActiveSession({
  info,
  autoAcceptUploads,
  busy,
  onRefreshCode,
  onToggleAutoAccept,
  onOpenFolder,
  onStop,
}: ActiveSessionProps) {
  const [now, setNow] = useState(() => Date.now());
  const [copied, setCopied] = useState<'link' | 'code' | null>(null);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  const remainingSeconds = Math.max(0, Math.round((info.pairing_expires_at_ms - now) / 1000));
  const expired = remainingSeconds <= 0;
  const sessionRemaining = Math.max(0, Math.round((info.session_expires_at_ms - now) / 1000));

  const qrSvg = useMemo(() => (info.qr_svg.trim().startsWith('<svg') ? info.qr_svg : ''), [info.qr_svg]);
  const groupedCode = useMemo(
    () =>
      (info.pairing_code.match(/.{1,4}/g) ?? [info.pairing_code]).join('-'),
    [info.pairing_code],
  );

  const copy = async (text: string, which: 'link' | 'code') => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(which);
      window.setTimeout(() => setCopied(null), 2000);
    } catch {
      setCopied(null);
    }
  };

  return (
    <section className="card p-6">
      <div className="flex items-start justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold">Scan to connect</h2>
          <p className="text-sm text-ink-600">
            Point the phone camera at the QR code, or type the address and pairing code.
          </p>
        </div>
        <span className="chip bg-brand-100 text-brand-800">{info.host_name}</span>
      </div>

      <div className="mt-5 flex justify-center">
        {qrSvg ? (
          <div
            className="rounded-2xl border border-ink-200 bg-white p-3 [&>svg]:h-56 [&>svg]:w-56"
            // Generated locally by the Rust `qrcode` crate from a string we build.
            dangerouslySetInnerHTML={{ __html: qrSvg }}
            role="img"
            aria-label={`QR code for ${info.url}`}
          />
        ) : (
          <Banner tone="warning" title="QR code unavailable">
            Type the address and pairing code shown below on your phone.
          </Banner>
        )}
      </div>

      <dl className="mt-5 grid gap-3 text-sm">
        <div>
          <dt className="label">Address</dt>
          <dd className="mt-1 flex items-center gap-2">
            <code className="flex-1 truncate rounded-lg bg-ink-100 px-3 py-2 font-mono text-xs">
              {info.url}
            </code>
            <button
              type="button"
              className="btn-secondary shrink-0 px-3 text-xs"
              onClick={() => void copy(info.pairing_link, 'link')}
            >
              {copied === 'link' ? 'Copied' : 'Copy link'}
            </button>
          </dd>
        </div>

        <div>
          <dt className="label">Pairing code</dt>
          <dd className="mt-1 flex items-center gap-2">
            <code className="flex-1 rounded-lg bg-ink-100 px-3 py-2 font-mono text-base tracking-widest">
              {groupedCode}
            </code>
            <button
              type="button"
              className="btn-secondary shrink-0 px-3 text-xs"
              onClick={() => void copy(info.pairing_code, 'code')}
            >
              {copied === 'code' ? 'Copied' : 'Copy code'}
            </button>
          </dd>
          <p className={`mt-1 text-xs ${expired ? 'text-red-700' : 'text-ink-500'}`}>
            {expired
              ? 'This code expired. Generate a new one to connect another phone.'
              : `Expires in ${remainingSeconds}s. Only one code is valid at a time.`}
          </p>
        </div>

        {info.certificate_fingerprint ? (
          <div>
            <dt className="label">Pinned certificate fingerprint</dt>
            <dd className="mt-1">
              <code className="block break-all rounded-lg bg-ink-100 px-3 py-2 font-mono text-xs">
                {info.certificate_fingerprint}
              </code>
              <p className="mt-1 text-xs text-ink-500">
                Encrypted session (TLS 1.3). The mobile app only connects if the certificate it
                receives hashes to this value, so a machine in the middle cannot impersonate this
                host.
              </p>
            </dd>
          </div>
        ) : null}
      </dl>

      <div className="mt-4 flex flex-wrap gap-2">
        <button type="button" className="btn-secondary" disabled={busy} onClick={onRefreshCode}>
          New pairing code
        </button>
        <button type="button" className="btn-ghost" onClick={onOpenFolder}>
          Open Incoming folder
        </button>
        <button type="button" className="btn-danger ml-auto" disabled={busy} onClick={onStop}>
          Stop sharing
        </button>
      </div>

      <div className="mt-5 rounded-xl bg-ink-50 p-3 text-xs text-ink-600">
        <p>
          Received files are saved to <code className="font-mono">{info.incoming_dir}</code>.
        </p>
        <p className="mt-1">
          The session closes automatically in about{' '}
          {Math.floor(sessionRemaining / 3600)} h {Math.floor((sessionRemaining % 3600) / 60)} min.
        </p>
      </div>

      <label className="mt-4 flex items-start gap-3 rounded-xl border border-ink-200 p-3 text-sm">
        <input
          type="checkbox"
          className="mt-0.5 h-4 w-4 accent-brand-600"
          checked={autoAcceptUploads}
          onChange={(event) => onToggleAutoAccept(event.target.checked)}
        />
        <span>
          <span className="font-semibold">Auto-accept uploads from approved phones</span>
          <span className="mt-1 block text-xs text-ink-500">
            When off, each incoming file waits for your approval and shows its name and size first.
          </span>
        </span>
      </label>
    </section>
  );
}
