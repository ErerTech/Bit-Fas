import { useCallback, useEffect, useRef, useState } from 'react';
import type { BitFastClient } from '../../src/lib/api';
import { formatBytes, formatEta, formatSpeed, shortChecksum } from '../../src/lib/format';
import type { UploadView } from '../../src/lib/types';
import type { JobView, UploadEngine } from '../../src/lib/uploader';
import { Banner } from './Banner';
import { ProgressBar } from './ProgressBar';

interface SendTabProps {
  client: BitFastClient;
  engine: UploadEngine;
  jobs: JobView[];
  enabled: boolean;
  chunkSize: number;
  maxUploadBytes: number;
}

const STATE_LABEL: Record<JobView['state'], string> = {
  queued: 'Queued',
  awaiting_approval: 'Waiting for approval',
  uploading: 'Sending',
  paused: 'Paused',
  verifying: 'Verifying',
  done: 'Received by laptop',
  failed: 'Failed',
  cancelled: 'Cancelled',
  declined: 'Refused',
};

export function SendTab({
  client,
  engine,
  jobs,
  enabled,
  chunkSize,
  maxUploadBytes,
}: SendTabProps) {
  const inputRef = useRef<HTMLInputElement>(null);
  const [error, setError] = useState<string | null>(null);
  const [hostUploads, setHostUploads] = useState<UploadView[]>([]);

  const refreshHostUploads = useCallback(async () => {
    try {
      setHostUploads(await client.uploads());
    } catch {
      // Not fatal: the queue above is still accurate for this page.
    }
  }, [client]);

  useEffect(() => {
    if (enabled) void refreshHostUploads();
  }, [enabled, refreshHostUploads]);

  useEffect(() => {
    const anyDone = jobs.some((job) => job.state === 'done');
    if (anyDone) void refreshHostUploads();
  }, [jobs, refreshHostUploads]);

  const onPick = (list: FileList | null) => {
    if (!list || list.length === 0) return;
    const files: File[] = [];
    for (const file of Array.from(list)) {
      if (file.size > maxUploadBytes) {
        setError(`${file.name} is larger than the ${formatBytes(maxUploadBytes)} limit.`);
        continue;
      }
      files.push(file);
    }
    setError(null);
    if (files.length === 0) return;
    engine.addFiles(files);
    void engine.startAll();
  };

  if (!enabled) {
    return (
      <Banner tone="warning" title="Uploads are not allowed for this device">
        The host approved this phone for downloads only. Ask the host to allow uploads.
      </Banner>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="card p-4">
        <h2 className="text-sm font-semibold text-ink-700">Send files to the laptop</h2>
        <p className="mt-1 text-xs text-ink-500">
          Files are sent in {formatBytes(chunkSize)} chunks. The laptop shows each file (name and
          size) before accepting it.
        </p>

        <input
          ref={inputRef}
          id="file-input"
          type="file"
          multiple
          className="sr-only"
          onChange={(event) => {
            onPick(event.target.files);
            event.target.value = '';
          }}
        />
        <label htmlFor="file-input" className="btn-primary mt-3 w-full cursor-pointer">
          Choose files
        </label>
      </div>

      {error ? (
        <Banner tone="error" live="assertive">
          {error}
        </Banner>
      ) : null}

      {jobs.length === 0 ? (
        <Banner tone="info" title="No files queued">
          Pick photos, videos or documents with “Choose files”. Keep this page open while they
          upload.
        </Banner>
      ) : (
        <ul className="flex flex-col gap-2">
          {jobs.map((job) => (
            <li key={job.key} className="card p-3">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <p className="truncate text-sm font-semibold" title={job.name}>
                    {job.name}
                  </p>
                  <p className="text-xs text-ink-500">
                    {job.sizeBytes === 0 ? (
                      <>Empty file · nothing to send</>
                    ) : (
                      <>
                        {formatBytes(job.transferredBytes)} of {formatBytes(job.sizeBytes)} ·{' '}
                        {formatSpeed(job.bytesPerSec)}
                        {job.state === 'uploading' ? ` · ${formatEta(job.etaSeconds)}` : ''}
                      </>
                    )}
                  </p>
                </div>
                <span
                  className={`chip shrink-0 ${
                    job.state === 'done'
                      ? 'bg-brand-100 text-brand-800'
                      : job.state === 'failed' || job.state === 'declined'
                        ? 'bg-red-100 text-red-800'
                        : job.state === 'paused'
                          ? 'bg-amber-100 text-amber-900'
                          : 'bg-ink-100 text-ink-700'
                  }`}
                >
                  {STATE_LABEL[job.state]}
                </span>
              </div>

              <div className="mt-3">
                <ProgressBar
                  transferred={job.transferredBytes}
                  total={job.sizeBytes}
                  label={`Uploading ${job.name}`}
                  tone={job.state === 'failed' || job.state === 'declined' ? 'danger' : 'brand'}
                  completed={job.state === 'done'}
                />
              </div>

              {job.message ? (
                <p className="mt-2 text-xs text-ink-600" role="status" aria-live="polite">
                  {job.message}
                </p>
              ) : null}

              {job.checksum ? (
                <p className="mt-2 break-all font-mono text-[11px] text-ink-500">
                  BLAKE3 {shortChecksum(job.checksum, 24)}
                </p>
              ) : null}

              <div className="mt-3 flex flex-wrap gap-2">
                {job.state === 'uploading' || job.state === 'awaiting_approval' || job.state === 'verifying' ? (
                  <button type="button" className="btn-secondary" onClick={() => engine.pause(job.key)}>
                    Pause
                  </button>
                ) : null}
                {job.actionable ? (
                  <button type="button" className="btn-primary" onClick={() => void engine.resume(job.key)}>
                    Resume
                  </button>
                ) : null}
                {job.state !== 'done' && job.state !== 'cancelled' && job.state !== 'declined' ? (
                  <button type="button" className="btn-danger" onClick={() => void engine.cancel(job.key)}>
                    Cancel
                  </button>
                ) : (
                  <button type="button" className="btn-ghost" onClick={() => engine.remove(job.key)}>
                    Clear
                  </button>
                )}
              </div>
            </li>
          ))}
        </ul>
      )}

      {jobs.some((job) => job.state === 'done') ? (
        <button type="button" className="btn-ghost" onClick={() => engine.clearFinished()}>
          Clear finished
        </button>
      ) : null}

      {hostUploads.length > 0 ? (
        <details className="card p-3">
          <summary className="cursor-pointer text-sm font-semibold text-ink-700">
            Transfers known to the laptop ({hostUploads.length})
          </summary>
          <ul className="mt-2 flex flex-col gap-1 text-xs text-ink-600">
            {hostUploads.slice(0, 10).map((upload) => (
              <li key={upload.id} className="flex items-center justify-between gap-2">
                <span className="truncate" title={upload.name}>
                  {upload.name}
                </span>
                <span className="shrink-0 font-mono text-[11px] uppercase">{upload.status}</span>
              </li>
            ))}
          </ul>
          <p className="mt-2 text-[11px] leading-relaxed text-ink-500">
            Interrupted transfers stay on the laptop. Choose the same file again to resume — only
            the missing chunks are sent.
          </p>
        </details>
      ) : null}
    </div>
  );
}
