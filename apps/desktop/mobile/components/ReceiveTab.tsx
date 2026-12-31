import { useCallback, useEffect, useState } from 'react';
import type { BitFastClient } from '../../src/lib/api';
import { formatBytes } from '../../src/lib/format';
import type { SharedFile } from '../../src/lib/types';
import { Banner } from './Banner';

interface ReceiveTabProps {
  client: BitFastClient;
  enabled: boolean;
}

export function ReceiveTab({ client, enabled }: ReceiveTabProps) {
  const [files, setFiles] = useState<SharedFile[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setError(null);
    try {
      setFiles(await client.files());
    } catch (err) {
      setFiles([]);
      setError(err instanceof Error ? err.message : 'Could not load the shared files.');
    }
  }, [client]);

  useEffect(() => {
    if (enabled) void refresh();
  }, [enabled, refresh]);

  const copyLink = async (file: SharedFile) => {
    const url = new URL(client.downloadUrl(file.id), globalThis.location?.href ?? 'http://localhost');
    try {
      await navigator.clipboard.writeText(url.toString());
      setCopied(file.id);
      setTimeout(() => setCopied(null), 2000);
    } catch {
      setError('Copying is blocked in this browser. Tap Download instead.');
    }
  };

  if (!enabled) {
    return (
      <Banner tone="warning" title="Downloads are not allowed for this device">
        The host approved this phone for uploads only. Ask the host to allow downloads.
      </Banner>
    );
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center justify-between">
        <h2 className="text-sm font-semibold text-ink-700">Files shared by the laptop</h2>
        <button type="button" className="btn-ghost px-2" onClick={() => void refresh()}>
          Refresh
        </button>
      </div>

      {error ? (
        <Banner tone="error" live="assertive">
          {error}
        </Banner>
      ) : null}

      {files === null ? (
        <p className="text-sm text-ink-500" role="status">
          Loading…
        </p>
      ) : files.length === 0 ? (
        <Banner tone="info" title="Nothing shared yet">
          The host has not selected any files. Ask them to add files in the Bit-Fast window on the
          laptop.
        </Banner>
      ) : (
        <ul className="flex flex-col gap-2">
          {files.map((file) => (
            <li key={file.id} className="card flex flex-col gap-3 p-3">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <p className="truncate text-sm font-semibold" title={file.name}>
                    {file.name}
                  </p>
                  <p className="text-xs text-ink-500">{formatBytes(file.size_bytes)}</p>
                </div>
                <a
                  className="btn-primary shrink-0"
                  href={client.downloadUrl(file.id)}
                  download={file.name}
                  rel="noopener"
                >
                  Download
                </a>
              </div>
              <div className="flex items-center justify-between gap-2">
                <p className="text-xs text-ink-500">
                  Range requests are supported, so an interrupted download resumes.
                </p>
                <button
                  type="button"
                  className="btn-ghost px-2 text-xs"
                  onClick={() => void copyLink(file)}
                >
                  {copied === file.id ? 'Link copied' : 'Copy link'}
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}

      <p className="text-xs leading-relaxed text-ink-500">
        On iPhone, Safari may open the file instead of saving it: tap the Share button and choose
        “Save to Files”. On Android, Chrome saves to your Downloads folder.
      </p>
    </div>
  );
}
