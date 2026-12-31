import type { ProgressSnapshot, UploadView } from '../lib/desktop';
import { formatBytes, formatEta, formatSpeed, shortChecksum } from '../lib/format';
import { Banner } from './Banner';

interface TransferPanelProps {
  uploads: UploadView[];
  progress: Record<string, ProgressSnapshot>;
  stagedBytes: number;
  incomingDir: string;
  busy: boolean;
  onApprove: (id: string) => void;
  onDecline: (id: string) => void;
  onCancel: (id: string) => void;
  onOpenFolder: () => void;
}

const STATUS_LABEL: Record<UploadView['status'], string> = {
  pending_approval: 'Waiting for approval',
  accepted: 'Accepted',
  in_progress: 'Receiving',
  interrupted: 'Interrupted — resumable',
  completed: 'Completed',
  cancelled: 'Cancelled',
  declined: 'Declined',
  failed: 'Failed',
};

const STATUS_TONE: Record<UploadView['status'], string> = {
  pending_approval: 'bg-amber-100 text-amber-900',
  accepted: 'bg-ink-100 text-ink-700',
  in_progress: 'bg-brand-100 text-brand-800',
  interrupted: 'bg-amber-100 text-amber-900',
  completed: 'bg-brand-100 text-brand-800',
  cancelled: 'bg-ink-100 text-ink-600',
  declined: 'bg-red-100 text-red-800',
  failed: 'bg-red-100 text-red-800',
};

export function TransferPanel({
  uploads,
  progress,
  stagedBytes,
  incomingDir,
  busy,
  onApprove,
  onDecline,
  onCancel,
  onOpenFolder,
}: TransferPanelProps) {
  const pending = uploads.filter((upload) => upload.status === 'pending_approval');
  const active = uploads.filter((upload) => upload.status === 'accepted' || upload.status === 'in_progress');
  const others = uploads.filter(
    (upload) => !['pending_approval', 'accepted', 'in_progress'].includes(upload.status),
  );

  return (
    <section className="card p-6">
      <div className="flex items-center justify-between gap-3">
        <div>
          <h2 className="text-base font-semibold">Transfers</h2>
          <p className="text-xs text-ink-500">
            Received files land in <code className="font-mono">{incomingDir}</code>
          </p>
        </div>
        <button type="button" className="btn-secondary shrink-0" onClick={onOpenFolder}>
          Open folder
        </button>
      </div>

      {pending.length > 0 ? (
        <div className="mt-4">
          <h3 className="label">Waiting for your approval</h3>
          <ul className="mt-2 flex flex-col gap-2">
            {pending.map((upload) => (
              <li key={upload.id} className="rounded-xl border border-amber-300 bg-amber-50 p-3">
                <p className="text-sm font-semibold">
                  {upload.name} · {formatBytes(upload.size_bytes)}
                </p>
                <p className="text-xs text-ink-600">
                  from {upload.device_name} · {upload.total_chunks} chunk(s)
                </p>
                <div className="mt-3 flex gap-2">
                  <button
                    type="button"
                    className="btn-primary flex-1"
                    disabled={busy}
                    onClick={() => onApprove(upload.id)}
                  >
                    Accept file
                  </button>
                  <button
                    type="button"
                    className="btn-danger"
                    disabled={busy}
                    onClick={() => onDecline(upload.id)}
                  >
                    Decline
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {active.length > 0 ? (
        <div className="mt-4">
          <h3 className="label">In progress</h3>
          <ul className="mt-2 flex flex-col gap-3">
            {active.map((upload) => {
              const live = progress[upload.id];
              const transferred = live?.transferred_bytes ?? upload.received_bytes;
              const total = live?.total_bytes ?? upload.size_bytes;
              const finished = upload.status === 'completed';
              const percentage =
                total > 0 ? Math.min(100, (transferred / total) * 100) : finished ? 100 : 0;
              return (
                <li key={upload.id} className="rounded-xl border border-ink-200 p-3">
                  <div className="flex items-center justify-between gap-2">
                    <p className="truncate text-sm font-semibold" title={upload.name}>
                      {upload.name}
                    </p>
                    <span className={`chip ${STATUS_TONE[upload.status]}`}>
                      {STATUS_LABEL[upload.status]}
                    </span>
                  </div>
                  <div className="mt-2 h-2 w-full overflow-hidden rounded-full bg-ink-200">
                    <div
                      className="h-full rounded-full bg-brand-500 transition-[width] duration-200"
                      style={{ width: `${percentage}%` }}
                      role="progressbar"
                      aria-label={`Receiving ${upload.name}`}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={Math.round(percentage)}
                    />
                  </div>
                  <div className="mt-1 flex items-center justify-between text-xs text-ink-600">
                    <span>
                      {total === 0 ? (
                        <>Empty file · nothing to receive</>
                      ) : (
                        <>
                          {formatBytes(transferred)} of {formatBytes(total)} ·{' '}
                          {formatSpeed(live?.bytes_per_sec ?? 0)}
                        </>
                      )}
                    </span>
                    <span>{live ? formatEta(live.eta_seconds) : '—'}</span>
                  </div>
                  <div className="mt-2 flex justify-end">
                    <button
                      type="button"
                      className="btn-danger px-3 text-xs"
                      disabled={busy}
                      onClick={() => onCancel(upload.id)}
                    >
                      Cancel
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      ) : null}

      {others.length > 0 ? (
        <div className="mt-4">
          <h3 className="label">History</h3>
          <ul className="mt-2 flex flex-col gap-2">
            {others.slice(0, 20).map((upload) => (
              <li key={upload.id} className="flex items-start justify-between gap-3 py-2">
                <div className="min-w-0">
                  <p className="truncate text-sm" title={upload.name}>
                    {upload.final_name ?? upload.name}{' '}
                    <span className="text-xs text-ink-500">({formatBytes(upload.size_bytes)})</span>
                  </p>
                  {upload.checksum ? (
                    <p className="font-mono text-[11px] text-ink-500">
                      BLAKE3 {shortChecksum(upload.checksum, 20)}
                    </p>
                  ) : null}
                  {upload.error ? (
                    <p className="text-[11px] text-red-700">{upload.error}</p>
                  ) : null}
                </div>
                <span className={`chip shrink-0 ${STATUS_TONE[upload.status]}`}>
                  {STATUS_LABEL[upload.status]}
                </span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {uploads.length === 0 ? (
        <div className="mt-4">
          <Banner tone="info" title="No transfers yet">
            When a phone sends a file you will see its name and size here before anything is
            accepted.
          </Banner>
        </div>
      ) : null}

      {stagedBytes > 0 ? (
        <p className="mt-4 text-xs text-ink-500">
          Partially received data on disk: {formatBytes(stagedBytes)}. Interrupted transfers keep
          their chunks so they can resume later.
        </p>
      ) : null}
    </section>
  );
}
